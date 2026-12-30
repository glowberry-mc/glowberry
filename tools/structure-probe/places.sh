#!/usr/bin/env bash
# Usage: places.sh <directory> [prefix]. Writes the `place` dumps that
# `cargo test -p glowberry-structures` replays into <directory>/place, or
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

# place <name> <structure> <seed> <terrain> <biome>, in chunk 3,5 unless
# PROBE_CHUNK names another.
failed=0
place() {
    case "$1" in "$only"*) ;; *) return ;; esac
    while [ "$(jobs -rp | wc -l)" -ge 4 ]; do wait -n || failed=1; done
    (
        PROBE_BIOME="$5" GLOWBERRY_PROBE_WORK="${GLOWBERRY_PROBE_WORK:-/tmp/structure-probe}/$1" "$here/run.sh" place "$2" "$3" ${PROBE_CHUNK:-3 5} "$4" all 2>/dev/null \
            | sed 's/^\[[^]]*\] \[[^]]*\]: \[STDOUT\]: //' \
            | grep -E '^(run|dimension|tag|nbt|chunk|tag after|nbt after|final|block entity|start) ' > "$out/$1.txt" \
            || { echo "$1: nothing dumped" >&2; exit 1; }
    ) &
}

# End cities with several ship orientations, including a peaceful crew.
for spec in '6 0 0 normal' '18 0 0 peaceful' '7 1 -1 normal' '32 2 1 normal' '15 -2 2 normal'; do
    read -r seed x z difficulty <<< "$spec"
    PROBE_CHUNK="$x $z" PROBE_DIMENSION=the_end PROBE_DIFFICULTY="$difficulty" \
        place "end_$seed" minecraft:end_city "$seed" 'end_stone*65' minecraft:end_highlands
done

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
# Ruined portals: the template's first block is at 48,80 before it is
# flipped and turned, and one chunk places the whole of it. Every variant on
# flat ground (standard seeds 33 and 37 are giants), then hills with a pond,
# a pit, a pillar and a lava pool, strips of caves holding air, water and
# lava for the buried ones, an uneven sea floor, a swamp, tall ground for the
# ones in mountains, and surface blocks netherrack may and may not replace.
land='bedrock,stone*126,dirt*2,grass_block'
hills="$land / 40..52 70..84 : bedrock,stone*129,dirt*2,grass_block / 53..70 85..100 : bedrock,stone*123,dirt*2,grass_block / 50..53 82..86 : bedrock,stone*124,dirt,water*3 / 44..45 86..88 : bedrock,stone*100 / 58..59 78..79 : bedrock,stone*140 / 55..56 81..82 : bedrock,stone*120,lava*9"
layers() {
    local out="" i
    for i in 1 2 3 4 5 6 7; do out="$out$1,"; done
    echo "$out"
}
caves="$land / 40..46 60..100 : bedrock,stone*8,$(layers 'stone*3,air*2,stone*3,water*2,stone*3,lava*2')stone*13,dirt*2,grass_block / 53..58 60..100 : bedrock,stone*12,$(layers 'air*2,stone*3,lava*2,stone*3,water*2,stone*3')stone*9,dirt*2,grass_block"
seabed='bedrock,stone*90,gravel*3,water*30'
reefs="$seabed / 40..50 70..84 : bedrock,stone*95,gravel*3,water*25 / 53..70 85..100 : bedrock,stone*86,gravel*3,water*34 / 55..56 81..82 : bedrock,stone*80,lava*9,water*34 / 44..45 86..88 : bedrock,stone*60,air*5,stone*28,water*30"
marsh='bedrock,stone*122,dirt*3,water*2 / 40..52 70..84 : bedrock,stone*126,dirt*2,grass_block / 53..70 85..100 : bedrock,stone*119,dirt*3,water*5'
peaks='bedrock,stone*200,dirt*2,grass_block'
crags="$peaks / 40..52 70..84 : bedrock,stone*150,air*6,stone*20,water*3,stone*24 / 53..70 85..100 : bedrock,stone*140,lava*4,stone*30,air*3,stone*26"
under='bedrock,stone*126,dirt*2'
kept="$land / 36..41 60..100 : $under,crying_obsidian / 42..43 60..100 : $under,chest / 44..45 60..100 : $under,iron_bars / 46..47 60..100 : $under,bedrock / 57..58 60..100 : $under,spawner / 59..60 60..100 : $under,grass_block,short_grass / 61..62 60..100 : $under,grass_block,snow / 63..64 60..100 : $under,oak_leaves / 65..70 60..100 : $under,reinforced_deepslate / 48..56 88..89 : $under,end_portal_frame / 48..56 90..91 : $under,vault / 48..56 92..93 : $under,trial_spawner / 48..56 94..96 : $under,ice / 48..56 76..77 : $under,packed_ice / 48..56 74..75 : $under,sand / 48..56 72..73 : $under,oak_log"
# portal <name> <variant, or std> <seed> <terrain> <biome>
portal() {
    local structure=minecraft:ruined_portal
    [ "$2" = std ] || structure="minecraft:ruined_portal_$2"
    place "portal_$1" "$structure" "$3" "$4" "minecraft:$5"
}
for seed in 1 2 3 4 5 6 7 8 9 10 33 37; do
    portal "flat_$seed" std "$seed" "$land" plains
done
for seed in 1 2 3 4 5 6; do
    portal "jungle_$seed" jungle "$seed" "$land" jungle
    portal "swamp_$seed" swamp "$seed" "$land" swamp
    portal "peak_$seed" mountain "$seed" "$peaks" stony_peaks
    portal "crag_$seed" mountain "$seed" "$crags" stony_peaks
done
for seed in 1 2 3 4; do
    portal "hills_$seed" std "$seed" "$hills" plains
    portal "caves_$seed" std "$seed" "$caves" plains
    portal "snow_hills_$seed" std "$seed" "$hills" snowy_plains
    portal "snow_caves_$seed" std "$seed" "$caves" snowy_plains
    portal "jungle_hills_$seed" jungle "$seed" "$hills" jungle
    portal "desert_$seed" desert "$seed" 'bedrock,stone*120,sand*8' desert
    portal "desert_hills_$seed" desert "$seed" "$hills" desert
    portal "sea_$seed" ocean "$seed" "$seabed" ocean
    portal "reefs_$seed" ocean "$seed" "$reefs" ocean
    portal "frozen_$seed" ocean "$seed" "$reefs" frozen_ocean
    portal "marsh_$seed" swamp "$seed" "$marsh" swamp
done
for seed in 5 6 7 8 9 10; do
    portal "hills_$seed" std "$seed" "$hills" plains
    portal "caves_$seed" std "$seed" "$caves" plains
done
portal kept_6 std 6 "$kept" plains
portal kept_10 std 10 "$kept" plains
portal jungle_kept_1 jungle 1 "$kept" jungle
# Leaves, vines and grass a tree or a patch from the next chunk left in the
# portal's box before its vines are hung.
canopy="$land / 49..52 78..81 : $under,grass_block,air*5,oak_leaves*2 / 54..55 85..90 : $under,grass_block,air*4,oak_leaves*3 / 50..50 82..82 : $under,grass_block,air*2,vine*3 / 51..52 84..84 : $under,grass_block,short_grass"
portal canopy_swamp_1 swamp 1 "$canopy" swamp
portal canopy_swamp_2 swamp 2 "$canopy" swamp
portal canopy_jungle_1 jungle 1 "$canopy" jungle
plants="$land / 43..47 81..86 : $under,grass_block,tall_grass[half=lower],tall_grass[half=upper] / 49..53 81..86 : $under,grass_block,short_grass"
portal plants std 1 "$plants" plains
# The desert portal of seed 3 has four walls above the sand, at 56 65 81,
# 53 66 81, 53 66 87 and 53 68 87, with obsidian south of the second and
# north of the last two. Each set stands blocks beside and over them, to
# show which a wall joins, how high and whether it keeps its post.
sand='bedrock,stone*120,sand*8'
# beside <x> <z> <layers from y 65 up>
beside() {
    echo " / $1..$1 $2..$2 : $sand,$3"
}
walls() {
    local name="$1" terrain="$sand"
    shift
    while [ "$#" -gt 0 ]; do
        terrain="$terrain$(beside "$1" "$2" "$3")"
        shift 3
    done
    portal "walls_$name" desert 3 "$terrain" desert
}
walls buried 55 81 sand 57 81 sand 56 80 sand 56 82 sand 56 81 air,sand \
    52 81 air,sand 54 81 air,sand 53 80 air,sand 53 81 air,air,sand \
    52 87 air,stone,air,stone 54 87 air,stone,air,stone 53 88 air,stone,air,stone
walls straight 56 80 sand 56 82 sand 53 80 air,sand \
    52 87 air,stone 54 87 air,stone 53 88 air,air,air,stone
walls crossed 55 81 sand 57 81 sand 56 80 sand 56 82 sand \
    52 81 air,sand 54 81 air,sand \
    52 87 'air,stone_brick_wall,air,oak_fence_gate' 54 87 'air,iron_bars,air,oak_fence_gate[facing=east]' \
    53 88 air,glass_pane,air,oak_fence
walls posts 56 80 sand 56 82 sand 56 81 air,stone_brick_wall \
    53 80 air,sand 53 81 air,air,torch \
    52 87 air,oak_leaves,air,smooth_stone_slab 54 87 air,glass,air,stone_brick_stairs \
    53 88 air,pumpkin,air,stone_brick_stairs
walls slabs 56 80 sand 56 82 sand 56 81 air,smooth_stone_slab \
    53 80 air,sand 53 81 'air,air,smooth_stone_slab[type=top]' \
    52 87 air,sand 54 87 air,sand
walls steps 56 80 sand 56 82 sand 56 81 'air,stone_brick_stairs[half=top]' \
    53 80 air,sand 53 81 air,air,iron_bars \
    53 88 air,sand 52 87 air,air,air,sand
walls fences 55 81 sand 57 81 sand 56 81 air,oak_fence \
    53 80 air,sand 53 81 'air,air,stone_brick_stairs[facing=south]' \
    52 87 'air,stone_brick_stairs[facing=east]' 54 87 'air,stone_brick_stairs[facing=east]'
walls corner 56 80 sand 57 81 sand \
    53 80 air,sand 53 81 air,air,glass \
    53 88 'air,oak_fence_gate[facing=east],air,oak_fence_gate'
walls fork 56 80 sand 56 82 sand 57 81 sand 56 81 'air,stone_brick_stairs[facing=south]' \
    52 81 air,sand 53 81 air,air,sand
place village_plains_flat minecraft:village_plains 1 "$flat" minecraft:plains
place village_plains_stepped minecraft:village_plains 2 \
    "$flat / 40..45 70..90 : bedrock,stone*134,dirt*2,grass_block / 60..70 50..100 : bedrock,stone*122,dirt*2,grass_block" minecraft:plains
place village_plains_zombie minecraft:village_plains 15 "$flat" minecraft:plains
place village_desert_flat minecraft:village_desert 1 "$desert" minecraft:desert
place village_savanna_flat minecraft:village_savanna 1 "$flat" minecraft:savanna
place village_snowy_flat minecraft:village_snowy 1 "$flat" minecraft:snowy_plains
place village_taiga_flat minecraft:village_taiga 1 "$flat" minecraft:taiga

for seed in 1 2 3 4; do
    place "outpost_$seed" minecraft:pillager_outpost "$seed" \
        "$flat / 50..80 40..140 : bedrock,stone*128,dirt*2,grass_block" minecraft:plains
done
place trail_ruins_flat minecraft:trail_ruins 1 "$flat" minecraft:taiga
for seed in 2 3 4; do
    place "trail_ruins_stepped_$seed" minecraft:trail_ruins "$seed" \
        "$flat / 40..80 60..100 : bedrock,stone*128,dirt*2,grass_block" minecraft:old_growth_birch_forest
done
place ancient_city_dry minecraft:ancient_city 1 \
    'bedrock,deepslate*33,stone*93,dirt*2,grass_block' minecraft:deep_dark
place ancient_city_cavern minecraft:ancient_city 2 \
    'bedrock,deepslate*20,air*16,deepslate*6,stone*83,dirt*2,grass_block / 25..40 40..90 : bedrock,deepslate*14,water*23,stone*90,dirt*2,grass_block' minecraft:deep_dark
place ancient_city_sculk minecraft:ancient_city 1 \
    'bedrock,deepslate*12,air*40,stone*76,dirt*2,grass_block' minecraft:deep_dark
place trial_chambers_flat minecraft:trial_chambers 1 \
    'bedrock,deepslate*33,stone*93,dirt*2,grass_block' minecraft:plains
place trial_chambers_wet minecraft:trial_chambers 8 \
    'bedrock,deepslate*26,water*19,stone*82,dirt*2,grass_block / 40..60 50..100 : bedrock,deepslate*4,bedrock*28,water*14,stone*81,dirt*2,grass_block' minecraft:plains
place stronghold_flat minecraft:stronghold 1 'bedrock,stone*126,dirt*2,grass_block' minecraft:plains
place stronghold_stepped minecraft:stronghold 2 \
    'bedrock,stone*86 / 40..100 80..120 : bedrock,deepslate*70,water*23' minecraft:plains
place stronghold_air minecraft:stronghold 3 bedrock minecraft:plains
place stronghold_retry minecraft:stronghold 18 'bedrock,stone*126,dirt*2,grass_block' minecraft:plains
place mine_flat minecraft:mineshaft 1 'bedrock,stone*126,dirt*2,grass_block' minecraft:plains
place mine_surface minecraft:mineshaft 1 'bedrock,stone*86' minecraft:plains
place mine_wet minecraft:mineshaft 1 \
    'bedrock,stone*126 / 54..58 77..81 : bedrock,stone*73,air*13,stone*60 / 54..58 62..67 : bedrock,stone*50,air*36,stone*60 / 40..46 83..90 : bedrock,stone*65,water*25' minecraft:plains
place mine_mesa minecraft:mineshaft_mesa 1 \
    'bedrock,stone*155,dirt*3,grass_block / 54..58 77..81 : bedrock,stone*91,air*15,stone*63' minecraft:badlands
monument_water='bedrock,stone*95,water*31'
for seed in 1 2 3 4 5 6; do
    place "monument_basin_$seed" minecraft:monument "$seed" "$monument_water" minecraft:deep_ocean
done
for seed in 31 34 52 62; do
    place "monument_rooms_$seed" minecraft:monument "$seed" "$monument_water" minecraft:deep_ocean
done
place monument_frozen minecraft:monument 8 \
    "$monument_water / 18..28 63..81 : bedrock,stone*82,water*43,ice / 58..80 80..100 : bedrock,stone*117,water*9,packed_ice / 28..32 83..90 : bedrock,stone*127,blue_ice" minecraft:deep_frozen_ocean
PROBE_DIFFICULTY=peaceful place monument_peaceful minecraft:monument 1 "$monument_water" minecraft:deep_ocean
place mansion_flat minecraft:mansion 1 "$flat" minecraft:dark_forest
place mansion_stepped minecraft:mansion 2 \
    "bedrock,stone*120,dirt*2,grass_block / 48..62 80..94 : $flat / 0..20 50..100 : bedrock,stone*118,water*6" minecraft:dark_forest
place mansion_mirrors minecraft:mansion 5 "$flat" minecraft:dark_forest
PROBE_BRIGHTNESS=15 place mansion_mushrooms minecraft:mansion 6 "$flat" minecraft:dark_forest
PROBE_DIFFICULTY=peaceful place mansion_peaceful minecraft:mansion 3 "$flat" minecraft:dark_forest

for biome in bamboo_jungle birch_forest cherry_grove dappled_forest flower_forest forest meadow \
    old_growth_birch_forest old_growth_pine_taiga old_growth_spruce_taiga pale_garden savanna \
    snowy_taiga sparse_jungle swamp taiga windswept_forest wooded_badlands; do
    place "camp_$biome" "minecraft:abandoned_camp_$biome" 1 "$hilly" "minecraft:$biome"
done

# The Nether, whose layers start at y 0: a cavern between a floor and a
# roof, or a lava sea under one.
nether() { PROBE_DIMENSION=the_nether place "$@"; }
cavern='bedrock,netherrack*40,air*20,netherrack*60'
low_cavern='bedrock,netherrack*39,air*21,netherrack*60'
for seed in 1 2; do
    nether "fossil_flat_$seed" minecraft:nether_fossil "$seed" "$cavern" minecraft:soul_sand_valley
done
# A fossil on a raised column, with its dried ghast in the next chunk.
PROBE_CHUNK='0 0' nether fossil_bone_24 minecraft:nether_fossil 24 "$low_cavern / 11..11 10..10 : $cavern" minecraft:soul_sand_valley
PROBE_CHUNK='0 0' nether fossil_ghast_12 minecraft:nether_fossil 12 "$low_cavern / 11..11 0..0 : $cavern" minecraft:soul_sand_valley
PROBE_CHUNK='0 0' nether fossil_ghast_13 minecraft:nether_fossil 13 "$low_cavern / 11..11 5..5 : $cavern" minecraft:soul_sand_valley
portal_floor='bedrock,netherrack*60,air*40,netherrack*27'
for seed in 1 2 3 4 5 6 7 8; do
    nether "nportal_floor_$seed" minecraft:ruined_portal_nether "$seed" "$portal_floor" minecraft:nether_wastes
done
for seed in 1 4 6 9 11; do
    nether "nportal_sea_$seed" minecraft:ruined_portal_nether "$seed" \
        'bedrock,netherrack*10,lava*21,air*60,netherrack*36' minecraft:nether_wastes
    PROBE_CHUNK='0 0' nether "nportal_steps_$seed" minecraft:ruined_portal_nether "$seed" \
        "$portal_floor / 0..5 0..40 : bedrock,netherrack*64,air*36,netherrack*27 / 6..40 6..9 : bedrock,netherrack*57,air*43,netherrack*27" minecraft:crimson_forest
done
# Fortresses over a low floor, a void, a lava sea, and ground that rises
# through their bridges on one side.
for seed in 1 2 3; do
    nether "fortress_floor_$seed" minecraft:fortress "$seed" 'bedrock,netherrack*30' minecraft:nether_wastes
done
nether fortress_void_4 minecraft:fortress 4 bedrock minecraft:nether_wastes
nether fortress_sea_5 minecraft:fortress 5 'bedrock,netherrack*10,lava*21' minecraft:nether_wastes
nether fortress_hill_6 minecraft:fortress 6 \
    'bedrock,netherrack*30 / 48..200 60..140 : bedrock,netherrack*58 / -100..40 0..79 : bedrock,netherrack*20,lava*11' minecraft:soul_sand_valley
# Bastions: a hoglin stable, a treasure room, housing units and a bridge,
# then one in a lava sea, one buried in netherrack and two on peaceful,
# which keeps their piglins but not their hoglins or brutes.
for seed in 1 2 3 4; do
    nether "bastion_floor_$seed" minecraft:bastion_remnant "$seed" 'bedrock,netherrack*30' minecraft:nether_wastes
done
nether bastion_sea_5 minecraft:bastion_remnant 5 'bedrock,netherrack*10,lava*21' minecraft:nether_wastes
nether bastion_buried_6 minecraft:bastion_remnant 6 'bedrock,netherrack*100' minecraft:crimson_forest
for seed in 1 7; do
    PROBE_DIFFICULTY=peaceful nether "bastion_peaceful_$seed" minecraft:bastion_remnant "$seed" 'bedrock,netherrack*30' minecraft:nether_wastes
done
while :; do
    rc=0
    wait -n || rc=$?
    [ "$rc" -eq 127 ] && break
    [ "$rc" -eq 0 ] || failed=1
done
exit "$failed"
