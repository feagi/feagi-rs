//! Requests to stop from outside: Ctrl+C in a terminal, and the signal Neurorobotics Studio, the Python SDK
//! and the operating system send

use crate::error::FeagiError;

/// Calls `on_request` with the name of every request, on a thread of its own
#[cfg(unix)]
pub fn watch(on_request: impl Fn(&'static str) + Send + 'static) -> Result<(), FeagiError> {
    use signal_hook::consts::{SIGINT, SIGTERM};

    let mut signals = signal_hook::iterator::Signals::new([SIGINT, SIGTERM])
        .map_err(|error| FeagiError::StopRequests(error.to_string()))?;
    std::thread::spawn(move || {
        for signal in signals.forever() {
            on_request(if signal == SIGINT {
                "Ctrl+C"
            } else {
                "SIGTERM"
            });
        }
    });
    Ok(())
}

/// Calls `on_request` with the name of every request, on a thread of its own
#[cfg(windows)]
pub fn watch(on_request: impl Fn(&'static str) + Send + 'static) -> Result<(), FeagiError> {
    ctrlc::set_handler(move || on_request("Ctrl+C or a closed window"))
        .map_err(|error| FeagiError::StopRequests(error.to_string()))
}
