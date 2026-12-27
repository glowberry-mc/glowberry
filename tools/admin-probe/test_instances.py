"""Two clients at the test instance editor on a dedicated server."""
import io
import json
import os
import sys
import tempfile
from pathlib import Path

from structure_blocks import HERE, SPOT, Probe, at, compare, data, number, payload, standing, string, var

READ = f"data get block {SPOT}"


class Instances(Probe):
    def seen(self, name, packet, body):
        if packet == "test_instance_block_status":
            stream = io.BytesIO(body)
            message = payload(stream, stream.read(1)[0])
            size = [number(stream) for _ in range(3)] if stream.read(1) == b"\1" else None
            assert not stream.read()
            # A line break in a list may be a bare string or a wrapped string.
            def lines(text):
                if isinstance(text, list):
                    return [lines(part) for part in text]
                if isinstance(text, dict):
                    if text in ({"": "\n"}, {"text": "\n"}):
                        return "\n"
                    return {key: lines(child) for key, child in text.items()}
                return text
            return [lines(message), size]
        if packet in ("game_test_highlight_pos", "debug/event", "custom_payload"):
            return body.hex()
        return super().seen(name, packet, body)

    def action(self, action, test="minecraft:always_pass", size=(2, 3, 4), rotation=0, ignore=False,
               status=0, who="L2", pos=HERE):
        key = b"\1" + string(test) if test else b"\0"
        self.act(who, "test_instance_block_action", at(*pos) + var(action) + key +
                 b"".join(var(n & 0xffffffff) for n in size) + bytes([rotation, ignore, status, 0]))


def editor(p):
    for who, mode in (("L1", "creative"), ("L2", "survival"), ("L2", "creative")):
        p.row("case", who, mode)
        p.set(*standing(who, mode), f"setblock {SPOT} air", f"setblock {SPOT} test_instance_block")
        p.click(who, HERE)
        p.action(0, None, who=who)
        p.action(2, "probe:box", rotation=1, ignore=True, who=who)
        p.ask(READ)
        p.act(who, "pick_item_from_block", at(*HERE) + b"\1")
        p.ask(f"data get entity {who} Inventory")
        p.dig(who, HERE)
        p.ask(READ)
        p.set(f"setblock {SPOT} air", f"item replace entity {who} weapon.mainhand with test_instance_block")
        p.click(who, (2, -61, 2))
        p.ask(READ)

    p.row("case", "forged")
    p.action(1, pos=(1, -60, 2))
    p.action(2, pos=(13000, -60, 2))
    p.ask("execute if loaded 13000 -60 2")
    p.row("case", "unregistered")
    for action in (1, 2, 3, 6):
        p.action(action, "probe:absent")
    p.action(4, None)
    p.ask(READ)

    p.row("case", "description")
    p.action(0)
    p.action(1)
    p.row("case", "empty")
    p.action(4, size=(0, 0, 0))
    p.files()
    p.action(1)
    p.row("case", "save")
    p.set("setblock 2 -59 3 gold_block", "setblock 3 -59 6 diamond_block")
    p.action(4)
    p.files()
    p.action(1)
    p.row("case", "reset")
    p.set("setblock 2 -59 3 air", "setblock 5 -59 4 emerald_block")
    p.action(3, rotation=1)
    p.ask(READ, "execute if block 5 -59 3 gold_block", "execute if block 2 -59 4 diamond_block")
    p.row("case", "half turn")
    p.set('summon armor_stand 2.5 -59 4.5 {NoGravity:1b,Tags:["saved"]}',
          'summon armor_stand 1.9 -59 3.5 {NoGravity:1b,Tags:["edge"]}')
    p.action(4)
    p.set('summon armor_stand 3.5 -59 3.5 {NoGravity:1b,Tags:["inside"]}',
          'summon armor_stand 5.5 -59 3.5 {NoGravity:1b,Tags:["outside"]}',
          "setblock 3 -59 3 stone", "setblock 3 -58 3 torch", "tp L1 2.5 -59 3.5")
    for ignore in (False, False, True):
        p.action(3, rotation=2, ignore=ignore)
        p.ask(READ, *(f"execute if entity @e[{selector}]" for selector in
                      ("tag=saved", "tag=edge", "tag=inside", "tag=outside", "type=item", "type=player")))
    p.row("case", "export")
    p.action(5, "probe:box", rotation=3, ignore=True)
    p.files()
    p.ask(READ)


def drive(work, binary, out):
    people = ["L1", "L2"]
    p = Instances(work / "server", out, binary, people)
    try:
        p.set("gamerule random_tick_speed 0", "gamerule spawn_mobs false", "kill @e[type=!player]")
        editor(p)
    finally:
        p.stop()
    for client in p.people.values():
        client.close()
    p.people.clear()
    p.start(work / "server", out, binary, people, {})
    try:
        p.row("case", "restart")
        p.ask(READ)
        p.action(1)
    finally:
        p.stop()


def runs(work, out, binary=None):
    """Keep the dedicated tree, replies and stored results together."""
    class Tests(Instances):
        def start(self, work, out, binary, people, properties):
            pack = work / "world/datapacks/probe"
            tests = pack / "data/probe/test_instance"
            tests.mkdir(parents=True, exist_ok=True)
            (pack / "pack.mcmeta").write_text(json.dumps(
                {"pack": {"description": "Game tests", "min_format": [129, 0], "max_format": 129}}))
            for test in ("missing", "wide", "wait", "pass", "fail"):
                (tests / f"{test}.json").write_text(json.dumps({
                    "type": "minecraft:block_based", "structure": "probe:" + test,
                    "environment": "minecraft:default", "max_ticks": 40, "setup_ticks": 1,
                    "required": True,
                }))
            super().start(work, out, binary, people, properties)

        def command(self, tail, who="L2"):
            self.row("case", who, tail)
            self.set("data merge storage probe:result {ok:-1,n:-1}")
            line = "execute store success storage probe:result ok int 1 store result storage probe:result n int 1 run test "
            self.act(who, "chat_command", string(line + tail))
            self.ask("data get storage probe:result")

    people = ["L1", "L2"]
    p = Tests(work / "server", out, binary, people)
    try:
        p.row("tree", json.dumps(json.loads((data / "reports/commands.json").read_text())["children"]["test"]))
        p.ask("help test")
        p.set("gamerule spawn_mobs false", "kill @e[type=!player]", *standing("L1"), *standing("L2"))
        for who in people:
            p.act(who, "chat_command", string("help test"))
        p.set("gamemode survival L2")
        p.command("locate always_pass")
        p.set(*standing("L2"))
        for tail in ("runclosest", "runthat", "runthese", "runfailed", "resetthat", "resetclosest",
                     "resetthese", "clearthat", "clearthese", "clearall 12", "pos", "locate always_pass",
                     "stop", "create probe:box 2 3 4", "run always_pass", "runmultiple always_pass 2",
                     "verify always_pass", "stop", "run probe:missing", "stop"):
            p.command(tail)
        p.set(f"setblock {SPOT} test_instance_block", "setblock 2 -59 3 test_block[mode=start]")
        for test, mode in (("wide", "accept"), ("pass", "accept"), ("fail", "fail"), ("wait", "log")):
            p.row("case", "structure", test)
            # Fail and timeout still need a reachable test definition with
            # an accept block. Keep it two blocks away from start, unpowered.
            size = (49 if test == "wide" else 3, 1, 1)
            p.set("setblock 4 -59 3 test_block[mode=accept]",
                  f'setblock 3 -59 3 test_block[mode={mode}]{{mode:"{mode}",message:"probe"}}')
            p.action(4, "probe:" + test, size=size)
            p.action(1, "probe:" + test)
            p.action(6, "probe:" + test, size=size)
            p.gather(2.5 if test == "wait" else 0.5)
            p.ask(READ)
        p.set("tick freeze")
        p.command("run probe:wait")
        p.command("run probe:wait")
        p.set("tick step 6", wait=0.5)
        p.command("stop")
        p.action(6, "probe:wait", size=(3, 1, 1))
        p.set("tick step 6", wait=0.5)
        p.ask(READ, "save-all flush", READ)
    finally:
        p.stop()
    for client in p.people.values():
        client.close()
    p.people.clear()
    p.start(work / "server", out, binary, people, {})
    try:
        p.row("case", "restart")
        p.ask(READ)
        p.gather(2.5)
        p.ask(READ)
    finally:
        p.stop()


if __name__ == "__main__":
    if replay := os.getenv("GLOWBERRY_PACK_TEST_TRACE"):
        def outcomes(path):
            running = False
            for line in path.read_text().splitlines():
                if line.startswith("case\t"):
                    running = line.startswith("case\tstructure\t")
                elif running and line.startswith("got\tL2\tblock_entity_data\t"):
                    packet = json.loads(line.split("\t", 3)[3])
                    if packet[:3] == [2, -60, 2]:
                        data = packet[4]["data"]
                        if data["status"] == "finished":
                            yield data["test"], data["size"], data.get("error_message")
                            running = False

        def descriptions(path):
            return [json.loads(line.split("\t", 3)[3]) for line in path.read_text().splitlines()
                    if line.startswith("got\tL2\ttest_instance_block_status\t")]

        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp)
            actual = work / "actual.tsv"
            with actual.open("w") as out:
                runs(work, out, str(Path(sys.argv[1]).resolve()))
            expected = descriptions(Path(replay))
            received = descriptions(actual)
            assert len(expected) == 4 and expected == received, (expected, received)
            expected = list(outcomes(Path(replay)))
            received = list(outcomes(actual))
            assert len(expected) == 4 and expected == received, (expected, received)
            sys.exit(0)
    if replay := os.getenv("GLOWBERRY_TEST_INSTANCE_TRACE"):
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp)
            actual = work / "actual.tsv"
            with actual.open("w") as out:
                drive(work, str(Path(sys.argv[1]).resolve()), out)
            sys.exit(bool(compare(replay, actual)))
    work = Path(sys.argv[1]).resolve()
    work.mkdir(parents=True, exist_ok=True)
    with (work / "vanilla.tsv").open("x") as out:
        if sys.argv[2:] == ["runs"]:
            runs(work, out)
        else:
            drive(work, None, out)
