#!/usr/bin/env bash
# Each probe runs in a separate world. Keep only the traces together.
set -euo pipefail
work="$(realpath -m "${1:?Pass a fresh output directory}")"
tools="$(cd "$(dirname "$0")/.." && pwd)"
mkdir -p "$work"
mkdir "$work/flight" "$work/hits" "$work/charges"
"$tools/run-java.sh" "$tools/velocity-probe/ThrowProbe.java" "$work/flight" projectiles
"$tools/mob-probe/run.sh" "$work/hits" projectiles
"$tools/run-java.sh" "$tools/enchantment-probe/EnchantmentProbe.java" "$work/charges" projectiles
cp "$work/flight/flight.txt" "$work/hits/mobs.txt" "$work/charges/vanilla.tsv" "$work/"
