"""Measure inhabited time through flushed saves in a frozen flat world."""
import json
import os
import sys
import tempfile
from pathlib import Path

from monster_rules import Probe, step
from world_edit import saved_chunk


def counters(server, edge):
    region = server.work / "world/dimensions/minecraft/overworld/region"
    local = (region / "r.0.0.mca").read_bytes()
    forced = (region / "r.1.0.mca").read_bytes()
    rows = {"20,0": saved_chunk(forced, 8, 20)["InhabitedTime"]}
    for x in range(-edge, edge + 1):
        for z in range(-edge, edge + 1):
            rows[f"{x},{z}"] = saved_chunk(local, 20 + x, 20 + z)["InhabitedTime"]
    return rows


def record(work, binary, view, simulation):
    work.mkdir(parents=True)
    edge = min(view, 8)
    snapshots = {}
    settings = {"view-distance": view, "simulation-distance": simulation}
    with (work / "commands.txt").open("w") as log:
        p = Probe(work / "server", log, binary, None, difficulty="peaceful", **settings)
        try:
            p.join()
            for line in ("tick freeze", "tick rate 100", "gamemode creative", "tp @s 328.0 -60 328.0",
                         "gamerule spawn_mobs false", "gamerule random_tick_speed 0",
                         "gamerule advance_weather false", "forceload add 648 328"):
                p.do(line)
            step(p, 250)
            for x, z in ((648, 328), (328 + edge * 16, 328), (328 - edge * 16, 328),
                         (328, 328 + edge * 16), (328, 328 - edge * 16)):
                for _ in range(120):
                    if p.number(f"execute if loaded {x} -60 {z}"):
                        break
                    step(p, 40)
                else:
                    raise AssertionError((x, z))
            step(p, 100)

            def sample(label, block=None):
                # An otherwise clean chunk can still hold a newer value in memory.
                if block:
                    for z in range(-edge, edge + 1):
                        p.do(f"fill {328-edge*16} -61 {328+z*16} {328+edge*16} -61 {328+z*16} {block}")
                    p.do(f"setblock 648 -61 328 {block}")
                assert p.run("save-all flush")
                snapshots[label] = counters(p, edge)

            sample("base", "stone")
            step(p, 37)
            sample("clean")
            sample("off", "dirt")
            p.idle(1)
            sample("freeze", "stone")
            p.do("gamerule spawn_mobs true")
            step(p, 31)
            sample("on", "dirt")
            p.do("gamemode spectator")
            step(p, 29)
            sample("spectator", "stone")
            p.do("gamemode creative")
            p.do("tp @s 328.5 -60 328.5")
            step(p, 23)
            sample("offset", "dirt")
            p.join("Bob")
            p.do("gamemode creative Bob")
            p.do("tp Bob 328.5 -60 328.5")
            step(p, 19)
            sample("two", "stone")
            p.do("gamemode spectator Bob")
            step(p, 17)
            sample("mixed", "dirt")
            p.part("Bob")
            step(p, 13)
            p.do("tp @s 1560 -60 1560")
            step(p, 300)
            sample("unload")
        finally:
            p.stop()
    (work / "all.json").write_text(json.dumps(snapshots))
    return snapshots


def changes(snapshots, edge):
    # Initial load time varies. Compare each saved increment at every position.
    previous = snapshots["base"]
    for name, current in snapshots.items():
        for key, value in current.items():
            x, z = map(int, key.split(","))
            if max(abs(x), abs(z)) <= edge or key == "20,0":
                yield name, key, value - previous[key]
        previous = current


def run(root, binary=None):
    for view, simulation in ((3, 5), (8, 5), (10, 10)):
        folder = root / f"{view}-{simulation}"
        if binary:
            expected = json.loads((folder / "all.json").read_text())
            with tempfile.TemporaryDirectory() as temp:
                actual = record(Path(temp) / "replay", binary, view, simulation)
            want = sorted(changes(expected, min(view, 8)))
            got = sorted(changes(actual, min(view, 8)))
            for a, b in zip(want, got, strict=True):
                assert a == b, (view, simulation, a, b)
        else:
            record(folder, None, view, simulation)
        print(folder / "all.json", flush=True)


if __name__ == "__main__":
    os.environ["GLOWBERRY_WORLD"] = "world"
    if trace := os.getenv("GLOWBERRY_INHABITED_TRACE"):
        run(Path(trace), str(Path(sys.argv[1]).resolve()))
    else:
        run(Path(sys.argv[1]).resolve(), str(Path(sys.argv[2]).resolve()) if len(sys.argv) > 2 else None)
