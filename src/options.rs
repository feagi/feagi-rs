//! The command line

use clap::parser::ValueSource;
use clap::{Arg, ArgAction, CommandFactory, FromArgMatches, Parser};
use std::path::PathBuf;

/// FEAGI - Framework for Evolutionary Artificial General Intelligence
#[derive(Parser, Debug)]
#[command(name = "feagi", version, author, about, long_about = None)]
pub struct Options {
    /// Path to feagi_configuration.toml (searched for if not given)
    #[arg(short = 'f', long)]
    pub config: Option<PathBuf>,

    /// Path to a `.genome` file to start with
    #[arg(short = 'g', long)]
    pub genome: Option<PathBuf>,

    /// Log debug messages of all FEAGI crates
    #[arg(short, long)]
    pub verbose: bool,

    /// Log debug messages of one crate, for example `--debug feagi-genome`. Can be repeated
    #[arg(long, value_name = "CRATE")]
    pub debug: Vec<String>,

    /// Log debug messages of all FEAGI crates
    #[arg(long)]
    pub debug_all: bool,

    /// Use this port for the REST API instead of the one in the configuration
    #[arg(long, value_name = "PORT", value_parser = clap::value_parser!(u16).range(1..))]
    pub api_port: Option<u16>,

    /// Number format of the neurons. Only fp32 is available
    #[arg(long, value_parser = ["fp32", "int8"])]
    pub precision: Option<String>,

    /// Has no effect. The genome sets the burst rate
    #[arg(long, value_name = "HZ")]
    pub burst_hz: Option<u64>,
}

/// An option of the old FEAGI that can do nothing on the new core. It stays known, so that whoever uses it
/// learns why it is refused
struct RefusedOption {
    name: &'static str,
    short: Option<char>,
    takes_value: bool,
    reason: &'static str,
}

const NO_TRACING: &str = "the new FEAGI core cannot trace single neurons";

const REFUSED_OPTIONS: [RefusedOption; 13] = [
    refused("connectome", Some('c'), true, "the new FEAGI core cannot restore a connectome yet. Start its genome with --genome instead"),
    refused("viz-transport", None, true, "the new FEAGI core sends activity over Zenoh only, so there is nothing to choose"),
    refused("npu-trace", None, false, NO_TRACING),
    refused("npu-trace-synapse", None, false, NO_TRACING),
    refused("npu-trace-dynamics", None, false, NO_TRACING),
    refused("npu-trace-src", None, true, NO_TRACING),
    refused("npu-trace-dst", None, true, NO_TRACING),
    refused("npu-trace-neuron", None, true, NO_TRACING),
    refused("npu-trace-cortical-idx", None, true, NO_TRACING),
    refused("npu-trace-cortical-id", None, true, NO_TRACING),
    refused("npu-trace-chain-upstream", None, true, NO_TRACING),
    refused("npu-trace-chain-downstream", None, true, NO_TRACING),
    refused("npu-trace-area-fire-ids", None, false, NO_TRACING),
];

const fn refused(
    name: &'static str,
    short: Option<char>,
    takes_value: bool,
    reason: &'static str,
) -> RefusedOption {
    RefusedOption {
        name,
        short,
        takes_value,
        reason,
    }
}

impl Options {
    /// Reads the command line. Prints help, the version or an error of the command line and ends the program
    /// where `clap` does. `Err` holds the message for an option that is refused
    pub fn from_command_line() -> Result<Self, String> {
        let command = REFUSED_OPTIONS
            .iter()
            .fold(Self::command(), |command, option| {
                let action = if option.takes_value {
                    ArgAction::Append
                } else {
                    ArgAction::SetTrue
                };
                command.arg(
                    Arg::new(option.name)
                        .long(option.name)
                        .short(option.short)
                        .action(action)
                        .hide(true),
                )
            });
        let matches = command.get_matches();

        for option in &REFUSED_OPTIONS {
            if matches.value_source(option.name) == Some(ValueSource::CommandLine) {
                return Err(format!(
                    "--{} is not available: {}",
                    option.name, option.reason
                ));
            }
        }
        let options = Self::from_arg_matches(&matches).unwrap_or_else(|error| error.exit());
        if options.precision.as_deref() == Some("int8") {
            return Err(
                "--precision int8 is not available: the new FEAGI core computes with fp32 only"
                    .to_string(),
            );
        }
        Ok(options)
    }
}
