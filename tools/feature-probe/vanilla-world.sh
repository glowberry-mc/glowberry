#!/usr/bin/env bash
# Generates a vanilla world as a black box for the carver and feature
# parity tests. Usage:
#   vanilla-world.sh <world dir> <seed> <min chunk x> <min chunk z> <max chunk x> <max chunk z> [datapack dir]
# It force-loads the chunks in the box (at most 256), which vanilla generates
# in full, saves and stops. Running it accepts Mojang's EULA for this
# temporary server. Keep worlds under /tmp and never commit them.
set -euo pipefail
repo="$(cd "$(dirname "$0")/../.." && pwd)"
dir="$(realpath -m "$1")"
seed="$2"
x1="$3" z1="$4" x2="$5" z2="$6"
pack="${7:-}"
port="${GLOWBERRY_PROBE_PORT:-25791}"
if [ -n "${GLOWBERRY_SERVER_JAR:-}" ]; then
    jar="$(realpath "$GLOWBERRY_SERVER_JAR")"
else
    data="$(realpath "${GLOWBERRY_DATA_DIR:-$repo/data/generated}")"
    version="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["id"])' "$data/version.json")"
    jar="$(dirname "$data")/server-$version.jar"
fi
mkdir -p "$dir"
cd "$dir"
echo "eula=true" > eula.txt
cat > server.properties <<EOF
server-ip=127.0.0.1
server-port=$port
online-mode=false
level-type=minecraft:normal
level-seed=$seed
generate-structures=false
difficulty=peaceful
view-distance=2
simulation-distance=2
sync-chunk-writes=false
EOF
if [ -n "$pack" ]; then
    mkdir -p world/datapacks
    rm -rf world/datapacks/probe
    cp -r "$pack" world/datapacks/probe
fi
rm -f in.fifo
mkfifo in.fifo
nice -n 15 java -Xmx3g -jar "$jar" nogui < in.fifo > server.log 2>&1 &
java_pid=$!
exec 3> in.fifo
until grep -q 'Done (' server.log; do
    if ! kill -0 "$java_pid" 2>/dev/null; then
        tail -n 30 server.log >&2
        exit 1
    fi
    sleep 1
done
# Frozen, so generated chunks are saved as generated: no fluid or random ticks.
echo "tick freeze" >&3
echo "forceload add $((x1 * 16)) $((z1 * 16)) $((x2 * 16)) $((z2 * 16))" >&3
# Wait for the generation burst to finish: the process goes quiet.
quiet=0
while [ "$quiet" -lt 8 ]; do
    sleep 1
    cpu="$(ps -o %cpu= -p "$java_pid" | tr -d ' ')"
    ticks1="$(awk '{print $14 + $15}' "/proc/$java_pid/stat")"
    sleep 1
    ticks2="$(awk '{print $14 + $15}' "/proc/$java_pid/stat")"
    if [ $((ticks2 - ticks1)) -lt 30 ]; then quiet=$((quiet + 1)); else quiet=0; fi
done
echo "save-all flush" >&3
until grep -q 'Saved the game' server.log; do sleep 1; done
echo "stop" >&3
wait "$java_pid" || true
exec 3>&-
rm -f in.fifo
echo "world in $dir/world"
