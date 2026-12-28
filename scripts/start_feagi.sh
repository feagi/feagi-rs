#!/bin/bash
# Copyright 2025-2026 Neuraville Inc.
# Licensed under the Apache License, Version 2.0
#
# Stops a FEAGI that is still running, then builds and starts FEAGI (Mac/Linux)
#
# Usage: ./start_feagi.sh [--yes] [options of feagi]
#   --yes, -y  Stop a running FEAGI without asking
# Example: ./start_feagi.sh --yes --debug-all --genome path/to/brain.genome

set -e

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"

# --yes is for the clean-up. Everything else goes to FEAGI as it is
YES=""
OWN_CONFIG=""
for argument in "$@"; do
    shift
    case $argument in
        --yes|-y) YES="--yes"; continue ;;
        --config|--config=*|-f*) OWN_CONFIG=1 ;;
    esac
    set -- "$@" "$argument"
done
if [ -z "$OWN_CONFIG" ]; then
    set -- --config "$PROJECT_ROOT/feagi_configuration.toml" "$@"
fi

"$SCRIPT_DIR/cleanup_feagi.sh" $YES || echo "Going on. FEAGI will say so if one of its ports is taken"

# In the project, so that its Rust version is used. FEAGI itself starts where you are
(cd "$PROJECT_ROOT" && cargo build --release)
exec "${CARGO_TARGET_DIR:-$PROJECT_ROOT/target}/release/feagi" "$@"
