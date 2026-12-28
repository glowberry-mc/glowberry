"""Record vanilla's /setblock, /fill, /clone, /fillbiome and /place.

Usage: world_edit.py <fresh directory> <mode> [server binary]
See MODES at the end for the modes. Set GLOWBERRY_SERVER_JAR to use another jar.

The world's ticks are frozen, so each command's effect is seen on its own. The
order in which blocks change is the redstone probe's to record. Rows, besides
those locations.py writes, all start with `saw` and a client's name: `blocks`
are the states it was sent, sorted by position, `data` a block entity, `event`
a level event, `entity` a new entity and `biomes` a whole biome packet.
"""
import io
import json
from pathlib import Path
import struct
import sys
import time
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parent))
import teleport  # noqa: E402
from locations import payload  # noqa: E402
from teleport import Probe, unpack  # noqa: E402
from tick_end import number, string, var  # noqa: E402

ORIGIN = "0.5 -60 0.5"


def signed(value, bits):
    return value - (1 << bits) if value >> (bits - 1) & 1 else value


def block_pos(packed):
    packed &= (1 << 64) - 1
    return signed(packed >> 38, 26), signed(packed & 0xFFF, 12), signed(packed >> 12 & 0x3FFFFFF, 26)


class Watcher(teleport.Viewer):
    """Keeps what a client is told about blocks and biomes."""

    def __init__(self, probe, name):
        super().__init__(probe, name)
        self.blocks = {}

    def take(self, name, body):
        s = io.BytesIO(body)
        if name == "block_update":
            at = block_pos(unpack(s, "q")[0])
            self.blocks[at] = number(s)
        elif name == "section_blocks_update":
            packed = unpack(s, "q")[0] & (1 << 64) - 1
            x, z, y = signed(packed >> 42, 22), signed(packed >> 20 & 0x3FFFFF, 22), signed(packed & 0xFFFFF, 20)
            for _ in range(number(s)):
                entry = long(s)
                at = entry & 0xFFF
                self.blocks[x * 16 + (at >> 8), y * 16 + (at & 15), z * 16 + (at >> 4 & 15)] = entry >> 12
        elif name == "block_entity_data":
            at = block_pos(unpack(s, "q")[0])
            kind = number(s)
            tag = s.read(1)[0]
            shown = payload(s, tag) if tag else None
            self.rows.append(("data", *at, kind, json.dumps(shown, sort_keys=True)))
        elif name == "level_event":
            event, at, value = unpack(s, "iqi")
            self.rows.append(("event", event, *block_pos(at), value))
        elif name == "chunks_biomes":
            self.rows.append(("biomes", body.hex()))
        elif name == "add_entity":
            number(s)
            s.read(16)
            kind = number(s)
            self.rows.append(("entity", kind, *(round(n, 4) for n in unpack(s, "3d"))))

    def flush(self):
        if self.blocks:
            self.rows.insert(0, ("blocks", " ".join(
                f"{x},{y},{z}={state}" for (x, y, z), state in sorted(self.blocks.items()))))
        self.blocks = {}
        super().flush()


def long(s):
    value = shift = 0
    while True:
        byte = s.read(1)[0]
        value |= (byte & 127) << shift
        if byte < 128:
            return value
        shift += 7


class Edit(Probe):
    watcher = Watcher

    def do(self, line):
        super().do(line)
        self.unsettled = True

    def join(self, name="Alice", at=ORIGIN):
        view = int(self.properties.get("view-distance", 5))
        client = super().join(name, at)
        # Without its settings a client only asks to see two chunks away.
        client.send("client_information", string("en_us") + struct.pack(">b", view) + bytes([0, 1, 0, 1, 0, 1, 0]))
        while len(client.chunks) < (view * 2 + 1) ** 2:
            self.server.idle(0.1)
            client.barrier()
        return client

    def ask(self, *commands):
        for command in commands:
            if self.unsettled:
                self.settle()
                self.unsettled = False
            self.tp(command)
            print(command, "->", *(row for row in self.last))

    def __init__(self, *args, **properties):
        self.unsettled = False
        self.properties = properties
        super().__init__(*args, **properties)
        write = self.server.row
        self.last = []

        def row(*cells):
            if cells[0] == "command":
                self.last = []
            elif cells[0] == "reply":
                self.last.append(cells[-1])
            elif cells[0] in ("outcome", "saw"):
                self.last.append(" ".join(map(str, cells))[:200])
            write(*cells)
        self.row = row

    def clear(self):
        super().clear()
        for viewer in self.viewers:
            viewer.blocks = {}

    def load(self, x1, z1, x2, z2, dimension="overworld"):
        self.do(f"execute in {dimension} run forceload add {x1} {z1} {x2} {z2}")
        self.row("loaded", dimension, x1, z1, x2, z2)
        while not self.server.matches(f"in {dimension} if loaded {x1} 0 {z1} if loaded {x2} 0 {z2}"):
            time.sleep(0.2)
        self.server.idle(1)


def session(others=(), **properties):
    def wrap(mode):
        def run(work, binary, out):
            probe = Edit(work, out, binary, **properties)
            try:
                probe.join()
                for name, at in others:
                    probe.join(name, at)
                probe.freeze()
                probe.settle()
                probe.clear()
                mode(probe)
            finally:
                probe.stop()
        return run
    return wrap


CHEST = 'chest{Items:[{Slot:0b,id:"minecraft:diamond",count:%d}]}'


@session()
def setblock(p):
    p.load(0, 0, 31, 31)
    at = "setblock 8 -60 8"
    p.ask(f"{at} stone", f"{at} stone", f"{at} stone strict", f"{at} stone keep", f"{at} stone destroy",
          f"{at} stone replace", f"{at} dirt strict", f"{at} dirt keep", f"{at} air", f"{at} air", f"{at} air strict",
          f"{at} air destroy", f"{at} air keep", f"{at} cave_air", f"{at} air", f"{at} void_air", f"{at} stone keep",
          f"{at} {CHEST % 3}", f"{at} {CHEST % 3}", f"{at} {CHEST % 4}", f"{at} {CHEST % 4} strict",
          f"{at} {CHEST % 5} strict", f"{at} {CHEST % 5} keep", f"{at} {CHEST % 6} destroy", f"{at} chest",
          f"{at} chest[facing=east]", f"data get block 8 -60 8", f"{at} barrel", f"data get block 8 -60 8",
          f"{at} stone{{a:1}}", f"{at} stone{{a:1}}", f"{at} chest{{Items:5}}", f"data get block 8 -60 8",
          f"{at} chest{{id:\"minecraft:barrel\",x:4,foo:1b,CustomName:\"Box\"}}", f"data get block 8 -60 8",
          f"{at} oak_sign{{front_text:{{messages:[\"a\",\"b\",\"c\",\"d\"]}}}}",
          f"{at} oak_sign[rotation=4]", f"data get block 8 -60 8", f"{at} oak_wall_sign", f"{at} spawner",
          f"{at} spawner{{SpawnData:{{entity:{{id:\"minecraft:pig\"}}}}}}", f"{at} air destroy",
          f"{at} water", f"{at} water", f"{at} stone keep", f"{at} oak_slab[waterlogged=true]", f"{at} air destroy",
          f"{at} lava", f"{at} water", f"{at} air", f"{at} fire", f"{at} soul_fire", f"{at} fire strict", f"{at} air")
    p.ask("setblock 10 -60 8 stone", "setblock 9 -60 8 oak_fence", "setblock 9 -60 8 oak_fence", "setblock 9 -60 8 oak_fence strict",
          "setblock 9 -60 8 oak_fence[west=true] strict", "setblock 9 -60 8 oak_fence keep", "setblock 9 -60 8 air",
          "setblock 9 -55 8 torch", "setblock 9 -55 8 torch", "setblock 9 -55 8 air", "setblock 9 -55 8 oak_door[half=lower]",
          "setblock 9 -55 8 oak_door[half=upper]", "setblock 9 -55 8 air", "setblock 9 -55 8 oak_wall_sign[facing=north]",
          "setblock 9 -55 8 sand", "setblock 9 -55 8 sugar_cane", "setblock 9 -55 8 air",
          "setblock 9 -55 8 red_bed[part=head,facing=east]", "setblock 9 -55 8 air",
          "setblock 9 -55 8 moving_piston", "setblock 9 -55 8 piston_head", "setblock 9 -55 8 air",
          "setblock 9 -55 8 nether_portal", "setblock 9 -55 8 end_portal", "setblock 9 -55 8 bubble_column", "setblock 9 -55 8 air")
    p.ask("setblock 8 319 8 stone", "setblock 8 320 8 stone", "setblock 8 -64 8 stone", "setblock 8 -65 8 stone",
          "setblock 8 2047 8 stone", "setblock 8 -2048 8 stone", "setblock 8 20000000 8 stone", "setblock 8 20000001 8 stone",
          "setblock 1000 -60 1000 stone", "setblock 1000 500 1000 stone", "setblock 29999999 0 0 stone",
          "setblock 30000000 0 0 stone", "setblock -30000000 0 0 stone", "setblock -30000001 0 0 stone",
          "setblock 30000000 0 0 stone", "setblock 2147483647 0 0 stone", "setblock 2147483648 0 0 stone",
          "execute in the_nether run setblock 0 0 0 stone", "execute in the_end run setblock 0 0 0 stone",
          "setblock ~8 ~-1 ~9 stone", "setblock ~8.7 ~ ~9.2 stone", "setblock ^3 ^ ^9 stone", "setblock 8.5 -60 9 stone",
          "setblock 8 -60 9", "setblock 8 -60 nonsense", "setblock 8 -60 9 nonsense", "setblock 8 -60 9 stone[a=b]",
          "setblock 8 -60 9 oak_slab[type=nope]", "setblock 8 -60 9 oak_slab[type=top,type=top]", "setblock 8 -60 9 #wool",
          "setblock 8 -60 9 stone nope", "setblock 8 -60 9 stone strict destroy", "setblock 8 -60 9 stone outline",
          "setblock 8 -60 9 stone {}", "setblock 8 -60 9 chest{", "setblock 8 -60 9 oak_slab[")


@session()
def fill(p):
    p.load(0, 0, 63, 63)
    box = "fill 4 -60 4 8 -56 8"
    p.ask(f"{box} stone", f"{box} stone", f"{box} stone strict", f"{box} stone destroy", f"{box} stone keep",
          "fill 4 -60 4 6 -58 6 dirt", f"{box} stone", f"{box} dirt keep", f"{box} dirt replace", f"{box} dirt outline",
          f"{box} stone outline", f"{box} stone outline", f"{box} stone hollow", f"{box} stone hollow", f"{box} glass hollow",
          f"{box} air", f"{box} air", f"{box} air hollow", f"{box} air destroy", f"{box} stone hollow",
          "fill 4 -60 4 5 -59 5 glass hollow", "fill 4 -60 4 8 -60 8 glass outline", "fill 4 -60 4 8 -60 8 dirt hollow",
          "fill 6 -58 6 6 -58 6 gold_block hollow", "fill 6 -58 6 6 -58 6 gold_block hollow",
          f"{box} stone replace dirt", f"{box} dirt replace #minecraft:stone_ore_replaceables", f"{box} dirt replace #base_stone_overworld",
          f"{box} dirt replace gravel", f"{box} dirt replace dirt", f"{box} glass replace #dirt outline",
          f"{box} glass replace #dirt hollow", f"{box} gold_block replace glass strict", f"{box} glass replace gold_block destroy",
          f"{box} glass replace #nope", f"{box} glass replace nope", f"{box} glass replace stone keep", f"{box} glass replace stone replace",
          f"{box} glass outline strict", f"{box} glass strict outline", f"{box} air",
          "fill 4 -60 4 8 -60 8 oak_slab", "setblock 5 -60 5 oak_slab[type=top]", "setblock 6 -60 5 oak_slab[type=double]",
          "fill 4 -60 4 8 -60 8 stone replace oak_slab[type=top]", "fill 4 -60 4 8 -60 8 stone replace #slabs[type=double]",
          "fill 4 -60 4 8 -60 8 stone replace #slabs[nope=double]", "fill 4 -60 4 8 -60 8 stone replace oak_slab[type=nope]",
          "fill 4 -60 4 8 -60 8 stone replace oak_slab[nope=1]", "fill 4 -60 4 8 -60 8 stone replace oak_slab",
          "fill 4 -60 4 8 -60 8 " + CHEST % 3, "fill 4 -60 4 8 -60 8 " + CHEST % 3, "fill 4 -60 4 5 -60 5 " + CHEST % 4,
          "fill 4 -60 4 8 -60 8 " + CHEST % 3 + " strict",
          "fill 4 -60 4 5 -60 4 " + CHEST % 7, "fill 4 -60 4 8 -60 8 barrel replace " + CHEST % 7,
          "fill 4 -60 4 8 -60 8 barrel replace chest{Items:[{id:\"minecraft:diamond\"}]}",
          "setblock 4 -60 4 " + CHEST % 5, "fill 4 -60 4 8 -60 8 barrel replace chest{Items:[{count:4}]}",
          "fill 4 -60 4 8 -60 8 barrel replace #copper_chests{Items:[]}", "fill 4 -60 4 8 -60 8 barrel replace chest{Items:[{count:5}]}",
          "fill 4 -60 4 8 -60 8 stone replace barrel{Items:[]}", "fill 4 -60 4 8 -60 8 stone replace barrel{}",
          "fill 4 -60 4 8 -60 8 stone{a:1}", "fill 4 -60 4 8 -60 8 dirt replace stone{a:1}", "fill 4 -60 4 8 -60 8 dirt replace stone{}",
          "fill 4 -60 4 8 -60 8 air destroy",
          "fill 4 -60 4 4 -60 8 torch", "fill 4 -55 4 4 -55 8 torch", "fill 4 -55 4 4 -55 8 torch", "fill 4 -55 4 4 -55 8 air",
          "fill 4 -60 4 4 -60 8 oak_fence", "fill 4 -60 4 4 -60 8 oak_fence", "fill 4 -60 4 4 -60 8 oak_fence strict",
          "fill 5 -60 4 5 -60 8 oak_fence", "fill 4 -60 4 5 -60 8 air")
    p.ask("fill 8 -56 8 4 -60 4 stone", "fill 4 -56 8 8 -60 4 air", "fill 4 319 4 5 320 5 stone", "fill 4 -65 4 5 -60 5 stone",
          "fill 4 320 4 5 319 5 stone", "fill 1000 0 0 1000 0 0 stone", "fill 63 -60 4 140 -60 4 stone", "fill 1000 500 0 1000 0 0 stone",
          "fill 30000000 0 0 30000000 0 0 stone", "fill 29999999 0 0 30000000 0 0 stone", "fill 4 -60 4 1000 -60 4 stone",
          "fill 0 -60 0 1000 0 1000 stone", "fill -30000000 -60 -30000000 29999999 -60 29999999 stone",
          "fill 0 0 0 31 31 32 stone", "fill 0 0 0 31 31 31 stone keep", "fill 0 0 0 31 31 31 stone", "fill 0 0 0 31 31 31 air strict")
    p.do("gamerule max_block_modifications 10")
    p.ask("fill 4 -60 4 13 -60 4 stone", "fill 4 -60 4 14 -60 4 stone", "fill 4 -60 4 14 -60 4 stone replace gravel",
          "fill 1000 -60 4 1014 -60 4 stone", "clone 4 -60 4 13 -60 4 4 -58 4", "clone 4 -60 4 14 -60 4 4 -58 4",
          "fillbiome 4 -60 4 13 -60 4 desert", "fillbiome 4 -60 4 14 -60 4 desert", "gamerule max_block_modifications 0")
    p.do("gamerule max_block_modifications 32768")
    p.ask("fill 4 -60 4 5 -60 5", "fill 4 -60 4", "fill 4 -60 4 5 -60 5 stone nope", "fill 4 -60 4 5 -60 5 stone replace",
          "fill 4 -60 4 5 -60 5 chest{", "fill 4 -60 4 5 -60 5 stone replace stone[", "fill 4 -60 4 5 -60 5 stone replace stone{",
          "fill 4 -60 4 5 -60 5 stone replace stone nope", "execute in the_nether run fill 0 0 0 1 1 1 stone")


@session()
def clone(p):
    p.load(0, 0, 63, 63)

    def build():
        p.do("fill 0 -60 0 63 -50 30 air strict")
        p.do("fill 4 -60 4 6 -60 6 stone")
        p.do("setblock 5 -59 5 torch")
        p.do("setblock 4 -59 4 " + CHEST % 3)
        p.do("setblock 6 -59 4 oak_fence")
        p.do("setblock 6 -59 6 water")
    source = "clone 4 -60 4 6 -59 6"
    for tail in ("", "replace", "replace normal", "replace force", "replace move", "masked", "masked normal", "masked force",
                 "masked move", "filtered stone", "filtered stone normal", "filtered stone force", "filtered stone move",
                 "filtered chest", "filtered " + CHEST % 3, "filtered " + CHEST % 4, "filtered " + CHEST % 3 + " move",
                 "filtered #air", "filtered #nope", "filtered nope", "filtered gravel", "filtered", "filtered move", "nope", "replace nope", "force", "move",
                 "strict", "strict replace", "strict replace move", "strict replace force", "strict masked", "strict masked move",
                 "strict filtered stone", "strict filtered stone move", "strict filtered chest force", "strict move", "strict filtered"):
        build()
        p.ask(f"{source} 12 -60 4 {tail}".strip())
        if not tail or tail in ("replace", "masked", "strict", "filtered stone"):
            p.ask(f"{source} 12 -60 4 {tail}".strip())
    build()
    p.ask(f"{source} 4 -60 4", f"{source} 4 -60 4 replace force", f"{source} 4 -60 4 replace move", f"{source} 4 -60 4 masked force")
    for to in ("5 -60 4", "6 -59 6", "7 -60 4", "4 -58 4", "2 -61 2", "3 -60 4"):
        for tail in ("", "replace force", "replace move", "masked move", "strict replace move", "filtered chest force"):
            build()
            p.ask(f"{source} {to} {tail}".strip())
    build()
    p.ask("clone 6 -59 6 4 -60 4 12 -60 4", f"{source} 12 319 4", f"{source} 12 318 4", f"{source} 12 -64 4", f"{source} 12 -65 4",
          "clone 4 -65 4 6 -60 6 12 -60 4", "clone 4 -60 4 6 320 6 12 -60 4", "clone 1000 0 0 1001 0 0 12 -60 4", f"{source} 1000 -60 4",
          f"{source} 62 -60 4", f"{source} 128 -60 4", f"{source} 143 -60 4", "clone 30000000 0 0 30000000 0 0 12 -60 4",
          f"{source} 30000000 0 0", f"{source} 29999999 0 0", "clone 0 0 0 31 31 32 32 0 32", "clone 0 0 0 31 31 32 1 0 0",
          "clone 1000 0 0 1000 1000 1000 1 0 0", "clone 0 -64 0 31 -33 31 32 0 32", "clone 0 -64 0 31 -33 31 32 0 32 strict",
          "clone 0 -64 0 31 -33 31 32 0 32 masked", "clone 0 0 0 1 1 1 32 0 32", "clone 0 0 0 1 1 1 32 100 32", "clone 4 -60 4 6 -59 6", "clone 4 -60 4",
          "clone from overworld 4 -60 4 6 -59 6 to overworld 5 -60 4", "clone from overworld 4 -60 4 6 -59 6 to overworld 22 -60 4",
          "clone from overworld 4 -60 4 6 -59 6 24 -60 4 masked", "clone 4 -60 4 6 -59 6 to overworld 26 -60 4 strict replace force",
          "clone from nope 4 -60 4 6 -59 6 22 -60 4", "clone from", "clone 4 -60 4 6 -59 6 to nope 22 -60 4",
          "execute in the_nether run clone from overworld 4 -60 4 6 -59 6 to overworld 28 -60 4")


@session()
def dimensions(p):
    p.load(0, 0, 31, 31)
    p.do("fill 4 -60 4 6 -60 6 stone")
    p.do("setblock 4 -59 4 " + CHEST % 3)
    p.do("setblock 5 -59 5 torch")
    p.ask("clone 4 -60 4 6 -59 6 to the_nether 4 100 4", "clone from the_nether 4 100 4 6 101 6 4 -50 4",
          "clone 4 -60 4 6 -59 6 to the_nether 4 500 4", "clone 4 -60 4 6 -59 6 to the_nether 1000 100 4")
    p.load(0, 0, 15, 15, "the_nether")
    nether = "execute in the_nether run"
    p.do(f"{nether} fill 0 96 0 15 120 15 air strict")
    p.ask("clone 4 -60 4 6 -59 6 to the_nether 4 100 4", "clone 4 -60 4 6 -59 6 to the_nether 4 100 4",
          "clone 4 -60 4 6 -59 6 to the_nether 5 100 4", "clone 4 -60 4 6 -59 6 to the_nether 4 -60 4",
          "clone 4 -60 4 6 -59 6 to the_nether 4 254 4", "clone 4 -60 4 6 -59 6 to the_nether 4 255 4",
          "clone from the_nether 4 100 4 6 101 6 to overworld 4 -50 4", "clone from the_nether 4 100 4 6 101 6 4 -50 8",
          f"{nether} clone 4 100 4 6 101 6 to overworld 4 -50 12", f"{nether} clone from overworld 4 -60 4 6 -59 6 8 100 4",
          f"{nether} clone from overworld 4 -60 4 6 -59 6 4 100 4 replace move", "execute if blocks 4 -60 4 6 -59 6 4 -60 4 all")
    p.do("fill 4 -60 4 6 -60 6 stone")
    p.ask("clone 4 -60 4 6 -59 6 to the_nether 4 100 4 filtered stone move", "clone 4 -60 4 6 -59 6 to the_nether 5 100 4 masked force",
          "clone 1000 -60 4 1006 -59 6 to the_nether 4 100 4", "clone 4 -60 4 6 -59 6 to the_nether 14 100 40",
          "clone 1000 -60 4 1006 -59 6 to the_nether 4 999 4", "clone 1000 999 4 1006 999 6 to the_nether 4 999 4",
          "clone 4 -65 4 6 -59 6 to the_nether 4 100 4", f"{nether} data get block 8 101 4")
    for command in ("fill 4 101 4 4 102 4 stone", "fill 4 101 4 4 256 4 stone", "fill 4 -1 4 4 1 4 stone", "setblock 4 256 4 stone",
                    "setblock 4 128 4 stone", "setblock 500 100 500 stone"):
        p.ask(f"{nether} {command}")
    p.ask("clone 4 -61 4 6 -61 6 to the_nether 4 104 4")


@session(others=[("Bob", "70.5 -60 0.5")])
def biomes(p):
    p.load(0, 0, 47, 47)
    probe = [(x, y, z) for x in (3, 4, 5, 7, 8) for y in (-60, -59, -57, -56, -55) for z in (4, 7, 8)]

    def cells(*names):
        for x, y, z in probe:
            for name in names:
                p.server.matches(f"if biome {x} {y} {z} {name}")
    p.ask("fillbiome 4 -60 4 4 -60 4 desert")
    cells("desert")
    p.ask("fillbiome 4 -60 4 4 -60 4 desert", "fillbiome 5 -59 5 6 -58 6 forest")
    cells("desert", "forest")
    p.ask("fillbiome 4 -60 4 7 -57 7 desert", "fillbiome 4 -60 4 7 -57 7 desert", "fillbiome 3 -61 3 8 -56 8 savanna")
    cells("savanna")
    p.ask("fillbiome 0 -64 0 15 -49 15 plains", "fillbiome 0 -64 0 15 -49 15 plains", "fillbiome 1 -64 1 2 -49 2 desert",
          "fillbiome 0 -64 0 15 -49 15 forest replace desert", "fillbiome 0 -64 0 15 -49 15 desert replace #is_forest",
          "fillbiome 0 -64 0 15 -49 15 desert replace #is_forest", "fillbiome 0 -64 0 15 -49 15 desert replace forest",
          "fillbiome 0 -64 0 15 -49 15 desert replace desert", "fillbiome 0 -64 0 15 -49 15 plains replace #nope",
          "fillbiome 0 -64 0 15 -49 15 plains replace nope", "fillbiome 0 -64 0 15 -49 15 nope", "fillbiome 0 -64 0 15 -49 15 #is_forest",
          "fillbiome 0 -64 0 15 -49 15", "fillbiome 0 -64 0 15 -49 15 plains desert", "fillbiome 0 -64 0 15 -49 15 plains replace")
    # A section with no plains left in it.
    p.ask("fillbiome 0 -32 0 15 -17 15 desert", "fillbiome 3 -30 3 3 -30 3 forest", "fillbiome 0 -32 0 15 -17 15 forest",
          "fillbiome 0 -32 0 15 -17 15 plains")
    p.ask("fillbiome 15 -50 15 16 -47 16 cherry_grove", "fillbiome 40 -60 0 47 -60 7 jungle", "fillbiome 47 -60 0 40 -60 7 taiga",
          "fillbiome 47 -60 8 48 -60 8 taiga", "fillbiome 95 -60 8 96 -60 8 taiga",
          "fillbiome 4 319 4 4 319 4 desert", "fillbiome 4 320 4 4 320 4 desert", "fillbiome 4 -65 4 4 -60 4 desert",
          "fillbiome 1000 0 0 1000 0 0 desert", "fillbiome 30000000 0 0 30000000 0 0 desert", "fillbiome 0 0 0 31 31 31 desert",
          "fillbiome 0 0 0 31 31 32 desert", "fillbiome 0 0 0 31 31 31 desert", "fillbiome 0 0 0 28 31 28 plains",
          "fillbiome 0 0 0 40 24 32 plains", "fillbiome 1000 0 0 1000 1000 1000 desert", "fillbiome 0 -30 0 0 -30 0 nether_wastes",
          "fillbiome 0 -30 0 0 -30 0 the_void", "execute in the_nether run fillbiome 0 0 0 1 1 1 desert",
          "fillbiome 20 -60 20 20 -60 20 minecraft:snowy_plains", "fillbiome 21 -60 21 21 -60 21 desert replace snowy_plains",
          "setblock 20 -60 20 water strict")
    p.server.run("save-all flush")
    p.server.idle(2)
    p.server.stop()
    chunks(p, (0, 0), (1, 1))


@session()
def gaps(p):
    """Boxes whose corners are loaded and whose middle isn't."""
    p.load(0, 0, 15, 15)
    p.load(400, 0, 415, 15)
    p.ask("fill 4 -60 4 404 -60 4 stone", "fill 4 -60 5 404 -60 5 air", "execute if loaded 200 -60 4",
          "clone 4 -60 4 404 -60 4 4 -58 4", "clone 4 -60 4 6 -60 6 14 -60 14", "clone 4 -60 4 8 -60 8 412 -60 12",
          "execute if loaded 416 -60 16", "fillbiome 4 -60 4 404 -60 4 desert", "fillbiome 4 -60 4 404 -60 4 desert",
          "place template igloo/top 412 -60 12", "place structure igloo 408 -60 8", "place feature void_start_platform 408 -60 8",
          "place feature oak 415 -60 15", "place jigsaw village/plains/town_centers bottom 3 408 -60 8")


@session()
def wide(p):
    """A strip below the block limit, with over 512 cold chunks between its ends."""
    p.load(0, 0, 15, 15)
    p.load(8704, 0, 8719, 15)
    p.ask("execute if loaded 4352 -60 4", "fill 4 -60 4 8708 -60 4 stone strict",
          "execute if loaded 4352 -60 4")
    p.load(4352, 0, 4367, 15)
    p.ask("execute if block 4352 -60 4 stone")


@session()
def overhangs(p):
    """Layouts with a piece that writes past every box, into a chunk nobody loaded.

    The last test of each is false if something got there. The village comes
    with one more ring, since vanilla refuses it if `if loaded` would for a corner of its box."""
    for command, box, (x, z), low, high, same in (
            # Spruces at 10516 -60 -47 and 4768 -60 -1, then a portal whose middle is at 853 -5.
            ("place structure village_taiga 10512 -60 0", (10480, -32, 10559, 47), (10512, -64), -60, -45, "10512 -30 -64"),
            ("place jigsaw village/taiga/streets street 3 4800 -60 0", (4800, -16, 4815, 15), (4752, -16), -60, -45, "4752 -30 -16"),
            ("place structure ruined_portal_desert 848 -60 0", (880, -16, 895, -1), (832, -16), -61, -61, "816 -61 -16")):
        p.load(*box)
        p.server.matches(f"if loaded {x} 0 {z}")
        p.ask(command)
        p.load(x, z, x, z)
        p.server.matches(f"if blocks {x} {low} {z} {x + 15} {high} {z + 15} {same} all")


def saved_chunk(raw, x, z):
    """One chunk in a deflated region, at region-local coordinates."""
    entry = struct.unpack_from(">I", raw, 4 * (x + z * 32))[0]
    start = (entry >> 8) * 4096
    size, kind = struct.unpack_from(">IB", raw, start)
    assert start and kind == 2, (x, z, start, kind)
    stream = io.BytesIO(zlib.decompress(raw[start + 5:start + 4 + size]))
    stream.read(3)
    return payload(stream, 10)


def chunks(p, *wanted):
    """The biomes and the other keys of saved chunks."""
    region = next((p.server.work / "world").rglob("overworld/region/r.0.0.mca"))
    raw = region.read_bytes()
    for x, z in wanted:
        chunk = saved_chunk(raw, x, z)
        for section in chunk["sections"]:
            if "biomes" in section:
                p.row("saved", x, z, section["Y"], json.dumps(section["biomes"], sort_keys=True), " ".join(sorted(section)))
        p.row("keys", x, z, " ".join(sorted(chunk)), chunk.get("Status"))


def floor(p, x1, z1, x2, z2):
    """Bare grass, a slab at a time to stay under the limit."""
    for y in range(-60, -10, 5):
        p.do(f"fill {x1} {y} {z1} {x2} {y + 4} {z2} air strict")
    p.do(f"fill {x1} -61 {z1} {x2} -61 {z2} grass_block strict")
    p.do(f"fill {x1} -63 {z1} {x2} -62 {z2} dirt strict")
    p.do("kill @e[type=!player]")


@session()
def template(p):
    p.load(-32, -32, 63, 63)
    p.do("gamerule max_block_modifications 1000000")
    houses = "place template village/plains/houses/plains_small_house_1 20 -60 20"
    igloo = "place template igloo/bottom 20 -60 20"
    ship = "place template shipwreck/with_mast 20 -60 20"
    tests = [houses, igloo, ship, "place template village/plains/villagers/unemployed 20 -60 20",
             "place template village/plains/houses/plains_stable_1 20 -60 20", "place template bastion/mobs/piglin 20 -60 20",
             "place template pillager_outpost/feature_cage1 20 -60 20", "place template ruined_portal/portal_1 20 -60 20",
             "place template igloo/top"]
    for turn in ("none", "clockwise_90", "180", "counterclockwise_90"):
        for mirror in ("none", "front_back", "left_right"):
            tests.append(f"{igloo} {turn} {mirror}")
    tests += [f"{houses} none none {n}" for n in ("0", "0.5 7", "0.5 7", "0.5 8", "0.5 0", "0.1 -5", "1 7", "0.9999 3", "1.5", "-1")]
    tests += [f"{igloo} 180 left_right 0.7 99", f"{igloo} 180 left_right 0.7 99 strict", f"{houses} none none 1 0 strict",
              f"{ship} none none 1 0 strict", f"{ship} clockwise_90 none 0.5 1"]
    for command in tests:
        floor(p, 5, 5, 40, 40)
        p.ask(command)
    # Which way an entity ends up facing, and where.
    for turn in ("none", "clockwise_90", "180", "counterclockwise_90"):
        for mirror in ("none", "front_back", "left_right"):
            p.do("kill @e[type=!player]")
            p.ask(f"place template village/plains/villagers/unemployed 20 -60 20 {turn} {mirror}",
                  "data get entity @e[type=villager,limit=1] Rotation", "data get entity @e[type=villager,limit=1] Pos")
    floor(p, 5, 5, 40, 40)
    p.do("fill 18 -61 18 30 -58 30 water strict")
    p.ask(houses, houses)
    p.ask("place template nope", "place template minecraft:nope 20 -60 20", "place template empty 20 -60 20", "place template Nope",
          "place template end_city/ship 20 -60 20", "place template igloo/top 20 316 20", "place template igloo/top 20 320 20",
          "place template igloo/top 20 -65 20", "place template igloo/top 20 -66 20", "place template igloo/top 63 -60 20", "place template igloo/top 143 -60 20",
          "place template igloo/top 1000 -60 20", "place template igloo/top 30000000 -60 20", "place template igloo/top 29999998 -60 20",
          "place template igloo/top 20 -60 20 nope", "place template igloo/top 20 -60 20 none nope", "place template igloo/top 20 -60 20 none none x",
          "place template igloo/top 20 -60 20 none none 1 x", "place template igloo/top 20 -60 20 none none 1 1 x",
          "place template igloo/top 20 -60 20 none none 1 99999999999", "place template", "place nope", "place",
          "place template igloo/top 20 -60 20 ~", "place template igloo/top 20 -60")


FEATURES = ("oak", "fancy_oak", "acacia", "cherry", "mangrove", "huge_red_mushroom", "crimson_fungus", "crimson_fungus_planted",
            "bamboo_no_podzol", "chorus_plant", "end_platform", "void_start_platform", "end_spike", "end_island", "end_podium_active",
            "end_podium_inactive", "end_gateway_delayed", "end_gateway_return", "monster_room", "desert_well", "fossil_coal",
            "freeze_top_layer", "ice_spike", "iceberg_packed", "lake_lava", "ore_dirt", "ore_iron", "disk_sand", "bonus_chest", "sculk_patch_deep_dark",
            "sculk_vein", "seagrass_short", "kelp", "coral", "warm_ocean_vegetation", "spring_water", "glow_lichen", "vines", "pumpkin",
            "flower_plain", "trees_plains", "amethyst_geode", "basalt_pillar", "delta", "forest_rock", "pile_hay", "snow_layer",
            "sulfur_spring", "sulfur_pool", "fallen_oak_tree", "dripstone_cluster", "icicle_cluster", "firefly_bush", "grass", "sunflower",
            "waterlily", "weeping_vines", "glowstone_extra", "nether_sprouts", "patch_fire")


def feature(part, parts=2):
    @session()
    def run(p):
        p.load(-32, -32, 63, 63)
        p.do("gamerule max_block_modifications 1000000")
        for name in FEATURES[part::parts]:
            floor(p, 5, 5, 40, 40)
            p.ask(f"place feature {name} 20 -60 20", f"place feature {name} 20 -60 20", f"place feature {name} 20 -30 20")
        if part:
            return
        floor(p, 5, 5, 40, 40)
        p.ask("place feature void_start_platform", "place feature nope", "place feature nope 20 -60 20", "place feature #nope",
              "place feature void_start_platform 20 319 20", "place feature void_start_platform 20 320 20",
              "place feature void_start_platform 20 -65 20", "place feature void_start_platform 1000 0 0",
              "place feature void_start_platform 63 -60 63", "place feature void_start_platform 143 -60 20",
              "place feature void_start_platform 30000000 0 0",
              "place feature end_platform 63 -60 20", "place feature oak 20 318 20", "place feature end_platform 20 319 20",
              "place feature {type:\"minecraft:void_start_platform\"} 20 -50 20", "place feature {type:void_start_platform} 20 -50 20",
              "place feature {type:nope} 20 -50 20", "place feature {} 20 -50 20",
              "place feature {type:\"minecraft:simple_block\",to_place:{type:\"minecraft:simple_state_provider\",state:{Name:\"minecraft:stone\"}}} 20 -50 20",
              "place feature {type:\"minecraft:simple_block\",to_place:{id:\"minecraft:gold_block\"}} 20 -50 20",
              "place feature {type:\"minecraft:simple_block\",to_place:\"minecraft:gold_block\"} 20 -50 20",
              "place feature oak 20 -60", "place feature", "place feature oak 20 -60 20 x")
    return run


def structures():
    base = Path(teleport.__file__).resolve().parents[2] / "data/generated/data/minecraft/worldgen/structure"
    return sorted(path.stem for path in base.glob("*.json"))


def structure(part, parts=4):
    @session(**{"view-distance": 10, "simulation-distance": 5})
    def run(p):
        p.load(-112, -112, 143, 143)
        p.do("gamerule max_block_modifications 10000000")
        if part == parts - 1:
            p.ask("place structure nope", "place structure igloo 1000 0 0", "place structure igloo 30000000 0 0", "place structure #village",
                  "place structure igloo 24 320 24", "place structure igloo 24 -65 24", "place structure igloo 24 -20 24", "place structure igloo 31 -60 31",
                  "place structure igloo 24 -60 24 x", "place structure", "place structure igloo", "place structure igloo 136 -60 136",
                  "place structure village_plains 136 -60 136", "place structure desert_pyramid 143 -60 143",
                  "execute in the_nether run place structure fortress 0 0 0")
        for name in structures()[part::parts]:
            # Two goes in the same chunk show what chance decides.
            for _ in range(2):
                for y in range(-60, 0, 4):
                    p.do(f"fill -100 {y} -100 130 {y + 3} 130 air strict")
                p.do("fill -100 -63 -100 130 -62 130 dirt strict")
                p.do("fill -100 -61 -100 130 -61 130 grass_block strict")
                p.do("kill @e[type=!player]")
                p.ask(f"place structure {name} 24 -60 24")
    return run


@session(**{"view-distance": 8, "simulation-distance": 5})
def jigsaw(p):
    p.load(-96, -96, 127, 127)
    p.do("gamerule max_block_modifications 10000000")

    def clean():
        for y in range(-60, -20, 4):
            p.do(f"fill -80 {y} -80 110 {y + 3} 110 air strict")
        p.do("fill -80 -63 -80 110 -62 110 dirt strict")
        p.do("fill -80 -61 -80 110 -61 110 grass_block strict")
        p.do("kill @e[type=!player]")
    for tail in ("village/plains/town_centers bottom 1 24 -60 24", "village/plains/town_centers bottom 1 24 -60 24",
                 "village/plains/town_centers bottom 1 24 -50 24", "village/plains/town_centers bottom 1 25 -60 26",
                 "village/plains/town_centers bottom 3 24 -60 24", "village/plains/town_centers empty 1 24 -60 24",
                 "village/plains/houses building_entrance 1 24 -60 24", "village/plains/houses building_entrance 2 24 -60 24",
                 "pillager_outpost/base_plates bottom 7 24 -60 24", "trial_chambers/chamber/end nope 2 24 -60 24",
                 "village/plains/houses minecraft:building_entrance 1", "bastion/starts bastion 2 24 -60 24", "empty bottom 3 24 -60 24"):
        clean()
        p.ask(f"place jigsaw {tail}")
    p.ask("place jigsaw nope bottom 1", "place jigsaw village/plains/town_centers bottom 0", "place jigsaw village/plains/town_centers bottom 21",
          "place jigsaw village/plains/town_centers bottom 20 1000 0 0", "place jigsaw village/plains/town_centers bottom 1 24 320 24",
          "place jigsaw village/plains/town_centers bottom 1 127 -60 127", "place jigsaw village/plains/town_centers bottom",
          "place jigsaw village/plains/town_centers", "place jigsaw village/plains/town_centers Bottom! 1", "place jigsaw",
          "place jigsaw village/plains/town_centers bottom 1 24 -60 24 x", "place jigsaw village/plains/town_centers bottom 1 30000000 0 0")


COMPLETIONS = [
    "setblock ", "setblock 1 ", "setblock 1 1 1 ", "setblock 1 1 1 oak_sl", "setblock 1 1 1 oak_slab", "setblock 1 1 1 oak_slab[", "setblock 1 1 1 oak_slab[type=",
    "setblock 1 1 1 stone", "setblock 1 1 1 chest", "setblock 1 1 1 barrier", "setblock 1 1 1 spawner", "setblock 1 1 1 #", "setblock 1 1 1 oak_slab[t",
    "setblock 1 1 1 oak_slab[type", "setblock 1 1 1 oak_slab[type=bo", "setblock 1 1 1 oak_slab[type=top", "setblock 1 1 1 oak_slab[type=top,",
    "setblock 1 1 1 oak_slab[type=top,waterlogged=true", "setblock 1 1 1 oak_slab[type=top]", "setblock 1 1 1 chest[]", "setblock 1 1 1 chest{",
    "fill 1 1 1 2 2 2 stone replace #slabs", "fill 1 1 1 2 2 2 stone replace #slabs[", "fill 1 1 1 2 2 2 stone replace #slabs[ty",
    "fill 1 1 1 2 2 2 stone replace #slabs[type=", "fill 1 1 1 2 2 2 stone replace oak_slab[", "fill 1 1 1 2 2 2 stone replace oak_slab[type=top",
    "setblock 1 1 1 stone ", "setblock 1 1 1 stone s", "fill 1 1 1 2 2 2 ", "fill 1 1 1 2 2 2 stone ", "fill 1 1 1 2 2 2 stone replace ",
    "fill 1 1 1 2 2 2 stone replace #wo", "fill 1 1 1 2 2 2 stone replace stone ", "clone ", "clone from ", "clone from the", "clone from overworld ",
    "clone 1 1 1 2 2 2 ", "clone 1 1 1 2 2 2 to ", "clone 1 1 1 2 2 2 3 3 3 ", "clone 1 1 1 2 2 2 3 3 3 strict ", "clone 1 1 1 2 2 2 3 3 3 masked ",
    "clone 1 1 1 2 2 2 3 3 3 filtered ", "clone 1 1 1 2 2 2 3 3 3 filtered stone ", "fillbiome ", "fillbiome 1 1 1 2 2 2 ", "fillbiome 1 1 1 2 2 2 des",
    "fillbiome 1 1 1 2 2 2 desert ", "fillbiome 1 1 1 2 2 2 desert replace ", "fillbiome 1 1 1 2 2 2 desert replace #", "place ", "place feature ",
    "place feature oa", "place feature minecraft:end", "place feature {", "place feature oak ", "place structure ", "place structure vil", "place structure igloo ",
    "place jigsaw ", "place jigsaw vill", "place jigsaw village/plains/town_centers ", "place jigsaw village/plains/town_centers bottom ",
    "place jigsaw village/plains/town_centers bottom 3 ", "place template ", "place template igl", "place template minecraft:igl", "place template plains_small", "place template igloo/top ",
    "place template igloo/top 1 1 1 ", "place template igloo/top 1 1 1 c", "place template igloo/top 1 1 1 none ", "place template igloo/top 1 1 1 none f",
    "place template igloo/top 1 1 1 none none ", "place template igloo/top 1 1 1 none none 1 ", "place template igloo/top 1 1 1 none none 1 1 ",
]


@session()
def complete(p):
    client = p.server.client
    for n, line in enumerate(COMPLETIONS, 1):
        client.send("command_suggestion", var(n) + string("/" + line))
        body = client.until("command_suggestions")
        p.row("complete", line, body.hex())
        print(line, body[:300])


MODES = {"setblock": setblock, "fill": fill, "clone": clone, "dimensions": dimensions, "biomes": biomes, "gaps": gaps, "wide": wide, "overhangs": overhangs, "template": template,
         "features-0": feature(0), "features-1": feature(1), "jigsaw": jigsaw, "complete": complete} | {
             f"structures-{n}": structure(n) for n in range(4)}

if __name__ == "__main__":
    target = Path(sys.argv[1]).resolve()
    target.mkdir(parents=True, exist_ok=True)
    with (target / f"{sys.argv[2]}.tsv").open("x") as trace:
        MODES[sys.argv[2]](target, sys.argv[3] if len(sys.argv) > 3 else None, trace)
