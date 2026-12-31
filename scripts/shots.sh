#!/bin/bash
# Runs the headless UI test and lays its pictures beside the GPUI app's: scripts/shots.sh PAGE...
set -euo pipefail
cd "$(dirname "$0")/.."
export SUP_SHOTS=${SUP_SHOTS:-/tmp/sup-shots}
mkdir -p "$SUP_SHOTS"
cargo test -p sup-coffee --test ui 2>&1 | grep -E '^(error|warning: unused)|-->|panicked|never|assert|^ok|test result' || true
