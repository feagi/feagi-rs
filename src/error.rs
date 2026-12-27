//! Why FEAGI could not start or stop. Every message is one line, as it is shown to the user as it is

use feagi_core::genome::data::genomes::file::GenomeFileLoadError;
use feagi_core::runtimes::brain_server::designer_brain_server::DesignerBrainServerLaunchError;
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum FeagiError {
    #[error("No feagi_configuration.toml in {} or its parent folders. Give one with --config or FEAGI_CONFIG_PATH", .0.display())]
    ConfigurationNotFound(PathBuf),
    #[error("Cannot read the configuration file {}: {error}", .path.display())]
    ConfigurationUnreadable {
        path: PathBuf,
        error: std::io::Error,
    },
    #[error("The configuration file {} is not valid, line {line} (`{text}`): {message}", .path.display())]
    ConfigurationInvalid {
        path: PathBuf,
        line: usize,
        text: String,
        message: String,
    },
    #[error("{setting} is not valid: {reason}")]
    SettingInvalid {
        setting: &'static str,
        reason: String,
    },
    #[error("The log filter from {origin} is not valid: {error}")]
    LogFilterInvalid { origin: &'static str, error: String },
    #[error("Cannot read the genome file {}: {error}", .path.display())]
    GenomeUnreadable {
        path: PathBuf,
        error: std::io::Error,
    },
    #[error("Genome files must use the .genome extension, which {} does not have", .0.display())]
    GenomeExtension(PathBuf),
    #[error("Cannot open the genome file {}: {error}", .path.display())]
    GenomeInvalid {
        path: PathBuf,
        error: GenomeFileLoadError,
    },
    #[cfg(feature = "legacy-genomes")]
    #[error("Cannot open the genome file {}. It is not a genome of the new FEAGI, and as one of the old FEAGI: {error}", .path.display())]
    LegacyGenomeInvalid {
        path: PathBuf,
        error: feagi_core::migrator::MigrateError,
    },
    #[cfg(not(feature = "legacy-genomes"))]
    #[error("Cannot open the genome file {}. It is not a genome of the new FEAGI, and this build cannot convert genomes of the old one", .0.display())]
    LegacyGenomeNotSupported(PathBuf),
    /// Studio looks for "Cannot bind" to tell a taken port from other errors
    #[error("Cannot bind {service} to {address}: {error}")]
    CannotBind {
        service: &'static str,
        address: String,
        error: std::io::Error,
    },
    #[error("The brain server did not start: {0}")]
    Launch(DesignerBrainServerLaunchError),
    #[error("Cannot listen for stop requests: {0}")]
    StopRequests(String),
    #[error("The brain server ended before it was told to stop")]
    EndedEarly,
    #[error("FEAGI did not stop within {0} seconds, so it was ended")]
    StopTimedOut(u64),
    #[error("Told to stop twice, so FEAGI was ended without waiting")]
    StoppedTwice,
}
