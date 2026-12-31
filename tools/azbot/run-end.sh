#!/usr/bin/env bash
# Run the End probe against a fresh local Glowberry world.
set -euo pipefail
if [[ $# != 3 || ( $1 != --end && $1 != --end-eye ) ]]; then
    echo "Usage: $0 [--end|--end-eye] <glowberry binary> <azbot binary>" >&2
    exit 2
fi
mode="$1"
server="$(realpath "$2")"
bot="$(realpath "$3")"
address="127.0.0.1:${GLOWBERRY_TEST_PORT:-25650}"
generated=$(dirname "$0")/../../data/generated
if [[ -z ${GLOWBERRY_DATA_DIR:-} && -z ${GLOWBERRY_SERVER_JAR:-} && -d $generated ]]; then
    GLOWBERRY_DATA_DIR=$(realpath "$generated")
    export GLOWBERRY_DATA_DIR
fi
export GLOWBERRY_EULA=true GLOWBERRY_WHITELIST=false

work="$(mktemp -d "${TMPDIR:-/tmp}/glowberry-end-probe.XXXXXX")"
cd "$work"
echo "End probe world and server log are in $work"
# Offline UUID for endcheck.
cat > ops.json <<'JSON'
[{"uuid":"75309b2f-f38c-3b6e-8e24-636a5045cae9","name":"endcheck","level":4,"bypassesPlayerLimit":false}]
JSON

# The bot checks End stone west of the platform on this seed, even
# when the overworld it leaves is flat.
export GLOWBERRY_WORLD="$work/world" GLOWBERRY_LEVEL_TYPE=flat GLOWBERRY_SEED=42
export GLOWBERRY_GENERATE_STRUCTURES=true GLOWBERRY_VIEW_DISTANCE=3 GLOWBERRY_WORLDGEN_THREADS=2
if [[ $mode == --end-eye ]]; then
    export GLOWBERRY_LEVEL_TYPE=normal
    # The bot teleports to the test site before it builds a floor to land on.
    if ! "$server" pregen -2 0 2 2 > pregen.log 2>&1; then
        tail -30 pregen.log >&2
        exit 1
    fi
fi
GLOWBERRY_ONLINE_MODE=false GLOWBERRY_BIND="$address" \
    "$server" <<< 'gamerule respawn_radius 0' > server.log 2>&1 &
pid=$!
trap 'kill -TERM "$pid" 2>/dev/null || true; wait "$pid" || true' EXIT
for ((i = 0; i < 300; i++)); do
    if [[ -f server.log ]] && grep -Fq 'listening on' server.log &&
        grep -Fq 'Game rule respawn_radius is now set to 0' server.log; then
        timeout 300 "$bot" endcheck "$address" "$mode"
        exit
    fi
    kill -0 "$pid" 2>/dev/null || break
    sleep 1
done
tail -30 server.log >&2
exit 1
