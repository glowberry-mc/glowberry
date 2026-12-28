"""Run the stock test from the editor and the dedicated command tree."""
import json
import os
import re
import sys
import tempfile
import time
from pathlib import Path

from structure_blocks import SPOT, standing, string, suggestions, var
from test_instances import Instances


class Games(Instances):
    finished = None

    def seen(self, name, packet, body):
        if self.finished is not None and packet == "system_chat" and b"commands.test.summary.all_required_passed" in body:
            self.finished.add(name)
        return super().seen(name, packet, body)

    def command(self, tail, wait=0.35):
        self.row("case", tail)
        self.set("data merge storage probe:result {ok:-1,n:-1}")
        line = "execute store success storage probe:result ok int 1 store result storage probe:result n int 1 run test "
        if tail.startswith("verify "):
            self.finished = set()
        self.act("L2", "chat_command", string(line + tail), wait)
        if self.finished is not None:
            deadline = time.monotonic() + 30
            while self.finished != self.people.keys():
                if time.monotonic() >= deadline:
                    raise TimeoutError(f"Missing test summary for {self.people.keys() - self.finished}")
                self.gather()
            self.finished = None
        self.ask("data get storage probe:result")


def drive(work, binary, out):
    p = Games(work / "server", out, binary, ["L1", "L2"])
    try:
        p.set("gamerule spawn_mobs false", "kill @e[type=!player]", *standing("L1"), *standing("L2"))
        p.row("case", "suggestions")
        for tail in ("run ", "run al", "run mine", "run #", "run *", "run minecraft:", "locate ", "verify "):
            p.people["L2"].send("command_suggestion", var(1) + string("/test " + tail))
            p.row("matches", tail, suggestions(p.people["L2"].until("command_suggestions")))
        p.act("L1", "chat_command", string("test run always_pass"))
        for tail in ("runclosest", "runthat", "runthese", "runfailed", "resetclosest", "resetthese",
                     "resetthat", "clearthat", "clearthese", "clearall", "stop", "pos", "locate always_pass",
                     "run unknown", "run #nothing", "create probe:big 49", "create probe:box", "runclosest",
                     "resetclosest", "clearthese", "create always_pass 3", "locate always_pass"):
            p.command(tail)
        p.set("tp L2 1.5 -60 2.5 0 0")
        for tail in ("pos", "pos here", "runthat", "resetthat", "clearthat"):
            p.command(tail)
        p.set("tp L2 0.5 -60 2.5 0 0")
        p.command("create always_pass 3")
        p.set("tp L2 1.5 -58 7.5 0 90")
        for tail in ("pos", "pos here", "resetthat", "runthat", "clearthat"):
            p.command(tail)
        p.set(*standing("L2"))
        for tail in ("clearall", "run always_pass", "runclosest", "resetclosest", "runthese",
                     "resetthese", "runmultiple always_pass 2", "locate always_pass", "clearthese",
                     "run * 2 false 1 2", "runfailed true", "clearall 12"):
            p.command(tail, 0.6)
        p.row("case", "editor")
        p.set(f"setblock {SPOT} test_instance_block")
        p.action(6, size=(1, 1, 1))
        p.gather(0.5)
        p.ask(f"data get block {SPOT}")
        p.row("case", "frozen")
        p.set("tick freeze")
        p.command("run always_pass")
        for _ in range(5):
            p.set("tick step 1", wait=0.25)
            p.ask("data get block 0 -60 5")
        p.command("stop")
        p.set("tick unfreeze")
        p.command("runmultiple always_pass")
        p.command("run always_pass 0", 0.5)
        p.command("stop")
        p.command("run *pass")
        p.command("run a*")
        p.command("run always_pass 1 true")
        p.command("verify always_pass")
    finally:
        p.stop()


def components(value):
    # The dimension suffix in a coordinate label may be a bare or wrapped string.
    if isinstance(value, dict):
        if set(value) == {"text"}:
            return value["text"]
        return {key: components(child) for key, child in value.items()}
    return [components(child) for child in value] if isinstance(value, list) else value


def observations(path):
    """Keep each sender's order. Ignore elapsed milliseconds and tick races on stop."""
    current = None
    for line in path.read_text().splitlines():
        kind, *fields = line.split("\t")
        if kind == "case":
            if current is not None:
                yield current
            current = {"case": fields[0]}
            continue
        if current is None:
            continue
        case = current["case"]
        if kind == "matches":
            current.setdefault("suggestions", []).append(fields)
        if kind == "log":
            if fields[0].startswith("data get storage"):
                values = dict(re.findall(r"\b(ok|n):\s*(-?\d+)", fields[1]))
                if values:
                    current["result"] = values
            if fields[0].startswith("data get block") and (match := re.search(r'status: ?"(\w+)"', fields[1])):
                current.setdefault("status", []).append(match[1])
        if kind != "got":
            continue
        who, packet, body = fields
        if packet == "game_test_highlight_pos":
            current.setdefault("highlight", []).append([who, body])
        if packet != "system_chat":
            continue
        message = json.loads(re.sub(r"\d+ms", "ms", body))[0]
        if "commands.test." not in body and "test_instance_block." not in body and "passed!" not in body and \
                "argument.resource_selector" not in body and "command.expected.separator" not in body and \
                "command.unknown.command" not in body:
            continue
        if case == "stop" or case == "run always_pass 0":
            if case != "stop" and "passed!" in body:
                current[who] = "repeated"
            continue
        current.setdefault(who, []).append(components(message))
    if current is not None:
        yield current


def compare(expected, actual):
    from itertools import zip_longest
    failed = 0
    for left, right in zip_longest(observations(expected), observations(actual)):
        if left != right:
            failed += 1
            print("Expected", str(left)[:1200])
            print("Received", str(right)[:1200])
    return failed


if __name__ == "__main__":
    if replay := os.getenv("GLOWBERRY_GAME_TEST_TRACE"):
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp)
            actual = work / "actual.tsv"
            with actual.open("w") as out:
                drive(work, str(Path(sys.argv[1]).resolve()), out)
            sys.exit(bool(compare(Path(replay), actual)))
    work = Path(sys.argv[1]).resolve()
    work.mkdir(parents=True, exist_ok=True)
    with (work / "vanilla.tsv").open("x") as out:
        drive(work, None, out)
