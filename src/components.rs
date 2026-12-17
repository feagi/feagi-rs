//! Internal FEAGI component initialization
//!
//! This module contains the logic for initializing FEAGI's core components.
//! It is internal to the library and should not be used directly by embedders.

use anyhow::{Context, Result};
use parking_lot::RwLock;
use std::sync::{Arc, Mutex};
use tracing::{error, info, warn};

use crate::network_provider::FeagiNetworkConnectionInfoProvider;
use feagi_api::endpoints::network::NetworkConnectionInfoProvider;
use feagi_api::transports::http::server::{create_http_server, ApiState};
use feagi_brain_development::ConnectomeManager;
use feagi_config::FeagiConfig;
use feagi_io::{AgentID, SensoryIntakeQueue};
use feagi_npu_burst_engine::backend::GpuConfig;
use feagi_npu_burst_engine::{
    BurstLoopRunner, DynamicNPU, RustNPU, SensoryIngressPayload, SensoryIntake, TracingMutex,
};
use feagi_services::impls::{AgentServiceImpl, SystemServiceImpl};
use feagi_services::traits::agent_service::AgentService;
use feagi_services::*;

// New architecture imports
use feagi_agent::server::auth::DummyAuth;
use feagi_agent::server::FeagiAgentHandler;

use feagi_io::protocol_implementations::websocket::websocket_std::{
    FeagiWebSocketServerPublisherProperties, FeagiWebSocketServerPullerProperties,
    FeagiWebSocketServerRouterProperties,
};
#[cfg(feature = "zmq-transport")]
use feagi_io::protocol_implementations::zmq::{
    FeagiZmqServerPublisherProperties, FeagiZmqServerPullerProperties,
    FeagiZmqServerRouterProperties,
};

/// Core FEAGI components
///
/// All components are wrapped in Arc/Mutex for thread-safe access.
pub struct FeagiComponents {
    pub npu: Arc<feagi_npu_burst_engine::TracingMutex<DynamicNPU>>,
    pub connectome_manager: Arc<RwLock<ConnectomeManager>>,
    pub runtime_service: Arc<RuntimeServiceImpl>,
    pub burst_runner: Arc<RwLock<BurstLoopRunner>>,
    pub agent_handler: Arc<Mutex<FeagiAgentHandler>>,
    /// Transport-agnostic sensory queue (feagi-io); feed from polling loop when agents send sensory
    pub sensory_intake_queue: Arc<SensoryIntakeQueue>,
}

/// Initialize all core FEAGI components
///
/// This function is adapted from main.rs initialization logic.
pub async fn initialize_components(config: &FeagiConfig) -> Result<FeagiComponents> {
    use feagi_npu_burst_engine::backend::CPUBackend;
    use feagi_npu_neural::types::FeagiError;
    use feagi_npu_runtime::StdRuntime;

    info!("  Initializing NPU...");

    // GPU config is available but not yet used in NPU initialization
    let _gpu_config = GpuConfig {
        use_gpu: config.resources.use_gpu,
        hybrid_enabled: config.neural.hybrid.enabled,
        gpu_threshold: config.neural.hybrid.gpu_threshold,
        gpu_memory_fraction: config.resources.gpu_memory_fraction,
    };

    // Default to INT8 quantization for embedded mode (memory efficient)
    let runtime = StdRuntime;
    let backend = CPUBackend::new();

    let npu_result = RustNPU::new(
        runtime,
        backend,
        config.connectome.neuron_space,
        config.connectome.synapse_space,
        10, // fire_ledger_window
    );

    // Wrap NPU in TracingMutex (or Mutex if tracing disabled) to automatically log all lock acquisitions
    // When npu-lock-tracing feature is disabled, TracingMutex is a type alias for std::sync::Mutex (zero overhead)
    let npu = Arc::new(TracingMutex::new(
        DynamicNPU::INT8(
            npu_result.map_err(|e: FeagiError| anyhow::anyhow!("Failed to create NPU: {}", e))?,
        ),
        "NPU",
    ));

    info!("    ✓ NPU initialized with INT8 quantization");

    // Initialize ConnectomeManager
    info!("  Initializing ConnectomeManager...");
    let manager = ConnectomeManager::instance();
    manager.write().set_npu(Arc::clone(&npu));
    // Library mode has no binary startup: set the IO plate scope before any genome can load.
    apply_io_plate_scope_to_manager(config, &manager);
    info!("    ✓ ConnectomeManager initialized");

    // Initialize Agent Handler (new architecture)
    info!("  Creating Agent Handler (new architecture)...");

    let auth_backend = Box::new(DummyAuth {});
    let mut agent_handler = FeagiAgentHandler::new(auth_backend);

    // Add ZMQ servers if enabled
    #[cfg(feature = "zmq-transport")]
    {
        info!("    Adding ZMQ transport servers...");

        // Registration router (command/control) - single shared router
        let registration_addr = format!(
            "tcp://{}:{}",
            config.agent.bind_host, config.agent.registration_port
        );
        let registration_adv_addr = format!(
            "tcp://{}:{}",
            config.agent.advertised_host, config.agent.registration_port
        );
        let router_props = Box::new(
            FeagiZmqServerRouterProperties::new(&registration_addr, &registration_adv_addr)
                .context("Failed to create ZMQ router properties")?,
        );
        agent_handler
            .add_and_start_command_control_server(router_props)
            .context("Failed to add ZMQ registration server")?;
        info!("      ✓ ZMQ registration router: {}", registration_addr);

        // Multiple agent slots: handler consumes one puller + two publishers per ZMQ agent.
        // Slot 0 uses config ports; slots 1..N use offset ranges to avoid overlap.
        const ZMQ_AGENT_SLOTS: u16 = 8;
        const ZMQ_SENSORY_OFFSET: u16 = 5566; // slots 1.. use 5566, 5567, ...
        const ZMQ_MOTOR_OFFSET: u16 = 5574; // slots 1.. use 5574, 5575, ...
        const ZMQ_VIZ_OFFSET: u16 = 5582; // slots 1.. use 5582, 5583, ...

        for slot in 0..ZMQ_AGENT_SLOTS {
            let (sensory_port, motor_port, viz_port) = if slot == 0 {
                (
                    config.ports.zmq_sensory_port,
                    config.ports.zmq_motor_port,
                    config.ports.zmq_visualization_port,
                )
            } else {
                let i = slot;
                (
                    ZMQ_SENSORY_OFFSET + i - 1,
                    ZMQ_MOTOR_OFFSET + i - 1,
                    ZMQ_VIZ_OFFSET + i - 1,
                )
            };

            let sensory_addr = format!("tcp://{}:{}", config.zmq.bind_host, sensory_port);
            let sensory_adv_addr = format!("tcp://{}:{}", config.zmq.advertised_host, sensory_port);
            let sensory_props = Box::new(
                FeagiZmqServerPullerProperties::new(&sensory_addr, &sensory_adv_addr)
                    .context("Failed to create ZMQ sensory puller properties")?,
            );
            agent_handler.add_puller_server(sensory_props);

            let motor_addr = format!("tcp://{}:{}", config.zmq.bind_host, motor_port);
            let motor_adv_addr = format!("tcp://{}:{}", config.zmq.advertised_host, motor_port);
            let motor_props = Box::new(
                FeagiZmqServerPublisherProperties::new(&motor_addr, &motor_adv_addr)
                    .context("Failed to create ZMQ motor publisher properties")?,
            );
            agent_handler.add_publisher_server(motor_props);

            let viz_addr = format!("tcp://{}:{}", config.zmq.bind_host, viz_port);
            let viz_adv_addr = format!("tcp://{}:{}", config.zmq.advertised_host, viz_port);
            let viz_props = Box::new(
                FeagiZmqServerPublisherProperties::new(&viz_addr, &viz_adv_addr)
                    .context("Failed to create ZMQ visualization publisher properties")?,
            );
            agent_handler.add_publisher_server(viz_props);
        }
        info!(
            "      ✓ ZMQ sensory/motor/viz: {} slots (ports 0: {}/{}/{}, 1..: {}-{}/{}-{}/{}-{})",
            ZMQ_AGENT_SLOTS,
            config.ports.zmq_sensory_port,
            config.ports.zmq_motor_port,
            config.ports.zmq_visualization_port,
            ZMQ_SENSORY_OFFSET,
            ZMQ_SENSORY_OFFSET + ZMQ_AGENT_SLOTS - 2,
            ZMQ_MOTOR_OFFSET,
            ZMQ_MOTOR_OFFSET + ZMQ_AGENT_SLOTS - 2,
            ZMQ_VIZ_OFFSET,
            ZMQ_VIZ_OFFSET + ZMQ_AGENT_SLOTS - 2
        );
    }

    // Add WebSocket servers if enabled
    if config.websocket.enabled {
        info!("    Adding WebSocket transport servers...");

        // Registration router
        let ws_registration_addr = format!(
            "{}:{}",
            config.websocket.bind_host, config.websocket.registration_port
        );
        let ws_registration_adv_addr = format!(
            "{}:{}",
            config.websocket.advertised_host, config.websocket.registration_port
        );
        let ws_router_props = Box::new(
            FeagiWebSocketServerRouterProperties::new_with_remote(
                &ws_registration_addr,
                &ws_registration_adv_addr,
            )
            .context("Failed to create WebSocket router properties")?,
        );
        agent_handler
            .add_and_start_command_control_server(ws_router_props)
            .context("Failed to add WebSocket registration server")?;
        info!(
            "      ✓ WebSocket registration router: {}",
            ws_registration_addr
        );

        // Sensory puller
        let ws_sensory_addr = format!(
            "{}:{}",
            config.websocket.bind_host, config.websocket.sensory_port
        );
        let ws_sensory_adv_addr = format!(
            "{}:{}",
            config.websocket.advertised_host, config.websocket.sensory_port
        );
        let ws_sensory_props = Box::new(
            FeagiWebSocketServerPullerProperties::new_with_remote(
                &ws_sensory_addr,
                &ws_sensory_adv_addr,
            )
            .context("Failed to create WebSocket sensory puller properties")?,
        );
        agent_handler.add_puller_server(ws_sensory_props);
        info!("      ✓ WebSocket sensory puller: {}", ws_sensory_addr);

        // Motor publisher
        let ws_motor_addr = format!(
            "{}:{}",
            config.websocket.bind_host, config.websocket.motor_port
        );
        let ws_motor_adv_addr = format!(
            "{}:{}",
            config.websocket.advertised_host, config.websocket.motor_port
        );
        let ws_motor_props = Box::new(
            FeagiWebSocketServerPublisherProperties::new(&ws_motor_addr, &ws_motor_adv_addr)
                .context("Failed to create WebSocket motor publisher properties")?,
        );
        agent_handler.add_publisher_server(ws_motor_props);
        info!("      ✓ WebSocket motor publisher: {}", ws_motor_addr);

        // Visualization publisher
        let ws_viz_addr = format!(
            "{}:{}",
            config.websocket.bind_host, config.websocket.visualization_port
        );
        let ws_viz_adv_addr = format!(
            "{}:{}",
            config.websocket.advertised_host, config.websocket.visualization_port
        );
        let ws_viz_props = Box::new(
            FeagiWebSocketServerPublisherProperties::new(&ws_viz_addr, &ws_viz_adv_addr)
                .context("Failed to create WebSocket visualization publisher properties")?,
        );
        agent_handler.add_publisher_server(ws_viz_props);
        info!("      ✓ WebSocket visualization publisher: {}", ws_viz_addr);
    }

    let agent_handler = Arc::new(Mutex::new(agent_handler));
    info!("    ✓ Agent Handler created with transports");

    // Initialize BurstLoopRunner
    info!("  Initializing BurstLoopRunner...");
    let burst_timestep = config.neural.burst_engine_timestep;

    // Create agent-handler-backed publishers
    struct AgentHandlerVisualizationPublisher {
        #[allow(dead_code)] // TODO: Use when encoding/sending is implemented
        handler: Arc<Mutex<FeagiAgentHandler>>,
    }

    impl feagi_npu_burst_engine::VisualizationPublisher for AgentHandlerVisualizationPublisher {
        fn publish_raw_fire_queue_for_agent(
            &self,
            agent_id: &str,
            fire_data: feagi_npu_burst_engine::RawFireQueueSnapshot,
        ) -> Result<(), String> {
            if fire_data.is_empty() {
                return Ok(());
            }

            let mut handler_guard = self.handler.lock().unwrap();

            // Convert RawFireQueueSnapshot to CorticalMappedXYZPNeuronVoxels
            use feagi_serialization::FeagiByteContainer;
            use feagi_structures::genomic::cortical_area::CorticalID;
            use feagi_structures::neuron_voxels::xyzp::{
                CorticalMappedXYZPNeuronVoxels, NeuronVoxelXYZPArrays,
            };

            let mut cortical_mapped = CorticalMappedXYZPNeuronVoxels::new();

            for (_area_idx, fire_queue_data) in fire_data {
                // Parse cortical_id from base64 string
                if let Ok(cortical_id) = CorticalID::try_from_base_64(&fire_queue_data.cortical_id)
                {
                    if let Ok(neuron_voxels) = NeuronVoxelXYZPArrays::new_from_vectors(
                        fire_queue_data.coords_x,
                        fire_queue_data.coords_y,
                        fire_queue_data.coords_z,
                        fire_queue_data.potentials,
                    ) {
                        cortical_mapped.insert(cortical_id, neuron_voxels);
                    }
                }
            }

            let agent_id = match AgentID::try_from_base64(agent_id) {
                Ok(id) => id,
                Err(e) => {
                    static WARNED_VIZ: std::sync::OnceLock<
                        std::sync::Mutex<std::collections::HashSet<String>>,
                    > = std::sync::OnceLock::new();
                    let warned = WARNED_VIZ
                        .get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()));
                    let mut warned = warned.lock().unwrap();
                    if warned.insert(agent_id.to_string()) {
                        tracing::warn!(
                            "Visualization agent_id '{}' is not valid base64 AgentID ({}). \
                             Skipping viz publish. Ensure agents register with base64-encoded AgentDescriptor.",
                            agent_id, e
                        );
                    }
                    return Ok(());
                }
            };

            // Wrap visualization payload in a FEAGI byte container and route by AgentID.
            let mut container = FeagiByteContainer::new_empty();
            container
                .set_agent_identifier(agent_id)
                .map_err(|e| format!("Failed to set visualization agent identifier: {:?}", e))?;
            container
                .overwrite_byte_data_with_single_struct_data(&cortical_mapped, 0)
                .map_err(|e| format!("Failed to wrap visualization: {:?}", e))?;
            handler_guard
                .send_visualization_data(agent_id, &container)
                .map_err(|e| format!("Failed to send visualization: {:?}", e))?;

            Ok(())
        }
    }

    struct AgentHandlerMotorPublisher {
        #[allow(dead_code)] // TODO: Use when SessionID lookup is implemented
        handler: Arc<Mutex<FeagiAgentHandler>>,
    }

    impl feagi_npu_burst_engine::MotorPublisher for AgentHandlerMotorPublisher {
        fn publish_motor(&self, agent_id: &str, data: &[u8]) -> Result<(), String> {
            if data.is_empty() {
                return Ok(());
            }

            let mut handler_guard = self.handler.lock().unwrap();

            let agent_id = match AgentID::try_from_base64(agent_id) {
                Ok(id) => id,
                Err(e) => {
                    static WARNED_MOTOR: std::sync::OnceLock<
                        std::sync::Mutex<std::collections::HashSet<String>>,
                    > = std::sync::OnceLock::new();
                    let warned = WARNED_MOTOR
                        .get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()));
                    let mut warned = warned.lock().unwrap();
                    if warned.insert(agent_id.to_string()) {
                        tracing::warn!(
                            "Motor agent_id '{}' is not valid base64 AgentID ({}). \
                             Skipping motor publish. Ensure agents register with base64-encoded AgentDescriptor.",
                            agent_id, e
                        );
                    }
                    return Ok(());
                }
            };

            // Motor data is already encoded as FeagiByteContainer bytes
            use feagi_serialization::FeagiByteContainer;
            // Create container by copying existing bytes
            let mut container = FeagiByteContainer::new_empty();
            container
                .try_write_data_by_copy_and_verify(data)
                .map_err(|e| format!("Failed to parse motor data: {:?}", e))?;

            // Send via handler
            handler_guard
                .send_motor_data(agent_id, &container)
                .map_err(|e| format!("Failed to send motor data: {:?}", e))?;

            Ok(())
        }
    }

    let viz_publisher = Arc::new(Mutex::new(AgentHandlerVisualizationPublisher {
        handler: Arc::clone(&agent_handler),
    }));
    let motor_publisher = Arc::new(Mutex::new(AgentHandlerMotorPublisher {
        handler: Arc::clone(&agent_handler),
    }));

    let burst_hz = 1.0 / burst_timestep;

    let burst_runner = Arc::new(RwLock::new(BurstLoopRunner::new(
        Arc::clone(&npu),
        Some(viz_publisher),
        Some(motor_publisher),
        burst_hz,
    )));
    info!("    ✓ BurstLoopRunner initialized ({:.0}Hz)", burst_hz);

    // Create runtime service
    let runtime_service = Arc::new(RuntimeServiceImpl::new(Arc::clone(&burst_runner)));
    info!("    ✓ Runtime service created");

    // Transport-agnostic sensory intake (feagi-io): burst loop consumes from queue; caller feeds it
    let sensory_intake_queue = Arc::new(SensoryIntakeQueue::new());
    struct SensoryIntakeAdapter {
        queue: Arc<SensoryIntakeQueue>,
    }
    impl SensoryIntake for SensoryIntakeAdapter {
        fn poll_sensory_data(&mut self) -> Result<Option<SensoryIngressPayload>, String> {
            let packet = self.queue.poll_next().map(|packet| SensoryIngressPayload {
                bytes: packet.bytes,
                source_id: packet.source_id,
                received_at: packet.received_at,
            });
            Ok(packet)
        }
    }
    burst_runner
        .write()
        .set_sensory_intake(Arc::new(Mutex::new(SensoryIntakeAdapter {
            queue: Arc::clone(&sensory_intake_queue),
        })) as Arc<Mutex<dyn SensoryIntake>>);
    burst_runner
        .write()
        .set_sequential_ingest_max_frames(config.burst_engine.sequential_ingest_max_frames)
        .map_err(|e| anyhow::anyhow!(e))?;
    info!("    ✓ Sensory intake (feagi-io) wired to BurstLoopRunner");

    Ok(FeagiComponents {
        npu,
        connectome_manager: manager,
        runtime_service,
        burst_runner,
        agent_handler,
        sensory_intake_queue,
    })
}

/// Where the IO plate reservation scope of this process came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IoPlateScopeSource {
    /// `agent.io_plate_reservation_scope` (config file or environment).
    Configured,
    /// The persisted installation id under `system.data_dir`.
    InstallationId,
    /// Neither was available: every reservation fails open to Unassigned.
    None,
}

/// Decide the reservation scope: configured scope, else installation id, else none.
pub fn decide_io_plate_scope(config: &FeagiConfig) -> (Option<String>, IoPlateScopeSource) {
    let configured = config
        .agent
        .io_plate_reservation_scope
        .as_ref()
        .is_some_and(|s| !s.trim().is_empty());
    match feagi_config::resolve_io_plate_reservation_scope(config) {
        Some(scope) if configured => (Some(scope), IoPlateScopeSource::Configured),
        Some(scope) => (Some(scope), IoPlateScopeSource::InstallationId),
        None => (None, IoPlateScopeSource::None),
    }
}

/// Resolve the current IO plate reservation scope and set it on the connectome service.
///
/// Startup calls this once the connectome service exists and before any genome is loaded, so a
/// reload keeps the plates of this scope and drops the rest. Logs the source (never a path
/// beyond the data dir); one warning when no scope is available.
pub async fn apply_io_plate_scope(
    config: &FeagiConfig,
    connectome_service: &dyn ConnectomeService,
) -> IoPlateScopeSource {
    let (scope, source) = decide_io_plate_scope(config);
    log_io_plate_scope_source(config, source);
    if let Err(error) = connectome_service
        .set_io_plate_reservation_scope(scope)
        .await
    {
        warn!("Could not set the IO plate reservation scope: {error}");
    }
    source
}

/// Library-mode variant of [`apply_io_plate_scope`]: sets the scope directly on the connectome
/// manager. `initialize_components` calls it, so the scope is set before any genome load in a
/// process that embeds FEAGI without the binary's startup.
pub fn apply_io_plate_scope_to_manager(
    config: &FeagiConfig,
    manager: &Arc<RwLock<ConnectomeManager>>,
) -> IoPlateScopeSource {
    let (scope, source) = decide_io_plate_scope(config);
    log_io_plate_scope_source(config, source);
    manager.write().set_io_plate_scope(scope);
    source
}

fn log_io_plate_scope_source(config: &FeagiConfig, source: IoPlateScopeSource) {
    match source {
        IoPlateScopeSource::Configured => {
            info!("IO plate reservation scope: configured (agent.io_plate_reservation_scope)")
        }
        IoPlateScopeSource::InstallationId => info!(
            "IO plate reservation scope: installation id stored in {}",
            config.system.data_dir.display()
        ),
        IoPlateScopeSource::None => warn!(
            "IO plate reservation scope unavailable (none configured and the installation id in {} could not be read or written); IO plate reservations will not survive a genome reload",
            config.system.data_dir.display()
        ),
    }
}

/// Wire message and handler summary for a refused device registration.
///
/// IO plate clashes carry their owner; dimension conflicts are listed without one. The code is
/// the same stable code the REST refusal uses.
pub fn refusal_to_agent_message(
    refusal: &feagi_api::common::agent_registration::RegistrationRefusal,
) -> (
    feagi_agent::command_and_control::FeagiMessage,
    feagi_agent::server::SessionRefusalSummary,
) {
    use feagi_agent::command_and_control::agent_embodiment_configuration_message::{
        AgentEmbodimentConfigurationMessage, ConfigurationClash,
    };
    let error_code = feagi_api::common::agent_registration::registration_refusal_error(refusal)
        .error_code
        .unwrap_or_else(|| "registration_refused".to_string());
    let mut clashes: Vec<ConfigurationClash> = refusal
        .clashes
        .iter()
        .map(|c| ConfigurationClash {
            cortical_id: c.cortical_id.clone(),
            friendly_name: c.name.clone(),
            owner_agent_uuid: Some(c.owner_agent_uuid.clone()),
            owner_label: Some(c.owner_label.clone()),
        })
        .collect();
    clashes.extend(
        refusal
            .dimension_conflicts
            .iter()
            .map(|d| ConfigurationClash {
                cortical_id: d.cortical_id.clone(),
                friendly_name: d.name.clone(),
                owner_agent_uuid: None,
                owner_label: None,
            }),
    );
    // A unit that found no free unit index: no area exists yet, so the cortical id and owner
    // stay empty and the name says which device failed (`direction/unit`).
    clashes.extend(refusal.exhausted.iter().map(|e| ConfigurationClash {
        cortical_id: String::new(),
        friendly_name: format!("{}/{}", e.direction, e.unit),
        owner_agent_uuid: None,
        owner_label: None,
    }));
    let summary = feagi_agent::server::SessionRefusalSummary {
        error_code: error_code.clone(),
        clash_count: clashes.len(),
    };
    let message = feagi_agent::command_and_control::FeagiMessage::AgentConfiguration(
        AgentEmbodimentConfigurationMessage::ConfigurationRefused {
            error_code,
            clashes,
        },
    );
    (message, summary)
}

/// What registering one session's device configuration did.
pub enum SessionReconcile {
    /// Applied; any earlier refusal of this session is cleared.
    Applied {
        /// `ConfigurationAccepted` for the session: the unit indexes assigned to the units
        /// this configuration declared (empty for a session without a permanent id).
        message: Box<feagi_agent::command_and_control::FeagiMessage>,
    },
    /// Refused, nothing changed; the session is marked refused in the handler.
    Refused {
        /// `ConfigurationRefused` for the session.
        message: Box<feagi_agent::command_and_control::FeagiMessage>,
        /// `false` when the session was already marked with the same refusal.
        newly_refused: bool,
    },
}

/// `ConfigurationAccepted` for an accepted registration: the plate's assigned indexes, limited
/// to the units this configuration declared (`device_registrations` is the DECLARED blob), with
/// their digest.
pub fn accepted_to_agent_message(
    outcome: &feagi_api::common::agent_registration::RegistrationOutcome,
    device_registrations: &serde_json::Value,
) -> feagi_agent::command_and_control::FeagiMessage {
    use feagi_agent::command_and_control::agent_embodiment_configuration_message::AgentEmbodimentConfigurationMessage;
    let (_, assignments) = feagi_api::common::agent_registration::assigned_registrations(
        device_registrations,
        outcome,
    );
    feagi_agent::command_and_control::FeagiMessage::AgentConfiguration(
        AgentEmbodimentConfigurationMessage::accepted(assignments, outcome.notices.clone()),
    )
}

/// Send the result of a reconcile to the session, only when it declared
/// `io_index_assignment`. A session that did not gets nothing (an older client cannot decode
/// the message); a refusal still blocks it (the handler's refused flag is already set).
/// Returns whether a message was sent. Takes the handler lock briefly.
pub fn send_reconcile_result_to_session(
    handler: &Mutex<FeagiAgentHandler>,
    session_id: AgentID,
    result: SessionReconcile,
) -> bool {
    let message = match result {
        SessionReconcile::Applied { message } => *message,
        SessionReconcile::Refused { message, .. } => *message,
    };
    match handler
        .lock()
        .unwrap()
        .send_configuration_result_to_agent(session_id, message)
    {
        Ok(sent) => sent,
        Err(e) => {
            warn!(
                "[MOTOR-REG] Could not send the configuration result to session {}: {:?}",
                session_id.to_base64(),
                e
            );
            false
        }
    }
}

/// Register one session's device configuration through its own identity.
///
/// `device_registrations` is the DECLARED blob (local unit indexes), never the stored one: the
/// stored one carries assigned indexes once reconciled (use
/// `FeagiAgentHandler::declared_registrations_for_session`).
///
/// A session with a permanent id that declared `io_index_assignment` goes through
/// `reconcile_device_registrations_for_agent` with the descriptor's agent name as plate label;
/// any other session (including a UUID session without the feature) is reconciled as a legacy
/// agent (`FeagiAgentHandler::reconcile_identity_for_session`). On success the handler rewrites
/// the session's stored registrations to the assigned indexes and gates the session until the
/// agent confirms them when an index changed; on refusal it marks the session refused (one
/// warning per new refusal). Call without holding the handler lock.
pub async fn reconcile_session_registrations(
    api: &ApiState,
    handler: &Mutex<FeagiAgentHandler>,
    session_id: AgentID,
    device_registrations: &serde_json::Value,
) -> SessionReconcile {
    let (identity, label) = {
        let mut guard = handler.lock().unwrap();
        let label = guard
            .get_all_registered_agents()
            .get(&session_id)
            .map(|(descriptor, _)| descriptor.agent_name().to_string())
            .unwrap_or_default();
        (guard.reconcile_identity_for_session(session_id), label)
    };
    let result = match identity {
        Some(identity) => {
            feagi_api::common::agent_registration::reconcile_device_registrations_for_agent(
                api,
                &identity,
                &label,
                device_registrations,
            )
            .await
            .map(|outcome| {
                let applied = feagi_api::common::agent_registration::assigned_registrations(
                    device_registrations,
                    &outcome,
                );
                (
                    accepted_to_agent_message(&outcome, device_registrations),
                    Some(applied),
                )
            })
        }
        None => {
            feagi_api::common::agent_registration::auto_create_cortical_areas_from_device_registrations(
                api,
                device_registrations,
            )
            .await;
            Ok((
                accepted_to_agent_message(
                    &feagi_api::common::agent_registration::RegistrationOutcome::default(),
                    device_registrations,
                ),
                None,
            ))
        }
    };
    match result {
        Ok((message, applied)) => {
            let mut guard = handler.lock().unwrap();
            match applied {
                Some((assigned, assignments)) => {
                    guard.record_reconcile_success(session_id, assigned, &assignments);
                }
                None => {
                    guard.clear_session_refused(session_id);
                }
            }
            drop(guard);
            SessionReconcile::Applied {
                message: Box::new(message),
            }
        }
        Err(refusal) => {
            let (message, summary) = refusal_to_agent_message(&refusal);
            let newly_refused = handler
                .lock()
                .unwrap()
                .mark_session_refused(session_id, summary.clone());
            if newly_refused {
                warn!(
                    "[MOTOR-REG] Device configuration of session {} refused ({}, {} area(s)); its sensory data is dropped and it gets no motor subscription until a configuration is accepted",
                    session_id.to_base64(),
                    summary.error_code,
                    summary.clash_count
                );
            }
            SessionReconcile::Refused {
                message: Box::new(message),
                newly_refused,
            }
        }
    }
}

/// Change ledger limits from the `[genome]` configuration section.
pub fn change_ledger_config(
    genome: &feagi_config::GenomeConfig,
) -> feagi_services::change_ledger::ChangeLedgerConfig {
    feagi_services::change_ledger::ChangeLedgerConfig {
        session_capacity: genome.change_ledger_session_capacity,
        max_persisted_entries: genome.change_history_max_entries,
        max_persisted_bytes: genome.change_history_max_bytes,
        agent_id_max_length: genome.change_agent_id_max_length,
    }
}

/// Start HTTP API server
///
/// Spawns Axum server on Tokio runtime (non-blocking).
pub async fn start_http_server(components: &FeagiComponents, config: &FeagiConfig) -> Result<()> {
    info!("  Creating service layer...");

    // Get parameter queue from burst runner
    let parameter_queue = components.burst_runner.read().parameter_queue.clone();

    // Create GenomeServiceImpl and get reference to current_genome for sharing
    let mut genome_service_impl = GenomeServiceImpl::new_with_parameter_queue(
        Arc::clone(&components.connectome_manager),
        parameter_queue,
    );
    // Wire burst runner for cache refresh
    genome_service_impl.set_burst_runner(Arc::clone(&components.burst_runner));
    let genome_service_impl = Arc::new(genome_service_impl);
    let current_genome = genome_service_impl.get_current_genome_arc();
    let genome_load_counter = genome_service_impl.get_genome_load_counter_arc();
    let genome_load_timestamp = genome_service_impl.get_genome_load_timestamp_arc();
    let genome_service = genome_service_impl;

    let mut connectome_service_impl = ConnectomeServiceImpl::new(
        Arc::clone(&components.connectome_manager),
        current_genome.clone(),
    );
    // Wire burst runner for cache refresh
    connectome_service_impl.set_burst_runner(Arc::clone(&components.burst_runner));
    connectome_service_impl.set_genome_load_signals(genome_load_counter, genome_load_timestamp);
    let recorded = feagi_services::change_ledger::record_changes(
        genome_service,
        Arc::new(connectome_service_impl),
        current_genome,
        change_ledger_config(&config.genome),
    )
    .map_err(|error| anyhow::anyhow!("Invalid [genome] change ledger configuration: {error}"))?;
    let genome_service = recorded.genome;
    let connectome_service = recorded.connectome;
    let analytics_service = Arc::new(AnalyticsServiceImpl::new(
        Arc::clone(&components.connectome_manager),
        Some(Arc::clone(&components.burst_runner)),
    ));
    let neuron_service = Arc::new(NeuronServiceImpl::new(Arc::clone(
        &components.connectome_manager,
    )));

    // Collect version information for all crates in this binary
    let version_info = crate::version::collect_version_info();

    let system_service = Arc::new(SystemServiceImpl::new(
        Arc::clone(&components.connectome_manager),
        Some(Arc::clone(&components.burst_runner)),
        version_info,
    ));

    // TODO: Create agent service with agent registry from handler
    // For now, create minimal agent service with empty registry
    use parking_lot::RwLock as PRwLock;
    // Create empty agent registry with default settings
    let empty_registry = Arc::new(PRwLock::new(feagi_services::AgentRegistry::new(100, 60000)));
    let agent_service_impl =
        AgentServiceImpl::new(Arc::clone(&components.connectome_manager), empty_registry);
    let agent_service = Arc::new(agent_service_impl);

    info!("    ✓ Services created");

    // Get FEAGI session timestamp (when this instance started)
    let feagi_session_timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);

    info!("    ✓ FEAGI session timestamp: {}", feagi_session_timestamp);

    let api_port = config.api.port;
    let api_bind_host = config.api.bind_host.clone();
    let api_advertised_host = config.api.advertised_host.clone();
    let network_provider = Arc::new(FeagiNetworkConnectionInfoProvider {
        api_advertised_host: api_advertised_host.clone(),
        api_port,
        agent_handler: Arc::clone(&components.agent_handler),
        viz_transport_policy: config.visualization.transport.clone(),
        // Registration endpoint is from agent config; data endpoints are from ZMQ ports config.
        zmq_enabled: true,
        zmq_registration_advertised_host: config.agent.advertised_host.clone(),
        zmq_advertised_host: config.zmq.advertised_host.clone(),
        zmq_registration_port: config.agent.registration_port,
        zmq_sensory_port: config.ports.zmq_sensory_port,
        zmq_motor_port: config.ports.zmq_motor_port,
        zmq_visualization_port: config.ports.zmq_visualization_port,
        zmq_api_control_port: config.ports.zmq_rest_port,
        websocket_enabled: config.websocket.enabled,
        websocket_advertised_host: config.websocket.advertised_host.clone(),
        websocket_registration_port: config.websocket.registration_port,
        websocket_sensory_port: config.websocket.sensory_port,
        websocket_motor_port: config.websocket.motor_port,
        websocket_visualization_port: config.websocket.visualization_port,
        websocket_rest_api_port: config.websocket.rest_api_port,
    }) as Arc<dyn NetworkConnectionInfoProvider>;
    let (genome_transition_lock, genome_transition_in_progress) =
        ApiState::init_genome_transition_controls();

    let filesystem_data_root = ApiState::filesystem_data_root_from_config(&config.system.data_dir);

    let api_state = ApiState {
        network_connection_info_provider: Some(network_provider),
        agent_service: Some(agent_service as Arc<dyn AgentService + Send + Sync>),
        genome_service,
        connectome_service,
        analytics_service: analytics_service as Arc<dyn AnalyticsService + Send + Sync>,
        runtime_service: components.runtime_service.clone()
            as Arc<dyn RuntimeService + Send + Sync>,
        neuron_service: neuron_service as Arc<dyn NeuronService + Send + Sync>,
        system_service: system_service
            as Arc<dyn feagi_services::traits::SystemService + Send + Sync>,
        feagi_session_timestamp,
        filesystem_data_root,
        #[cfg(feature = "plasticity")]
        memory_stats_cache: None, // Will be initialized with plasticity manager in main.rs
        #[cfg(not(feature = "plasticity"))]
        memory_stats_cache: None,
        amalgamation_state: ApiState::init_amalgamation_state(),
        genome_transition_lock,
        genome_transition_in_progress,
        genome_transition_holder: ApiState::init_genome_transition_holder(),
        last_failed_mutation: ApiState::init_last_failed_mutation(),
        change_ledger: Some(recorded.ledger),
        #[cfg(feature = "feagi-agent")]
        agent_handler: Some(Arc::clone(&components.agent_handler)),
        #[cfg(not(feature = "feagi-agent"))]
        agent_handler: None,
    };

    // Start HTTP API server
    info!(
        "  Starting HTTP API server on {}:{} (advertised as {}:{})...",
        api_bind_host, api_port, api_advertised_host, api_port
    );
    let app = create_http_server(api_state);
    let addr = format!("{}:{}", api_bind_host, api_port);

    info!("  Spawning HTTP server task...");
    tokio::spawn(async move {
        info!("  📡 HTTP server task started - binding to {}...", addr);

        let listener = match tokio::net::TcpListener::bind(&addr).await {
            Ok(l) => {
                info!("  ✅ HTTP listener bound successfully to {}", addr);
                l
            }
            Err(e) => {
                error!("  ❌ Failed to bind HTTP listener to {}: {}", addr, e);
                panic!("Failed to bind API server: {}", e);
            }
        };

        info!("  📡 Swagger UI available at http://{}/swagger-ui/", addr);
        info!("  🌐 HTTP server accepting connections on {}...", addr);

        match axum::serve(listener, app).await {
            Ok(_) => info!("  ✅ HTTP server serve() completed gracefully"),
            Err(e) => error!("  ❌ HTTP server serve() error: {}", e),
        }

        error!("  ⚠️ HTTP server task ending (should never happen!)");
    });

    // CRITICAL: Give the spawned server task time to bind
    tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
    info!("  ✅ HTTP server task spawned successfully");

    Ok(())
}

/// Load genome and notify agent handler
pub async fn load_genome_with_agent_handler(
    manager: &Arc<RwLock<ConnectomeManager>>,
    _agent_handler: &Arc<Mutex<FeagiAgentHandler>>,
    genome_path: &std::path::Path,
) -> Result<()> {
    use feagi_evolutionary::{load_genome_from_file, validate_genome};

    info!("    [GENOME-LOAD] Step 1: Loading genome file...");

    // Load genome from file
    let genome = load_genome_from_file(genome_path).context("Failed to load genome file")?;

    // Validate genome
    let validation = validate_genome(&genome);
    if !validation.errors.is_empty() {
        warn!("Genome validation errors:");
        for error in &validation.errors {
            warn!("  - {}", error);
        }
        return Err(anyhow::anyhow!("Genome validation failed"));
    }

    if !validation.warnings.is_empty() {
        warn!("Genome validation warnings:");
        for warning in &validation.warnings {
            warn!("  - {}", warning);
        }
    }

    let simulation_timestep = genome.physiology.simulation_timestep;
    info!(
        "    [GENOME-LOAD] Genome specifies simulation_timestep: {}s ({:.0}Hz)",
        simulation_timestep,
        1.0 / simulation_timestep
    );

    info!("    [GENOME-LOAD] Step 2: Performing neuroembryogenesis...");

    // Load genome into connectome (includes neuroembryogenesis)
    let result = {
        // Acquire write lock only for prepare/resize operations
        let mut mgr = manager.write();
        mgr.prepare_for_new_genome()
            .context("Failed to prepare for new genome")?;

        // Resize if needed
        mgr.resize_for_genome(&genome)
            .context("Failed to resize for genome")?;

        // Release write lock before long-running neuroembryogenesis
        drop(mgr);

        // Now develop genome (will acquire its own fine-grained locks)
        use feagi_brain_development::neuroembryogenesis::Neuroembryogenesis;
        let mut neuro = Neuroembryogenesis::new(manager.clone());
        neuro
            .develop_from_genome(&genome)
            .context("Failed to develop brain from genome")?;

        neuro.get_progress()
    };

    info!(
        "    [GENOME-LOAD] Neuroembryogenesis complete: {} neurons, {} synapses",
        result.neurons_created, result.synapses_created
    );

    // TODO: Notify agent handler of genome load for dynamic evaluation
    info!("    [GENOME-LOAD] ⚠ Agent handler notification not yet implemented");

    Ok(())
}

#[cfg(test)]
mod io_plate_scope_startup_tests {
    use super::*;
    use feagi_npu_burst_engine::backend::CPUBackend;
    use feagi_npu_burst_engine::{DynamicNPU, RustNPU, TracingMutex};
    use feagi_npu_runtime::StdRuntime;

    fn config_in(dir: &std::path::Path, configured: Option<&str>) -> FeagiConfig {
        let mut c = FeagiConfig::default();
        c.system.data_dir = dir.to_path_buf();
        c.agent.io_plate_reservation_scope = configured.map(str::to_string);
        c
    }

    fn service() -> ConnectomeServiceImpl {
        let npu = Arc::new(TracingMutex::new(
            DynamicNPU::F32(RustNPU::new(StdRuntime, CPUBackend::new(), 1_000, 1_000, 10).unwrap()),
            "ScopeStartupNPU",
        ));
        let manager = Arc::new(RwLock::new(ConnectomeManager::new_for_testing_with_npu(
            npu,
        )));
        ConnectomeServiceImpl::new(manager, Arc::new(RwLock::new(None)))
    }

    #[test]
    fn library_start_sets_scope_on_the_manager_before_any_genome_load() {
        let dir = tempfile::tempdir().unwrap();
        let npu = Arc::new(TracingMutex::new(
            DynamicNPU::F32(RustNPU::new(StdRuntime, CPUBackend::new(), 1_000, 1_000, 10).unwrap()),
            "LibScopeNPU",
        ));
        let manager = Arc::new(RwLock::new(ConnectomeManager::new_for_testing_with_npu(
            npu,
        )));
        assert_eq!(manager.read().io_plate_scope(), None);
        let source =
            apply_io_plate_scope_to_manager(&config_in(dir.path(), Some("fleet-7")), &manager);
        assert_eq!(source, IoPlateScopeSource::Configured);
        assert_eq!(manager.read().io_plate_scope().as_deref(), Some("fleet-7"));
    }

    #[test]
    fn configured_beats_installation_id_beats_none() {
        let dir = tempfile::tempdir().unwrap();
        let (scope, source) = decide_io_plate_scope(&config_in(dir.path(), Some("fleet-7")));
        assert_eq!(
            (scope.as_deref(), source),
            (Some("fleet-7"), IoPlateScopeSource::Configured)
        );
        // Blank configured value does not count as configured.
        let (scope, source) = decide_io_plate_scope(&config_in(dir.path(), Some("  ")));
        assert_eq!(source, IoPlateScopeSource::InstallationId);
        assert!(scope.is_some());
        let (_, source) = decide_io_plate_scope(&config_in(std::path::Path::new(""), None));
        assert_eq!(source, IoPlateScopeSource::None);
    }

    #[tokio::test]
    async fn scope_is_set_on_the_live_service_before_anything_loads() {
        let dir = tempfile::tempdir().unwrap();
        let svc = service();
        assert_eq!(svc.get_io_plate_reservation_scope().await.unwrap(), None);
        let source = apply_io_plate_scope(&config_in(dir.path(), Some("fleet-7")), &svc).await;
        assert_eq!(source, IoPlateScopeSource::Configured);
        assert_eq!(
            svc.get_io_plate_reservation_scope()
                .await
                .unwrap()
                .as_deref(),
            Some("fleet-7")
        );
        // Installation id: stable across two startups of the same data dir.
        let svc2 = service();
        let cfg = config_in(dir.path(), None);
        assert_eq!(
            apply_io_plate_scope(&cfg, &svc2).await,
            IoPlateScopeSource::InstallationId
        );
        let first = svc2.get_io_plate_reservation_scope().await.unwrap();
        let svc3 = service();
        apply_io_plate_scope(&cfg, &svc3).await;
        assert_eq!(svc3.get_io_plate_reservation_scope().await.unwrap(), first);
        // None: scope stays unset.
        let svc4 = service();
        let none = apply_io_plate_scope(&config_in(std::path::Path::new(""), None), &svc4).await;
        assert_eq!(none, IoPlateScopeSource::None);
        assert_eq!(svc4.get_io_plate_reservation_scope().await.unwrap(), None);
    }

    #[test]
    fn accepted_message_carries_only_declared_units_of_the_plate_map() {
        use feagi_api::common::agent_registration::RegistrationOutcome;
        let mut outcome = RegistrationOutcome::default();
        outcome.index_map.insert("output/Servo/0".to_string(), 3);
        outcome.index_map.insert("output/Servo/1".to_string(), 4);
        outcome.notices.push("note".to_string());
        // Declares only Servo local index 0.
        let declared = serde_json::json!({
            "output_units_and_decoder_properties": {
                "Servo": [[{"cortical_unit_index": 0}, {}]]
            }
        });
        let json = serde_json::to_value(accepted_to_agent_message(&outcome, &declared)).unwrap();
        let body = &json["agent_configuration"]["ConfigurationAccepted"];
        assert_eq!(body["assignments"].as_array().unwrap().len(), 1);
        assert_eq!(body["assignments"][0]["unit"], "Servo");
        assert_eq!(body["assignments"][0]["local_index"], 0);
        assert_eq!(body["assignments"][0]["assigned_index"], 3);
        assert_eq!(body["notices"][0], "note");
        // The digest is the shared function's value over the sent list.
        let sent: Vec<feagi_agent::command_and_control::agent_embodiment_configuration_message::IoIndexAssignment> =
            serde_json::from_value(body["assignments"].clone()).unwrap();
        assert_eq!(
            body["assignment_digest"],
            feagi_agent::command_and_control::agent_embodiment_configuration_message::assignment_digest(&sent)
        );
    }

    #[test]
    fn refusal_message_lists_clashes_with_owner_and_summary_matches() {
        use feagi_api::common::agent_registration::{IoPlateClash, RegistrationRefusal};
        let refusal = RegistrationRefusal {
            clashes: vec![IoPlateClash {
                cortical_id: "abc".to_string(),
                name: "Input A".to_string(),
                owner_agent_uuid: "0190a0b0-0000-7000-8000-000000000001".to_string(),
                owner_label: "agent-one".to_string(),
                plate_id: "p".to_string(),
            }],
            dimension_conflicts: vec![],
            exhausted: vec![],
        };
        let (message, summary) = refusal_to_agent_message(&refusal);
        assert_eq!(summary.error_code, "io_area_assigned_to_other_agent");
        assert_eq!(summary.clash_count, 1);
        let json = serde_json::to_value(&message).unwrap();
        let body = &json["agent_configuration"]["ConfigurationRefused"];
        assert_eq!(body["clashes"][0]["friendly_name"], "Input A");
        assert_eq!(body["clashes"][0]["owner_label"], "agent-one");
    }

    #[test]
    fn exhaustion_refusal_names_the_unit_and_round_trips() {
        use feagi_agent::command_and_control::FeagiMessage;
        use feagi_api::common::agent_registration::{IoIndexExhausted, RegistrationRefusal};
        let refusal = RegistrationRefusal {
            clashes: vec![],
            dimension_conflicts: vec![],
            exhausted: vec![IoIndexExhausted {
                direction: "output".to_string(),
                unit: "Servo".to_string(),
                max_index: u16::MAX,
            }],
        };
        let (message, summary) = refusal_to_agent_message(&refusal);
        assert_eq!(summary.error_code, "io_unit_indexes_exhausted");
        assert_eq!(summary.clash_count, 1);
        let json = serde_json::to_value(&message).unwrap();
        let body = &json["agent_configuration"]["ConfigurationRefused"];
        assert_eq!(body["clashes"][0]["friendly_name"], "output/Servo");
        assert_eq!(body["clashes"][0]["cortical_id"], "");
        assert!(body["clashes"][0]["owner_agent_uuid"].is_null());
        let back: FeagiMessage = serde_json::from_value(json).unwrap();
        assert_eq!(back, message);
    }
}
