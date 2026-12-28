#!/usr/bin/env bash
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
work="$(realpath -m "${1:?provide a fresh work directory}")"
if [[ ${2:-} == actions ]]; then
    pack="$work/worlds/probe/datapacks/actions"
    mkdir -p "$pack/data/test/advancement"
    echo '{"pack":{"description":"Action criteria","min_format":129,"max_format":129}}' > "$pack/pack.mcmeta"
    cp "$here/enchant.json" "$pack/data/test/advancement/"
    exec "$here/../run-java.sh" "$here/AdvancementProbe.java" "$work" actions
fi
for visit in first restart; do
    "$here/../run-java.sh" "$here/AdvancementProbe.java" "$work" "$visit"
    cp "$work"/worlds/probe/players/advancements/*.json "$work/$visit.json"
done
