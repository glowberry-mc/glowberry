"""Compare working survival farms on fresh flat worlds with a player nearby."""
import argparse
import io
import json
import os
from pathlib import Path
from statistics import mean
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "admin-probe"))
from locations import flatten, text, waiting
from tick import Probe
from tick_end import string

MEMORY = 'data get entity @e[type=villager,limit=1] Brain.memories."minecraft:golem_detected_recently".ttl'


def step(p, ticks):
    start = p.clock()
    p.do(f"tick step {ticks}")
    # Let the client drain packets without issuing a burst of clock queries.
    p.idle(ticks / 20)
    while (elapsed := p.clock() - start) < ticks:
        p.idle(0.1)
    assert elapsed == ticks


def advance(p, ticks):
    start = p.clock()
    # Vanilla can tick once more when a frozen world starts sprinting.
    p.client.send("chat_command", string(f"tick sprint {ticks - 1}"))
    p.client.until("system_chat", b"commands.tick.sprint.report")
    if p.clock() == start + ticks - 1:
        step(p, 1)
    assert p.clock() == start + ticks


def sensor(p):
    for line in ("fill -1 19 -1 1 22 1 stone hollow", "fill 3 19 -1 6 19 1 glass",
                 "summon villager 0.5 20 0.5", "summon iron_golem 5 20 0.5 {NoAI:1b}"):
        p.do(line)
    advance(p, 400)
    first = p.number(MEMORY)
    step(p, 200)
    second = p.number(MEMORY)
    p.do("tp @e[type=iron_golem] 40 20 0")
    advance(p, 800)
    expired = p.number(MEMORY)
    print("Golem memory after sprint, step and removal", first, second, expired, flush=True)
    assert 401 <= first <= 600 and first == second and expired == 0


def clear(p):
    p.do("kill @e[type=!player]")
    advance(p, 25)
    p.do("kill @e[type=item]")
    p.do("fill -7 17 -5 7 29 6 air")
    p.do("kill @e[type=item]")
    p.do("time set midnight")
    p.do("scoreboard players set spawned farm 0")
    p.do("scoreboard players set iron farm 0")


def breeder(p):
    p.do("time set 1000")
    p.do("fill -4 19 -3 4 24 4 glass hollow")
    for x in (-2, 0, 2):
        p.do(f"setblock {x} 20 1 red_bed[part=foot,facing=south]")
        p.do(f"setblock {x} 20 2 red_bed[part=head,facing=south]")
    for x in (-1, 1):
        p.do(f'summon villager {x + 0.5} 20 -0.5 ' +
             '{Inventory:[{id:"minecraft:bread",count:6}]}')
    advance(p, 6000)
    return dict(births=p.number("execute if entity @e[type=villager]") - 2,
                beds=sum(p.number(f"execute if block {x} 20 2 red_bed[part=head]") for x in (-2, 0, 2)))


def hall(p):
    p.do("time set 2000")
    p.do("fill -4 19 -1 4 22 1 glass")
    for x in (-3, 0, 3):
        p.do(f"fill {x} 20 0 {x} 21 0 air")
        p.do(f"setblock {x} 20 1 composter")
        p.do(f"setblock {x} 17 0 hopper")
        p.do(f"setblock {x} 18 0 rail")
        p.do(f"summon hopper_minecart {x + 0.5} 18 0.5")
        p.do(f"setblock {x} 19 0 farmland[moisture=7]")
        p.do(f"setblock {x} 20 0 wheat[age=7]")
        p.do(f'summon villager {x + 0.5} 20 0.5 ' +
             '{CanPickUpLoot:1b,VillagerData:{profession:"minecraft:farmer",level:2,type:"minecraft:plains"},Xp:10,'
             'Inventory:[{id:"minecraft:wheat_seeds",count:10}],'
             'Offers:{Recipes:[{buy:{id:"minecraft:wheat",count:20},sell:{id:"minecraft:emerald"},uses:4,maxUses:4}]}}')
    advance(p, 6000)
    return dict(traders=p.number("execute if entity @e[type=villager,nbt={Offers:{Recipes:[{buy:{id:'minecraft:wheat'}}]}}]"),
                sold_out=p.number("execute if entity @e[type=villager,nbt={Offers:{Recipes:[{uses:4}]}}]"),
                wheat=sum(p.number(f"execute if items block {x} 17 0 container.* wheat") for x in (-3, 0, 3)),
                planted=sum(p.number(f"execute if block {x} 20 0 wheat[age=0]") for x in (-3, 0, 3)),
                carts=p.number("execute if entity @e[type=hopper_minecart]"))


def platform(p):
    for line in ("fill -5 19 -4 5 23 3 glass hollow", "fill -4 20 -3 4 22 2 air",
                 "fill -5 20 -4 -3 22 3 glass", "fill 3 20 -4 5 22 3 glass",
                 "fill -7 25 -5 7 29 6 glass hollow", "fill -5 25 -3 5 25 2 stone",
                 "fill -7 22 3 7 25 6 glass", "fill -6 22 4 6 25 5 air",
                 "fill -6 22 4 6 22 5 hopper",
                 "fill -6 23 4 6 23 4 crimson_wall_sign[facing=south]",
                 "fill -6 23 5 6 23 5 crimson_wall_sign[facing=north]",
                 "fill -6 25 4 6 25 4 crimson_wall_sign[facing=south]",
                 "fill -6 25 5 6 25 5 crimson_wall_sign[facing=north]",
                 "fill -6 24 4 6 24 5 lava", "fill -6 26 -4 6 26 -4 water"):
        p.do(line)


def iron(p):
    platform(p)
    for x in (-1, 0, 1):
        p.do(f"setblock {x} 20 1 red_bed[part=foot,facing=south]")
        p.do(f"setblock {x} 20 2 red_bed[part=head,facing=south]")
        p.do(f"summon villager {x + 0.5} 20 0.5")
    advance(p, 600)
    p.do('summon zombie 0.5 20 -2.5 {NoAI:1b,PersistenceRequired:1b}')
    advance(p, 12000)
    p.do("function farm:items")
    spawned = p.number("scoreboard players get spawned farm")
    live = p.number("execute if entity @e[type=iron_golem]")
    return dict(spawned=spawned, killed=spawned - live, iron=p.number("scoreboard players get iron farm"),
                villagers=p.number("execute if entity @e[type=villager]"),
                water=p.number("execute if block 0 26 -4 water[level=0]"),
                lava=p.number("execute if block 0 24 4 lava[level=0]"),
                hopper=p.number("execute if block 0 22 4 hopper[enabled=true]"))


# The tick function counts each new arrival once. The enclosed pit has no exit.
PACK = {"farm": {
    "#minecraft:tick": ["farm:count"],
    "farm:count": (
        "execute as @e[type=iron_golem,tag=!counted] run scoreboard players add spawned farm 1\n"
        "tag @e[type=iron_golem,tag=!counted] add counted"
    ),
    "farm:items": "\n".join(
        f"execute store result score stack farm if items block {x} 22 {z} container.* iron_ingot\n"
        "scoreboard players operation iron farm += stack farm"
        for x in range(-6, 7) for z in (4, 5)
    ),
}}


def flow(p, run):
    clear(p)
    platform(p)
    advance(p, 300)
    p.do("summon zombie 0.5 20 -2.5 {NoAI:1b,PersistenceRequired:1b}")
    p.do("summon iron_golem 0.5 26 -2.5")
    run(p, 100)
    return p.number("data get entity @e[type=iron_golem,limit=1] Pos[2] 100")


def pickup(p):
    kinds = ("villager", "wandering_trader", "piglin", "piglin_brute", "dolphin", "sulfur_cube",
             "allay", "fox", "panda", "zombie", "skeleton", "drowned", "husk", "zombie_villager",
             "zombified_piglin", "witch", "vex")
    flags = {}
    for kind in kinds:
        flags[kind] = []
        for i, nbt in enumerate(("", "{}", "{CanPickUpLoot:0b}", "{CanPickUpLoot:1b}")):
            p.do(f"summon {kind} {i*3} 20 0 {nbt}".rstrip())
            target = f"@e[type={kind},x={i*3},y=20,z=0,distance=..1,limit=1]"
            flags[kind].append(p.number(f"data get entity {target} CanPickUpLoot"))
        p.idle(0.4)
    clear(p)
    assert breeder(p)["births"] == 1
    flags["family"] = p.number("execute if entity @e[type=villager,nbt={CanPickUpLoot:1b}]")
    clear(p)
    p.do("fill -7 19 -4 7 19 4 stone")
    # Template lookup can finish after the next command on the game thread.
    p.flush()
    p.client.send("chat_command", string("place template minecraft:village/plains/villagers/unemployed 0 20 0"))
    p.client.until("system_chat", b"commands.place.template.")
    flags["template"] = p.number("data get entity @e[type=villager,limit=1] CanPickUpLoot")
    return flags


KINDS = ("zombie", "skeleton", "creeper", "spider", "witch", "zombie_villager")


def grinder_pack():
    counter = []
    for kind in KINDS:
        counter.extend([f"execute as @e[type={kind},tag=!seen] run scoreboard players add {kind} farm 1",
                        f"tag @e[type={kind},tag=!seen] add seen"])
    items = []
    for x in range(8):
        for z in (8, 9):
            items.extend([f"execute store result score stack farm if items block {x} 110 {z} container.* *",
                          "scoreboard players operation drops farm += stack farm"])
    return {"farm": {"#minecraft:tick": ["farm:count"], "farm:count": "\n".join(counter),
                    "farm:items": "\n".join(items)}}


def grinder(p, mode):
    p.do("gamerule spawn_mobs false")
    p.do("tp @s 3 111 -2")
    p.do("kill @e[type=!player]")
    advance(p, 25)
    for line in ("fill -1 109 -1 8 141 10 air", "fill -1 109 7 8 135 10 tinted_glass hollow",
                 "fill 0 110 8 7 110 9 hopper", "fill -1 135 -1 8 140 10 tinted_glass hollow",
                 "fill 0 135 0 7 135 7 stone", "fill 0 134 8 7 135 9 air",
                 "fill 0 135 8 7 135 8 crimson_wall_sign[facing=south]",
                 "fill 0 135 9 7 135 9 crimson_wall_sign[facing=north]",
                 "setblock 3 110 -2 glass", "kill @e[type=item]"):
        p.do(line)
    for key in (*KINDS, "drops"):
        p.do(f"scoreboard players set {key} farm 0")
    if mode == "creeper":
        p.do("fill 0 137 0 7 137 9 oak_trapdoor[half=top]")
        for x in (1, 6):
            p.do(f"summon cat {x}.5 136 0.5 " + "{NoAI:1b,PersistenceRequired:1b}")
    if mode == "spawner":
        p.do("tp @s 3 141 4")
        p.do('setblock 3 138 4 spawner{SpawnData:{entity:{id:"minecraft:zombie"}}}')
        p.do("fill 0 136 0 7 136 0 water")
        advance(p, 4800)
    else:
        p.do("gamerule spawn_mobs true")
        for _ in range(10):
            advance(p, 300)
            p.do("fill 0 136 0 7 136 0 water")
            advance(p, 180)
            p.do("fill 0 136 0 7 136 0 air")
        p.do("gamerule spawn_mobs false")
    p.do("function farm:items")
    spawned = [p.number(f"scoreboard players get {kind} farm") for kind in KINDS]
    alive = p.number("execute if entity @e[tag=seen]")
    return dict(spawned=sum(spawned), creepers=spawned[2], killed=sum(spawned) - alive, items=p.number("scoreboard players get drops farm"),
                hopper=p.number("execute if block 3 110 8 hopper"), water=p.number("execute if block 0 136 0 water"))


def slime(p):
    for line in ("time set noon", "tp @s 40 74 8", "gamerule spawn_mobs false", "kill @e[type=!player]"):
        p.do(line)
    advance(p, 40)
    for line in ("fill 31 30 -1 48 45 16 air", "fill 31 31 -1 48 41 16 glass hollow",
                 "fill 31 41 -1 48 41 16 air", "fill 32 36 0 47 36 15 stone",
                 "fill 38 36 6 41 36 9 air", "fill 38 32 6 41 32 9 hopper",
                 "fill 38 33 6 41 33 9 soul_campfire", "fill 39 36 7 40 36 8 glass",
                 "summon iron_golem 40 37 8 {NoAI:1b,PersistenceRequired:1b}",
                 "scoreboard players set slime farm 0", "scoreboard players set drops farm 0",
                 "kill @e[type=item]", "gamerule spawn_mobs true"):
        p.do(line)
    advance(p, 4800)
    p.do("gamerule spawn_mobs false")
    p.do("function farm:items")
    return dict(spawned=p.number("scoreboard players get slime farm"),
                alive=p.number("execute if entity @e[type=slime,tag=seen]"),
                items=p.number("scoreboard players get drops farm"),
                hopper=p.number("execute if block 38 32 6 hopper"),
                golem=p.number("execute if entity @e[type=iron_golem]"))


def slime_pack():
    items = []
    for x in range(38, 42):
        for z in range(6, 10):
            items.extend([f"execute store result score stack farm if items block {x} 32 {z} container.* slime_ball",
                          "scoreboard players operation drops farm += stack farm"])
    return {"farm": {"#minecraft:tick": ["farm:count"], "farm:count":
                     "execute as @e[type=slime,tag=!seen,x=31,y=30,z=-1,dx=17,dy=15,dz=17] run scoreboard players add slime farm 1\n"
                     "tag @e[type=slime,tag=!seen,x=31,y=30,z=-1,dx=17,dy=15,dz=17] add seen",
                     "farm:items": "\n".join(items)}}


def end_platform(p):
    p.do("execute in minecraft:the_end run tp @s 512 70 1")
    p.idle(2)
    p.do("kill @e[type=enderman]")
    p.do("kill @e[type=endermite]")
    advance(p, 60)
    p.do("fill 503 69 -9 521 120 9 air")
    for line in ("fill 503 115 -9 521 115 9 stone", "fill 511 115 -1 513 115 1 air",
                 "fill 510 69 -2 514 114 2 glass hollow","fill 511 70 -1 513 114 1 air",
                 "fill 511 69 -1 513 69 1 hopper", "setblock 512 119 0 glass",
                 "summon endermite 512.5 120 0.5 {NoAI:1b,PersistenceRequired:1b}",
                 "fill 511 116 -1 513 116 -1 oak_trapdoor[open=true,facing=south]",
                 "fill 511 116 1 513 116 1 oak_trapdoor[open=true,facing=north]",
                 "setblock 511 116 0 oak_trapdoor[open=true,facing=east]",
                 "setblock 513 116 0 oak_trapdoor[open=true,facing=west]",
                 "tp @s 512 70 3", "setblock 512 69 3 glass"):
        p.do(line)
    for counter in ("end", "shaft", "landed"):
        p.do(f"scoreboard players set {counter} farm 0")
    p.do("gamerule spawn_mobs true")
    advance(p, 2400)
    p.do("gamerule spawn_mobs false")
    return dict(spawned=p.number("scoreboard players get end farm"),
                alive=p.number("execute if entity @e[type=enderman]"),
                shaft=p.number("scoreboard players get shaft farm"),
                landed=p.number("scoreboard players get landed farm"),
                pearls=sum(p.number(f"execute if items block {x} 69 {z} container.* ender_pearl")
                           for x in range(511, 514) for z in range(-1, 2)),
                bait=p.number("execute if entity @e[type=endermite]"),
                hopper=p.number("execute if block 512 69 0 hopper"))


def end_pack():
    counter = []
    for key, area in (("end", ""), ("shaft", ",x=511,y=90,z=-1,dx=2,dy=7,dz=2"),
                      ("landed", ",x=511,y=69,z=-1,dx=2,dy=2,dz=2")):
        target = f"@e[type=enderman,tag=!{key}{area}]"
        counter.extend([f"execute in minecraft:the_end as {target} run scoreboard players add {key} farm 1",
                        f"execute in minecraft:the_end run tag {target} add {key}"])
    return {"farm": {"#minecraft:tick": ["farm:count"], "farm:count": "\n".join(counter)}}


CROPS = ("sugar_cane", "bamboo", "cactus", "kelp", "melon", "pumpkin")


def plant_pack():
    setup = ["kill @e[type=!player]", "fill -3 15 -4 26 26 22 air", "time set noon", "fill -2 17 14 16 18 14 glass", "fill -2 17 18 16 18 18 glass"]
    totals = []
    for index, crop in enumerate(CROPS):
        z = index * 4
        setup.extend([f"fill -1 17 {z-1} 16 24 {z+1} glass hollow", f"fill -1 16 {z} 16 16 {z} stone"])
        totals.append(f"scoreboard players set {crop} farm 0")
        for x in range(0, 16, 2):
            setup.extend([f"setblock {x} 16 {z} hopper", f"setblock {x} 17 {z} rail",
                          f"summon hopper_minecart {x+0.5} 17 {z+0.5}",
                          f"setblock {x} 18 {z} dirt"])
            if crop in ("melon", "pumpkin"):
                setup.extend([f"setblock {x} 18 {z} dirt",
                              f"setblock {x+1} 18 {z-1} water", f"setblock {x+1} 18 {z} farmland[moisture=7]",
                              f"setblock {x+1} 19 {z} {crop}_stem[age=7]",
                              f"setblock {x+1} 20 {z} observer[facing=down]",
                              f"setblock {x} 20 {z} piston[facing=down]",
                              f"fill {x} 21 {z} {x+1} 21 {z} redstone_wire"])
            elif crop == "cactus":
                setup.extend([f"fill {x-1} 19 {z-1} {x+1} 19 {z+1} air", f"setblock {x} 18 {z} sand", f"setblock {x} 19 {z} cactus[age=12]",
                              f"setblock {x+1} 20 {z} oak_fence"])
            else:
                if crop == "sugar_cane":
                    setup.append(f"setblock {x+1} 18 {z} water")
                if crop == "kelp":
                    setup.extend([f"fill {x+1} 19 {z} {x+1} 21 {z} glass", f"setblock {x+1} 22 {z} hopper", f"fill {x} 19 {z} {x} 23 {z} water"])
                setup.extend([f"setblock {x} 19 {z} {crop}",
                              f"setblock {x} 20 {z-1} piston[facing=south]",
                              f"setblock {x} 21 {z-1} observer[facing=south]",
                              f"setblock {x} 20 {z-2} stone",
                              f"setblock {x} 21 {z-2} redstone_wire"])
                if crop == "sugar_cane":
                    setup.append(f"setblock {x} 20 {z} sugar_cane[age=12]")
            item = "melon_slice" if crop == "melon" else crop
            pos = f"{x+1} 22 {z}" if crop == "kelp" else f"{x} 16 {z}"
            totals.extend([f"execute store result score stack farm if items block {pos} container.* {item}",
                           f"scoreboard players operation {crop} farm += stack farm"])

    return {"farm": {"farm:plant": "\n".join(setup), "farm:total": "\n".join(totals)}}


def plants(p):
    p.do("function farm:plant")
    p.do("gamerule random_tick_speed 3")
    advance(p, 6000)
    p.do("gamerule random_tick_speed 0")
    advance(p, 100)
    p.do("function farm:total")
    return {crop: dict(items=p.number(f"scoreboard players get {crop} farm"),
                       hopper=p.number(f"execute if block 0 16 {i*4} hopper"),
                       carts=p.number(f"execute if entity @e[type=hopper_minecart,x=0,y=17,z={i*4},dx=15,dy=1,dz=0]"))
            for i, crop in enumerate(CROPS)}


def animal_pack():
    setup = ["kill @e[type=!player]", "fill -4 16 -4 14 24 4 air", "time set noon",
             "fill -1 19 -1 1 22 1 glass hollow", "setblock 0 19 0 hopper",
             "fill 4 19 -1 6 22 1 glass hollow", "setblock 5 19 0 hopper",
             "setblock 5 20 0 smooth_stone_slab[type=bottom]", "setblock 5 21 0 lava",
             "fill 8 19 -2 12 19 2 grass_block", "fill 9 20 -1 11 22 1 glass hollow", "setblock 10 20 0 air",
             "setblock 10 17 0 hopper", "setblock 10 18 0 rail",
             "summon hopper_minecart 10.5 18 0.5",
             "setblock 10 19 -1 observer[facing=south]", "setblock 10 19 -2 stone",
             "setblock 10 20 -2 redstone_wire[north=side,south=side,east=side,west=side]",
             'setblock 10 20 -1 dispenser[facing=south]{Items:[{Slot:0b,id:"minecraft:shears",count:1}]}',
             "summon sheep 10.5 20 0.5 {Color:0b}", "kill @e[type=item]"]
    setup += ["summon cow 0.5 20 0.5"] * 32
    setup += [f"summon chicken 5.5 20.5 0.5 {{Age:{-100-i*80}}}" for i in range(10)]
    return {"farm": {"farm:animals": "\n".join(setup)}}


def animals(p):
    p.do("function farm:animals")
    # Force the first grass change so even a sheep that never grazes tests the circuit.
    p.do("setblock 10 19 0 dirt")
    step(p, 2)
    assert p.number("execute if block 10 19 -1 observer[powered=true]")
    assert p.number("execute if block 10 20 -1 dispenser[triggered=true]")
    step(p, 4)
    assert p.number("execute if entity @e[type=sheep,nbt={Sheared:1b}]")
    p.do("gamerule random_tick_speed 3")
    advance(p, 6000)
    p.do("gamerule random_tick_speed 0")
    wool = p.number("execute if items block 10 17 0 container.* white_wool")
    assert wool > 0, "no wool reached the hopper"
    return dict(cows=p.number("execute if entity @e[type=cow]"),
                beef=p.number("execute if items block 0 19 0 container.* beef"),
                leather=p.number("execute if items block 0 19 0 container.* leather"),
                chickens=p.number("execute if entity @e[type=chicken]"),
                cooked=p.number("execute if items block 5 19 0 container.* cooked_chicken"),
                feathers=p.number("execute if items block 5 19 0 container.* feather"),
                wool=wool,
                grass=p.number("execute if block 10 19 0 grass_block"),
                lava=p.number("execute if block 5 21 0 lava"))


def inventory(item, count, slot=0):
    return f'{{Slot:{slot}b, id:"minecraft:{item}",count:{count}}}'


def machines():
    # A locked filter with 41 matching items and four filler items.
    layout = [
        "fill -5 18 -10 16 29 6 air",
        "fill 0 22 1 0 22 3 stone", "setblock 0 21 2 stone", "setblock 0 21 4 stone",
        "setblock 0 20 3 stone", "setblock 0 21 3 repeater[facing=south]",
        "setblock 0 21 1 redstone_wall_torch[facing=north]",
        "setblock 0 23 1 comparator[facing=north]",
        "fill 0 23 2 0 23 3 redstone_wire", "setblock 0 22 4 redstone_wire",
        "setblock 0 21 0 barrel", "setblock 0 22 0 hopper",
        "setblock 0 23 0 hopper[facing=north]{Items:[" + inventory("iron_ingot", 41) + ", " +
            ", ".join(inventory("stick", 1, i) for i in range(1, 5)) + "]}",
        "setblock 1 24 0 hopper", "setblock 1 23 0 barrel", "setblock 0 24 0 hopper[facing=east]",
        "setblock 3 20 0 barrel", "setblock 3 21 0 hopper", "setblock 3 22 0 rail",
        "setblock 5 20 0 hopper", "setblock 5 21 0 furnace", "setblock 5 22 0 hopper",
        "setblock 6 21 0 hopper[facing=west]",
        "fill 8 20 0 8 22 0 dropper[facing=up]", "setblock 8 23 0 barrel",
        "setblock -3 20 0 blue_shulker_box", "setblock -3 21 0 hopper",
        "setblock 12 20 0 hopper", "setblock 12 21 0 brewing_stand",
        "setblock 13 20 0 redstone_block",
        "fill -2 20 -6 9 22 -4 glass hollow", "fill -1 20 -5 6 20 -5 blue_ice",
        "setblock 7 20 -5 hopper", "setblock 8 21 -5 glass", "setblock -1 21 -5 water",
        "fill 11 19 -6 13 27 -4 glass hollow", "setblock 12 19 -5 soul_sand",
        "fill 12 20 -5 12 26 -5 water",
        "setblock 1 20 5 crafter[orientation=east_up]",
        "setblock 2 20 5 crafter[orientation=east_up]", "setblock 3 20 5 barrel",
        "kill @e[type=item]",
    ]
    start = [
        "summon item 0.5 21.2 -4.5 {Item:{id:'minecraft:coal',count:7},Motion:[0d, 0d, 0d]}",
        "summon item 12.5 20.2 -4.5 {Item:{id:'minecraft:clay_ball',count:1},Motion:[0d, 0d, 0d]}",
        "data merge block 1 20 5 {Items:[" + inventory("iron_nugget", 1, 8) + ", " +
            ", ".join(inventory("iron_nugget", 1, i) for i in range(8)) + "]}",
        "data merge block 2 20 5 {Items:[" + ", ".join(inventory("iron_ingot", 1, i) for i in range(8)) + "]}",
        "setblock 0 20 5 redstone_block",
        "setblock 0 25 0 barrel{Items:[" + inventory("iron_ingot", 6) + ", " + inventory("stone", 5, 1) + "]}",
        "summon hopper_minecart 3.5 22 0.5 {Items:[" + inventory("gold_ingot", 12) + "]}",
        "setblock 5 23 0 barrel{Items:[" + inventory("raw_iron", 4) + "]}",
        "setblock 7 21 0 hopper[facing=west]{Items:[" + inventory("coal", 1) + "]}",
        "data merge block 8 20 0 {Items:[" + inventory("dirt", 8) + "]}",
        "setblock -3 22 0 barrel{Items:[" + inventory("stone", 16) + "]}",
        'data merge block 12 21 0 {Items:[{Slot:0b, id:"minecraft:potion",count:1,components:{"minecraft:potion_contents":{potion:"minecraft:water"}}},' +
            inventory("nether_wart", 1, 3) + ", " + inventory("blaze_powder", 1, 4) + "]}",
    ]
    return layout, start


OUTPUTS = {"filter": "0 21 0", "overflow": "1 23 0", "cart": "3 20 0", "furnace": "5 20 0",
           "lift": "8 23 0", "box": "-3 20 0", "brew": "12 20 0", "ice": "7 20 -5", "chain": "3 20 5"}


def machine_pack():
    layout, start = machines()
    tick = ["scoreboard players add t farm 1"]
    for key, pos in OUTPUTS.items():
        tick.extend([f"execute store result score now farm if items block {pos} container.* *",
                     f"execute unless score now farm = {key} farm store result storage farm:s n int 1 run scoreboard players get t farm",
                     f"execute unless score now farm = {key} farm run data modify storage farm:s {key} append from storage farm:s n",
                     f"scoreboard players operation {key} farm = now farm"])
        start.extend([f"scoreboard players set {key} farm 0", f"data modify storage farm:s {key} set value []"])
    start.extend(["scoreboard players set t farm 0", "scoreboard players set run farm 1"])
    return {"farm": {"#minecraft:tick": ["farm:tick"],
                    "#minecraft:load": ["farm:load"],
                    "farm:load": "execute if score run farm matches 1 run tick freeze",
                    "farm:tick": "execute if score run farm matches 1 if loaded 0 21 0 if loaded -3 20 0 if loaded 7 20 -5 run function farm:measure",
                    "farm:measure": "\n".join(tick), "farm:setup": "\n".join(layout), "farm:start": "\n".join(start)}}


def transport(p, interrupt=None):
    p.do("function farm:setup")
    advance(p, 40)
    p.do("function farm:start")
    for turn in range(12):
        if turn == 2 and interrupt:
            p = interrupt(p)
        if turn == 1:
            p.do("setblock 2 21 5 redstone_block")
        p.do("fill 9 20 0 9 22 0 redstone_block")
        advance(p, 6)
        p.do("fill 9 20 0 9 22 0 air")
        advance(p, 6)
    advance(p, 276)
    p.do("setblock 13 20 0 air")
    advance(p, 580)
    p.do("scoreboard players set run farm 0")
    results = {}
    for key, pos in OUTPUTS.items():
        reply = p.run(f"data get storage farm:s {key}")
        times = flatten(text(reply[0])["with"][-1])
        results[key] = [p.number(f"execute if items block {pos} container.* *"), times]
    results["bubble"] = p.number("data get entity @e[type=item,nbt={Item:{id:'minecraft:clay_ball'}},limit=1] Pos[1] 100")
    results["potion"] = p.number('execute if items block 12 20 0 container.* potion[potion_contents~{potion:"minecraft:awkward"}]')
    return results


def arrive(p, place, chunks):
    """Teleports Alice and waits until she has been sent the chunks there."""
    p.flush()
    p.client.chunks.clear()
    p.do(f"tp @s {place}")
    for _ in waiting(f"the chunks at {place}"):
        if chunks <= p.client.chunks:
            break
        p.idle(0.05)


def machine_run(binary, mode):
    with tempfile.TemporaryDirectory() as folder:
        def open_server(pack):
            p = Probe(Path(folder) / "server", io.StringIO(), binary, pack, difficulty="normal")
            p.join()
            p.do("tick freeze")
            p.do("gamemode creative")
            p.do("tp @s 0 30 0")
            p.do("gamerule spawn_mobs false")
            p.do("gamerule random_tick_speed 0")
            p.do("scoreboard objectives add farm dummy")
            return p

        def interrupt(old):
            nonlocal server
            if mode == "restart":
                old.stop()
                server = open_server(None)
            elif mode == "away":
                old.do("scoreboard players set run farm 0")
                # A busy machine notices late that the player has moved, and
                # ticks the farm still runs until then are never measured.
                arrive(old, "512 20 512", {(32, 32)})
                old.idle(2)
                advance(old, 600)
                arrive(old, "0 30 0", {(0, 0), (-1, 0), (0, -1)})
                old.idle(2)
                old.do("scoreboard players set run farm 1")
            return server

        server = open_server(machine_pack())
        try:
            return transport(server, interrupt)
        finally:
            server.stop()


def record(p, runs, mode):
    p.join()
    for line in ("tick freeze", "gamemode creative", "tp @s 0 30 0", "time set midnight",
                 "gamerule spawn_mobs false", "gamerule random_tick_speed 0",
                 "scoreboard objectives add farm dummy"):
        p.do(line)
    if mode == "pickup":
        return pickup(p)
    if mode == "farms":
        sensor(p)
        print("Golem Z at tick 100 (cm), ordinary and sprint", flow(p, step), flow(p, advance), flush=True)
    results = []
    for _ in range(runs):
        row = {}
        if mode == "animals":
            row[mode] = animals(p)
            print(mode, row[mode], flush=True)
        elif mode == "plants":
            row = plants(p)
            print(mode, row, flush=True)
        elif mode in ("slime", "end"):
            row[mode] = slime(p) if mode == "slime" else end_platform(p)
            print(mode, row[mode], flush=True)
        elif mode == "grinders":
            for design in ("dark", "spawner", "creeper"):
                row[design] = grinder(p, design)
                print(design, row[design], flush=True)
        else:
            for build in ((hall,) if mode == "wheat" else (iron, breeder, hall)):
                clear(p)
                row[build.__name__] = build(p)
                print(build.__name__, row[build.__name__], flush=True)
        results.append(row)
    return results


def run(binary, mode, runs):
    if mode == "machines":
        rows = {}
        for case in ("normal", "restart", "away"):
            rows[case] = machine_run(binary, case)
            print(case, rows[case], flush=True)
        return rows
    pack = PACK
    if mode == "grinders":
        pack = grinder_pack()
    elif mode == "animals":
        pack = animal_pack()
    elif mode == "plants":
        pack = plant_pack()
    elif mode == "slime":
        pack = slime_pack()
    elif mode == "end":
        pack = end_pack()
    with tempfile.TemporaryDirectory() as folder:
        p = Probe(Path(folder) / "server", io.StringIO(), binary, pack, difficulty="normal")
        try:
            return record(p, runs, mode)
        except Exception:
            print((p.work / "console.log").read_text()[-1200:])
            raise
        finally:
            p.stop()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("path", type=Path, help="recording folder, or server binary when replaying")
    parser.add_argument("--runs", type=int, default=5)
    parser.add_argument("--mode", default="farms", choices=("farms", "wheat", "grinders", "machines", "pickup", "slime", "end", "plants", "animals"))
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("at least one run is required")
    reference = os.getenv("GLOWBERRY_PLAYER_FARMS")
    if not reference:
        rows = run(None, args.mode, args.runs)
        with (args.path / f"{args.mode}.json").open("x") as out:
            json.dump(rows, out, indent=2)
        return
    vanilla = json.loads(Path(reference).read_text())
    rows = run(args.path.resolve(), Path(reference).stem, len(vanilla))
    if isinstance(vanilla, dict):
        for key, expected in vanilla.items():
            assert rows[key] == expected, (key, expected, rows[key])
        return
    print("Mean per run", "vanilla", "Glowberry")
    for build, values in vanilla[0].items():
        for key in values:
            expected = [row[build][key] for row in vanilla]
            actual = [row[build][key] for row in rows]
            print(build, key, mean(expected), mean(actual))
            if key in {"spawned", "killed", "iron", "births"}:
                assert any(actual), (build, key, "no output")
            if key in {"water", "lava", "hopper", "villagers", "beds", "traders", "carts"}:
                assert actual == expected, (build, key, actual, expected)


if __name__ == "__main__":
    main()
