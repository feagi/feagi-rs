# FEAGI scripts

## Build and start: `start_feagi`

Stops a FEAGI that is still running (it asks first), builds FEAGI and starts it.

```bash
./start_feagi.sh                                        # Mac/Linux
./start_feagi.sh --yes                                  # Don't ask
./start_feagi.sh --yes --debug-all --genome brain.genome
```

Everything except `--yes` goes to FEAGI. The [README](../README.md#options) lists its options.

```powershell
.\start_feagi.ps1                                       # Windows
.\start_feagi.ps1 -Yes                                  # Don't ask
.\start_feagi.ps1 -Yes -DebugAll -Genome brain.genome
.\start_feagi.ps1 -ExtraArgs "--api-port", "9000"       # Other options of FEAGI
```

Without a configuration file of your own, FEAGI starts with the one of this repository.

## Stop: `cleanup_feagi`

Stops every FEAGI that is running. It lists them and asks first. Only programs named exactly `feagi` count. Brain
Visualizer, Neurorobotics Studio, controllers and builds are never touched.

```bash
./cleanup_feagi.sh                                      # Mac/Linux
./cleanup_feagi.sh --yes                                # Don't ask
./cleanup_feagi.sh --force                              # End at once, without a clean stop
```

```powershell
.\cleanup_feagi.ps1                                     # Windows
.\cleanup_feagi.ps1 -Yes                                # Don't ask
```

On Windows, FEAGI is always ended without a clean stop. For a clean one, press Ctrl+C where it runs.

## Free disk space: `clean-rust-build.sh`

Removes old build files from `target/`. `./clean-rust-build.sh --help` shows its options. Stop FEAGI first if it runs
from that folder.
