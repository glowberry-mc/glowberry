#!/usr/bin/env bash
# Usage: places.sh <directory> [prefix]. Writes the `place` dumps that
# `cargo test -p patinamc-structures` replays into <directory>/place, or
# only those whose name starts with the prefix. Four run at a time.
set -euo pipefail
here="$(dirname "$0")"
out="$1/place"
only="${2:-}"
mkdir -p "$out"

# Layers from y -64 up: the ground is at y 65.
flat='bedrock,stone*126,dirt*2,grass_block'
# The start chunk is 3,5: blocks 48..63 by 80..95.
hilly="$flat / 40..52 70..84 : bedrock,stone*129,dirt*2,grass_block / 53..70 85..100 : bedrock,stone*123,dirt*2,grass_block"
pond="$flat / 50..53 82..86 : bedrock,stone*124,dirt,water*3"
hole="$flat / 51..51 85..85 : bedrock,stone*10"

# place <name> <structure> <seed> <terrain> <biome>
place() {
    case "$1" in "$only"*) ;; *) return ;; esac
    while [ "$(jobs -rp | wc -l)" -ge 4 ]; do wait -n; done
    PROBE_BIOME="$5" PATINAMC_PROBE_WORK="${PATINAMC_PROBE_WORK:-/tmp/structure-probe}/$1" "$here/run.sh" place "$2" "$3" 3 5 "$4" all 2>/dev/null \
        | sed 's/^\[[^]]*\] \[[^]]*\]: \[STDOUT\]: //' \
        | grep -E '^(run|tag|nbt|chunk|tag after|nbt after|final|block entity|start) ' > "$out/$1.txt" || echo "$1: nothing dumped" >&2 &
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

# Desert pyramids: the box is 48..68 by 80..100. Flat ground for every way
# of facing, a cave where the buried room goes, pits and a pool under the
# base, and a slope.
desert='bedrock,stone*100,sandstone*20,sand*8'
pyramid() {
    place "pyramid_$1" minecraft:desert_pyramid "$2" "$3" minecraft:desert
}
for seed in 1 2 3 4 5 6 7 8; do
    pyramid "flat_$seed" "$seed" "$desert"
done
for seed in 1 2 3 5; do
    pyramid "cave_$seed" "$seed" "$desert / 53..67 82..96 : bedrock,stone*100,sandstone*20,air*5,sand*3"
    pyramid "pits_$seed" "$seed" "$desert / 48..52 80..84 : bedrock,stone*70 / 60..64 95..104 : bedrock,stone*100,sandstone*10,water*18"
    pyramid "slope_$seed" "$seed" "$desert / 40..55 70..110 : bedrock,stone*100,sandstone*20,sand*12 / 64..80 70..110 : bedrock,stone*100,sandstone*20,sand*5"
done

# Jungle temples: 12 by 15 from the chunk's corner, so always in one chunk.
jungle='bedrock,stone*126,dirt*2,grass_block'
temple() {
    place "temple_$1" minecraft:jungle_pyramid "$2" "$3" minecraft:jungle
}
for seed in 1 2 3 4 5 6; do
    temple "flat_$seed" "$seed" "$jungle"
done
for seed in 1 2 3 5; do
    temple "slope_$seed" "$seed" "$jungle / 40..53 70..110 : bedrock,stone*126,dirt*8,grass_block / 58..80 70..110 : bedrock,stone*120,dirt*2,grass_block"
    temple "pond_$seed" "$seed" "$jungle / 50..57 82..90 : bedrock,stone*110,air*8,stone*5,water*6"
done

# Shipwrecks: the template's first block is at 48,80 before it is turned.
# A flat sea floor for every way of lying, a floor that slopes, a sea too
# shallow to cover the ship, and plants and ice beside it.
sea='bedrock,stone*90,gravel*3,water*33'
ship() {
    place "ship_$1" minecraft:shipwreck "$2" "$3" minecraft:ocean
}
for seed in 1 2 3 4 5 6 7 8 9 10; do
    ship "sea_$seed" "$seed" "$sea"
done
for seed in 1 2 3 4; do
    ship "slope_$seed" "$seed" "$sea / 48..52 70..120 : bedrock,stone*80,gravel*3,water*43 / 53..70 95..120 : bedrock,stone*95,gravel*3,water*28"
    ship "shallow_$seed" "$seed" 'bedrock,stone*90,gravel*3,water*4'
    ship "weeds_$seed" "$seed" "bedrock,stone*90,sand*3,water*32,ice / 40..49 70..120 : bedrock,stone*90,sand*3,seagrass,water*32 / 55..70 70..120 : bedrock,stone*90,gravel*3,kelp_plant*6,kelp,water*26"
done
beach='bedrock,stone*120,sand*8'
for seed in 1 2 3 4 5 6 7 8; do
    place "beached_flat_$seed" minecraft:shipwreck_beached "$seed" "$beach" minecraft:beach
done
for seed in 1 2 3 4; do
    place "beached_dunes_$seed" minecraft:shipwreck_beached "$seed" "$beach / 48..52 70..120 : bedrock,stone*120,sand*2 / 53..70 95..120 : bedrock,stone*120,sand*14" minecraft:beach
    place "beached_tide_$seed" minecraft:shipwreck_beached "$seed" "$beach / 40..53 70..120 : bedrock,stone*120,sand*3,water*5" minecraft:beach
done

# Ocean ruins: the first block is at 48,80 and the ruin turns about it. Small
# ones on a flat floor, over pits, in a sea too shallow to cover them, and
# large ones with small ones round them (seeds 3, 5, 13 and 15) or alone
# (warm seed 8).
cold='bedrock,stone*90,gravel*3,water*33'
warm='bedrock,stone*90,sand*3,water*33'
pits='/ 40..46 70..90 : bedrock,stone*86,gravel*3,water*37 / 47..60 82..83 : bedrock,stone*80,gravel*3,water*43'
ruin() {
    place "ruin_$1" "minecraft:ocean_ruin_$2" "$3" "$4" "minecraft:${2}_ocean"
}
for seed in 1 2 4 7 9 10; do
    ruin "cold_$seed" cold "$seed" "$cold"
    ruin "warm_$seed" warm "$seed" "$warm"
done
for seed in 1 2 4; do
    ruin "cold_pits_$seed" cold "$seed" "$cold $pits"
    ruin "cold_shallow_$seed" cold "$seed" 'bedrock,stone*90,gravel*3,water*2'
    ruin "warm_shallow_$seed" warm "$seed" 'bedrock,stone*90,sand*3,water*4'
done
for seed in 3 5 13 15; do
    ruin "cold_large_$seed" cold "$seed" "$cold"
    ruin "warm_large_$seed" warm "$seed" "$warm"
done
ruin warm_large_8 warm 8 "$warm"
ruin cold_large_pits_3 cold 3 "$cold $pits"
# Sea plants a neighbouring chunk left where the ruin goes: tall seagrass,
# then seagrass and kelp.
for seed in 1 2 4 7; do
    ruin "warm_weeds_$seed" warm "$seed" 'bedrock,stone*90,sand*3,tall_seagrass[half=lower],tall_seagrass[half=upper],water*31'
    ruin "cold_weeds_$seed" cold "$seed" "bedrock,stone*90,gravel*3,seagrass,water*32 / 50..70 70..120 : bedrock,stone*90,gravel*3,kelp_plant*3,kelp,water*29"
done
wait
