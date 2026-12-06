#!/usr/bin/env bash
# Usage: run.sh seeds <seed>... | trace <seed> | score <x,z>... <continents> <ridges>
set -euo pipefail
here="$(dirname "$0")"
exec "$here/../run-java.sh" "$here/SpawnProbe.java" "${TMPDIR:-/tmp}/patinamc-spawn-probe" "$@"
