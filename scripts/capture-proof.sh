#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p tmp docs/media
asciinema rec --overwrite --command 'make flagship-proof' tmp/setpoint-proof.cast
agg tmp/setpoint-proof.cast docs/media/setpoint-proof.gif
