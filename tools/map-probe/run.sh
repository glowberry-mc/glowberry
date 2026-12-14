#!/usr/bin/env bash
set -euo pipefail
here="$(dirname "$0")"
for mode in flat normal; do
    dir="$1/$mode"
    mkdir -p "$dir"
    test ! -e "$dir/world"
    printf 'level-seed=42\ngenerate-structures=false\nonline-mode=false\n' > "$dir/server.properties"
    "$here/../run-java.sh" "$here/MapProbe.java" "$dir" "$mode"
done
GLOWBERRY_PROBE_WORK="$(realpath "$1")/structure" "$here/../structure-probe/run.sh" starts 42 -50 -50 50 50 \
    buried_treasure,monument,mansion,trial_chambers,abandoned_camp > "$1/starts.txt"
