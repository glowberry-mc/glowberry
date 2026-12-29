"""Sample timeline attributes during frozen batches and after a restart."""
import json
import os
import tempfile
from pathlib import Path
import sys

from tick import Probe, flatten, text


def pack():
    files = {}
    for name, timelines in {"empty": [], "day": ["day"], "moon": ["moon"],
                            "custom": ["probe:dark"], "pass": ["day"]}.items():
        files[f"data/probe/test_environment/{name}.json"] = json.dumps({
            "type": "timeline_attributes", "timelines": timelines,
        })
        files[f"data/probe/test_instance/{name}.json"] = json.dumps({
            "type": "block_based", "environment": f"probe:{name}", "structure": "minecraft:empty",
            "max_ticks": 40, "setup_ticks": 10,
        })
    files["data/probe/timeline/dark.json"] = json.dumps({
        "clock": "minecraft:overworld", "tracks": {
            "minecraft:gameplay/sky_light_level": {"keyframes": [{"ticks": 0, "value": 3.0}]}
        }
    })
    files["data/probe/test_instance/pass.json"] = json.dumps({
        "type": "function", "function": "minecraft:always_pass", "environment": "probe:pass",
        "structure": "minecraft:empty", "max_ticks": 40, "setup_ticks": 10,
    })
    return files


def sample(p):
    for key in ("sky_light_level", "surface_slime_spawn_chance"):
        p.ask(f'compute default float {{type:environment_attribute,attribute:"gameplay/{key}"}}')
    p.ask('execute if predicate {type:environment_attribute_check,attribute:"gameplay/monsters_burn",value:true}')


def record(folder, out, binary):
    if binary:
        os.environ["GLOWBERRY_WORLD"] = str(folder / "server/world")
    p = Probe(folder / "server", out, binary, {"env": pack()})
    try:
        p.join()
        p.do("tick freeze")
        p.do("gamemode creative Alice")
        p.do("time set 18000")
        sample(p)
        for name, end in (("empty", "stop"), ("day", "stop"), ("moon", "stop"),
                          ("custom", "finish"), ("pass", "finish"), ("day", "restart")):
            # Glowberry can suspend /test for template IO. Read the stored
            # result only after the batch starts, still on the frozen tick.
            command = f"test run probe:{name}"
            p.row("value", command)
            p.do("data merge storage probe:out {ok:-1,n:-1}")
            replies = p.run("execute store success storage probe:out ok int 1 "
                            f"store result storage probe:out n int 1 run {command}")
            if not any(b"commands.test.batch.starting" in body for body in replies):
                for _ in range(4096):
                    packet, body = p.client._read_packet()
                    if packet == "system_chat" and b"commands.test.batch.starting" in body:
                        replies.append(body[:-1])
                        break
                else:
                    raise AssertionError(f"batch did not start: {name}")
            p.heard("reply", replies)
            result = [flatten(text(p.run(f"data get storage probe:out {key}")[-1])["with"][-1])
                      for key in ("ok", "n")]
            p.row("outcome", *result)
            sample(p)
            p.do("tick step 2")
            p.idle(0.5)
            sample(p)
            if end == "finish":
                p.ask("tick step 16")
                p.idle(1.2)
            elif end == "stop":
                p.ask("test stop")
            sample(p)
        p.console("save-all flush")
        p.idle(1)
    finally:
        p.stop()
    again = Probe(folder / "server", out, binary, None)
    try:
        again.join()
        sample(again)
    finally:
        again.stop()


def observations(path):
    rows = []
    for line in path.read_text().splitlines():
        if line.startswith("value\t"):
            command = line.split("\t", 1)[1]
        elif line.startswith("reply\t") and command.startswith("compute "):
            reply = json.loads(line.split("\t", 2)[2])
            assert reply["translate"].startswith("commands.compute.result"), reply
            rows.append((command, float(flatten(reply["with"][0]))))
        elif line.startswith("outcome\t") and not command.startswith("compute "):
            rows.append((command, line))
    assert sum(c.startswith("compute ") for c, _ in rows) == 40
    return rows


def run(folder, binary=None, references=()):
    folder.mkdir(parents=True)
    with (folder / "trace.tsv").open("x") as out:
        record(folder, out, binary)
    print(folder / "trace.tsv")
    actual = observations(folder / "trace.tsv")
    for source in references:
        expected = observations(Path(source) / "trace.tsv")
        assert actual == expected, [(a, b) for a, b in zip(actual, expected) if a != b]


if __name__ == "__main__":
    if ref := os.getenv("GLOWBERRY_TIMELINE_TRACE"):
        with tempfile.TemporaryDirectory() as work:
            run(Path(work) / "replay", Path(sys.argv[1]).resolve(), [ref])
    else:
        run(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve() if len(sys.argv) > 2 else None,
            sys.argv[3:])
