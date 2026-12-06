#!/usr/bin/env bash
# Usage: run.sh <output directory>
set -euo pipefail
here="$(dirname "$0")"
out="$(realpath -m "$1")"
scratch="$(mktemp -d)"
trap 'rm -rf -- "$scratch"' EXIT
"$here/../run-java.sh" "$here/LightHarness.java" "$out" "$out" "$scratch"
