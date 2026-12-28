# FEAGI server

This program starts FEAGI, the Framework for Evolutionary Artificial General Intelligence. The brain, its REST API and
its Zenoh network are in [`feagi-core`](https://github.com/feagi/feagi-core). This program reads the configuration and a
genome, starts the core, writes the log to the console, and stops cleanly.

## The `integration` branch

This branch uses the rewritten `feagi-core`, published on crates.io as [`feagi`](https://crates.io/crates/feagi) 0.1.3. It is still in development, so
some features of the released FEAGI are missing.

ZMQ and the old WebSocket streams are gone. Zenoh replaces them.

## Build

You need [Rust](https://rustup.rs). The right version is installed by itself on the first build (`rust-toolchain.toml`).

The first build downloads the core from crates.io.

```bash
git clone --branch integration https://github.com/feagi/feagi-rs.git
cd feagi-rs
cargo build --release
```

The program is `target/release/feagi`.

## Run

```bash
feagi                                   # The barebones genome: Power and Death, and nothing else
feagi --genome brain.genome             # With a genome
feagi --config my_configuration.toml    # With another configuration file
```

Stop it with Ctrl+C.

[`scripts/`](scripts/README.md) has a script that builds and starts FEAGI in one step.

| What | Where, unless the configuration says otherwise |
|---|---|
| REST API | `http://127.0.0.1:8000` |
| Its documentation, to read and try | `http://127.0.0.1:8000/swagger-ui/feagi-server.html` |
| The same as an OpenAPI file | `http://127.0.0.1:8000/api-docs/openapi.json` |
| Zenoh network, over WebSocket | `ws/127.0.0.1:7446` |

### Options

| Option | Meaning |
|---|---|
| `-f`, `--config <FILE>` | The configuration file |
| `-g`, `--genome <FILE>` | The genome to start with. Without it, FEAGI starts with the barebones genome |
| `--api-port <PORT>` | Another port for the REST API |
| `-v`, `--verbose`, or `--debug-all` | Also log debug messages of all FEAGI crates |
| `--debug <CRATE>` | Also log debug messages of one crate. Can be repeated |
| `-h`, `--help` | Help |
| `-V`, `--version` | Version |

Some options of the released FEAGI can't work with the new core. `--connectome`, `--viz-transport`, `--precision int8`
and all `--npu-trace` options are refused with the reason. `--burst-hz` has no effect, and the log says so.

### Genomes

A genome file ends in `.genome`. FEAGI opens two kinds:

- **Files of the new core.** One without any cortical area is refused.
- **Files of the released FEAGI.** They are converted each time FEAGI starts, and the file itself is never changed. What
  the new core can't do yet is left out, and the log says what and why.

## Configuration

FEAGI needs a configuration file, [`feagi_configuration.toml`](feagi_configuration.toml). It explains every setting.
FEAGI takes the first of these:

1. The file given with `--config`
2. The file named in `FEAGI_CONFIG_PATH`
3. `feagi_configuration.toml` in the current folder, or in one of the five folders above it

Files of the released FEAGI still work. The log lists every setting that has no effect any more.

| Environment variable | Meaning |
|---|---|
| `FEAGI_API_HOST` | `bind_host` and `advertised_host` of `[api]` |
| `FEAGI_API_BIND_HOST`, `FEAGI_API_ADVERTISED_HOST`, `FEAGI_API_PORT` | The setting of the same name |
| `FEAGI_DATA_DIR` | `system.data_dir`: saved brains go to `cache/.genome` below it, `~/.feagi` if not set |
| `RUST_LOG` | What to log, as a [filter](https://docs.rs/tracing-subscriber/latest/tracing_subscriber/filter/struct.EnvFilter.html). Wins over the debug options |
| `FEAGI_DEBUG` | Crate names separated by commas, or `all`. Like `--debug` |

An environment variable wins over the file, and `--api-port` wins over both.

**Security.** By default only programs on this computer can connect. There is no login. If you set the `bind_host` of
`[api]` to `0.0.0.0`, everyone who can reach the computer can read and change the brain over the REST API. If you set
that of `[zenoh]`, they can watch the brain and connect an embodiment that sends it sensor data and receives motor data.
This can also add cortical areas.

Open FEAGI only to a network you trust. Anyone who can reach FEAGI can change the brain or send it false sensor data, and
so make a connected embodiment move.

## For programs that start FEAGI

- The log goes to the standard output.
- If FEAGI can't start or ends because of an error, one line that starts with `Error:` goes to the error output.
- `GET /v1/system/health_check` answers with 200 once FEAGI runs. `brain_readiness` in the answer is true once the
  genome is loaded.
- Ctrl+C and SIGTERM stop FEAGI cleanly, normally in a fraction of a second. After 5 seconds it ends by force.

| Exit code | Meaning |
|---|---|
| 0 | Stopped as asked |
| 1 | An error, or ended by force |
| 2 | A wrong or refused option |

## Troubleshooting

| Message | What to do |
|---|---|
| `No feagi_configuration.toml in ...` | Give the file with `--config` |
| `Cannot bind the REST API to ...: Address already in use` | Another program uses the port, often another FEAGI. Stop it, or use `--api-port` |
| `Cannot bind Zenoh to ...: Address already in use` | Stop the other program, or change `port` in `[zenoh]` |
| `Genome files must use the .genome extension` | Rename the file |

## Development

```bash
cargo test
cargo clippy --all-targets
cargo fmt --check
```

The tests in `tests/` run the real program, each on its own ports.

`cargo build --no-default-features` leaves out opening genomes of the released FEAGI, and with it the old crates that do
it.

`genomes/barebones.genome` and `genomes/essential.genome` are part of the program. A test fails when the core writes
genome files in another way than when they were made. To make them again, check out
`feagi-core` in a folder beside this one, at the tag of the version named in `Cargo.toml` (for example `v0.1.3`). Then run these from the `feagi-core` folder:

```bash
cargo run --example migrate_genome --features legacy-genomes -- ../feagi-rs/genomes/barebones_genome.json --out ../feagi-rs/genomes/barebones.genome
cargo run --example migrate_genome --features legacy-genomes -- ../feagi-rs/genomes/essential_genome.json --out ../feagi-rs/genomes/essential.genome
```

## License

Apache-2.0

## Authors

Neuraville Inc. <feagi@neuraville.com>

Copyright 2025-2026 Neuraville Inc. All Rights Reserved.
