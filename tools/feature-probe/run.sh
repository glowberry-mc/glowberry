#!/usr/bin/env bash
# Usage: run.sh <command> [arguments...]; see README.md.
set -euo pipefail
here="$(dirname "$0")"
exec "$here/../run-java.sh" "$here/FeatureProbe.java" "${GLOWBERRY_PROBE_WORK:-/tmp/feature-probe}" "$@"
