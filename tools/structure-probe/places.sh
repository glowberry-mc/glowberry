#!/usr/bin/env bash
# Usage: places.sh <directory>. Writes the `place` dumps that
# `cargo test -p patinamc-structures` replays into <directory>/place.
set -euo pipefail
here="$(dirname "$0")"
out="$1/place"
mkdir -p "$out"

# Layers from y -64 up: the ground is at y 65.
flat='bedrock,stone*126,dirt*2,grass_block'
# The start chunk is 3,5: blocks 48..63 by 80..95.
hilly="$flat / 40..52 70..84 : bedrock,stone*129,dirt*2,grass_block / 53..70 85..100 : bedrock,stone*123,dirt*2,grass_block"
pond="$flat / 50..53 82..86 : bedrock,stone*124,dirt,water*3"
hole="$flat / 51..51 85..85 : bedrock,stone*10"

# place <name> <structure> <seed> <terrain> <biome>
place() {
    PROBE_BIOME="$5" "$here/run.sh" place "$2" "$3" 3 5 "$4" all 2>/dev/null \
        | sed 's/^\[[^]]*\] \[[^]]*\]: \[STDOUT\]: //' \
        | grep -E '^(run|tag|nbt|chunk|tag after|nbt after|final|block entity|start) ' > "$out/$1.txt" || echo "$1: nothing dumped" >&2
}

for seed in 1 2 3 4 5 6; do
    place "igloo_flat_$seed" minecraft:igloo "$seed" "$flat" minecraft:snowy_plains
    place "hut_flat_$seed" minecraft:swamp_hut "$seed" "$flat" minecraft:swamp
done
for seed in 1 2 3; do
    place "igloo_hilly_$seed" minecraft:igloo "$seed" "$hilly" minecraft:snowy_plains
    place "hut_hilly_$seed" minecraft:swamp_hut "$seed" "$hilly" minecraft:swamp
    place "hut_pond_$seed" minecraft:swamp_hut "$seed" "$pond" minecraft:swamp
done
place igloo_hole_2 minecraft:igloo 2 "$hole" minecraft:snowy_plains
