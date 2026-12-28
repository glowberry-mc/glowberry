"""Record environment changes on a temporary offline server with a test pack."""
import json
from pathlib import Path
import sys
import re

from tick import Probe, flatten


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



def hooks(work, out, binary):
    files = {}
    cases = ("repeat", "setup_stop", "setup_run", "teardown_stop", "teardown_run")
    for name in ("plain", *cases):
        for stage in ("setup", "teardown"):
            lines = [
                f'data modify storage probe:s log append value "{name}_{stage}"',
                "data modify storage probe:s speeds append value 0",
                "execute store result storage probe:s speeds[-1] int 1 run gamerule random_tick_speed",
            ]
            if name.startswith(stage):
                command = "stop" if name.endswith("stop") else "run probe:plain"
                lines.append(f"execute as @a[name=Alice] at @s run test {command}")
            files[f"probe:{name}_{stage}"] = "\n".join(lines)
        definitions = [
            {"type": "game_rules", "rules": {"minecraft:random_tick_speed": n}} for n in (13, 23)
        ]
        definitions.append({"type": "function", "setup": f"probe:{name}_setup", "teardown": f"probe:{name}_teardown"})
        files[f"data/probe/test_environment/{name}.json"] = json.dumps({"type": "all_of", "definitions": definitions})
        files[f"data/probe/test_instance/{name}.json"] = json.dumps({
            "type": "block_based", "environment": f"probe:{name}", "structure": "minecraft:empty",
            "max_ticks": 20, "setup_ticks": 3,
        })
    p = Probe(work / "server", out, binary, {"hooks": files})
    try:
        p.join()
        p.do("gamemode creative Alice")
        p.do("tick freeze")
        for name in cases:
            p.do("test stop")
            p.do("gamerule random_tick_speed 7")
            p.do("data merge storage probe:s {log:[],speeds:[]}")
            p.ask(f"test run probe:{name}" + (" 3" if name == "repeat" else ""))
            p.idle(0.5)
            for _ in range(2):
                p.ask("gamerule random_tick_speed")
                p.ask("data get storage probe:s")
                p.do("tick step 24")
                p.idle(1.6)
    finally:
        p.stop()


def observations(path):
    # Storage formatting and key order vary. Compare the ordered hook calls and live rule.
    result = []
    for line in path.read_text().splitlines():
        if not line.startswith("reply\t"):
            continue
        reply = json.loads(line.split("\t", 2)[2])
        if reply.get("translate") == "commands.gamerule.query":
            speed = int(flatten(reply["with"][1]))
        if reply.get("translate") == "commands.data.storage.query":
            storage = flatten(reply["with"][1])
            log = re.findall(r"[a-z_]+_(?:setup|teardown)", storage)
            speeds = json.loads(re.search(r"speeds: *(\[[0-9, ]+\])", storage)[1])
            result.append((speed, log, speeds))
    assert len(result) == 10, result
    return result


if __name__ == "__main__":
    folder = Path(sys.argv[1]).resolve()
    folder.mkdir(parents=True)
    if len(sys.argv) == 2:
        with (folder / "trace.tsv").open("x") as out:
            record(folder, out)
    else:
        binary = Path(sys.argv[3]).resolve() if len(sys.argv) > 3 else None
        with (folder / "hooks.tsv").open("x") as out:
            hooks(folder, out, binary)
        if binary:
            vanilla = observations(Path(sys.argv[2]) / "hooks.tsv")
            actual = observations(folder / "hooks.tsv")
            # Vanilla leaks 23 when teardown runs a replacement. Require restoration here.
            assert vanilla[:-1] == actual[:-1], (vanilla, actual)
            assert vanilla[-1] == (23, vanilla[-1][1], [23, 23, 23, 7]), vanilla
            assert actual[-1] == (7, vanilla[-1][1], [23, 23, 23, 23]), actual
