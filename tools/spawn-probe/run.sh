#!/usr/bin/env bash
# Usage: run.sh seeds <seed>... | trace <seed> | surface-scan <directory> | placements <entity>... | winter-data | score <x,z>... <continents> <ridges>
set -euo pipefail
here="$(dirname "$0")"
if [ "${1:-}" = surface-scan ]; then
    work="$(realpath -m "${2:?Pass a fresh output directory for the surface scan}")"
    mkdir -p "$work"
    if [ -e "$work/world" ]; then
        echo "$work/world exists; use a fresh directory" >&2
        exit 1
    fi
    printf '%s\n' 'online-mode=false' > "$work/server.properties"
    exec "$here/../run-java.sh" "$here/SurfaceScan.java" "$work"
fi
if [ "${1:-}" = placements ] || [ "${1:-}" = winter-data ]; then
    work="$(mktemp -d)"
    trap 'rm -rf -- "$work"' EXIT
    "$here/../mob-probe/run.sh" "$work" "$@" >&2
    cat "$work/mobs.txt"
    exit
fi
exec "$here/../run-java.sh" "$here/SpawnProbe.java" "${TMPDIR:-/tmp}/glowberry-spawn-probe" "$@"
