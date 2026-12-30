#!/usr/bin/env bash
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
work="$(realpath -m "$1")"
shift
if [[ ${1:-} == falls-pack ]]; then
    pack="$work/worlds/mobs/datapacks/falls"
    mkdir -p "$pack/data/minecraft/tags/entity_type"
    echo '{"pack":{"description":"Fall immunity probe","min_format":129,"max_format":129}}' > "$pack/pack.mcmeta"
    echo '{"replace":true,"values":["minecraft:pig","minecraft:player","minecraft:item"]}' > "$pack/data/minecraft/tags/entity_type/fall_damage_immune.json"
fi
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
if [[ ${1:-} == allays ]]; then
    exec "$here/../run-java.sh" "$here/../spawn-probe/TrialProbe.java" "$work" "$here/${2:-allays}.txt"
fi
if [[ ${1:-} == sniffers ]]; then
    exec "$here/../run-java.sh" "$here/../spawn-probe/TrialProbe.java" "$work" "$here/${2:-sniffers}.txt"
fi
if [[ ${1:-} == goats || ${1:-} == foxes || ${1:-} == armadillos || ${1:-} == pandas || ${1:-} == polar-bears ]]; then
    exec "$here/../run-java.sh" "$here/../spawn-probe/TrialProbe.java" "$work" "$here/${2:-$1}.txt"
fi
if [[ ${1:-} == happy-ghasts ]]; then
    exec "$here/../run-java.sh" "$here/../spawn-probe/TrialProbe.java" "$work" "$here/${2:-happy-ghasts}.txt"
fi
if [[ ${1:-} == piglins ]]; then
    exec "$here/../run-java.sh" "$here/../spawn-probe/TrialProbe.java" "$work" "$here/${2:-piglins}.txt"
fi
if [[ ${1:-} == steps ]]; then
    shift
    [[ $# != 0 ]] || set -- driven mounts $(basename -s .txt "$here"/steps/*.txt)
    for script in "$@"; do
        if [[ -f $here/steps/$script.trial ]]; then
            "$here/../run-java.sh" "$here/../spawn-probe/TrialProbe.java" "$work/$script" "$here/steps/$script.trial"
            mv "$work/$script/$script.trial" "$work/$script.trial"
            continue
        fi
        "$here/../run-java.sh" "$here/StepProbe.java" "$work/$script" "$here/steps/$script.txt"
        mv "$work/$script/$script.txt" "$work/$script.txt"
    done
    exit
fi
if [[ ${1:-} == raids ]]; then
    shift
    # Each scene leaves its own world behind, so each gets its own directory.
    record() {
        "$here/../run-java.sh" "$here/RaidProbe.java" "$work/$(tr ' :' '--' <<< "$*")" "$@"
    }
    if [[ $# != 0 ]]; then
        record "$@"
        exit
    fi
    record omens plain amplified unclaimed outside edge spectator creative adventure peaceful rule \
        milk-raid leave-village lost-village peaceful-late rule-late spectator-late both
    record centres
    record timeline easy 1
    record timeline normal 0
    record timeline hard 4
    record endings early-loss loss loss-later peaceful peaceful-early rule names health
    record endings unload unload-near unload-wave unload-apart
    record tour 600 24,0 24,0 40,0 44,0 48,0 52,0 64,0 72,0 80,0
    record tour 600 0,0 33,33 40,40 30,38 0,47 0,52 0,-47 -47,0 -48,0
    record waves 120 normal:0 normal:1 normal:2 normal:3 normal:4 easy:0 easy:4
    record waves 120 hard:0 hard:2 hard:3 hard:4
    exit
fi
if [[ ${1:-} == script ]]; then
    shift
    if [ $# -eq 0 ]; then
        echo "no script files given" >&2
        exit 1
    fi
    # Each script records to its own name, so a repeat or a leftover would pass as this run's.
    for script in "$@"; do basename "$script"; done | sort | uniq -d | grep . >&2 && { echo "duplicate script names" >&2; exit 1; }
    for script in "$@"; do
        [ ! -e "$work/$(basename "$script")" ] || { echo "already recorded: $(basename "$script")" >&2; exit 1; }
    done
    "$here/../run-java.sh" "$here/MobProbe.java" "$work" script "$@"
    for script in "$@"; do
        out="$work/$(basename "$script")"
        if [ ! -s "$out" ] || ! grep -q '^> ' "$out" || [ "$(tail -n 1 "$out")" != "# end" ]; then
            echo "incomplete script recording: $(basename "$script")" >&2
            exit 1
        fi
    done
    exit
fi
exec "$here/../run-java.sh" "$here/MobProbe.java" "$work" "$@"
