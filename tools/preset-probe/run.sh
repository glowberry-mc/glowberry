#!/usr/bin/env bash
# Usage: run.sh <directory> settings|spawns [case...]
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
data="${GLOWBERRY_DATA_DIR:-$here/../../data/generated}"
out="$(realpath -m "$1")"
shift
exec "$here/../run-java.sh" "$here/PresetProbe.java" "$out" "$here/cases.json" \
    "$(realpath "$data")/data/minecraft/worldgen/flat_level_generator_preset" "$@"
