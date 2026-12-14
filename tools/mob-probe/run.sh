#!/usr/bin/env bash
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
work="$(realpath -m "$1")"
shift
if [[ ${1:-} == zombie-variants ]]; then
    "$here/../run-java.sh" "$here/MobProbe.java" "$work" zombie-variants
    PROBE_BIOME=minecraft:cold_ocean GLOWBERRY_PROBE_WORK="$work/ruin" \
        "$here/../structure-probe/run.sh" place minecraft:ocean_ruin_cold 3 3 5 'bedrock,stone*90,gravel*3,water*33' all \
        | sed -n 's/.*final entity \([0-9a-f]*\) .*/ruin \1/p' >> "$work/mobs.txt"
    grep -q '^ruin ' "$work/mobs.txt"
    exit
fi
if [[ ${1:-} == aquatic ]]; then
    "$here/../run-java.sh" "$here/MobProbe.java" "$work" aquatic
    "$here/../run-java.sh" "$here/MobProbe.java" "$work" aquatic-reload
    cat "$work/reload.txt" >> "$work/mobs.txt"
    exit
fi
exec "$here/../run-java.sh" "$here/MobProbe.java" "$work" "$@"
