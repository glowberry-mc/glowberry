"""Measure the last loaded game tick after killing a player's pearl."""
from pathlib import Path
import struct
import sys
from uuid import UUID

from gamerules import offline_uuid
from tick import Probe


def advance(p, ticks):
    goal = p.clock() + ticks
    p.do(f"tick step {ticks}")
    while p.clock() < goal:
        p.idle(0.2)
    assert p.clock() == goal


def record(work, mode, server=None):
    if mode not in ("stationary", "crossing"):
        raise ValueError("expected stationary or crossing")
    moving = mode == "crossing"
    work.mkdir(parents=True)
    x = 1016 if moving else 1000
    packs = {"expiry": {"#minecraft:tick": ["probe:check"], "probe:check":
             f"execute if loaded {x} 100 8 store result score last time run time query gametime"}}
    with (work / "trace.tsv").open("w") as out:
        p = Probe(work / "server", out, server, packs, **{"allow-flight": "true"})
        try:
            p.join()
            p.do("scoreboard objectives add time dummy")
            p.do("gamemode creative Alice")
            p.do("gamerule spawn_mobs false")
            p.do("tick freeze")
            p.do("tick rate 20")
            owner = ",".join(map(str, struct.unpack(">iiii", UUID(offline_uuid("Alice")).bytes)))
            p.do("tp Alice 0 100 8")
            # Finish generating and saving the destination before the first
            # flight. Pending chunk IO can keep /execute if loaded true.
            if moving:
                p.do("forceload add 1016 8")
                while not p.number("execute if loaded 1016 100 8"):
                    p.idle(0.2)
                p.do("save-all flush")
                p.do("forceload remove 1016 8")
                advance(p, 60)
            ages = (11, 12, 13, 14, 40, 49, 50, 80, 300) if moving else (5, 38, 39, 40, 41, 42, 78, 79, 80, 300, 321, 400)
            for age in ages:
                p.do("forceload add 1000 8")
                while not p.number("execute if loaded 1000 100 8"):
                    p.idle(0.2)
                p.idle(0.5)
                p.do(f"summon ender_pearl 1000.0 100 8 {{NoGravity:1b,Owner:[I;{owner}]}}")
                advance(p, 5)
                p.do("forceload remove 1000 8")
                p.idle(0.5)
                if moving:
                    advance(p, 5)
                    p.do("data merge entity @e[type=ender_pearl,limit=1] {Motion:[9d,0d,0d]}")
                    advance(p, 1)
                    p.do("data merge entity @e[type=ender_pearl,limit=1] {Motion:[0d,0d,0d]}")
                    position = p.number("data get entity @e[type=ender_pearl,limit=1] Pos[0]")
                    assert position >> 4 == x >> 4, position
                    if age > 11:
                        advance(p, age - 11)
                elif age > 5:
                    advance(p, age - 5)
                killed = p.clock()
                assert p.number("kill @e[type=ender_pearl]") == 1
                advance(p, 60)
                last = p.number("scoreboard players get last time")
                p.row("expiry", age, last - killed)
        finally:
            p.stop()
    print(work / "trace.tsv")


if __name__ == "__main__":
    record(Path(sys.argv[1]).resolve(), *sys.argv[2:])
