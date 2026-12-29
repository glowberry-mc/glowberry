"""Compare simulation edges with a two-chunk protocol client."""
import os

from command_values import compare
from monster_rules import Probe, step
from tick import string


def record(work, binary):
    os.environ["GLOWBERRY_WORLD"] = "world"
    rows = []
    for view in (3, 8):
        with (work / f"commands-{view}.txt").open("w") as log:
            p = Probe(work / str(view), log, binary, None, difficulty="hard", **{"view-distance": view})
            try:
                p.join()
                for line in ("tick freeze", "tick rate 100", "gamemode creative", "tp @s 328 -60 328",
                             "time set midnight", "gamerule advance_time false", "gamerule spawn_mobs false",
                             "gamerule random_tick_speed 0"):
                    p.do(line)
                p.client.send("client_information", string("en_us") + bytes([2, 0, 1, 0, 1, 0, 1, 0]))
                p.idle(2)
                edge = min(view, 5)
                # A settling server can have terrain without ticking entities.
                for _ in range(120):
                    step(p, 50)
                    if p.number(f"execute if loaded {328 + 16 * min(view, edge + 2)} -60 328"):
                        break
                else:
                    raise AssertionError("simulation edge never loaded")
                for ring in range(edge, edge + 3):
                    x = 328 + 16 * ring
                    p.do(f"summon pig {x} -60 328 {{Age:-100,NoAI:1b}}")
                    p.do(f"setblock {x + 1} -60 328 furnace{{lit_time_remaining:100s}}")
                    p.do(f"setblock {x + 2} -58 328 sand")
                    p.do(f"setblock {x + 3} -58 328 oak_leaves[distance=7,persistent=false]")
                p.do("gamerule random_tick_speed 1024")
                step(p, 60)
                for ring in range(edge, edge + 3):
                    x = 328 + 16 * ring
                    rows.append([view, ring,
                                 p.number(f"execute if loaded {x} -60 328"),
                                 p.number(f"data get entity @e[type=pig,x={x},y=-60,z=328,distance=..2,limit=1] Age"),
                                 p.number(f"data get block {x + 1} -60 328 lit_time_remaining"),
                                 p.number(f"execute if block {x + 2} -58 328 air"),
                                 p.number(f"execute if block {x + 3} -58 328 air")])
                    print(rows[-1], flush=True)
            finally:
                p.stop()
    return rows


if __name__ == "__main__":
    compare(record, "GLOWBERRY_SPAWN_AREA", "area.json", 2)
