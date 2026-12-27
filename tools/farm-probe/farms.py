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


def record(p, runs):
    p.join()
    for line in ("tick freeze", "gamemode creative", "tp @s 0 30 0", "time set midnight",
                 "gamerule spawn_mobs false", "gamerule random_tick_speed 0",
                 "scoreboard objectives add farm dummy"):
        p.do(line)
    sensor(p)
    print("Golem Z at tick 100 (cm), ordinary and sprint", flow(p, step), flow(p, advance), flush=True)
    results = []
    for _ in range(runs):
        row = {}
        for build in (iron, breeder, hall):
            clear(p)
            row[build.__name__] = build(p)
            print(build.__name__, row[build.__name__], flush=True)
        results.append(row)
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("path", type=Path, help="recording folder, or server binary when replaying")
    parser.add_argument("--runs", type=int, default=5)
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("at least one run is required")
    reference = os.getenv("GLOWBERRY_PLAYER_FARMS")
    binary = args.path.resolve() if reference else None
    vanilla = json.loads(Path(reference).read_text()) if reference else None
    with tempfile.TemporaryDirectory() as folder:
        p = Probe(Path(folder) / "server", io.StringIO(), binary, PACK, difficulty="normal")
        try:
            rows = record(p, len(vanilla) if vanilla is not None else args.runs)
        except Exception:
            print((p.work / "console.log").read_text()[-1200:])
            raise
        finally:
            p.stop()
    if vanilla is None:
        with (args.path / "farms.json").open("x") as out:
            json.dump(rows, out, indent=2)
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
