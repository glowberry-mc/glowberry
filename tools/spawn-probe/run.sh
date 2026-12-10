#!/usr/bin/env bash
# Usage: run.sh seeds <seed>... | trace <seed> | placements <entity>... | winter-data | score <x,z>... <continents> <ridges>
set -euo pipefail
here="$(dirname "$0")"
if [ "${1:-}" = placements ] || [ "${1:-}" = winter-data ]; then
    work="$(mktemp -d)"
    trap 'rm -rf -- "$work"' EXIT
    "$here/../mob-probe/run.sh" "$work" "$@" >&2
    cat "$work/mobs.txt"
    exit
fi
exec "$here/../run-java.sh" "$here/SpawnProbe.java" "${TMPDIR:-/tmp}/glowberry-spawn-probe" "$@"
