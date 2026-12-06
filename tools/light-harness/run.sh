#!/usr/bin/env bash
# Usage: run.sh <output directory>
set -euo pipefail
here="$(dirname "$0")"
out="$(realpath -m "$1")"
exec "$here/../run-java.sh" "$here/LightHarness.java" "$out" "$out"
