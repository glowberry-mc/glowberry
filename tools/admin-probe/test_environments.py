"""Record environment changes on a temporary offline server with a test pack."""
import json
from pathlib import Path
import sys

from tick import Probe


def pack():
    files = {
        "probe:up": 'data modify storage probe:s log append value "up"\ngamerule fall_damage false',
        "probe:down": 'data modify storage probe:s log append value "down"',
    }
    settings = {
        "clock_time": {"clock": "minecraft:overworld", "time": 7000},
        "difficulty": {"difficulty": "hard"},
        "function": {"setup": "probe:up", "teardown": "probe:down"},
        "game_rules": {"rules": {"minecraft:random_tick_speed": 13}},
        "timeline_attributes": {"timelines": ["minecraft:day"]},
        "weather": {"weather": "thunder"},
    }
    settings["all_of"] = {"definitions": [
        {"type": kind, **fields} for kind, fields in settings.items() if kind != "timeline_attributes"
    ]}
    for kind, fields in settings.items():
        files[f"data/probe/test_environment/{kind}.json"] = json.dumps({"type": kind, **fields})
        files[f"data/probe/test_instance/{kind}.json"] = json.dumps({
            "type": "block_based", "environment": f"probe:{kind}", "structure": "minecraft:empty",
            "max_ticks": 40, "setup_ticks": 10,
        })
    return files


def sample(p):
    for command in ("time query day", "difficulty", "gamerule random_tick_speed", "gamerule fall_damage",
                    "data get storage probe:s", 'execute if predicate {type:"minecraft:weather_check",thundering:true}'):
        p.ask(command)


def record(work, out):
    p = Probe(work / "server", out, None, {"env": pack()})
    try:
        p.join()
        p.do("tick freeze")
        for _ in range(2):
            p.ask("test run probe:*")
            p.do("tick step 100")
            p.idle(5.5)
            sample(p)
        for end, edited in (("test stop", True), ("test run probe:difficulty", True),
                            ("tick step 16", False), ("tick step 16", True), ("save-all flush", True)):
            for command in ("time set 1200", "difficulty easy", "gamerule random_tick_speed 7",
                            "gamerule fall_damage true", "weather clear"):
                p.do(command)
            p.ask("test run probe:all_of")
            sample(p)
            p.do("tick step 2")
            p.idle(0.5)
            sample(p)
            if edited:
                for command in ("time set 4000", "difficulty normal", "gamerule random_tick_speed 23"):
                    p.do(command)
            p.ask(end)
            p.idle(1.2)
            sample(p)
            if end == "test run probe:difficulty":
                p.ask("test stop")
                sample(p)
    finally:
        p.stop()


if __name__ == "__main__":
    folder = Path(sys.argv[1]).resolve()
    folder.mkdir(parents=True)
    with (folder / "trace.tsv").open("w") as out:
        record(folder, out)
