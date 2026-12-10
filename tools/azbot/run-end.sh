#!/usr/bin/env bash
# Run the End probe against a fresh local PatinaMC world.
set -euo pipefail
if [[ $# != 3 || ( $1 != --end && $1 != --end-eye ) ]]; then
    echo "Usage: $0 [--end|--end-eye] <patinamc binary> <azbot binary>" >&2
    exit 2
fi
mode="$1"
server="$(realpath "$2")"
bot="$(realpath "$3")"
address="127.0.0.1:${PATINAMC_TEST_PORT:-25650}"

work="$(mktemp -d /tmp/patinamc-end-probe.XXXXXX)"
cd "$work"
echo "End probe world and server log are in $work"
# Offline UUID for endcheck.
cat > ops.json <<'JSON'
[{"uuid":"75309b2f-f38c-3b6e-8e24-636a5045cae9","name":"endcheck","level":4,"bypassesPlayerLimit":false}]
JSON

export PATINAMC_WORLD="$work/world" PATINAMC_LEVEL_TYPE=flat PATINAMC_SEED=42
export PATINAMC_GENERATE_STRUCTURES=true PATINAMC_VIEW_DISTANCE=3 PATINAMC_WORLDGEN_THREADS=2
if [[ $mode == --end-eye ]]; then
    export PATINAMC_LEVEL_TYPE=normal
    # The bot teleports to the test site before it builds a floor to land on.
    if ! "$server" pregen -2 0 2 2 > pregen.log 2>&1; then
        tail -30 pregen.log >&2
        exit 1
    fi
fi
PATINAMC_EXPERIMENTAL_END=true PATINAMC_ONLINE_MODE=false PATINAMC_BIND="$address" \
    "$server" > server.log 2>&1 &
pid=$!
trap 'kill -TERM "$pid" 2>/dev/null || true; wait "$pid" || true' EXIT
for ((i = 0; i < 300; i++)); do
    if rg -q 'listening on' server.log; then
        timeout 300 "$bot" endcheck "$address" "$mode"
        exit
    fi
    kill -0 "$pid" 2>/dev/null || break
    sleep 1
done
tail -30 server.log >&2
exit 1
