#!/usr/bin/env bash
# Usage: run.sh <output directory> <seed> <min x> <min z> <max x> <max z>
# Records vanilla's chunk packets for the area twice: as generated (fresh/)
# and after a restart that reads the saved world back (saved/).
set -euo pipefail
here="$(dirname "$0")"
out="$(realpath -m "$1")"
mkdir -p "$out"
if [ -e "$out/world" ]; then
    echo "$out/world exists; use a fresh directory" >&2
    exit 1
fi
cat > "$out/server.properties" <<PROPERTIES
level-seed=$2
generate-structures=true
online-mode=false
PROPERTIES
"$here/../run-java.sh" "$here/ChunkPacketProbe.java" "$out" fresh "$3" "$4" "$5" "$6"
"$here/../run-java.sh" "$here/ChunkPacketProbe.java" "$out" saved "$3" "$4" "$5" "$6"
