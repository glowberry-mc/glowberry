"""Sources around a fork, moving supports and reconverging paths."""

import sys
from itertools import count

heights = count(8, 8)


def plot(name, ticks=16, fork=True):
    print("case", name, next(heights), ticks, -3, 4)
    print("0 0 -1 0 15 -1 15 stone")
    if fork:
        print("0 place 7 0 7 9 0 7 redstone_wire")
        print("0 place 10 0 5 10 0 9 redstone_wire")


for switch in ["lever", "stone_button"]:
    for face in ["wall", "ceiling", "floor"]:
        plot(switch + "_" + face, 25)
        if face == "wall":
            print("0 5 0 7 stone")
        if face == "ceiling":
            print("0 6 1 7 stone")
        print(f"0 6 0 7 {switch}[face={face},facing=east]")
        print("2 use 6 0 7")
        if switch == "lever":
            print("6 use 6 0 7")

plot("standing_torch")
print("0 6 0 7 redstone_torch")
print("0 6 -2 7 lever[face=ceiling]")
print("2 use 6 -2 7")
print("8 use 6 -2 7")

for plate in ["oak_pressure_plate", "light_weighted_pressure_plate"]:
    plot(plate, 32)
    print("0 6 0 7", plate)
    print('2 summon item 6.5 0.5 7.5 {Item:{id:"minecraft:stone",count:1}}')
    print("6 kill")

plot("hook")
print("0 6 0 4 stone")
print("0 6 0 10 stone")
print("0 6 0 5 tripwire_hook[facing=south]")
print("0 6 0 9 tripwire_hook[facing=north]")
print("0 place 6 0 6 6 0 8 tripwire")
print("0 place 7 0 5 7 0 6 redstone_wire")
print("2 6 0 7 air")

for facing in ["up", "east"]:
    plot("rod_" + facing)
    print("0 5 0 7 stone")
    print(f"0 6 0 7 waxed_lightning_rod[facing={facing}]")
    print("2 summon lightning_bolt 6.5 1 7.5 {visual:1b}")
    print("3 kill")

plot("pages")
print("0 6 0 7 lectern[facing=east]")
print("1 book 6 0 7 4")
print("5 button 6 0 7 2")

plot("bullseye", 28)
print("0 6 0 7 target")
print("2 summon arrow 6.5 3.0 7.5 {Motion:[0.0d,-1.0d,0.0d]}")

plot("trapped")
print("0 6 0 7 trapped_chest[facing=east]")
print("1 open 6 0 7 0")
print("4 close 6 0 7 0")

for count_blocks in [1, 3]:
    for end in ["air", "poppy"]:
        plot(f"push_{count_blocks}_{end}", fork=False)
        print("0 4 -1 7 10 -1 7 white_glazed_terracotta")
        print("0 4 0 7 sticky_piston[facing=east]")
        print("0 5 0 7", 4 + count_blocks, "0 7 slime_block")
        print("0", 5 + count_blocks, "0 7", end)
        print("2 3 0 7 redstone_block")
        print("9 3 0 7 air")

for support in ["tnt", "iron_trapdoor[half=top]"]:
    for trigger in ["source"] + (["bridge"] if support.split("[")[0] in sys.argv else []):
        plot(support.split("[")[0] + "_" + trigger, fork=False)
        print("0 7 -1 7", support)
        print("0 place 4 0 7 10 0 7 redstone_wire")
        if trigger == "bridge":
            print("0 5 0 7 air")
            print("0 3 0 7 redstone_block")
            print("2 place 5 0 7 redstone_wire")
        else:
            print("2 3 0 7 redstone_block")

for shape in ["sheet", "ring"]:
    plot(shape, fork=False)
    if shape == "sheet":
        print("0 place 3 0 3 12 0 12 redstone_wire")
    else:
        for side in [4, 10]:
            print("0 place", side, "0 4", side, "0 10 redstone_wire")
            print("0 place 4 0", side, "10 0", side, "redstone_wire")
        print("0 place 2 0 7 4 0 7 redstone_wire")
        print("0 place 10 0 7 13 0 7 redstone_wire")
    for t, x, z, state in [(1, 7, 4, "redstone_block"), (3, 7, 4, "air"),
                           (5, 4, 7, "redstone_block"), (7, 10, 7, "redstone_block"),
                           (9, 4, 7, "air"), (11, 10, 7, "air")]:
        print(t, x, 1, z, state)

plot("sun", 45)
print("0 6 0 7 daylight_detector")
print("1 time 6000")
print("24 time 18000")

plot("detector", 28)
print("0 6 0 7 detector_rail")
print("2 summon minecart 6.5 0 7.5")
print("6 kill")

plot("disc")
print("0 6 0 7 jukebox[has_record=true]")
print('0 data 6 0 7 {id:"minecraft:jukebox",RecordItem:{id:"minecraft:music_disc_cat",count:1},ticks_since_song_started:3712L}')

# Leave the sensors far enough away from the other circuits.
next(heights)
next(heights)
for sensor in ["sculk_sensor", "calibrated_sculk_sensor"]:
    plot(sensor, 48)
    print("0 6 0 7", sensor)
    print("2 emit 5 0 7 block_attach")

plot("dot_bare", fork=False)
print("0 place 7 0 7 redstone_wire")
print("2 use 7 0 7")
print("4 use 7 0 7")

plot("dot_surrounded", fork=False)
for x, z in [(6, 7), (7, 6), (8, 7), (7, 8)]:
    print("0", x, 0, z, "stone")
print("0 place 7 0 7 redstone_wire")
print("2 use 7 0 7")
print("4 use 7 0 7")

for track in ["east_west", "ascending_east"]:
    plot("detector_" + track, 28, fork=False)
    print("0 5 0 7 rail[shape=east_west]")
    y = int(track == "ascending_east")
    if y:
        print("0 7 0 7 stone")
    print("0 7", y, "7 rail[shape=east_west]")
    print("0 6 0 7 detector_rail[shape=" + track + "]")
    print("0 place 6 0 8 6 0 10 redstone_wire")
    print("0 place 5 0 11 7 0 11 redstone_wire")
    print("2 summon minecart 6.5 0 7.5")
    print("6 kill")
