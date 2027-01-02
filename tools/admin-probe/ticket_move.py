"""Observe player tickets during a function and after each entity turn."""
import os

from command_values import compare
from monster_rules import Probe, step


def turns(before, after):
    """What two pigs' ages come to, and whether each gained one tick or none. Outer chunks
    load on other threads, so the turns pass from the old pig to the new one a tick sooner
    or later. Either way just one of them has each turn."""
    return [sum(after), all(new - old in (0, 1) for old, new in zip(before, after, strict=True))]


def record(work, binary):
    os.environ["GLOWBERRY_WORLD"] = "world"
    rows = []
    checks = [f"execute if loaded {x} -60 328" for x in (312, 392)]
    checks += [f"data get entity @e[type=pig,tag={tag},limit=1] Age" for tag in ("old", "new")]
    files = {"#minecraft:tick": ["probe:tick"]}
    ticks = ["execute if score clock n matches 0..2 run scoreboard players add clock n 1"]
    samples = [checks, checks, checks[2:]]
    for i, commands in enumerate(samples):
        sample = [f"execute store result score r{i}_{j} n run {cmd}" for j, cmd in enumerate(commands)]
        if i == 0:
            sample.insert(0, "tp Alice 376 -60 328")
        files[f"probe:sample{i}"] = "\n".join(sample)
        ticks.append(f"execute if score clock n matches {i+1} run function probe:sample{i}")
    files["probe:tick"] = "\n".join(ticks)
    packs = {"move": files}
    with (work / "commands.txt").open("w") as log:
        p = Probe(work / "server", log, binary, packs, **{"view-distance": 3, "simulation-distance": 2})
        try:
            p.join()
            for line in ("tick freeze", "tick rate 100", "gamemode creative", "tp @s 328 -60 328",
                         "gamerule spawn_mobs false", "scoreboard objectives add n dummy"):
                p.do(line)
            for _ in range(60):
                step(p, 50)
                if all(p.number(f"execute if loaded {x} -60 328") for x in (280, 376)):
                    break
            else:
                raise AssertionError("ticket area never settled")
            for x, tag in ((328, "old"), (376, "new")):
                p.do(f'summon pig {x} -60 328 {{Tags:["{tag}"],Age:-100,NoAI:1b}}')
            step(p, 2)
            rows.append([p.number(line) for line in checks])
            p.do("scoreboard players set clock n 0")
            step(p, 3)
            for i, commands in enumerate(samples):
                rows.append([p.number(f"scoreboard players get r{i}_{j} n") for j in range(len(commands))])
            rows[-1] = turns(rows[-2][2:], rows[-1])
            ages = []
            for _ in range(2):
                step(p, 20)
                ages.append([p.number(line) for line in checks[2:]])
            rows.append([after - before for before, after in zip(*ages)])
            print(rows, flush=True)
        finally:
            p.stop()
    return rows


if __name__ == "__main__":
    compare(record, "GLOWBERRY_TICKET_MOVE", "move.json", 0)
