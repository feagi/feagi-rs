//! Where the log goes and what is in it. The core only reports; the program decides
//!
//! The log goes to the standard output. Neurorobotics Studio and the Python SDK save it from there

use crate::error::FeagiError;
use crate::options::Options;
use std::io::{IsTerminal, Write};
use tracing::info;
use tracing_subscriber::EnvFilter;

/// The old genome crate reports every cortical area it reads. What was converted is said in one line already
const DEFAULT_FILTER: &str = "info,feagi_evolutionary=warn";

/// How the names of FEAGI's crates start. A filter matches every name that starts with its own
const FEAGI_CRATES: [&str; 4] = ["feagi", "connectome", "burst", "migrator"];

/// Starts the log, and makes a panic on any thread end FEAGI
pub fn start(
    options: &Options,
    variable: impl Fn(&str) -> Option<String>,
) -> Result<(), FeagiError> {
    let debug_filter = debug_filter(options, variable("FEAGI_DEBUG"));
    let rust_log = variable("RUST_LOG");
    let (origin, text) = match &rust_log {
        Some(text) => ("RUST_LOG", text),
        None => ("--debug or FEAGI_DEBUG", &debug_filter),
    };
    let filter = EnvFilter::try_new(text).map_err(|error| FeagiError::LogFilterInvalid {
        origin,
        error: error.to_string(),
    })?;

    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        // Else a line that can't be written is reported with `eprintln!`, which panics when nobody reads any more
        .log_internal_errors(false)
        .with_ansi(std::io::stdout().is_terminal())
        .init();
    if rust_log.is_some() && debug_filter != DEFAULT_FILTER {
        info!("RUST_LOG is set, so --verbose, --debug, --debug-all and FEAGI_DEBUG have no effect");
    }

    // The core reports some failures as a panic, for example a genome it cannot build. Going on without one
    // of its threads would leave a FEAGI that answers but does nothing
    std::panic::set_hook(Box::new(|panic| {
        let message = panic.to_string().replace('\n', " ");
        error_line(format_args!(
            "Error: FEAGI ended because of an internal error: {message}"
        ));
        std::process::exit(1);
    }));
    Ok(())
}

/// Writes a line to the standard error. A line that can't be written is lost, as it must never end FEAGI:
/// `eprintln!` panics once the program that read the output has ended
pub fn error_line(line: std::fmt::Arguments) {
    let _ = writeln!(std::io::stderr(), "{line}");
}

/// The log filter for the debug options. `environment` is the value of `FEAGI_DEBUG`: `all` or crate names,
/// separated by commas
fn debug_filter(options: &Options, environment: Option<String>) -> String {
    let environment = environment.unwrap_or_default();
    let mut names: Vec<&str> = options.debug.iter().map(String::as_str).collect();
    names.extend(
        environment
            .split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty() && *name != "all"),
    );
    if options.verbose || options.debug_all || environment.trim() == "all" {
        names.extend(FEAGI_CRATES);
    }
    // A crate is `feagi-genome`, but its log messages are from `feagi_genome`
    let mut directives: Vec<String> = names
        .iter()
        .map(|name| format!("{}=debug", name.replace('-', "_")))
        .collect();
    directives.push(DEFAULT_FILTER.to_string());
    directives.join(",")
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    const PANIC_ON_PURPOSE: &str = "FEAGI_TEST_PANIC_ON_PURPOSE";

    /// Runs itself again, as the program that panics does not come back
    #[test]
    fn a_panic_on_any_thread_ends_the_program_with_one_error() {
        if std::env::var(PANIC_ON_PURPOSE).is_ok() {
            start(&Options::parse_from(["feagi"]), |_| None).expect("the log starts");
            let _ = std::thread::spawn(|| panic!("first line\nsecond line")).join();
            return; // Exit code 0, which fails the test
        }
        let name = "logging::tests::a_panic_on_any_thread_ends_the_program_with_one_error";
        let outcome = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env(PANIC_ON_PURPOSE, "1")
            .output()
            .unwrap();
        let errors = String::from_utf8(outcome.stderr).unwrap();
        assert_eq!(outcome.status.code(), Some(1), "{errors}");
        assert!(
            errors.starts_with("Error: FEAGI ended because of an internal error: "),
            "{errors}"
        );
        assert!(
            errors.trim_end().ends_with("first line second line") && errors.lines().count() == 1,
            "{errors}"
        );
    }

    fn filter(arguments: &[&str], environment: Option<&str>) -> String {
        let options = Options::parse_from([&["feagi"], arguments].concat());
        debug_filter(&options, environment.map(str::to_string))
    }

    #[test]
    fn debug_options_and_the_environment_add_crates() {
        assert_eq!(filter(&[], None), DEFAULT_FILTER);
        assert_eq!(
            filter(&["--debug", "feagi-genome"], Some("feagi_interop, ")),
            format!("feagi_genome=debug,feagi_interop=debug,{DEFAULT_FILTER}")
        );
        let all =
            format!("feagi=debug,connectome=debug,burst=debug,migrator=debug,{DEFAULT_FILTER}");
        assert_eq!(filter(&["--verbose"], None), all);
        assert_eq!(filter(&["--debug-all"], None), all);
        assert_eq!(filter(&[], Some("all")), all);
    }
}
