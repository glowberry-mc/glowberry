"""Two viewers, one test block editor and the debug screen's NBT requests."""
import io
import json
import os
from pathlib import Path
import sys
import tempfile

from structure_blocks import HERE, SPOT, Probe, at, compare, identifier, number, payload, standing, string, var

READ = f"data get block {SPOT}"
MODES = ("start", "log", "fail", "accept")


class Editor(Probe):
    def seen(self, name, packet, body):
        stream = io.BytesIO(body)
        if packet == "tag_query":
            transaction = number(stream)
            tag = stream.read(1)[0]
            result = payload(stream, tag) if tag else None
            assert not stream.read()
            return [transaction, result]
        if packet == "add_entity":
            entity = number(stream)
            stream.read(16)
            if number(stream) == identifier("entity_type", "command_block_minecart"):
                self.cart = entity
        return super().seen(name, packet, body)

    def edit(self, who, mode, message):
        self.act(who, "set_test_block", at(*HERE) + var(mode) + string(message))


def players(p):
    for name, mode in (("L1", "creative"), ("L2", "survival"), ("L2", "adventure"),
                       ("L2", "spectator"), ("L2", "creative")):
        p.row("case", name, mode)
        p.set(*standing(name, mode), f"setblock {SPOT} air", f"setblock {SPOT} test_block")
        p.click(name, HERE)
        p.edit(name, 2, "hidden")
        p.ask(READ)
        p.act(name, "pick_item_from_block", at(*HERE) + b"\1")
        p.ask(f"data get entity {name} Inventory")
        p.dig(name, HERE)
        p.ask(READ)
        for item in ("test_block", 'test_block[block_entity_data={id:"test_block",mode:"log",message:"placed"}]'):
            p.set(f"setblock {SPOT} air", f"item replace entity {name} weapon.mainhand with {item}")
            p.click(name, (2, -61, 2))
            p.ask(READ)


def power(p):
    p.set(*standing("L2"), "setblock 2 -60 1 redstone_lamp")
    lamp = "execute if block 2 -60 1 redstone_lamp[lit=true]"
    for i, mode in enumerate(MODES):
        p.row("case", "edit", mode)
        p.set(f"setblock {SPOT} air", f"setblock {SPOT} test_block[mode={mode}]")
        p.ask(READ)
        p.edit("L2", i, mode)
        p.set("setblock 2 -60 3 redstone_block")
        p.ask(READ, lamp)
        p.set("setblock 1 -60 2 stone")
        p.edit("L2", (i + 1) % 4, "changed")
        p.ask(READ)
        p.set("setblock 2 -60 3 air", "setblock 1 -60 2 air")
        p.ask(READ)
        p.row("case", "source", mode)
        p.set(f"setblock {SPOT} air", f'setblock {SPOT} test_block{{mode:"{mode}",powered:1b,message:"x"}}')
        p.ask(lamp)
        p.set("setblock 3 -60 2 stone", "setblock 4 -60 2 redstone_lamp", "setblock 4 -60 3 stone")
        p.ask("execute if block 4 -60 2 redstone_lamp[lit=true]")
        p.set("fill 3 -60 2 4 -60 3 air", "setblock 2 -60 1 air", "setblock 2 -60 1 redstone_lamp")
        p.ask(READ, lamp)
    p.row("case", "states")
    for item in ('test_block[block_state={mode:"accept"}]', 'test_block[block_state={mode:"fail"},block_entity_data={id:"test_block",mode:"accept"}]'):
        p.set(f"setblock {SPOT} air", f"item replace entity L2 weapon.mainhand with {item}")
        p.click("L2", (2, -61, 2))
        p.ask(READ)
    p.row("case", "odd")
    p.set(f'setblock {SPOT} test_block[mode=fail]{{mode:"BAD",message:1b,powered:1b}}')
    p.ask(READ)
    p.set(f'setblock {SPOT} air', f'setblock {SPOT} test_block[mode=log]{{message:"hidden"}}')
    p.ask(READ)
    p.edit("L2", 1, "hidden")
    p.set("setblock 2 -60 3 redstone_block")
    p.ask(READ)


def queries(p):
    # Pin the first tick flag. A newly summoned cart defaults differently on a frozen server.
    p.set("tick freeze", f'setblock {SPOT} command_block{{Command:"say private"}}',
          "setblock 3 -60 2 chest", 'summon command_block_minecart 3 -60 3 {Command:"say private",HasTicked:0b}', wait=0.5)
    for name, mode in (("L1", "creative"), ("L2", "survival"), ("L2", "creative")):
        p.row("case", "query", name, mode)
        p.set(*standing(name, mode))
        for x in (2, 3, 4):
            p.act(name, "block_entity_tag_query", var(1000 + x) + at(x, -60, 2))
        for entity in (p.cart, 9999999):
            p.act(name, "entity_tag_query", var(1234) + var(entity))


def drive(work, binary, out):
    p = Editor(work / "server", out, binary, ["L1", "L2"])
    try:
        p.set("gamerule random_tick_speed 0", "gamerule spawn_mobs false", "kill @e[type=!player]")
        players(p)
        power(p)
        for line in (p.work / "console.log").read_text().splitlines():
            if "Test log (at " in line:
                p.row("got", "console", "test_log", json.dumps(line.split("): ", 1)[1].strip('"')))
    finally:
        p.stop()
    for client in p.people.values():
        client.close()
    p.people.clear()
    p.start(work / "server", out, binary, ["L1", "L2"], {})
    try:
        p.row("case", "restart")
        p.ask(READ)
        p.set("setblock 2 -60 3 air")
        p.ask(READ)
        queries(p)
    finally:
        p.stop()


if __name__ == "__main__":
    if replay := os.getenv("GLOWBERRY_TEST_BLOCK_TRACE"):
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp)
            actual = work / "actual.tsv"
            with actual.open("w") as out:
                drive(work, str(Path(sys.argv[1]).resolve()), out)
            # Vanilla sends even commands to a survival operator. Keep all
            # query replies for builders only, including nested item data.
            expected = work / "expected.tsv"
            with expected.open("w") as out:
                survival = False
                for line in Path(replay).read_text().splitlines():
                    if line.startswith("case\t"):
                        survival = line == "case\tquery\tL2\tsurvival"
                    if not (survival and line.startswith("got\tL2\ttag_query\t")):
                        print(line, file=out)
            sys.exit(bool(compare(expected, actual)))
    work = Path(sys.argv[1]).resolve()
    work.mkdir(parents=True, exist_ok=True)
    with (work / "vanilla.tsv").open("x") as out:
        drive(work, None, out)
