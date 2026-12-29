"""Peaceful command results, custom spawners and biome-specific monsters."""
import os

from command_values import compare
from monster_rules import Probe, step
from tick import text


def record(work, binary):
    rows = []
    os.environ["GLOWBERRY_WORLD"] = "world"
    with (work / "commands.txt").open("w") as log:
        p = Probe(work / "server", log, binary, None, difficulty="peaceful")
        try:
            p.join()
            for line in ("tick freeze", "tick rate 100", "gamemode creative", "tp @s 152 -60 152",
                         "gamerule advance_time false", "time set midnight", "gamerule spawn_mobs false"):
                p.do(line)
            step(p, 100)
            for kind in ("zombie", "zombie_horse", "piglin", "sulfur_cube"):
                cmd = f"summon {kind} 152 -60 150"
                replies = [text(r).get("extra", [text(r)])[0].get("translate") for r in p.run(cmd)]
                rows.append([kind, replies, p.number(cmd)])
            p.do("kill @e[type=!player]")
            step(p, 25)
            for x, kind in ((146, "zombie_horse"), (158, "piglin")):
                p.do(f'setblock {x} -60 156 spawner{{Delay:0s,SpawnCount:4s,SpawnRange:2s,'
                     'SpawnData:{custom_spawn_rules:{block_light_limit:{min_inclusive:0,max_inclusive:15}},'
                     f'entity:{{id:"minecraft:{kind}"}}}}}}')
            step(p, 50)
            rows.append(["custom"] + [p.number(f"execute if entity @e[type={kind}]") > 0
                                      for kind in ("zombie_horse", "piglin")])
            print(rows, flush=True)
            p.do("fill 146 -60 156 158 -60 156 air")
            for biome, y, block in (("sulfur_caves", -60, "sulfur"), ("crimson_forest", 132, "crimson_nylium")):
                if y > 0:
                    p.do("execute in the_nether run tp @s 152 132 152")
                    # Game rules belong to the level. Keep the caves from
                    # filling the cap while the platform chunks load.
                    p.do("gamerule spawn_mobs false")
                    step(p, 150)
                # The Nether can still be generating after the teleport.
                for _ in range(120):
                    if all(p.number(f"execute if loaded {x} {y} {z}") for x in (104, 199) for z in (104, 199)):
                        break
                    step(p, 50)
                else:
                    raise AssertionError(f"{biome} platform never loaded")
                filled = p.number(f"fill 104 {y-1} 104 199 {y-1} 199 {block}")
                if filled != 96 * 96:
                    raise AssertionError((biome, filled))
                for x in (104, 152):
                    for z in (104, 152):
                        p.do(f"fillbiome {x} {y} {z} {x+47} {y+7} {z+47} {biome}")
                        if not p.number(f"execute if biome {x+24} {y} {z+24} {biome}"):
                            raise AssertionError((biome, x, z))
                p.do("gamerule spawn_mobs true")
                p.do("gamerule spawn_monsters false")
                p.do("gamerule spawn_monsters true")
                step(p, 500)
                kinds = ("sulfur_cube", "piglin", "hoglin", "zombified_piglin", "magma_cube", "enderman")
                counts = [p.number(f"execute if entity @e[type={kind},distance=..70]") for kind in kinds]
                print(biome, dict(zip(kinds, counts)), flush=True)
                rows.append([biome, [kind for kind, count in zip(kinds, counts) if count]])
                p.do("gamerule spawn_mobs false")
        finally:
            p.stop()
    return rows


if __name__ == "__main__":
    compare(record, "GLOWBERRY_PEACEFUL_BIOMES", "biomes.json", 1)
