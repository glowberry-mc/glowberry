"""Record structure blocks, jigsaw blocks and the structures they save.

Usage: structure_blocks.py <fresh directory> <mode> [server binary]
       structure_blocks.py compare <vanilla.tsv> <glowberry.tsv>
See MODES at the end for the modes. Set GLOWBERRY_SERVER_JAR to use another
jar. Give a server binary to drive it instead of vanilla. With
GLOWBERRY_STRUCTURE_BLOCK_TRACE naming a folder of recordings and just a
server binary, drive it through all of them and compare.

Rows are those of command_blocks.py, which this builds on, and also `blocks`,
the states a player was sent since the last step by position, and `file`, a
saved structure read back.
"""
from concurrent.futures import ThreadPoolExecutor
import gzip
import io
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from command_blocks import Probe as Players, at, identifier, nbt, stack, where  # noqa: E402
from locations import payload, saved, text  # noqa: E402
from world_edit import saved_chunk  # noqa: E402
from tick_end import data, number, string, var  # noqa: E402

UPDATE, SAVE, LOAD, SCAN = range(4)
SAVING, LOADING, CORNER, DATA = range(4)
MODE = ("save", "load", "corner", "data")
NO_ENTITIES, SHOW_AIR, SHOW_BOX, STRICT = 1, 2, 4, 8
HERE = (2, -60, 2)
SPOT = "2 -60 2"


def long_var(n):
    n &= (1 << 64) - 1
    out = b""
    while n > 127:
        out += bytes([128 | n & 127])
        n >>= 7
    return out + bytes([n])


def structure(pos, action=UPDATE, mode=SAVING, name="probe", offset=(0, 1, 0), size=(0, 0, 0), mirror=0, rotation=0, data="",
              integrity=1.0, seed=0, flags=NO_ENTITIES):
    return (at(*pos) + var(action) + var(mode) + string(name) + struct.pack(">6b", *offset, *size) + var(mirror) + var(rotation)
            + string(data) + struct.pack(">f", integrity) + long_var(seed) + bytes([flags]))


def jigsaw(pos, name="minecraft:empty", target="minecraft:empty", pool="minecraft:empty", final="minecraft:air", joint="rollable",
           selection=0, placement=0):
    return (at(*pos) + string(name) + string(target) + string(pool) + string(final) + string(joint)
            + var(selection & 0xFFFFFFFF) + var(placement & 0xFFFFFFFF))


def signed(value, bits):
    return value - (1 << bits) if value >> (bits - 1) & 1 else value


def scratch():
    """A folder for Glowberry's world. It answers a save once the file is on
    disk, so this one is in memory, where a busy disk can't hold that up."""
    return tempfile.TemporaryDirectory(dir="/dev/shm" if Path("/dev/shm").is_dir() else None)


class Probe(Players):
    def __init__(self, *args, **properties):
        self.blocks = {}
        self.chunks = {}
        super().__init__(*args, **properties)

    def enter(self, name):
        super().enter(name)
        # Without its settings a client only asks to see two chunks away.
        self.people[name].send("client_information", string("en_us") + struct.pack(">b", 3) + bytes([0, 1, 0, 1, 0, 1, 0]))

    def row(self, *cells):
        if cells[0] == "case":
            # What the last one set off belongs to it.
            self.gather()
        super().row(*cells)

    def seen(self, name, packet, body):
        stream = io.BytesIO(body)
        blocks = self.blocks.setdefault(name, {})
        if packet == "system_chat":
            if b"commands.save.success" in body:
                return None
            return [text(body[:-1]), body[-1]]
        if packet == "block_update":
            place = where(stream)
            blocks[place] = number(stream)
            return None
        if packet == "section_blocks_update":
            packed = struct.unpack(">Q", stream.read(8))[0]
            x, z, y = signed(packed >> 42, 22), signed(packed >> 20 & 0x3FFFFF, 22), signed(packed & 0xFFFFF, 20)
            for _ in range(number(stream)):
                entry = shift = 0
                while True:
                    byte = stream.read(1)[0]
                    entry |= (byte & 127) << shift
                    shift += 7
                    if byte < 128:
                        break
                cell = entry & 0xFFF
                blocks[x * 16 + (cell >> 8), y * 16 + (cell & 15), z * 16 + (cell >> 4 & 15)] = entry >> 12
            return None
        if packet == "block_entity_data":
            place = where(stream)
            kind = number(stream)
            tag = stream.read(1)[0]
            return [*place, kind, payload(stream, tag) if tag else None]
        if packet == "add_entity":
            number(stream)
            stream.read(16)
            kind = number(stream)
            if kind in (identifier("entity_type", "item"), identifier("entity_type", "player")):
                return None
            return [kind, *(round(n, 3) for n in struct.unpack(">3d", stream.read(24)))]
        if packet == "level_event":
            event, packed, value = struct.unpack(">iqi", stream.read(16))
            return [event, *where(io.BytesIO(struct.pack(">q", packed))), value]
        if packet == "respawn":
            self.chunks[name] = set()
            return None
        if packet == "level_chunk_with_light":
            self.chunks.setdefault(name, set()).add(struct.unpack(">ii", stream.read(8)))
            return "chunk with the hidden name" if b"hidden" in body else None
        if packet in ("container_set_slot", "set_player_inventory", "set_held_slot"):
            return None
        return super().seen(name, packet, body)

    def gather(self, wait=0.15):
        super().gather(wait)
        for name in self.people:
            if blocks := self.blocks.pop(name, None):
                self.row("blocks", name, " ".join(f"{x},{y},{z}={state}" for (x, y, z), state in sorted(blocks.items())))

    def arrive(self, name, line, wanted):
        """Send someone to another dimension and wait until they have these chunks of it."""
        self.chunks[name] = set()
        self.set(line)
        end = time.monotonic() + 300
        while not wanted <= self.chunks[name]:
            if time.monotonic() > end:
                raise TimeoutError("chunks never arrived")
            self.gather()

    def set(self, *lines, wait=0.1):
        for line in lines:
            self.row("console", line)
            self.console(line)
        self.gather(wait)

    def put(self, mode="save", more="", spot=SPOT):
        """A structure block out of nowhere."""
        self.set(f"setblock {spot} air", f"setblock {spot} structure_block[mode={mode}]{{{more}}}")

    def tell(self, *args, who="L4", wait=0.15, **kwargs):
        self.act(who, "set_structure_block", structure(*args, **kwargs), wait)
        if SAVE in args[1:2]:
            # Glowberry answers once the file is on disk, however long a busy
            # machine takes over it. A flush waits for that.
            self.console("save-all flush")
            self.gather(0.05)

    def generated(self):
        return self.work / "world/generated"

    def files(self, content=True):
        """Every file the world's folder of saved structures holds."""
        folder = self.generated()
        found = sorted(path for path in folder.rglob("*") if path.is_file()) if folder.exists() else []
        for path in found:
            try:
                shown = json.dumps(saved(path)) if content else ""
            except Exception as error:
                shown = type(error).__name__
            self.row("file", path.relative_to(self.work / "world"), shown)
        if not found:
            self.row("file", "none")

    def forget(self):
        shutil.rmtree(self.generated(), ignore_errors=True)


def standing(level="L4", mode="creative", spot="0.5 -60 2.5 0 0"):
    return f"gamemode {mode} {level}", f"clear {level}", f"tp {level} {spot}"


READ = (f"data get block {SPOT}", *(f"execute if block {SPOT} {name}" for name in ("structure_block", "jigsaw", "air")))
STATES = tuple(f"execute if block {SPOT} structure_block[mode={mode}]" for mode in MODE)
OLD = 'name:"old",mode:"SAVE"'
SHED = ("fill 4 -60 4 6 -58 6 air", "setblock 4 -60 4 stone", "setblock 5 -60 4 chest{Items:[{Slot:0b,id:diamond,count:3}]}",
        "setblock 6 -60 4 oak_stairs[facing=east]", "setblock 4 -60 5 oak_log[axis=x]", "setblock 5 -59 5 glass",
        'setblock 6 -60 6 oak_sign[rotation=3]{front_text:{messages:["a","b","",""]}}')


def players(level):
    """What one permission level may do in each game mode, and what it is sent."""
    def run(work, binary, out):
        name = f"L{level}"
        server = Probe(work / "server", out, binary, [name, "watcher"])
        try:
            for mode in ("creative", "survival", "adventure", "spectator"):
                server.row("case", mode)
                server.set("gamerule random_tick_speed 0", "gamerule spawn_mobs false", *standing(name, mode))
                server.put(more=OLD)
                server.click(name, HERE)
                server.tell(HERE, mode=LOADING, name="new", who=name)
                server.ask(*READ, *STATES)
                server.tell(HERE, SAVE, name="new", size=(1, 1, 1), who=name)
                server.files(False)
                server.forget()
                server.act(name, "pick_item_from_block", at(*HERE) + b"\1")
                server.ask(f"data get entity {name} Inventory")
                server.dig(name, HERE)
                server.ask(*READ)
                server.set(f"setblock {SPOT} air", f'setblock {SPOT} jigsaw{{pool:"village/plains/villagers",final_state:"stone"}}', f"clear {name}")
                server.click(name, HERE)
                server.act(name, "set_jigsaw_block", jigsaw(HERE, "a:b", "c:d", "village/plains/villagers", "dirt", "aligned", 3, 4))
                server.ask(*READ)
                server.act(name, "pick_item_from_block", at(*HERE) + b"\1")
                server.ask(f"data get entity {name} Inventory")
                server.act(name, "jigsaw_generate", at(*HERE) + var(1) + b"\0", 0.3)
                server.ask(*READ, "execute if entity @e[type=villager]")
                server.set("kill @e[type=villager]", f"setblock {SPOT} air", f"setblock {SPOT} jigsaw")
                server.dig(name, HERE)
                server.ask(*READ)
                for item in ("structure_block", "jigsaw", 'structure_block[block_entity_data={id:"structure_block",name:"item",mode:"CORNER"}]',
                             'jigsaw[block_entity_data={id:"jigsaw",pool:"a:item"}]'):
                    server.set(f"setblock {SPOT} air", f"item replace entity {name} weapon.mainhand with {item}")
                    server.click(name, (2, -61, 2))
                    server.ask(*READ)
            server.row("case", "arrives")
            server.put(more='name:"hidden"')
            server.quit("watcher")
            server.enter("watcher")
        finally:
            server.stop()
    return run


def session(mode):
    """A creative operator with everything, and somebody watching."""
    def run(work, binary, out):
        server = Probe(work / "server", out, binary, ["L4", "watcher"])
        try:
            server.set(*standing(), "gamerule random_tick_speed 0", "gamerule spawn_mobs false", "kill @e[type=!player]",
                       "gamerule max_block_modifications 1000000", "tp watcher 0.5 -60 0.5")
            mode(server)
        finally:
            server.stop()
    run.__doc__ = mode.__doc__
    return run


@session
def actions(p):
    """Every action in every mode, and how the state and the data follow."""
    p.set(*SHED)
    for mode in range(4):
        for action in range(4):
            p.row("case", MODE[mode], action)
            p.put(more=OLD)
            p.tell(HERE, action, mode, "shed", (2, 0, 2), (3, 3, 3), data="note")
            p.ask(READ[0], *STATES)
    for state in MODE:
        for mode in ("SAVE", "LOAD", "CORNER", "DATA"):
            p.row("case", "state", state, mode)
            p.put(state, f'mode:"{mode}"')
            p.ask(READ[0], *STATES)
    p.row("case", "no data")
    p.set(f"setblock {SPOT} air", f"setblock {SPOT} structure_block")
    p.ask(READ[0], *STATES)
    p.row("case", "watched")
    p.put(more=OLD)
    p.set("setblock 2 -60 3 observer[facing=north]", "setblock 2 -60 4 note_block[note=1]", "setblock 3 -60 2 comparator[facing=west]", "setblock 1 -60 2 redstone_wire", wait=0.4)
    for mode in (LOADING, LOADING, SAVING):
        p.tell(HERE, UPDATE, mode, "shed", wait=0.4)
    p.row("case", "bad name")
    for name in ("Bad Name", ""):
        p.put(more=OLD)
        p.tell(HERE, UPDATE, LOADING, name, (1, 2, 3))
        p.ask(READ[0])
    p.row("case", "whose")
    p.set("setblock 1 -60 2 air", "setblock 2 -60 3 air", "setblock 2 -60 4 air", "setblock 3 -60 2 air")
    saver = 'mode:"SAVE",name:"mine",author:"somebody",posX:2,posY:0,posZ:2,sizeX:1,sizeY:1,sizeZ:1'
    p.set(f"setblock {SPOT} air", f"setblock {SPOT} structure_block[mode=save]{{{saver}}}", "setblock 1 -60 2 redstone_block", wait=0.4)
    p.set("setblock 1 -60 2 air")
    for size in (2, 1):
        p.put("load", 'mode:"LOAD",author:"another"')
        p.tell(HERE, LOAD, LOADING, "mine", (10, 0, 2), (size, 1, 1), wait=0.4)
        p.ask(READ[0])


@session
def limits(p):
    """Numbers past every limit, and places with no structure block."""
    p.set("forceload add 60 2", wait=1)
    p.put()
    for size in (-128, -1, 0, 1, 47, 48, 49, 127):
        p.row("case", "size", size)
        p.tell(HERE, size=(size, 1, 1), offset=(size, size, size))
        p.ask(READ[0])
    for value in (-1.0, 0.0, 0.25, 1.5, float("inf"), float("-inf"), float("nan")):
        p.row("case", "integrity", value)
        p.tell(HERE, integrity=value)
        p.ask(READ[0])
    for seed in (1, -1, 1 << 40, (1 << 63) - 1, -1 << 63):
        p.row("case", "seed", seed)
        p.tell(HERE, seed=seed)
        p.ask(READ[0])
    for mirror, rotation in ((1, 0), (2, 0), (0, 1), (0, 2), (0, 3), (2, 3)):
        p.row("case", "turn", mirror, rotation)
        p.tell(HERE, mirror=mirror, rotation=rotation)
        p.ask(READ[0])
    for flags in (0, 15, 16, 255):
        p.row("case", "flags", flags)
        p.tell(HERE, flags=flags)
        p.ask(READ[0])
    for label, change in (("long data", {"data": "d" * 128}), ("longer data", {"data": "d" * 129}), ("long name", {"name": "n" * 128}),
                          ("longer name", {"name": "n" * 129}), ("mode 4", {"mode": 4}), ("mode -1", {"mode": 0xFFFFFFFF}),
                          ("action 4", {"action": 4}), ("mirror 3", {"mirror": 3}), ("rotation 4", {"rotation": 4})):
        p.row("case", label)
        if "L4" not in p.people:
            p.enter("L4")
        p.put(more=OLD)
        p.tell(HERE, **change)
        p.ask(READ[0])
    if "L4" not in p.people:
        p.enter("L4")
    p.set("setblock 4 -60 2 chest", "setblock 60 -60 2 structure_block", "tp L4 0.5 -60 2.5 0 0")
    for place in ((4, -60, 2), (5, -60, 2), (5000, -60, 2), (2, 1000, 2), (60, -60, 2)):
        p.row("case", "place", *place)
        p.tell(place, SAVE, size=(1, 1, 1))
    p.ask("data get block 4 -60 2", "data get block 60 -60 2")
    p.files(False)


@session
def loose(p):
    """Data that no editor would write."""
    for more in ("sizeX:100,sizeY:-5,sizeZ:48", "posX:100,posY:-100,posZ:49", 'mode:"BAD"', 'mode:"save"', "mode:1", 'rotation:"CLOCKWISE_90"',
                 'rotation:"clockwise_90"', 'rotation:"BAD"', 'mirror:"LEFT_RIGHT"', 'mirror:"BAD"', "integrity:5f", "integrity:-1f", 'integrity:"x"',
                 'name:"Bad Name"', 'name:"other:thing"', 'name:"a:b:c"', "name:5", 'metadata:"note"', "seed:-5L", "powered:1b", 'author:"me"',
                 "ignoreEntities:0b", "showair:1b", "showboundingbox:0b", "strict:1b", "extra:1", 'CustomName:"box"', "integrity:0.1d", "sizeX:3.7d", 'name:""'):
        p.row("case", more)
        p.put(more=more)
        p.ask(READ[0], *STATES)
    p.put(more=OLD)
    p.set(f'data merge block {SPOT} {{mode:"CORNER",name:"merged",sizeX:99}}')
    p.ask(READ[0], *STATES)
    for orientation in ("north_up", "up_east", "down_west", "south_up"):
        for more in ("", 'joint:"aligned"', 'joint:"rollable"', 'joint:"bad"', 'name:"Bad Name",target:"x:y",pool:"a:b"', 'pool:"Bad Pool"', "final_state:5",
                     'final_state:"nope[",selection_priority:-3,placement_priority:9', 'selection_priority:"x",extra:1'):
            p.row("case", "jigsaw", orientation, more)
            p.set(f"setblock {SPOT} air", f"setblock {SPOT} jigsaw[orientation={orientation}]{{{more}}}")
            p.ask(READ[0])


def corners(p, *places, name="box", mode="CORNER"):
    for place in places:
        p.set(f'setblock {place} structure_block[mode={mode.lower()}]{{mode:"{mode}",name:"{name}"}}', wait=0)


@session
def detect(p):
    """Finding a structure's size from corner blocks."""
    p.set("forceload add -96 -96 111 111", wait=2)
    clear = "fill -20 -60 -20 20 -40 20 air"
    for label, places in (("none", ()), ("one", ("5 -60 5",)), ("one level", ("5 -60 2",)), ("one above", ("2 -50 2",)), ("one beside", ("3 -60 2",)),
                          ("two", ("5 -60 5", "9 -55 10")), ("two flat", ("5 -60 5", "9 -60 10")), ("two in a line", ("5 -60 5", "9 -60 5")),
                          ("two together", ("5 -60 5", "6 -59 6")), ("two behind", ("-5 -60 -5", "-9 -55 -10")), ("around", ("-5 -60 -5", "9 -50 10")),
                          ("three", ("5 -60 5", "9 -55 10", "12 -58 3")), ("four", ("5 -60 5", "9 -55 5", "5 -58 9", "-3 -59 0")),
                          ("column", ("5 -60 5", "5 -50 5"))):
        p.row("case", label)
        p.set(clear)
        corners(p, *places)
        p.put(more=OLD)
        p.tell(HERE, SCAN, name="box", offset=(7, 7, 7), size=(9, 9, 9), wait=0.4)
        p.ask(READ[0])
    for label, setup in (("other name", (("5 -60 5",), ("9 -55 10",), "other", "CORNER")), ("full name", (("5 -60 5",), ("9 -55 10",), "minecraft:box", "CORNER")),
                         ("other namespace", (("5 -60 5",), ("9 -55 10",), "other:box", "CORNER")), ("save block", (("5 -60 5",), ("9 -55 10",), "box", "SAVE")),
                         ("load block", (("5 -60 5",), ("9 -55 10",), "box", "LOAD")), ("state only", (("5 -60 5",), ("9 -55 10",), "box", "DATA"))):
        p.row("case", label)
        p.set(clear)
        corners(p, *setup[0])
        corners(p, *setup[1], name=setup[2], mode=setup[3])
        p.put(more=OLD)
        p.tell(HERE, SCAN, name="box", wait=0.4)
        p.ask(READ[0])
    # How far it looks, and how big a box it takes.
    for far in (47, 48, 49, 50, 79, 80, 81, 82):
        for sign in (1, -1):
            for axis in range(3) if sign > 0 and far > 78 else (0,):
                place = [2, -60, 2]
                place[axis] += far * sign
                p.row("case", "far", *place)
                p.set(clear)
                corners(p, " ".join(map(str, place)), "4 -57 5")
                p.put(more=OLD)
                p.tell(HERE, SCAN, name="box", wait=0.4)
                p.ask(READ[0])
                p.set(f"setblock {' '.join(map(str, place))} air", wait=0)


@session
def detect_names(p):
    """Scans with odd names, in other modes, high up and next to unloaded chunks."""
    p.set("forceload add -32 -32 47 47", wait=1)
    corners(p, "5 -60 5", "9 -55 10")
    for name in ("box", "", "Bad Name", "other:box", "minecraft:box"):
        p.row("case", "name", name)
        p.put(more=OLD)
        p.tell(HERE, SCAN, name=name, wait=0.4)
        p.ask(READ[0])
    for mode in (LOADING, CORNER, DATA):
        p.row("case", MODE[mode])
        p.put(more=OLD)
        p.tell(HERE, SCAN, mode, name="box", wait=0.4)
        p.ask(READ[0])
    p.row("case", "nameless corners")
    p.set("fill 3 -60 3 12 -50 12 air")
    corners(p, "5 -60 5", "9 -55 10", name="")
    p.tell(HERE, SCAN, name="", wait=0.4)
    p.ask(READ[0])
    p.row("case", "top of the world")
    corners(p, "5 319 5", "9 310 10")
    p.set(f'setblock 2 300 2 structure_block{{{OLD}}}')
    p.tell((2, 300, 2), SCAN, name="box", wait=0.4)
    p.ask("data get block 2 300 2")
    p.set("setblock 5 319 5 air", "setblock 9 310 10 air")
    p.row("case", "powered corner")
    p.set("fill 3 -60 3 12 -50 12 air", "setblock 5 -60 6 redstone_block")
    corners(p, "5 -60 5", "9 -55 10")
    p.tell(HERE, SCAN, name="box", wait=0.4)
    p.ask(READ[0], "data get block 5 -60 5")


@session
def power(p):
    """Redstone beside a block in each mode."""
    p.set(*SHED)
    p.put(more=OLD)
    p.tell(HERE, SAVE, name="shed", offset=(2, 0, 2), size=(3, 3, 3))
    block = 'mode:"%s",name:"%s",posX:10,posY:0,posZ:2,sizeX:%d,sizeY:%d,sizeZ:%d'
    clear = "fill 11 -60 3 16 -57 6 air"
    for mode in ("SAVE", "LOAD", "CORNER", "DATA"):
        for name, size in (("shed", 3), ("shed", 0), ("shed", 2), ("nope", 3), ("", 3), ("made", 3)):
            p.row("case", mode, name, size)
            p.set(clear, "setblock 1 -60 2 air")
            p.put(mode.lower(), block % (mode, name, size, size, size))
            p.set("setblock 1 -60 2 redstone_block", wait=0.4)
            p.ask(READ[0])
            p.files(False)
            p.set(clear, "setblock 1 -60 2 air")
            p.ask(READ[0])
    for label, line in (("already powered", 'powered:1b'), ("not powered", 'powered:0b')):
        p.row("case", label)
        p.set(clear, "setblock 1 -60 2 redstone_block", f"setblock {SPOT} air", f"setblock {SPOT} structure_block[mode=load]{{{block % ('LOAD', 'shed', 3, 3, 3)},{line}}}",
              wait=0.4)
        p.ask(READ[0])
        p.set("setblock 3 -60 2 redstone_block", wait=0.4)
        p.set("setblock 3 -60 2 air", wait=0.4)
        p.ask(READ[0])
    p.row("case", "edited while powered")
    p.set(clear)
    p.put("data", block % ("DATA", "shed", 3, 3, 3))
    p.tell(HERE, mode=LOADING, name="shed", offset=(10, 0, 2), size=(3, 3, 3), wait=0.4)
    p.ask(READ[0])
    p.set("setblock 1 -60 2 air", "setblock 1 -60 2 redstone_block", wait=0.4)
    p.ask(READ[0])
    p.set("setblock 1 -60 2 air", "setblock 4 -60 4 gold_block")
    for mode in ("save", "load", "corner", "data"):
        name = f"only_{mode}"
        p.row("case", "forgotten", mode)
        small = 'mode:"%s",name:"%s",posX:2,posY:0,posZ:2,sizeX:1,sizeY:1,sizeZ:1'
        for turn in ("save", mode):
            p.set("setblock 1 -60 2 air", clear)
            p.put(turn, small % (turn.upper(), name))
            p.set("setblock 1 -60 2 redstone_block", wait=0.4)
        p.set(f"place template {name} 12 -60 4", wait=0.4)
        p.ask("execute if block 12 -60 4 gold_block")
    p.row("case", "saved by power then loaded")
    p.forget()
    p.set("setblock 1 -60 2 air", clear, "setblock 4 -60 4 gold_block")
    p.put("save", 'mode:"SAVE",name:"pulse",posX:2,posY:0,posZ:2,sizeX:3,sizeY:3,sizeZ:3')
    p.set("setblock 1 -60 2 redstone_block", wait=0.4)
    p.files(False)
    p.set("place template pulse 12 -60 4", wait=0.4)
    p.tell(HERE, LOAD, LOADING, "pulse", (10, 0, 2), (3, 3, 3), wait=0.4)
    p.set("save-all flush", wait=1)
    p.files(False)


KINDS = {
    "order": ("setblock 4 -60 4 stone", "setblock 5 -60 4 chest", "setblock 6 -60 4 torch", "setblock 4 -60 5 oak_slab", "setblock 5 -60 5 water",
              "setblock 6 -60 5 barrel{Items:[{Slot:1b,id:stick,count:2}]}", "setblock 4 -60 6 sand", "setblock 5 -60 6 oak_fence", "setblock 6 -60 6 furnace",
              "setblock 4 -59 4 dirt", "setblock 5 -59 4 structure_void", "setblock 6 -59 5 barrier", "setblock 4 -58 6 oak_leaves[persistent=true]",
              "setblock 5 -58 5 bedrock", "setblock 6 -58 6 cave_air", "setblock 5 -58 6 light"),
    "special": ('setblock 4 -60 4 structure_block[mode=data]{mode:"DATA",metadata:"mark",name:"x"}', 'setblock 5 -60 4 structure_block[mode=save]{mode:"SAVE"}',
                'setblock 6 -60 4 jigsaw[orientation=up_east]{pool:"a:b",final_state:"stone"}', 'setblock 4 -60 5 command_block{Command:"say hi"}',
                'setblock 5 -60 5 spawner{RequiredPlayerRange:0,Delay:20,MinSpawnDelay:200,MaxSpawnDelay:800,SpawnCount:4,MaxNearbyEntities:6,SpawnRange:4,SpawnData:{entity:{id:"minecraft:pig"}},SpawnPotentials:[{data:{entity:{id:"minecraft:pig"}},weight:1}]}', 'setblock 6 -60 5 chest{LootTable:"minecraft:chests/igloo_chest",LootTableSeed:5L}',
                'setblock 4 -60 6 player_head{profile:{name:"x",id:[I;1,2,3,4]}}', 'setblock 5 -60 6 white_banner{CustomName:"flag"}',
                "setblock 6 -60 6 campfire", "setblock 4 -59 6 bell", "setblock 5 -59 6 beacon", "setblock 6 -59 6 ender_chest"),
}
CREATURES = ("summon item 4.5 -60 4.5 {Item:{id:stick,count:2},PickupDelay:32767,NoGravity:1b}", "summon armor_stand 5.5 -60 4.5 {NoGravity:1b,Rotation:[30f,0f]}",
             'summon item_frame 6 -60 6 {Facing:1b,block_pos:[I;6,-60,6],Item:{id:stick}}', "summon painting 4 -59 6 {facing:0b,block_pos:[I;4,-59,6],variant:kebab}",
             "summon marker 6.999 -59 6.999", "summon marker 7.0 -59 6.5", "summon marker 4 -60 4", "summon marker 3.999 -60 4.5",
             "summon experience_orb 5.5 -59 5.5 {NoGravity:1b}", "summon pig 5.5 -60 6.2 {NoAI:1b,Silent:1b,Passengers:[{id:chicken,NoAI:1b}]}",
             "summon tnt 4.5 -58 4.5 {NoGravity:1b,fuse:30000}", "summon lightning_bolt 5 -59 5")


@session
def saving(p):
    """What a saved structure holds, and in which order."""
    whole = {"name": "kind", "offset": (2, 0, 2), "size": (3, 3, 3)}
    for label, lines in KINDS.items():
        p.row("case", label)
        p.set("fill 4 -60 4 6 -58 6 air", *lines, wait=0.3)
        p.put()
        p.tell(HERE, SAVE, **whole)
        p.files()
    p.row("case", "over the last")
    p.set("fill 4 -60 4 6 -58 6 air")
    p.tell(HERE, SAVE, **whole)
    p.files()
    for size in ((0, 1, 1), (1, 0, 1), (0, 0, 0), (1, 1, 1), (3, 1, 2)):
        p.row("case", "size", *size)
        p.forget()
        p.tell(HERE, SAVE, name="kind", offset=(2, -1, 2), size=size)
        p.files()
    p.row("case", "over itself")
    p.forget()
    p.tell(HERE, SAVE, name="kind", offset=(0, 0, 0), size=(1, 1, 1))
    p.files()
    p.row("case", "turned")
    p.set(*SHED)
    p.tell(HERE, SAVE, **whole, mirror=1, rotation=1, integrity=0.1, seed=4)
    p.files()
    p.row("case", "outside the world")
    p.forget()
    p.set(f"setblock 2 -64 2 structure_block")
    p.tell((2, -64, 2), SAVE, name="low", offset=(0, -2, 0), size=(1, 3, 1))
    p.set(f"setblock 2 319 2 structure_block")
    p.tell((2, 319, 2), SAVE, name="high", offset=(1, -1, 0), size=(1, 3, 1))
    p.files()
    p.row("case", "in the way")
    p.forget()
    p.generated().mkdir()
    (p.generated() / "minecraft").write_text("a file")
    p.tell(HERE, SAVE, **whole)
    p.files(False)
    p.forget()
    (p.generated() / "minecraft/structure/kind.nbt").mkdir(parents=True)
    p.tell(HERE, SAVE, **whole)
    p.files(False)


@session
def kinds(p):
    """Every block in one structure, for the order they are saved in."""
    names = [name for name in json.loads((data / "reports/blocks.json").read_text())]
    p.set("tick freeze", "forceload add 0 0 63 63", "fill 4 -60 4 51 -60 51 air")
    for start in range(0, len(names), 100):
        p.set(*(f"setblock {4 + n % 48} -60 {4 + n // 48} {name} strict" for n, name in enumerate(names) if start <= n < start + 100), wait=0.3)
    p.put()
    p.tell(HERE, SAVE, name="kinds", offset=(2, 0, 2), size=(48, 1, 48), wait=1)
    p.files()


@session
def creatures(p):
    """Entities in a saved structure, and out of it again."""
    p.set("gamerule mob_drops false", "fill 3 -61 3 8 -61 8 stone", "tick freeze", *CREATURES)
    # Whoever comes too close takes the orb.
    p.set("tp watcher 5.5 -60 5.5", "tp L4 0.5 -60 2.5")
    p.put()
    whole = {"name": "zoo", "offset": (2, 0, 2), "size": (3, 3, 3)}
    p.tell(HERE, SAVE, **whole, flags=NO_ENTITIES)
    p.files()
    p.tell(HERE, SAVE, **whole, flags=0)
    p.files()
    for flags in (NO_ENTITIES, 0, STRICT):
        for mirror, rotation in ((0, 0), (1, 0), (2, 1), (0, 2), (0, 3)):
            p.row("case", flags, mirror, rotation)
            p.set("kill @e[type=!player]", "tp watcher 0.5 -60 0.5")
            p.tell(HERE, LOAD, LOADING, "zoo", (10, 0, 2), (3, 3, 3), mirror, rotation, flags=flags, wait=0.4)
            for kind in ("item", "armor_stand", "item_frame", "painting", "marker", "experience_orb", "pig", "chicken", "tnt"):
                # Vanilla saves a turn for a frame on the floor that no client shows.
                for key in ("Pos",) if kind == "item_frame" else ("Pos", "Rotation"):
                    p.ask(f"execute as @e[type={kind},limit=1] run data get entity @s {key}")
    # What hangs from a block, on every side of one. The dead only go once time moves.
    p.set("kill @e[type=!player]", "tick unfreeze", wait=1.5)
    p.set("tick freeze", "setblock 5 -59 5 stone", "tp watcher 0.5 -60 0.5")
    for face, x, y, z in ((0, 5, -60, 5), (1, 5, -58, 5), (2, 5, -59, 4), (3, 5, -59, 6), (4, 4, -59, 5), (5, 6, -59, 5)):
        p.set(f"summon item_frame {x} {y} {z} {{Facing:{face}b,ItemRotation:1b,block_pos:[I;{x},{y},{z}],Tags:[f{face}]}}", wait=0)
    for face, x, z in ((0, 5, 6), (1, 4, 5), (2, 5, 4), (3, 6, 5)):
        p.set(f"setblock 5 -60 5 stone", f"summon painting {x} -60 {z} {{facing:{face}b,block_pos:[I;{x},-60,{z}],variant:kebab,Tags:[p{face}]}}", wait=0)
    p.tell(HERE, SAVE, **{**whole, "name": "hung"}, flags=0)
    for mirror in range(3):
        for rotation in range(4):
            p.row("case", "hung", mirror, rotation)
            p.set("kill @e[type=!player]", "fill 12 -60 4 14 -58 6 air")
            p.tell(HERE, LOAD, LOADING, "hung", (10, 0, 2), (3, 3, 3), mirror, rotation, flags=0, wait=0.4)
            for tag in ("f0", "f1", "f2", "f3", "f4", "f5", "p0", "p1", "p2", "p3"):
                kept = ("Facing", "ItemRotation") if tag[0] == "f" else ("facing",)
                p.ask(*(f"data get entity @e[tag={tag},limit=1] {key}" for key in ("Pos", "block_pos", *kept)))
    p.row("case", "no blocks")
    p.set("kill @e[type=!player]", "fill 4 -60 4 6 -58 6 structure_void", "fill 12 -60 4 14 -58 6 stone",
          'summon marker 5.5 -59 5.5 {Tags:["ghost"]}', 'summon marker 6.5 -58 4.5 {Tags:["ghost"]}')
    p.tell(HERE, SAVE, **{**whole, "name": "ghosts"}, flags=0)
    p.files()
    for rotation, flags in ((0, 0), (1, 0), (0, NO_ENTITIES)):
        p.set("kill @e[type=marker]")
        p.tell(HERE, LOAD, LOADING, "ghosts", (10, 0, 2), (3, 3, 3), rotation=rotation, flags=flags, wait=0.4)
        p.ask("execute as @e[type=marker] run data get entity @s Pos")
    p.set("kill @e[type=marker]")
    p.ask("place template ghosts 12 -60 4", "execute as @e[type=marker] run data get entity @s Pos", wait=0.2)
    p.row("case", "same UUID twice")
    p.set("kill @e[type=!player]")
    for _ in range(2):
        p.tell(HERE, LOAD, LOADING, "zoo", (10, 0, 2), (3, 3, 3), flags=0, wait=0.4)
    p.ask("execute if entity @e[type=pig]", "execute if entity @e[type=chicken]", "execute if entity @e[type=marker]")
    p.set("kill @e[type=!player]", "place template zoo 12 -60 4", "place template zoo 12 -60 4", wait=0.4)
    p.ask("execute if entity @e[type=pig]")


NAMES = ("probe", "UPPER", "a b", "other:thing", "a/b/c", "../escape", "a/../b", "/abs", "a//b", "a/", ".", "..", "...", "con", "a:b:c", ":x", "x:", "",
         "minecraft:../x", "..:x", ".:x", "../..:x", "a.nbt", "~a", "a\\b", "\u00e9", "com1/x", "CON", "test:con", "a./b", "a/./b", "igloo/top", "aux.txt", "a/nul",
         "minecraft:..", "x" * 128, "y/" * 60 + "z", "-", "_", " probe", "probe ", "a\0b", "a\nb", "con:x", "lpt9.nbt")


@session
def names(p):
    """What a structure can be called and where that puts its file."""
    p.set("setblock 4 -60 4 stone")
    p.put()
    for name in NAMES:
        p.row("case", json.dumps(name))
        if "L4" not in p.people:
            p.enter("L4")
        p.forget()
        p.tell(HERE, SAVE, name=name, offset=(2, 0, 2), size=(1, 1, 1))
        p.ask(READ[0])
        p.files(False)
        p.tell(HERE, LOAD, LOADING, name=name, offset=(10, 0, 2), size=(1, 1, 1))
    for path in sorted(p.work.rglob("*.nbt")):
        p.row("stray", path.relative_to(p.work))


@session
def loading(p):
    """Every turn, integrity and flag, and when a load only prepares."""
    p.set("tick freeze", *SHED, "setblock 4 -59 4 torch", "setblock 5 -60 5 redstone_wire", "setblock 5 -60 6 oak_fence", wait=0.3)
    p.put()
    p.tell(HERE, SAVE, name="shed", offset=(2, 0, 2), size=(3, 3, 3))
    floor = ("fill 6 -60 -4 20 -57 12 air strict", "setblock 11 -60 4 oak_fence strict", "setblock 12 -60 4 water strict", "setblock 15 -60 5 redstone_lamp strict",
             "setblock 12 -57 4 sand strict")
    for size in ((0, 0, 0), (3, 3, 3), (2, 3, 3), (3, 3, 3)):
        p.row("case", "size", *size)
        p.set(*floor)
        p.tell(HERE, LOAD, LOADING, "shed", (10, 0, 2), size, wait=0.4)
        p.ask(READ[0])
    for mirror in range(3):
        for rotation in range(4):
            p.row("case", "turn", mirror, rotation)
            p.set(*floor)
            p.tell(HERE, LOAD, LOADING, "shed", (10, 0, 2), (3, 3, 3), mirror, rotation, wait=0.4)
    for integrity, seed in ((0.0, 0), (0.5, 7), (0.5, 7), (0.5, -8), (0.9999, 3), (0.1, 1 << 40), (1.0, 7)):
        for flags in (0, STRICT):
            p.row("case", "integrity", integrity, seed, flags)
            p.set(*floor)
            p.tell(HERE, LOAD, LOADING, "shed", (10, 0, 2), (3, 3, 3), integrity=integrity, seed=seed, flags=flags, wait=0.4)
    for flags in (STRICT, SHOW_AIR, SHOW_BOX):
        p.row("case", "flags", flags)
        p.set(*floor)
        p.tell(HERE, LOAD, LOADING, "shed", (10, 0, 2), (3, 3, 3), flags=flags, wait=0.4)
        p.ask("data get block 13 -60 4")
    p.row("case", "over the block itself")
    p.tell(HERE, LOAD, LOADING, "shed", (0, 0, 0), (3, 3, 3), wait=0.4)
    p.ask(READ[0])
    p.row("case", "from the jar")
    p.put()
    p.tell(HERE, LOAD, LOADING, "igloo/top", (10, 0, 2), (0, 0, 0), wait=0.4)
    p.ask(READ[0])
    p.tell(HERE, LOAD, LOADING, "igloo/top", (10, 0, 2), (7, 5, 8), wait=0.4)
    p.ask(READ[0])
    for name in ("nope", "Bad Name", "", "minecraft:shed", "other:shed"):
        p.row("case", "name", name)
        p.tell(HERE, LOAD, LOADING, name, (10, 0, 2), (3, 3, 3), wait=0.4)
        p.ask(READ[0])
    for offset in ((48, 0, 0), (-48, 48, -48), (0, -48, 0)):
        p.row("case", "offset", *offset)
        p.set(f"setblock {SPOT} air")
        p.put()
        p.tell(HERE, LOAD, LOADING, "shed", offset, (3, 3, 3), wait=0.6)


def saved_as(name, body, folder="structure"):
    def write(p):
        path = p.generated() / f"minecraft/{folder}/{name}.nbt"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(body)
    return write


def tag(value):
    """As `nbt`, with lists too: a Python list holds one kind of value."""
    if isinstance(value, list):
        items = [tag(child) for child in value]
        return b"\x09" + (items[0][:1] if items else b"\0") + struct.pack(">i", len(items)) + b"".join(item[1:] for item in items)
    if isinstance(value, float):
        return b"\x06" + struct.pack(">d", value)
    if isinstance(value, dict):
        body = b""
        for key, child in value.items():
            made = tag(child)
            body += made[:1] + struct.pack(">H", len(key)) + key.encode() + made[1:]
        return b"\x0a" + body + b"\0"
    return nbt(value)


def template(**changes):
    whole = {"size": [2, 1, 1], "palette": [{"id": "minecraft:stone"}, {"id": "minecraft:oak_log", "properties": {"axis": "x"}}],
             "blocks": [{"pos": [0, 0, 0], "state": 0}, {"pos": [1, 0, 0], "state": 1}], "entities": [], "DataVersion": version_of_data()} | changes
    whole = {key: value for key, value in whole.items() if value is not None}
    made = tag(whole)
    return made[:1] + b"\0\0" + made[1:]


def version_of_data():
    return json.loads((data / "version.json").read_text())["world_version"]


ODD = {
    "plain": template(), "raw": None, "empty": None, "junk": None, "cut": None,
    "no-size": template(size=None), "no-palette": template(palette=None), "no-blocks": template(blocks=None), "no-entities": template(entities=None),
    "no-version": template(DataVersion=None), "old-version": template(DataVersion=1), "last-version": template(DataVersion=4790), "new-version": template(DataVersion=99999),
    "old-palette": template(palette=[{"Name": "minecraft:stone"}, {"Name": "minecraft:oak_log", "Properties": {"axis": "x"}}]),
    "old-palette-old-version": template(palette=[{"Name": "minecraft:stone"}, {"Name": "minecraft:oak_log", "Properties": {"axis": "x"}}], DataVersion=4790),
    "bad-block": template(palette=[{"id": "minecraft:nope"}, {"id": "minecraft:stone"}]),
    "bad-property": template(palette=[{"id": "minecraft:oak_log", "properties": {"axis": "w", "no": "x"}}, {"id": "minecraft:stone"}]),
    "state-past-end": template(blocks=[{"pos": [0, 0, 0], "state": 5}, {"pos": [1, 0, 0], "state": 1}]),
    "state-negative": template(blocks=[{"pos": [0, 0, 0], "state": -1}, {"pos": [1, 0, 0], "state": 1}]),
    "outside": template(blocks=[{"pos": [5, 0, 0], "state": 0}, {"pos": [-2, 0, 0], "state": 1}]),
    "twice": template(blocks=[{"pos": [0, 0, 0], "state": 0}, {"pos": [0, 0, 0], "state": 1}]),
    "short-pos": template(blocks=[{"pos": [1], "state": 0}, {"state": 1}, {"pos": [1, 0, 0]}]),
    "zero-size": template(size=[0, 0, 0]), "negative-size": template(size=[-3, 1, 1]), "big-size": template(size=[20, 20, 20]), "short-size": template(size=[2]),
    "wide": template(size=[50, 1, 1], blocks=[{"pos": [0, 0, 0], "state": 0}, {"pos": [49, 0, 0], "state": 1}]),
    "palettes": template(palette=None, palettes=[[{"id": "minecraft:stone"}, {"id": "minecraft:dirt"}], [{"id": "minecraft:sand"}, {"id": "minecraft:gravel"}]]),
    "both-palettes": template(palettes=[[{"id": "minecraft:sand"}, {"id": "minecraft:gravel"}]]),
    "no-palettes": template(palette=None, palettes=[]),
    "bad-entity": template(entities=[{"pos": [0.5, 1.0, 0.5], "blockPos": [0, 1, 0], "nbt": {"id": "minecraft:nope"}}, {"pos": [0.5, 1.0, 0.5], "blockPos": [0, 1, 0]},
                                     {"pos": [0.5, 1.0, 0.5], "blockPos": [0, 1, 0], "nbt": {"id": "minecraft:marker"}}]),
    "entity-without-block": template(entities=[{"pos": [0.5, 1.0, 0.5], "nbt": {"id": "minecraft:marker"}}]),
    "block-data": template(palette=[{"id": "minecraft:chest"}, {"id": "minecraft:stone"}],
                           blocks=[{"pos": [0, 0, 0], "state": 0, "nbt": {"id": "minecraft:barrel", "CustomName": "box"}},
                                   {"pos": [1, 0, 0], "state": 1, "nbt": {"id": "minecraft:chest", "a": "b"}}]),
    "data-without-id": template(palette=[{"id": "minecraft:chest"}, {"id": "minecraft:chest"}],
                                blocks=[{"pos": [0, 0, 0], "state": 0, "nbt": {"CustomName": "box"}}, {"pos": [1, 0, 0], "state": 1, "nbt": {"id": "nope", "CustomName": "x"}}]),
    "extra": template(author="me", extra={"a": 1}),
}
ODD_BYTES = {"plain": gzip.compress(ODD["plain"]), "raw": ODD["plain"], "empty": b"", "junk": b"not a structure", "cut": gzip.compress(ODD["plain"])[:60]}


def odd(names):
    @session
    def run(p):
        p.put()
        for name in names:
            p.row("case", name)
            p.set("fill 8 -60 2 14 -57 6 air strict", "kill @e[type=marker]")
            saved_as(name, ODD_BYTES[name] if name in ODD_BYTES else gzip.compress(ODD[name]))(p)
            p.ask(f"place template {name} 12 -60 4", wait=0.1)
            p.ask("data get block 12 -60 4", "execute if entity @e[type=marker]")
            p.tell(HERE, LOAD, LOADING, name, (10, 0, 2), (0, 0, 0), wait=0.3)
            p.ask(READ[0])
    run.__doc__ = "Structure files no server wrote."
    return run


def placed(p, name):
    p.set("setblock 12 -60 4 air", wait=0)
    p.ask(f"place template {name} 12 -60 4", wait=0.2)
    p.gather()
    p.ask("execute if block 12 -60 4 gold_block", "execute if block 12 -60 4 stone")


@session
def swaps(p):
    """Files changed under a running server, which Glowberry may notice sooner."""
    def place(name):
        placed(p, name)
    p.row("case", "asked for before it exists")
    place("later")
    saved_as("later", gzip.compress(template(size=[1, 1, 1], palette=[{"id": "minecraft:gold_block"}], blocks=[{"pos": [0, 0, 0], "state": 0}])))(p)
    place("later")
    p.row("case", "changed on disk")
    saved_as("later", gzip.compress(template(size=[1, 1, 1], palette=[{"id": "minecraft:stone"}], blocks=[{"pos": [0, 0, 0], "state": 0}])))(p)
    place("later")
    p.row("case", "gone from disk")
    p.forget()
    place("later")
    p.set("reload", wait=2)
    place("later")
    p.row("case", "changed, reloaded")
    saved_as("fresh", gzip.compress(template(size=[1, 1, 1], palette=[{"id": "minecraft:gold_block"}], blocks=[{"pos": [0, 0, 0], "state": 0}])))(p)
    place("fresh")
    saved_as("fresh", gzip.compress(template(size=[1, 1, 1], palette=[{"id": "minecraft:stone"}], blocks=[{"pos": [0, 0, 0], "state": 0}])))(p)
    p.set("reload", wait=2)
    place("fresh")


@session
def files(p):
    """Files that come and go, the jar's own names and what is suggested."""
    p.set("setblock 4 -60 4 gold_block", "setblock 5 -60 4 stone")
    p.put()
    small = {"offset": (2, 0, 2), "size": (1, 1, 1)}

    def suggest(line):
        p.row("suggest", line)
        p.people["L4"].send("command_suggestion", var(1) + string(line))
        # A slow save's block data can still be on its way here.
        while (sent := p.people["L4"]._read_packet())[0] != "command_suggestions":
            p.got("L4", *sent)
        p.row("suggested", sent[1].hex())

    def place(name):
        placed(p, name)
    p.row("case", "the jar's name")
    p.tell(HERE, SAVE, name="igloo/top", **small)
    p.files(False)
    place("igloo/top")
    p.set("fill 8 -60 0 24 -50 16 air strict")
    p.row("case", "the jar's name before it was read")
    saved_as("igloo/middle", gzip.compress(template(size=[1, 1, 1], palette=[{"id": "minecraft:gold_block"}], blocks=[{"pos": [0, 0, 0], "state": 0}])))(p)
    place("igloo/middle")
    p.row("case", "folders")
    saved_as("olden", gzip.compress(template()), "structures")(p)
    place("olden")
    p.tell(HERE, SAVE, name="other:deep/one", **small)
    p.tell(HERE, SAVE, name="made", **small)
    saved_as("notes.txt", b"")(p)
    (p.generated() / "minecraft/structure/readme.txt").write_text("no")
    (p.generated() / "minecraft/structure/Upper.nbt").write_bytes(b"")
    p.files(False)
    for line in ("/place template ", "/place template ma", "/place template minecraft:ma", "/place template other:", "/place template dee", "/place template one",
                 "/place template igloo/", "/place template ol", "/place template fr", "/place template no", "/place template up"):
        suggest(line)
    for name in ("other:deep/one", "deep/one", "made", "notes.txt"):
        place(name)
    p.ask("place template made 12 -60 4 clockwise_90 front_back 0.5 3 strict", "place template made 5000 -60 4", "place template nope 12 -60 4", "place template igloo/top 12 -60 4", wait=0.1)


@session
def jigsaws(p):
    """The jigsaw editor's fields and what they make of the block."""
    p.set(f"setblock {SPOT} jigsaw")
    for label, change in (("plain", {}), ("all", {"name": "a:b", "target": "c:d/e", "pool": "village/plains/houses", "final": "oak_slab[type=top]", "joint": "aligned",
                                                  "selection": 5, "placement": -5}),
                          ("bad joint", {"joint": "nope"}), ("empty joint", {"joint": ""}), ("shouted joint", {"joint": "ALIGNED"}), ("no state", {"final": ""}),
                          ("bad state", {"final": "nope[["}), ("long state", {"final": "s" * 5000}), ("short ids", {"name": "x", "target": "y", "pool": "z"}),
                          ("limits", {"selection": 2 ** 31 - 1, "placement": -2 ** 31}), ("bad name", {"name": "Bad Name"}), ("bad pool", {"pool": "Bad:Pool"}),
                          ("bad target", {"target": "a b"}), ("empty name", {"name": ""})):
        p.row("case", label)
        if "L4" not in p.people:
            p.enter("L4")
            p.set(*standing())
        p.act("L4", "set_jigsaw_block", jigsaw(HERE, **change))
        p.ask(READ[0])
    if "L4" not in p.people:
        p.enter("L4")
        p.set(*standing())
    p.row("case", "elsewhere")
    p.act("L4", "set_jigsaw_block", jigsaw((3, -60, 2)))
    p.put()
    p.act("L4", "set_jigsaw_block", jigsaw(HERE))
    p.act("L4", "jigsaw_generate", at(*HERE) + var(1) + b"\0")
    p.ask(READ[0])
    p.set(f"setblock {SPOT} jigsaw")
    p.tell(HERE)
    p.ask(READ[0])
    orientations = ("down_east", "down_north", "down_south", "down_west", "up_east", "up_north", "up_south", "up_west", "west_up", "east_up", "north_up", "south_up")
    for yaw in (0, 90, 180, 270):
        for label, pos, face, hit in (("floor", (2, -61, 2), 1, SPOT), ("roof", (2, -58, 2), 0, "2 -59 2"), ("north", (2, -59, 4), 2, "2 -59 3"),
                                      ("south", (2, -59, 0), 3, "2 -59 1"), ("west", (3, -59, 2), 4, "2 -59 2"), ("east", (1, -59, 2), 5, "2 -59 2")):
            p.row("case", "place", yaw, label)
            p.set("fill 1 -60 0 3 -58 4 air", f"setblock {' '.join(map(str, pos))} stone", f"tp L4 0.5 -60 2.5 {yaw} 0")
            p.hold("L4", stack("jigsaw"))
            p.click("L4", pos, face)
            p.ask(f"data get block {hit}", *(f"execute if block {hit} jigsaw[orientation={way}]" for way in orientations))


@session
def memory(p):
    """How long a structure that only redstone saved can still be loaded."""
    began = time.time()
    p.set("setblock 4 -60 4 gold_block")

    def pulse(name):
        p.set("setblock 1 -60 2 air", f"setblock {SPOT} air",
              f'setblock {SPOT} structure_block[mode=save]{{mode:"SAVE",name:"{name}",posX:2,posY:0,posZ:2,sizeX:1,sizeY:1,sizeZ:1}}',
              "setblock 1 -60 2 redstone_block", wait=0)

    def there(name):
        p.set(f"setblock 12 -60 4 air", f"place template {name} 12 -60 4", wait=0)
        p.ask("execute if block 12 -60 4 gold_block")
    for age in ("a2", "a4", "a6", "a8", "a10", "a12", "a14", "a16", "a20", "a25", "a30", "kept", "reloaded", "flushed"):
        pulse(age)
    p.set("save-all flush", wait=0.5)
    there("flushed")
    for age in (2, 4, 6, 8, 10, 12, 14, 16, 20, 25, 30):
        while time.time() < began + 1.5 + age:
            time.sleep(0.1)
        there("kept")
        there(f"a{age}")
    p.set("reload", wait=2)
    there("kept")
    there("reloaded")


def generate(cases):
    @session
    def run(p):
        p.set("forceload add -48 -48 63 63", wait=1)
        for label, orientation, more, levels, keep in cases:
            p.row("case", label, orientation, levels, keep)
            for y in range(-60, -30, 6):
                p.set(f"fill -48 {y} -48 63 {y + 5} 63 air strict", wait=0)
            p.set("fill -48 -61 -48 63 -61 63 grass_block strict", "kill @e[type=!player]")
            p.set(f"setblock {SPOT} jigsaw[orientation={orientation}]{{{more}}}")
            p.act("L4", "jigsaw_generate", at(*HERE) + var(levels & 0xFFFFFFFF) + bytes([keep]), 1)
            p.ask(*READ)
            if "L4" not in p.people:
                p.enter("L4")
                p.set(*standing())
    run.__doc__ = "Generating from a jigsaw block."
    return run


# Houses mix in random blocks, so these are the pools that come out alike.
STREETS = 'pool:"village/plains/streets",target:"street",name:"street",final_state:"dirt_path"'
GENERATE = (
    [("street", way, STREETS, 1, keep) for way in ("north_up", "east_up", "south_up", "west_up") for keep in (0, 1)],
    [("street", "north_up", STREETS, levels, 0) for levels in (0, 1, -1)] + [
        ("down", "down_east", STREETS, 1, 0),
        ("rolls", "up_north", 'pool:"trial_chambers/chamber/end",target:"nope"', 2, 0),
        ("no pool", "north_up", 'pool:"empty"', 1, 0), ("unknown pool", "north_up", 'pool:"nope:nope"', 1, 0),
        ("unknown target", "north_up", 'pool:"village/plains/streets",target:"nope",final_state:"gold_block"', 1, 0),
        ("plain", "north_up", "", 1, 0)],
    [("villager up", way, 'pool:"village/plains/villagers",target:"bottom",final_state:"gold_block",joint:"%s"' % joint, 1, 0)
     for way in ("up_north", "up_east", "up_south", "up_west", "north_up", "down_north") for joint in ("rollable", "aligned")],
)


def dimensions(work, binary, out):
    """Place overworld structures above the terrain generator's ceiling."""
    p = Probe(work / "server", out, binary, ["L4"])
    try:
        p.set("gamemode creative L4", "tick freeze", "gamerule spawn_mobs false", "gamerule show_advancement_messages false")
        for dimension in ("the_end", "the_nether"):
            run = f"execute in {dimension} run"
            p.row("case", dimension, "floor")
            p.set(f"{run} forceload add 288 288 367 367")
            p.arrive("L4", f"{run} tp L4 328 160 328", {(x, z) for x in range(18, 23) for z in range(18, 23)})
            p.set(f"{run} fill 296 159 296 359 159 359 grass_block strict", wait=1)
            p.row("case", dimension, "structure")
            p.act("L4", "chat_command", string("place structure swamp_hut 304 190 304"), 2)
            p.row("case", dimension, "jigsaw")
            p.act("L4", "chat_command", string("place jigsaw village/plains/streets street 1 344 160 344"), 2)
            p.row("case", dimension, "generate")
            p.set(f"{run} setblock 328 160 326 jigsaw[orientation=north_up]{{{STREETS}}}")
            p.act("L4", "jigsaw_generate", at(328, 160, 326) + var(1) + bytes([1]), 2)
            p.ask(f"{run} data get block 328 160 326")
    finally:
        p.stop()

    # Ignore natural terrain ticks below the plot. The templates write into
    # several chunks, including ones either side of the specified positions.
    for dimension in ("the_end", "the_nether"):
        raw = next((p.work / "world").rglob(f"{dimension}/region/r.0.0.mca")).read_bytes()
        for x in range(18, 23):
            for z in range(18, 23):
                chunk = saved_chunk(raw, x, z)
                p.row("saved", dimension, x, z, "structures", json.dumps(chunk["structures"], sort_keys=True))
                for key in ("block_entities", "block_ticks", "fluid_ticks"):
                    for entry in chunk.get(key, []):
                        if entry["y"] >= 159:
                            p.row("saved", dimension, x, z, key, json.dumps(entry, sort_keys=True))


def restart(work, binary, out):
    """What a stop keeps, and what it forgets."""
    server = Probe(work / "server", out, binary, ["L4"])
    try:
        server.set("gamerule random_tick_speed 0", *standing(), *SHED)
        server.put()
        server.tell(HERE, SAVE, name="shed", offset=(2, 0, 2), size=(3, 3, 3), flags=0)
        server.set("setblock 1 -60 8 redstone_block", 'setblock 2 -60 8 structure_block[mode=save]{mode:"SAVE",name:"pulse",posX:2,posZ:-4,posY:0,sizeX:3,sizeY:3,sizeZ:3}',
                   "setblock 1 -60 8 air", "setblock 1 -60 8 redstone_block", wait=0.4)
        server.files(False)
        # On its own, or the tick decides whether anyone sees it before it goes.
        server.set("place template pulse 12 -60 4", wait=0.4)
        server.set("fill 12 -60 4 15 -57 8 air", 'setblock 2 -60 4 jigsaw[orientation=up_east]{pool:"a:b",joint:"aligned"}')
    finally:
        server.stop()
    server.files(False)
    server.start(work / "server", out, binary, ["L4"], {})
    try:
        server.row("case", "started again")
        server.ask(READ[0], "data get block 2 -60 8", "data get block 2 -60 4")
        server.set("place template shed 12 -60 4", wait=0.4)
        server.set("fill 12 -60 4 15 -57 8 air")
        server.set("place template pulse 12 -60 4", wait=0.4)
        server.tell(HERE, LOAD, LOADING, "shed", (10, 0, 2), (3, 3, 3), wait=0.4)
        server.set("setblock 1 -60 8 air", "setblock 1 -60 8 redstone_block", wait=0.4)
        server.files(False)
    finally:
        server.stop()


RANDOM = ("UUID", "Motion", "attributes", "LastExecution", "EggLayTime")
# What Glowberry doesn't save: a pig's boost and the empty entry of the bolt in CREATURES.
UNSAVED = ("item_based_steering",)
BOLT = {"nbt": {}, "blockPos": [1, 1, 1], "pos": [1.5, 1.0, 1.5]}
# What the script did, which is the same on both sides.
GIVEN = ("start", "act", "console", "join", "leave", "suggest")


def plain(value):
    if isinstance(value, dict):
        return {key: plain(child) for key, child in value.items() if key not in RANDOM + UNSAVED}
    return [plain(child) for child in value if child != BOLT] if isinstance(value, list) else value


def suggestions(body):
    """The part of the line a completion replaces and what with. Clients sort them."""
    stream = io.BytesIO(body)
    number(stream)
    replaced = [number(stream), number(stream)]
    offered = []
    for _ in range(number(stream)):
        offered.append(stream.read(number(stream)).decode())
        assert stream.read(1) == b"\0", "a template has no tooltip"
    return [*replaced, *sorted(offered)]


def cases(path):
    """What each case came to, however its packets fell between the ticks.
    What the script did before the first one is a case of its own."""
    found = {}
    now = found.setdefault("before", {})
    for line in Path(path).read_text().splitlines():
        kind, *fields = line.split("\t")
        if kind == "case":
            now = found.setdefault(" ".join(fields), {})
        elif kind == "blocks":
            who, *cells = fields[0], *fields[1].split()
            now.setdefault(f"blocks {who}", {}).update(cell.split("=") for cell in cells)
        elif kind == "got":
            who, packet, body = fields
            what = "gone" if packet == "disconnect" else plain(json.loads(body))
            if packet == "system_chat" and "multiplayer.player.joined" in body:
                continue
            # Digging sends one a tick.
            if packet == "level_event" and what in now.get(f"{who} {packet}", []):
                continue
            # Only messages have an order of their own.
            key = f"{who} {packet}" + (f" {what[:3]}" if packet == "block_entity_data" else "")
            now.setdefault(key, []).append(what)
        elif kind == "log":
            # Only the answers, some of which come late, not why a file couldn't be read. NBT in it lists its keys in the order of a Java map.
            _, answer, said = fields[1].partition("System chat: ")
            if answer:
                now.setdefault("log", []).append(sorted(re.split(r"[,{}\[\]] *", said)))
        elif kind == "file":
            whole = fields[1:] and fields[1].startswith("{")
            now.setdefault("file", []).append([fields[0], plain(json.loads(fields[1])) if whole else fields[1:]])
        elif kind == "saved":
            found.setdefault("saved plots", {}).setdefault("saved", []).append(fields)
        elif kind == "stray":
            now.setdefault("stray", []).append(fields[0])
        elif kind == "suggested":
            now.setdefault("suggested", []).append(suggestions(bytes.fromhex(fields[0])))
        elif kind not in GIVEN:
            raise ValueError(f"nothing compares the {kind!r} rows in {path}")
    for now in found.values():
        for key, rows in now.items():
            # An answer that waited for the disk can come a line late.
            if key.endswith("add_entity") or key in ("log", "saved"):
                rows.sort(key=str)
    return found


def compare(expected, actual):
    """Prints what differs and returns how many things do."""
    expected, actual = cases(expected), cases(actual)
    different = 0
    for case in expected | actual:
        ours, theirs = actual.get(case, {}), expected.get(case, {})
        for key in theirs | ours:
            a, b = theirs.get(key), ours.get(key)
            if a == b:
                continue
            different += 1
            print(f"{case}: {key}")
            if isinstance(a, dict) and isinstance(b, dict):
                a, b = ({at: state for at, state in one.items() if other.get(at) != state} for one, other in ((a, b), (b, a)))
            elif isinstance(a, list) and isinstance(b, list):
                a, b = [x for x in a if x not in b] or a, [x for x in b if x not in a] or b
            for name, side in (("vanilla  ", a), ("glowberry", b)):
                print(f"  {name} {json.dumps(side)[:1500]}")
    return different


half = len(ODD) // 2
MODES = {f"players-{level}": players(level) for level in range(5)} | {
    "actions": actions, "limits": limits, "loose": loose, "detect": detect, "detect-names": detect_names, "power": power, "saving": saving,
    "kinds": kinds, "creatures": creatures, "names": names, "loading": loading, "odd-0": odd(list(ODD)[:half]), "odd-1": odd(list(ODD)[half:]), "files": files, "swaps": swaps,
    "dimensions": dimensions, "jigsaws": jigsaws, "memory": memory, "restart": restart} | {f"generate-{n}": generate(cases) for n, cases in enumerate(GENERATE)}

# Glowberry sees these change without a `/reload`, or they are here to read.
UNLIKE = ("swaps", "memory", "kinds")

if __name__ == "__main__":
    replay = os.getenv("GLOWBERRY_STRUCTURE_BLOCK_TRACE")
    if sys.argv[1] == "compare":
        sys.exit(bool(compare(*sys.argv[2:4])))
    if replay:
        binary = str(Path(sys.argv[1]).resolve())
        recorded = [mode for mode in MODES if mode not in UNLIKE and (Path(replay) / mode / f"{mode}.tsv").exists()]
        assert recorded, f"no recordings in {replay}"
        with scratch() as temp:
            def drive(mode):
                run = [sys.executable, __file__, f"{temp}/{mode}", mode, binary]
                subprocess.run(run, check=True, env={key: value for key, value in os.environ.items() if key != "GLOWBERRY_STRUCTURE_BLOCK_TRACE"})
                return Path(temp) / mode / f"{mode}.tsv"
            with ThreadPoolExecutor(4) as pool:
                different = {mode: compare(Path(replay) / mode / f"{mode}.tsv", ours) for mode, ours in zip(recorded, pool.map(drive, recorded))}
        for mode in filter(different.get, different):
            print(f"FAIL_CASE {mode}")
        failed = sum(map(bool, different.values()))
        print(f"DRIVE_RESULT {len(different) - failed} {failed}")
        sys.exit(bool(failed))
    target = Path(sys.argv[1]).resolve()
    target.mkdir(parents=True, exist_ok=True)
    with (target / f"{sys.argv[2]}.tsv").open("x") as trace:
        MODES[sys.argv[2]](target, sys.argv[3] if len(sys.argv) > 3 else None, trace)
