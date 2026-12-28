//! # FEAGI - Framework for Evolutionary Artificial General Intelligence
//!
//! The program that starts FEAGI. The brain, its REST API and its Zenoh network are in `feagi-core`. This
//! program reads the command line, the configuration and the genome, starts the core's brain server, sends
//! the log to the console, and stops the server when it is told to.

mod brain_server;
mod configuration;
mod error;
mod genome;
mod logging;
mod options;
mod stop_request;

use crate::brain_server::{Addresses, BrainServer};
use crate::configuration::LoadedConfiguration;
use crate::error::FeagiError;
use crate::options::Options;
use feagi_core::interop::transport::rest::server::web_page_access::WebPageAccess;
use feagi_core::runtimes::brain_server::request_network::{AdvertisedAddress, AdvertisedAddresses};
use std::io::Write;
use std::process::ExitCode;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;
use tracing::{info, warn};

/// The exit code for a command line that cannot be used, as `clap` has it
const EXIT_CODE_USAGE: u8 = 2;

/// How long stopping may take. A REST connection that sends nothing can hold it up for longer
const STOP_LIMIT: Duration = Duration::from_secs(5);

/// What the main thread waits for
enum Event {
    StopRequested(&'static str),
    Stopped(Result<(), FeagiError>),
}

fn main() -> ExitCode {
    let options = match Options::from_command_line() {
        Ok(options) => options,
        Err(message) => {
            logging::error_line(format_args!("Error: {message}"));
            return ExitCode::from(EXIT_CODE_USAGE);
        }
    };
    match run(&options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            logging::error_line(format_args!("Error: {error}"));
            ExitCode::FAILURE
        }
    }
}

/// Runs FEAGI until it is told to stop
fn run(options: &Options) -> Result<(), FeagiError> {
    let variable = |name: &str| std::env::var(name).ok();
    logging::start(options, variable)?;
    print_banner();

    let loaded = LoadedConfiguration::load(options.config.as_deref(), variable)?;
    report(&loaded, options);
    let api = &loaded.configuration.api;
    let zenoh = &loaded.configuration.zenoh;

    let web_page_access = api.web_page_access()?;
    if matches!(web_page_access, WebPageAccess::EveryPage) {
        warn!("Every web page open on a computer that reaches FEAGI can read and change the brain (api.web_page_access)");
    }

    // Before the genome, as that can take long and a taken port is known at once
    let addresses = Addresses::find_free(
        &format!("{}:{}", api.bind_host, options.api_port.unwrap_or(api.port)),
        &format!("{}:{}", zenoh.bind_host, zenoh.port),
    )?;
    let genome = match &options.genome {
        Some(path) => genome::open(path)?,
        None => {
            info!("No genome given, so FEAGI starts with the barebones genome");
            genome::barebones()
        }
    };

    // From here on a request to stop is a clean stop. Until now nothing runs, and it just ends the program
    let (sender, events) = mpsc::channel();
    let stop_sender = sender.clone();
    stop_request::watch(move |name| {
        let _ = stop_sender.send(Event::StopRequested(name));
    })?;

    let data_folder = loaded.configuration.system.data_folder();
    match &data_folder {
        Some(folder) => info!(
            "Brains are saved in {}",
            folder.join("cache").join(".genome").display()
        ),
        None => warn!("No home folder is known, so a brain is saved only to a file you name"),
    }
    // What programs that ask are told. The ports are the ones listened on
    let advertised_addresses = AdvertisedAddresses {
        rest_api: Some(AdvertisedAddress {
            host: api.advertised_host.clone(),
            port: addresses.rest_api.port(),
        }),
        zenoh: Some(AdvertisedAddress {
            host: zenoh.advertised_host.clone(),
            port: addresses.zenoh.port(),
        }),
    };

    let server = BrainServer::start(
        addresses,
        web_page_access,
        advertised_addresses,
        genome,
        data_folder,
    )?;
    info!("FEAGI is running. Press Ctrl+C to stop");
    info!("  REST API:   http://{}", addresses.rest_api);
    info!(
        "  Advertised: http://{}:{}",
        api.advertised_host,
        addresses.rest_api.port()
    );
    info!(
        "  Swagger UI: http://{}/swagger-ui/feagi-server.html",
        addresses.rest_api
    );
    info!("  Zenoh:      ws/{}", addresses.zenoh);

    if let Ok(Event::StopRequested(name)) = events.recv() {
        info!("{name} received, stopping");
    }
    std::thread::spawn(move || {
        let _ = sender.send(Event::Stopped(server.stop()));
    });
    match events.recv_timeout(STOP_LIMIT) {
        Ok(Event::Stopped(result)) => result.inspect(|()| info!("FEAGI has stopped")),
        Ok(Event::StopRequested(_)) => Err(FeagiError::StoppedTwice),
        Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
            Err(FeagiError::StopTimedOut(STOP_LIMIT.as_secs()))
        }
    }
}

/// Says which configuration is used, and what the user set that does nothing
fn report(loaded: &LoadedConfiguration, options: &Options) {
    info!("Configuration: {}", loaded.path.display());
    if !loaded.settings_without_effect.is_empty() {
        info!(
            "Settings in it that have no effect in this version: {}",
            loaded.settings_without_effect.join(", ")
        );
    }
    if !loaded.variables_without_effect.is_empty() {
        warn!(
            "Environment variables that have no effect in this version: {}",
            loaded.variables_without_effect.join(", ")
        );
    }
    if options.burst_hz.is_some() {
        warn!("--burst-hz has no effect. The genome sets the burst rate");
    }
}

fn print_banner() {
    let version = format!("Version {} - Apache-2.0 License", env!("CARGO_PKG_VERSION"));
    // Not `println!`, which panics if nobody reads the output
    let _ = writeln!(
        std::io::stdout(),
        r#"
╔═══════════════════════════════════════════════════════════════════╗
║                                                                   ║
║   ███████╗███████╗ █████╗  ██████╗ ██╗                            ║
║   ██╔════╝██╔════╝██╔══██╗██╔════╝ ██║                            ║
║   █████╗  █████╗  ███████║██║  ███╗██║                            ║
║   ██╔══╝  ██╔══╝  ██╔══██║██║   ██║██║                            ║
║   ██║     ███████╗██║  ██║╚██████╔╝██║                            ║
║   ╚═╝     ╚══════╝╚═╝  ╚═╝ ╚═════╝ ╚═╝                            ║
║                                                                   ║
║   Framework for Evolutionary Artificial General Intelligence      ║
║   {version:<64}║
║   Copyright 2016-2026 Neuraville Inc.                             ║
║                                                                   ║
╚═══════════════════════════════════════════════════════════════════╝
"#
    );
}
