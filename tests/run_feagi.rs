//! Runs the real program, the way Neurorobotics Studio and the Python SDK do: with a configuration file and a
//! genome, stopping it with a signal. Every test has ports of its own, so another FEAGI can run beside them

#![cfg(unix)]

use feagi_core::feagi_basis::parallelism::block_on_thread;
use feagi_core::feagi_basis::parallelism::feagi_worker::feagi_worker_builder::FeagiWorkerBuilder;
use feagi_core::feagi_basis::parallelism::feagi_worker::worker_internals::worker_spawner_implementation::impl_std::FeagiStdThreadSpawner;
use feagi_core::feagi_basis::target_frequency::TargetFrequency;
use feagi_core::genome::data::genomes::genome_builder::GenomeBuilder;
use feagi_core::genome::data::genomes::storage::GenomeStorageLiteOrFull;
use feagi_core::interop::node::feagi_node_flags::FeagiNodeFlags;
use feagi_core::interop::transport::zenoh::zenoh_configuration::ZenohConfigurationBuilder;
use feagi_core::interop::transport::zenoh::zenoh_worker_builder::{ZenohWorkerBuilder, ZenohWorkerRequests};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::{Duration, Instant};
use tempfile::TempDir;

/// How long FEAGI may take to start or to end, also on a busy computer. It ends by force and with exit code 1
/// when its own limit of 5 seconds is over, so exit code 0 is what shows a clean stop
const LIMIT: Duration = Duration::from_secs(30);

/// A folder with a configuration file for two free ports, and the programs started from it
struct Setup {
    folder: TempDir,
    rest_address: String,
    zenoh_address: String,
}

/// How a run ended
struct Outcome {
    code: Option<i32>,
    output: String,
    errors: String,
}

/// A port for this test alone. It is below the ports that systems give to outgoing connections, so that no
/// connection takes it before FEAGI does
fn free_port() -> u16 {
    static NEXT: AtomicU16 = AtomicU16::new(21_000);
    loop {
        let port = NEXT.fetch_add(1, Ordering::Relaxed);
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

impl Setup {
    fn new() -> Self {
        let (rest, zenoh) = (free_port(), free_port());
        let setup = Self {
            folder: tempfile::tempdir().unwrap(),
            rest_address: format!("127.0.0.1:{rest}"),
            zenoh_address: format!("127.0.0.1:{zenoh}"),
        };
        let configuration = format!("[api]\nport = {rest}\n[zenoh]\nport = {zenoh}\n");
        setup.write("feagi_configuration.toml", configuration.as_bytes());
        setup
    }

    fn write(&self, name: &str, content: &[u8]) -> PathBuf {
        let path = self.folder.path().join(name);
        std::fs::write(&path, content).unwrap();
        path
    }

    fn start(&self, arguments: &[&str]) -> Child {
        let mut command = Command::new(env!("CARGO_BIN_EXE_feagi"));
        for (name, _) in
            std::env::vars().filter(|(name, _)| name.starts_with("FEAGI_") || name == "RUST_LOG")
        {
            command.env_remove(name);
        }
        command
            .args(arguments)
            .current_dir(self.folder.path())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    }

    /// For a FEAGI that cannot start: waits for it to end
    fn run(&self, arguments: &[&str]) -> Outcome {
        finish(self.start(arguments), LIMIT)
    }

    /// Starts FEAGI and waits until it answers
    fn start_and_wait(&self, arguments: &[&str]) -> Child {
        let mut feagi = self.start(arguments);
        let started = Instant::now();
        while self.get("/v1/system/health_check").is_none() {
            assert!(
                feagi.try_wait().unwrap().is_none() && started.elapsed() < LIMIT,
                "FEAGI did not start"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        feagi
    }

    /// The body of a successful answer
    fn get(&self, path: &str) -> Option<String> {
        let (head, body) = self.request("GET", path, "", "")?;
        head.starts_with("HTTP/1.1 200").then_some(body)
    }

    /// The head and the body of any answer. `headers` end with a line break each
    fn request(
        &self,
        method: &str,
        path: &str,
        headers: &str,
        body: &str,
    ) -> Option<(String, String)> {
        let mut stream = TcpStream::connect(&self.rest_address).ok()?;
        let (host, length) = (&self.rest_address, body.len());
        write!(stream, "{method} {path} HTTP/1.1\r\nHost: {host}\r\nContent-Length: {length}\r\n{headers}\r\n{body}").ok()?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer).ok()?;
        let (head, body) = answer.split_once("\r\n\r\n")?;
        Some((head.to_string(), body.to_string()))
    }
}

fn finish(mut feagi: Child, limit: Duration) -> Outcome {
    let status = wait(&mut feagi, limit);
    let (mut output, mut errors) = (String::new(), String::new());
    feagi
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut output)
        .unwrap();
    feagi
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut errors)
        .unwrap();
    Outcome {
        code: status.code(),
        output,
        errors,
    }
}

fn wait(feagi: &mut Child, limit: Duration) -> ExitStatus {
    let started = Instant::now();
    loop {
        if let Some(status) = feagi.try_wait().unwrap() {
            return status;
        }
        if started.elapsed() > limit {
            feagi.kill().unwrap();
            panic!("FEAGI did not end within {limit:?}");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn port_of(address: &str) -> &str {
    address.rsplit(':').next().unwrap()
}

fn send(feagi: &Child, signal: &str) {
    assert!(Command::new("kill")
        .args([signal, &feagi.id().to_string()])
        .status()
        .unwrap()
        .success());
}

/// The example genome of the core as a genome file, with three cortical areas
fn genome_file() -> Vec<u8> {
    let frequency = TargetFrequency::new_from_frequency(30.0).unwrap();
    let genome = GenomeBuilder::init_essentials_genome(frequency).export_as_storage_genome_lite();
    let genome: GenomeStorageLiteOrFull<
        feagi_core::connectome::quantization_levels::FeagiIndexQuantizationLegacy,
    > = GenomeStorageLiteOrFull::Lite(genome);
    genome.to_file_bytes().unwrap()
}

#[track_caller]
fn assert_one_error(outcome: &Outcome, code: i32, expected: &str) {
    let errors = outcome.errors.trim();
    assert!(
        outcome.code == Some(code)
            && errors.starts_with("Error: ")
            && errors.lines().count() == 1
            && errors.contains(expected),
        "expected exit code {code} and one error with `{expected}`, got {:?}:\n{errors}",
        outcome.code
    );
}

/// Studio and the SDKs ask the server which FEAGI they talk to. The program has to say the same at the start
#[test]
fn the_program_and_the_server_report_the_same_version() {
    let setup = Setup::new();
    let feagi = setup.start_and_wait(&[]);
    let versions = setup.get("/v1/system/versions").expect("the versions");
    send(&feagi, "-TERM");
    finish(feagi, LIMIT);
    let expected = format!("\"feagi\":\"{}\"", env!("CARGO_PKG_VERSION"));
    assert!(versions.contains(&expected), "{versions}");
}

/// The program that reads the output can end first, as a closing Studio does. The stop must still be clean, so
/// that the brain is saved
#[test]
fn stops_cleanly_when_nobody_reads_its_output_any_more() {
    let setup = Setup::new();
    let genome = setup.write("brain.genome", &genome_file());
    let mut feagi = setup.start_and_wait(&["--genome", genome.to_str().unwrap()]);
    drop((feagi.stdout.take(), feagi.stderr.take()));
    send(&feagi, "-TERM");
    assert_eq!(wait(&mut feagi, LIMIT).code(), Some(0));
}

#[test]
fn answers_and_stops_cleanly_on_both_signals() {
    let setup = Setup::new();
    let genome = setup.write("brain.genome", &genome_file());
    for signal in ["-INT", "-TERM"] {
        let feagi = setup.start_and_wait(&["--genome", genome.to_str().unwrap()]);
        let areas = setup
            .get("/v1/cortical_area/cortical_area_name_list")
            .expect("areas are answered");
        assert!(
            ["Power", "Marco", "Polo"]
                .iter()
                .all(|name| areas.contains(name)),
            "{areas}"
        );
        assert!(setup
            .get("/api-docs/openapi.json")
            .is_some_and(|document| document.contains("openapi")));

        send(&feagi, signal);
        let outcome = finish(feagi, LIMIT);
        assert_eq!((outcome.code, outcome.errors.as_str()), (Some(0), ""));
        // Both can be used again at once
        for address in [&setup.rest_address, &setup.zenoh_address] {
            TcpListener::bind(address).expect("the port is free again");
        }
    }
}

#[test]
fn another_node_finds_it_over_zenoh_and_does_not_hold_up_the_stop() {
    let setup = Setup::new();
    let feagi = setup.start_and_wait(&[]);

    let mut configuration = ZenohConfigurationBuilder::new();
    configuration.set_ws_client_target(setup.zenoh_address.parse().unwrap());
    let builder = ZenohWorkerBuilder::new(configuration.build().unwrap(), FeagiNodeFlags::new());
    let own_id = builder.feagi_node_id();
    let (mut node, ()) = builder
        .build_worker(&FeagiStdThreadSpawner, None)
        .expect("the node connects");
    let found =
        block_on_thread(node.find_nodes(Duration::from_secs(2), 8)).expect("the network answers");
    let mut others = 0;
    while let Some(item) = block_on_thread(found.recv()) {
        others += usize::from(item.into_inner().is_some_and(|node| node.node_id != own_id));
    }
    assert_eq!(others, 1, "FEAGI is the only other node");

    send(&feagi, "-TERM");
    let outcome = finish(feagi, LIMIT);
    assert_eq!((outcome.code, outcome.errors.as_str()), (Some(0), ""));
}

#[test]
fn a_connection_that_sends_nothing_cannot_keep_it_running() {
    let setup = Setup::new();
    let feagi = setup.start_and_wait(&[]);
    let idle = [
        TcpStream::connect(&setup.rest_address).unwrap(),
        TcpStream::connect(&setup.zenoh_address).unwrap(),
    ];
    std::thread::sleep(Duration::from_millis(200));
    send(&feagi, "-TERM");
    let outcome = finish(feagi, LIMIT);
    drop(idle);
    match outcome.code {
        Some(0) => assert_eq!(outcome.errors, ""),
        _ => assert_one_error(&outcome, 1, "did not stop within 5 seconds"),
    }
}

#[test]
fn wrong_files_give_one_error() {
    let setup = Setup::new();
    let mut damaged = genome_file();
    *damaged.last_mut().unwrap() ^= 0xFF;
    let path = |name, content: &[u8]| setup.write(name, content).to_str().unwrap().to_string();
    let damaged = path("damaged.genome", &damaged);
    let text = path("text.genome", b"hello");
    let json = path("brain.json", b"{}");
    let broken = path("broken.toml", b"[api]\nport = \"abc\"\n");

    assert_one_error(
        &setup.run(&["--genome", "missing.genome"]),
        1,
        "Cannot read the genome file missing.genome",
    );
    assert_one_error(
        &setup.run(&["--genome", &damaged]),
        1,
        "the file is damaged",
    );
    assert_one_error(
        &setup.run(&["--genome", &text]),
        1,
        "text.genome. It is not a genome",
    );
    assert_one_error(
        &setup.run(&["--genome", &json]),
        1,
        "must use the .genome extension",
    );
    assert_one_error(
        &setup.run(&["--config", "missing.toml"]),
        1,
        "Cannot read the configuration file missing.toml",
    );
    assert_one_error(
        &setup.run(&["--config", &broken]),
        1,
        "line 2 (`port = \"abc\"`)",
    );
}

#[test]
fn a_taken_port_gives_one_error() {
    let setup = Setup::new();
    for (address, service) in [
        (&setup.rest_address, "the REST API"),
        (&setup.zenoh_address, "Zenoh"),
    ] {
        let taken = TcpListener::bind(address).unwrap();
        let outcome = setup.run(&[]);
        assert_one_error(
            &outcome,
            1,
            &format!("Cannot bind {service} to {address}: "),
        );
        // What Studio looks for to tell the user that the port is taken
        assert!(outcome
            .errors
            .to_lowercase()
            .contains("address already in use"));
        drop(taken);
    }
    // Both on the same port
    let outcome = setup.run(&["--api-port", port_of(&setup.zenoh_address)]);
    assert_one_error(&outcome, 1, "zenoh.port is not valid: ");
}

#[test]
fn options_that_cannot_work_are_refused() {
    let setup = Setup::new();
    for arguments in [
        ["--connectome", "brain.connectome"],
        ["-c", "brain.connectome"],
        ["--viz-transport", "shm"],
        ["--npu-trace-src", "5"],
    ] {
        assert_one_error(&setup.run(&arguments), 2, "is not available");
    }
    assert_one_error(
        &setup.run(&["--npu-trace"]),
        2,
        "--npu-trace is not available",
    );
    assert_one_error(&setup.run(&["--precision", "int8"]), 2, "fp32 only");
}

#[test]
fn says_what_has_no_effect() {
    let setup = Setup::new();
    let port = port_of(&setup.rest_address);
    let zenoh = port_of(&setup.zenoh_address);
    let configuration =
        format!("[api]\nport = 9000\nprot = 1\n[zenoh]\nport = {zenoh}\n[zmq]\nenabled = true\n[neural]\nburst_engine_timestep = 0.0\n");
    let configuration = setup.write("other.toml", configuration.as_bytes());
    let arguments = [
        "--config",
        configuration.to_str().unwrap(),
        "--api-port",
        port,
        "--burst-hz",
        "50",
    ];
    let feagi = setup.start_and_wait(&arguments);
    let areas = setup.get("/v1/cortical_area/cortical_area_name_list");
    let timestep = setup.get("/v1/burst_engine/simulation_timestep");
    send(&feagi, "-TERM");
    let outcome = finish(feagi, LIMIT);
    assert_eq!(outcome.code, Some(0));
    // The barebones genome, at its own 40 Hz
    let areas = areas.expect("areas are answered");
    assert!(
        areas.contains("Power") && areas.contains("Brain_Death") && areas.matches(',').count() == 1,
        "{areas}"
    );
    assert_eq!(timestep.as_deref(), Some("0.025")); // Sent alone, as FEAGI always did
    for expected in [
        "no effect in this version: api.prot, neural, zmq",
        "--burst-hz has no effect",
        "starts with the barebones genome",
    ] {
        assert!(
            outcome.output.contains(expected),
            "`{expected}` is missing in:\n{}",
            outcome.output
        );
    }
}

#[test]
fn web_pages_are_allowed_as_the_configuration_says() {
    const HERE: &str = "http://localhost:3000";
    const LISTED: &str = "https://bv.example.com";
    const OTHER: &str = "https://other.example.com";
    let setup = Setup::new();
    let ports =
        std::fs::read_to_string(setup.folder.path().join("feagi_configuration.toml")).unwrap();
    for (value, allowed, refused) in [
        ("\"this-computer\"", vec![HERE], vec![LISTED, OTHER]),
        (
            "[\"https://bv.example.com\"]",
            vec![HERE, LISTED],
            vec![OTHER],
        ),
        ("\"every-page\"", vec![HERE, LISTED, OTHER], vec![]),
    ] {
        let text = ports.replace("[api]\n", &format!("[api]\nweb_page_access = {value}\n"));
        let configuration = setup.write("access.toml", text.as_bytes());
        let feagi = setup.start_and_wait(&["--config", configuration.to_str().unwrap()]);
        for (origins, status, permitted) in [(allowed, "200", true), (refused, "403", false)] {
            for origin in origins {
                let header = format!("Origin: {origin}\r\n");
                let (head, _) = setup
                    .request("GET", "/v1/system/health_check", &header, "")
                    .unwrap();
                let head = head.to_lowercase();
                assert!(
                    head.starts_with(&format!("http/1.1 {status}")),
                    "{value}, {origin}: {head}"
                );
                assert_eq!(
                    head.contains("access-control-allow-origin"),
                    permitted,
                    "{value}, {origin}: {head}"
                );
            }
        }
        send(&feagi, "-TERM");
        let outcome = finish(feagi, LIMIT);
        assert_eq!(outcome.code, Some(0));
        assert_eq!(
            outcome.output.contains("Every web page"),
            value.contains("every-page")
        );
    }
}
