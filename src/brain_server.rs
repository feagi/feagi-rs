//! Starts and stops the brain server of feagi-core

use crate::error::FeagiError;
use crate::genome::Genome;
use feagi_core::feagi_basis::parallelism::block_on_thread;
use feagi_core::feagi_basis::parallelism::feagi_worker::feagi_worker_builder::{FeagiWorkerBuilder, WorkerStartError};
use feagi_core::feagi_basis::parallelism::feagi_worker::worker_internals::worker_spawner_implementation::impl_std::FeagiStdThreadSpawner;
use feagi_core::runtimes::brain_server::designer_brain_server::{
    DesignerBrainServerLaunchError, DesignerBrainServerWorker, DesignerBrainServerWorkerBuilder,
};
use feagi_interop::transport::rest::server::web_page_access::WebPageAccess;
use feagi_interop::transport::zenoh::zenoh_configuration::ZenohConfigurationBuilder;
use std::net::{SocketAddr, TcpListener, ToSocketAddrs};

const REST_API: &str = "the REST API";
const ZENOH: &str = "Zenoh";

/// Decides everything left to chance, such as neurons that fire by chance. Always the same one, so that every
/// start of a genome runs the same
const RUN_SEED: u64 = 0;

/// The addresses the brain server listens on
#[derive(Debug, Clone, Copy)]
pub struct Addresses {
    pub rest_api: SocketAddr,
    pub zenoh: SocketAddr,
}

impl Addresses {
    /// Looks up the names in `host:port` and checks that both addresses are free, so that a taken port is known before
    /// anything is started
    pub fn find_free(rest_api: &str, zenoh: &str) -> Result<Self, FeagiError> {
        let rest_api = free_address(REST_API, rest_api)?;
        let zenoh = free_address(ZENOH, zenoh)?;
        if rest_api == zenoh {
            return Err(FeagiError::SettingInvalid {
                setting: "zenoh.port",
                reason: format!("{zenoh} is already used for the REST API"),
            });
        }
        Ok(Self { rest_api, zenoh })
    }
}

/// The first of the addresses `address` stands for that can be listened on
fn free_address(service: &'static str, address: &str) -> Result<SocketAddr, FeagiError> {
    let bind = || {
        let candidates: Vec<SocketAddr> = address.to_socket_addrs()?.collect();
        // Closed again right away. The brain server opens its own
        TcpListener::bind(candidates.as_slice())?.local_addr()
    };
    bind().map_err(|error| FeagiError::CannotBind {
        service,
        address: address.to_string(),
        error,
    })
}

/// A running brain server
pub struct BrainServer {
    worker: DesignerBrainServerWorker,
}

impl BrainServer {
    /// Starts the brain server. It answers at once, and builds the brain from `genome` on its own thread
    pub fn start(
        addresses: Addresses,
        web_page_access: WebPageAccess,
        genome: Genome,
    ) -> Result<Self, FeagiError> {
        let mut zenoh_configuration = ZenohConfigurationBuilder::new();
        zenoh_configuration.set_ws_server_bind(addresses.zenoh);
        let builder = DesignerBrainServerWorkerBuilder {
            rest_server_socket: addresses.rest_api,
            rest_web_page_access: web_page_access,
            zenoh_configuration: zenoh_configuration
                .build()
                .expect("a websocket server is enabled"),
            initial_genome: genome,
            run_seed: RUN_SEED,
        };
        match builder.build_worker(&FeagiStdThreadSpawner, ()) {
            Ok((worker, ())) => Ok(Self { worker }),
            Err(WorkerStartError::WorkerError(error)) => Err(launch_error(error, addresses)),
            Err(WorkerStartError::SpawnerError(error)) => Err(FeagiError::Launch(error.into())),
        }
    }

    /// Stops the brain server and waits until all of its threads have ended
    pub fn stop(mut self) -> Result<(), FeagiError> {
        block_on_thread(self.worker.stop()).map_err(|_| FeagiError::EndedEarly)?;
        self.worker.join().map_err(|_| FeagiError::EndedEarly)
    }
}

/// The core does not say why it could not listen on an address, so ask the system again. Another program can
/// have taken the address after it was checked
fn launch_error(error: DesignerBrainServerLaunchError, addresses: Addresses) -> FeagiError {
    let check = match &error {
        DesignerBrainServerLaunchError::RestServer(_) => {
            free_address(REST_API, &addresses.rest_api.to_string())
        }
        DesignerBrainServerLaunchError::Zenoh(_) => {
            free_address(ZENOH, &addresses.zenoh.to_string())
        }
        _ => return FeagiError::Launch(error),
    };
    check.err().unwrap_or(FeagiError::Launch(error))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_gives_an_address_and_a_taken_one_gives_the_reason() {
        let taken = TcpListener::bind("127.0.0.1:0").expect("a port is free");
        let address = taken.local_addr().expect("it has an address").to_string();
        let message = free_address(REST_API, &address)
            .expect_err("the port is taken")
            .to_string();
        assert!(
            message.starts_with(&format!("Cannot bind the REST API to {address}: ")),
            "{message}"
        );

        drop(taken);
        let port = address.rsplit(':').next().expect("it has a port");
        let found =
            free_address(REST_API, &format!("localhost:{port}")).expect("the port is free again");
        assert_eq!(found.port().to_string(), port);
    }

    #[test]
    fn a_port_taken_after_the_check_is_named_too() {
        let taken = TcpListener::bind("127.0.0.1:0").expect("a port is free");
        let address = taken.local_addr().expect("it has an address");
        let error = DesignerBrainServerLaunchError::RestServer(WorkerStartError::WorkerError(
            feagi_interop::transport::rest::server::error::FeagiRestServerError::FailedToBindToSocket,
        ));
        let message = launch_error(
            error,
            Addresses {
                rest_api: address,
                zenoh: address,
            },
        )
        .to_string();
        assert!(message.starts_with("Cannot bind the REST API"), "{message}");
    }
}
