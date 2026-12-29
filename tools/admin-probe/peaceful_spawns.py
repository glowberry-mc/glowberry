"""Which monster types appear and persist on a Peaceful flat world?"""
import os
from pathlib import Path

from command_values import compare
from monster_rules import Probe, step
from tick import string, text


def record(work, binary):
    os.environ["GLOWBERRY_WORLD"] = "world"
    rows = []
    with (work / "commands.txt").open("w") as log:
        p = Probe(work / "server", log, binary, None, difficulty="normal")
        try:
            p.join()
            p.client.send("client_information", string("en_us") + bytes([5, 0, 1, 0, 1, 0, 1, 0]))
            for line in ("tick freeze", "tick rate 100", "gamemode creative", "tp @s 152 -60 152",
                         "gamerule advance_time false", "time set midnight", "gamerule mob_drops false",
                         "difficulty peaceful", "gamerule random_tick_speed 0"):
                p.do(line)
            p.idle(2)

            def sample(label, ticks):
                step(p, ticks)
                replies = p.run("execute as @e[type=!player,distance=..130] run data get entity @s Pos")
                types = [text(r)["with"][0]["hover_event"]["id"].split(":")[-1] for r in replies
                         if text(r).get("translate") == "commands.data.entity.query"]
                counts = {kind: types.count(kind) for kind in sorted(set(types))}
                print(label, counts, flush=True)
                rows.append([label, sorted(set(types) & monsters)])

            def clear():
                p.do("gamerule spawn_mobs false")
                p.do("kill @e[type=!player]")
                step(p, 25)

            monsters = set("zombie zombie_horse zombie_nautilus camel_husk drowned slime spider "
                           "skeleton creeper witch enderman piglin hoglin zombified_piglin".split())
            sample("night", 200)
            p.do("gamerule spawn_mobs false")
            p.do("difficulty normal")
            sample("normal", 3)
            p.do("difficulty peaceful")
            sample("peaceful again", 3)
            clear()
            for i, kind in enumerate(("zombie_horse", "zombie", "piglin")):
                x = 146 + 6 * i
                p.do(f'setblock {x} -60 156 spawner{{Delay:0s,SpawnCount:4s,SpawnRange:2s,'
                     f'SpawnData:{{entity:{{id:"minecraft:{kind}"}}}}}}')
            sample("spawners", 60)
            p.do("difficulty hard")
            sample("spawners hard", 80)
            p.do("difficulty peaceful")
            sample("spawners peaceful again", 3)
            p.do("fill 146 -60 156 158 -60 156 air")
            clear()
            for kind in sorted(monsters):
                p.do(f"summon {kind} 158 -60 150 {{NoAI:1b,PersistenceRequired:1b}}")
            sample("summons", 2)
            clear()
            p.do("time set noon")
            # Refresh after changing difficulty with natural spawning off.
            p.do("gamerule spawn_mobs true")
            p.do("gamerule spawn_monsters false")
            p.do("gamerule spawn_monsters true")
            p.do("fill 104 -56 104 199 -56 199 stone")
            p.do("fill 104 -55 104 199 -55 199 glass")
            p.do("gamerule spawn_mobs true")
            sample("cave", 400)
            clear()
            p.do("tp @s 152 -57 152")
            for y in (-60, -58):
                p.do(f"fill 104 {y} 104 199 {y+1} 199 water")
                p.do(f"fillbiome 104 {y} 104 199 {y+1} 199 ocean")
            p.do("gamerule spawn_mobs true")
            sample("ocean", 400)
        finally:
            p.stop()
    return rows


if __name__ == "__main__":
    compare(record, "GLOWBERRY_PEACEFUL_SPAWNS", "peaceful.json", 1)
