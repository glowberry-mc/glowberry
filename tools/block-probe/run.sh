#!/usr/bin/env bash
# Usage: run.sh <output directory>
set -euo pipefail
here="$(dirname "$0")"
if [ "${2:-}" = portals ]; then
    exec "$here/../mob-probe/run.sh" "$1" portal-blocks
fi
out="$(realpath -m "$1")"
scratch="$(mktemp -d)"
trap 'rm -rf -- "$scratch"' EXIT
"$here/../run-java.sh" "$here/BlockProbe.java" "$out" "$out" "$scratch"
