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

# Buried treasure: the spot is 57,89. What the chest rests on, what it is
# buried in, and what is open or see-through beside it.
sand='bedrock,stone*60,sandstone*3,sand*4'
glass='bedrock,stone*60,sandstone*3,glass*4'
treasure() {
    place "treasure_$1" minecraft:buried_treasure 1 "$2" minecraft:beach
}
treasure sand "$sand"
treasure deep_sand 'bedrock,stone*60,sand*7'
treasure gravel 'bedrock,stone*60,gravel*4'
treasure dirt 'bedrock,stone*60,dirt*3,grass_block'
treasure sea 'bedrock,stone*50,sandstone*3,sand*4,water*6'
treasure granite 'bedrock,stone*10,granite*50,sand*3'
treasure diorite 'bedrock,stone*40,andesite*10,diorite*10,sand*2,water*3'
treasure no_rock 'bedrock,sand*70'
treasure deepslate 'bedrock,deepslate*60,sand*3'
treasure bare 'bedrock,stone*60,sandstone*3'
treasure open_sides "$sand / 58..58 89..89 : bedrock,stone*60,sandstone*3 / 57..57 90..90 : bedrock,stone*60,sandstone*3,water*4"
treasure gap "$sand / 56..56 89..89 : bedrock,stone*60,sandstone*2 / 57..57 88..88 : bedrock,stone*60,sandstone*3,sand,water*3"
treasure gravel_gap 'bedrock,stone*60,gravel*4 / 58..58 89..89 : bedrock,stone*61 / 57..57 90..90 : bedrock,stone*61,water*4 / 56..56 89..89 : bedrock,stone*59'
treasure gravel_side 'bedrock,stone*60,gravel*4 / 58..58 89..89 : bedrock,stone*60'
treasure dirt_lava 'bedrock,stone*60,dirt*4 / 58..58 89..89 : bedrock,stone*60 / 57..57 90..90 : bedrock,stone*60,lava*4'
treasure glass_fence "$sand / 57..57 88..88 : $glass / 58..58 89..89 : bedrock,stone*60,sandstone*3,oak_fence*4"
treasure sea_plants 'bedrock,stone*60,sandstone*3,water*4 / 57..57 88..88 : bedrock,stone*60,sandstone*3,seagrass,water*3 / 58..58 89..89 : bedrock,stone*60,sandstone*3,kelp_plant,water*3'
treasure wall_south "$sand / 57..57 88..88 : $glass / 58..58 89..89 : $glass / 56..56 89..89 : $glass"
treasure wall_north "$sand / 57..57 90..90 : $glass / 58..58 89..89 : $glass / 56..56 89..89 : $glass"
treasure wall_east "$sand / 57..57 90..90 : $glass / 57..57 88..88 : $glass / 56..56 89..89 : $glass"
