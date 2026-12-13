#!/usr/bin/env bash
# Record each scenario in a separate world and collect only its trace.
set -euo pipefail
work="$(realpath -m "${1:?Pass a fresh output directory}")"
tools="$(cd "$(dirname "$0")/.." && pwd)"
mkdir -p "$work"
if [[ -e "$work/flight" || -e "$work/impacts" || -e "$work/wind" || -e "$work/pearls" ]]; then
    echo "Choose a fresh directory for the projectile probes." >&2
    exit 1
fi
"$tools/run-java.sh" "$tools/velocity-probe/ThrowProbe.java" "$work/flight"
"$tools/mob-probe/run.sh" "$work/impacts" impacts
"$tools/run-java.sh" "$tools/explosion-probe/ExplosionProbe.java" "$work/wind" wind
"$tools/spawn-probe/run.sh" pearls "$work/pearls"
"$tools/spawn-probe/run.sh" throw-spawns > "$work/spawns.txt"
cp "$work/flight/flight.txt" "$work/impacts/mobs.txt" "$work/wind/wind.txt" "$work/pearls/pearls.txt" "$work/"
