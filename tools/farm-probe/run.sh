#!/usr/bin/env bash
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
work="$(realpath -m "$1")"
mode=${2:-farm}
case "$mode" in
    transform-pack)
        pack="$work/worlds/farm/datapacks/transforms"
        mkdir -p "$pack/data/minecraft/block_transformer"
        echo '{"pack":{"description":"Transformer probe","min_format":129,"max_format":129}}' > "$pack/pack.mcmeta"
        cp "$here/axe.json" "$pack/data/minecraft/block_transformer/"
        ;;
    farm|growth|trees|spread|natural|copper|transform) ;;
    sniffer-eggs) exec "$here/../run-java.sh" "$here/../spawn-probe/TrialProbe.java" "$work" "$here/sniffer-eggs.txt" ;;
    dried-ghasts) exec "$here/../run-java.sh" "$here/../spawn-probe/TrialProbe.java" "$work" "$here/dried-ghasts.txt" ;;
    *) echo "Usage: $0 <directory> [farm|growth|trees|spread|natural|copper|transform|transform-pack|sniffer-eggs|dried-ghasts]" >&2; exit 2 ;;
esac
exec "$here/../run-java.sh" "$here/FarmProbe.java" "$work" "$work/$mode.txt" "$mode"
