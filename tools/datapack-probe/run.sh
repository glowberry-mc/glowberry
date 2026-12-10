#!/usr/bin/env bash
# Usage: run.sh <output directory>
set -euo pipefail
here="$(dirname "$0")"
out="$(realpath -m "$1")"
"$here/../run-java.sh" "$here/DatapackProbe.java" "$out" "$out"
