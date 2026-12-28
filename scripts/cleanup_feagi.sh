#!/bin/bash
# Copyright 2025-2026 Neuraville Inc.
# Licensed under the Apache License, Version 2.0
#
# Stops every FEAGI that is running (Mac/Linux). Only your programs named exactly `feagi` count, so that
# nothing else with "feagi" in its path is ended.
#
# Usage: ./cleanup_feagi.sh [--yes] [--force]
#   --yes, -y    Don't ask first
#   --force, -f  End them at once, without a clean stop
# Exit code: 0 if no FEAGI is running any more, else 1

set -e

YES=""
SIGNAL="TERM"
for argument in "$@"; do
    case $argument in
        --yes|-y) YES=1 ;;
        --force|-f) SIGNAL="KILL" ;;
        *) echo "Unknown option $argument. Usage: $0 [--yes] [--force]" >&2; exit 1 ;;
    esac
done

PIDS=$(pgrep -x -U "$(id -u)" feagi || true)
if [ -z "$PIDS" ]; then
    echo "No FEAGI is running"
    exit 0
fi

# Those of PIDS that still run
running() {
    for pid in $PIDS; do
        if kill -0 "$pid" 2>/dev/null; then echo "$pid"; fi
    done
}

echo "Running now:"
for pid in $PIDS; do
    ps -o pid=,args= -p "$pid" || true
done
if [ -z "$YES" ]; then
    read -r -p "Stop? [y/N] " answer || true
    case $answer in
        y|Y) ;;
        *) echo "Nothing was stopped"; exit 1 ;;
    esac
fi

for pid in $PIDS; do
    kill -"$SIGNAL" "$pid" 2>/dev/null || true
done
# FEAGI ends by itself within 5 seconds
for _ in $(seq 60); do
    if [ -z "$(running)" ]; then
        echo "Stopped"
        exit 0
    fi
    sleep 0.1
done

echo "Still running, so ended by force:" $(running)
for pid in $(running); do
    kill -KILL "$pid" 2>/dev/null || true
done
sleep 0.5
[ -z "$(running)" ]
