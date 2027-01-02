"""Record the command block editor and what each player may do with one.

Usage: command_blocks.py <fresh directory> <players|editor|placing|commands|carts|restart|watch> [server binary]
       command_blocks.py compare <vanilla.tsv> <glowberry.tsv>
Set GLOWBERRY_SERVER_JAR to use another jar. Give a server binary to drive it
instead of vanilla. `compare` then prints the steps that went differently,
leaving out inventory and block echoes, whose timing varies.

Players L0 to L4 have that permission level. `console` rows set things up and
`act` rows are packets a player sends, as their name and body. `got` is what
a player was sent for it and `log` what the console said. Clock times inside
the last output read as [time] and entity ids as names.
"""
import hashlib
import io
import json
from pathlib import Path
import re
import struct
import sys
import time
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parent))
from locations import FLAT, Server, payload, text  # noqa: E402
from tick_end import Client, Disconnected, data, number, string, var  # noqa: E402

registries = json.loads((data / "reports/registries.json").read_text())
CLOCK = re.compile(r"\[\d\d:\d\d:\d\d\]")
FLOOR = -61
CHAIN, REPEAT, IMPULSE = 0, 1, 2
TRACK, CONDITIONAL, AUTO = 1, 2, 4
SECRET = b"the hidden word"


def identifier(registry, name):
    return registries["minecraft:" + registry]["entries"]["minecraft:" + name]["protocol_id"]


def at(x, y, z):
    return struct.pack(">q", (x & 0x3FFFFFF) << 38 | (z & 0x3FFFFFF) << 12 | y & 0xFFF)


def where(stream):
    packed = struct.unpack(">q", stream.read(8))[0]
    return packed >> 38, (packed << 52 & (1 << 64) - 1) - (1 << 64 if packed & 0x800 else 0) >> 52, \
        ((packed >> 12 & 0x3FFFFFF) ^ 0x2000000) - 0x2000000


def clock(value):
    if isinstance(value, str):
        return CLOCK.sub("[time]", value)
    if isinstance(value, dict):
        return {key: 0 if key == "LastExecution" else clock(child) for key, child in value.items()}
    if isinstance(value, list):
        return [clock(child) for child in value]
    return value


def nbt(value):
    """An unnamed NBT compound of strings, bytes, ints and compounds."""
    if isinstance(value, bool):
        return b"\1" + struct.pack(">b", value)
    if isinstance(value, int):
        return b"\3" + struct.pack(">i", value)
    if isinstance(value, str):
        raw = value.encode()
        return b"\x08" + struct.pack(">H", len(raw)) + raw
    body = b""
    for key, child in value.items():
        tag = nbt(child)
        body += tag[:1] + struct.pack(">H", len(key)) + key.encode() + tag[1:]
    return b"\x0a" + body + b"\0"


def stack(item, count=1, **components):
    """A stack as the creative menu sends it, each component with its length."""
    out = var(count) + var(identifier("item", item)) + var(len(components)) + var(0)
    for name, value in components.items():
        out += var(identifier("data_component_type", name)) + var(len(value)) + value
    return out


def block_data(command, kind="command_block", **more):
    return var(identifier("block_entity_type", kind)) + nbt({"Command": command, **more})


def cart_data(command, kind="command_block_minecart", **more):
    return var(identifier("entity_type", kind)) + nbt({"Command": command, **more})


class Probe(Server):
    def __init__(self, work, out, binary, people, **properties):
        self.people = {}
        self.carts = {}
        work.mkdir(parents=True)
        ops = []
        for level in range(1, 5):
            raw = bytearray(hashlib.md5(f"OfflinePlayer:L{level}".encode()).digest())
            raw[6] = raw[6] & 15 | 48
            raw[8] = raw[8] & 63 | 128
            ops.append({"uuid": str(uuid.UUID(bytes=bytes(raw))), "name": f"L{level}", "level": level,
                        "bypassesPlayerLimit": False})
        (work / "ops.json").write_text(json.dumps(ops))
        self.start(work, out, binary, people, properties)

    def start(self, work, out, binary, people, properties):
        super().__init__(work, out, binary, **FLAT, **{"broadcast-console-to-ops": "false"}, **properties)
        self.ready()
        for name in people:
            self.enter(name)

    def enter(self, name):
        self.row("join", name)
        self.people[name] = Client(self.port, name)
        self.people[name].socket.settimeout(30)
        self.gather()

    def quit(self, name):
        self.row("leave", name)
        self.people.pop(name).close()
        time.sleep(0.2)

    def seen(self, name, packet, body):
        """What of a packet matters here, or nothing."""
        stream = io.BytesIO(body)
        if SECRET in body:
            return "tells the command"
        if packet == "system_chat":
            return clock(text(body[:-1]))
        if packet == "block_update":
            return [*where(stream), number(stream)]
        if packet == "block_entity_data":
            place = where(stream)
            kind = number(stream)
            if kind != identifier("block_entity_type", "command_block"):
                return None
            return [*place, clock(payload(stream, stream.read(1)[0]))]
        if packet == "tag_query":
            number(stream)
            kind = stream.read(1)[0]
            return clock(payload(stream, kind)) if kind else None
        if packet in ("open_screen", "open_sign_editor", "open_book", "set_held_slot"):
            return body.hex()
        if packet in ("container_set_slot", "set_player_inventory"):
            return body[-160:].hex()
        if packet == "add_entity":
            entity = number(stream)
            stream.read(16)
            if number(stream) == identifier("entity_type", "command_block_minecart"):
                self.carts[entity] = f"cart{len(self.carts)}"
                return self.carts[entity]
        if packet == "set_entity_data":
            entity = number(stream)
            if entity in self.carts:
                return self.carts[entity] + " " + stream.read().hex()
        return None

    def gather(self, wait=0.15):
        """Write down what the last step sent everyone, over this many seconds
        and two ticks more. A mark comes ahead of the block changes its tick
        ends with, and Glowberry answers a save a tick or two after vanilla."""
        end = time.time() + wait
        ticks = round(wait * 20) + 2
        while ticks > 0 or time.time() < end:
            if not self.people:
                time.sleep(max(0, end - time.time()))
                return
            # The console is read once a tick.
            self.sweep()
            ticks -= 1

    def got(self, name, packet, body):
        try:
            what = self.seen(name, packet, body)
        except Exception as error:  # A row that says so beats no recording.
            what = f"{type(error).__name__} {body.hex()}"
        if what is not None:
            self.row("got", name, packet, json.dumps(what))

    def sweep(self):
        """Write down everything sent before a mark."""
        mark = f"mark{time.time_ns()}"
        self.console(f'tellraw @a "{mark}"')
        for name, client in list(self.people.items()):
            try:
                while True:
                    packet, body = client._read_packet()
                    if packet == "system_chat" and mark.encode() in body:
                        break
                    self.got(name, packet, body)
            except (Disconnected, EOFError, OSError) as error:
                self.row("got", name, "disconnect", json.dumps(str(error)))
                client.close()
                del self.people[name]

    def set(self, *lines):
        for line in lines:
            self.row("console", line)
            self.console(line)
        self.gather()

    def act(self, name, packet, body=b"", wait=0.15):
        self.row("act", name, packet, body.hex())
        self.people[name].send(packet, body)
        self.gather(wait)

    def ask(self, *lines, wait=0):
        """The console's answers, in order. Give one that takes a while some time."""
        for line in lines:
            path = self.work / "console.log"
            before = path.stat().st_size
            self.console(line)
            time.sleep(wait)
            mark = f"asked{time.time_ns()}"
            self.console(f"say {mark}")
            while mark.encode() not in (log := path.read_bytes()[before:]):
                time.sleep(0.02)
            for heard in log.decode(errors="replace").splitlines():
                heard = re.sub(r"^\[[^\]]*\] \[[^\]]*\]: |^\S+ +INFO \S+ ", "", heard)
                if mark not in heard and heard.strip():
                    heard = re.sub(r"LastExecution: \d+L", "LastExecution: 0L", CLOCK.sub("[time]", heard))
                    self.row("log", line, heard)

    def edit(self, name, pos, command, mode, flags, wait=0.15):
        self.act(name, "set_command_block", at(*pos) + string(command) + var(mode) + bytes([flags]), wait)

    def click(self, name, pos, face=1):
        """Right-click a block with the main hand."""
        self.serial = getattr(self, "serial", 0) + 1
        self.act(name, "use_item_on", var(0) + at(*pos) + var(face) + struct.pack(">fff??", .5, 1, .5, False, False)
                 + var(self.serial))

    def dig(self, name, pos):
        self.serial = getattr(self, "serial", 0) + 1
        self.act(name, "player_action", var(0) + at(*pos) + b"\1" + var(self.serial))

    def hold(self, name, item):
        self.act(name, "set_creative_mode_slot", struct.pack(">h", 36) + item)


BLOCK = (2, FLOOR + 1, 2)
NEXT = "2 -60 2"
READ = (f"data get block {NEXT}", *(f"execute if block {NEXT} {name}" for name in (
    "command_block", "chain_command_block", "repeating_command_block", "air")))


def fresh(server, name, mode, extra=""):
    server.set(f"setblock {NEXT} air", f'setblock {NEXT} command_block[facing=east]{{Command:"say old",'
               f'CustomName:"kept"{extra}}}', f"gamemode {mode} {name}", f"clear {name}",
               f"tp {name} 0.5 -60 2.5 0 0")


def players(work, binary, out):
    """What each permission level may do in each game mode."""
    server = Probe(work / "server", out, binary, ["L4"])
    try:
        for level in range(5):
            name = f"L{level}"
            if name not in server.people:
                server.enter(name)
            for mode in ("creative", "survival", "adventure", "spectator"):
                server.row("case", name, mode)
                fresh(server, name, mode)
                server.click(name, BLOCK)
                server.edit(name, BLOCK, "say new", REPEAT, CONDITIONAL)
                server.ask(*READ)
                server.act(name, "block_entity_tag_query", var(7) + at(*BLOCK))
                server.act(name, "pick_item_from_block", at(*BLOCK) + b"\1")
                server.ask(f"data get entity {name} Inventory", f"data get entity {name} SelectedItem")
                server.dig(name, BLOCK)
                server.ask(*READ)
                server.set(f"setblock {NEXT} air", f"clear {name}")
                if mode in ("adventure", "spectator"):
                    continue
                for item in (stack("command_block"),
                             stack("chain_command_block", block_entity_data=block_data("say item", auto=True)),
                             stack("chest", block_entity_data=block_data("say chest", "chest")),
                             stack("oak_sign", block_entity_data=block_data("say sign", "command_block"))):
                    server.hold(name, item)
                    server.ask(f"data get entity {name} SelectedItem")
                    server.click(name, (2, FLOOR, 2))
                    server.ask(*READ)
                    server.set(f"setblock {NEXT} air", f"clear {name}")
                server.set(f'give {name} command_block[block_entity_data={{id:"command_block",Command:"say given"}}]')
                server.click(name, (2, FLOOR, 2))
                server.ask(*READ)
                server.set(f"setblock {NEXT} air", f"clear {name}")
            if name != "L4":
                server.quit(name)
        # What a chunk packet and a query tell someone who can't edit.
        server.row("case", "L0", "arrives")
        server.set(f'setblock {NEXT} command_block{{Command:"say secret"}}')
        server.enter("L0")
        server.set(f'data merge block {NEXT} {{Command:"say changed"}}')
    finally:
        server.stop()


def editor(work, binary, out):
    """Every change of mode and flag, bad input and odd places."""
    server = Probe(work / "server", out, binary, ["L4"])
    me = "L4"
    try:
        kinds = {"command_block": IMPULSE, "repeating_command_block": REPEAT, "chain_command_block": CHAIN}
        fresh(server, me, "creative")
        for start in kinds:
            for powered in (False, True):
                for auto in (0, 1):
                    for mode in (CHAIN, REPEAT, IMPULSE):
                        for flags in (TRACK, TRACK | AUTO, CONDITIONAL):
                            server.row("case", start, powered, auto, mode, flags)
                            server.set(f"setblock 3 -60 2 {'redstone_block' if powered else 'air'}", f"setblock {NEXT} air",
                                       f'setblock {NEXT} {start}[facing=up]{{Command:"setblock ~ ~3 ~ stone",auto:{auto}b}}')
                            server.set("setblock 2 -57 2 air")
                            server.edit(me, BLOCK, "setblock ~ ~3 ~ glass", mode, flags)
                            server.set(f"data merge block {NEXT} {{Command:\"\"}}")
                            server.ask(f"data get block {NEXT}", "execute if block 2 -57 2 glass",
                                       "execute if block 2 -57 2 stone",
                                       *(f"execute if block {NEXT} {kind}[conditional={value},facing=up]"
                                         for kind in kinds for value in ("true", "false")))
        server.set("setblock 3 -60 2 air", "setblock 2 -57 2 air")
        for label, command in (("slash", "/say slashed"), ("two slashes", "//say"), ("empty", ""), ("blank", "  "),
                               ("spaces", "  say spaced  "), ("section", "say \u00a7cred"), ("newline", "say a\nb"),
                               ("longest", "x" * 32500), ("over", "x" * 32767), ("Searge", "Searge")):
            server.row("case", label)
            fresh(server, me, "creative")
            server.edit(me, BLOCK, command, IMPULSE, TRACK | AUTO)
            server.ask(f"data get block {NEXT}")
        server.row("case", "output")
        fresh(server, me, "creative", ',LastOutput:"was here",SuccessCount:3')
        server.edit(me, BLOCK, "say old", IMPULSE, TRACK)
        server.ask(f"data get block {NEXT}")
        fresh(server, me, "creative", ',LastOutput:"was here",SuccessCount:3')
        server.edit(me, BLOCK, "say old", IMPULSE, 0)
        server.ask(f"data get block {NEXT}")
        fresh(server, me, "creative", ',LastOutput:"was here",SuccessCount:3,TrackOutput:0b')
        server.edit(me, BLOCK, "say old", IMPULSE, TRACK)
        server.ask(f"data get block {NEXT}")
        for flags in (8, 255):
            server.row("case", "flags", flags)
            fresh(server, me, "creative")
            server.edit(me, BLOCK, "say flags", CHAIN, flags)
            server.ask(*READ)
        server.row("case", "rule off")
        server.set("gamerule command_blocks_work false")
        fresh(server, me, "creative")
        server.edit(me, BLOCK, "say off", IMPULSE, TRACK | AUTO)
        server.edit(me, BLOCK, "", IMPULSE, TRACK | AUTO)
        server.click(me, BLOCK)
        server.ask(f"data get block {NEXT}")
        server.set("gamerule command_blocks_work true")
        server.row("case", "places")
        server.set("setblock 4 -60 2 chest")
        server.edit(me, (4, -60, 2), "say chest", IMPULSE, TRACK)
        server.edit(me, (5, -60, 2), "say air", IMPULSE, TRACK)
        server.edit(me, (5000, -60, 2), "say unloaded", IMPULSE, TRACK)
        server.edit(me, (2, 5000 & 0x7FF, 2), "say too high", IMPULSE, TRACK)
        server.set("setblock 30 -60 2 command_block")
        server.edit(me, (30, -60, 2), "say far", IMPULSE, TRACK)
        server.ask("data get block 30 -60 2")
        server.row("case", "sneaking and holding")
        fresh(server, me, "creative")
        server.hold(me, stack("stone"))
        server.click(me, BLOCK)
        server.ask("execute if block 2 -59 2 stone")
        for mode in (3, -1 & 0xFFFFFFFF):
            server.row("case", "bad mode", mode)
            if me not in server.people:
                server.enter(me)
            fresh(server, me, "creative")
            server.edit(me, BLOCK, "say bad", mode, TRACK)
            server.ask(*READ)
        server.row("case", "too long")
        if me not in server.people:
            server.enter(me)
        server.edit(me, BLOCK, "x" * 32768, IMPULSE, TRACK)
        server.ask(*READ[1:])
    finally:
        server.stop()


def commands(work, binary, out):
    """Which commands a block may run, as whom, and who hears about it."""
    server = Probe(work / "server", out, binary, ["L4", "L0", "L1"])
    tree = json.loads((data / "reports/commands.json").read_text())["children"]
    try:
        server.set("gamemode creative L4", "scoreboard objectives add n dummy", "team add red")
        clear = ["fill 0 -60 0 8 -55 8 air", "kill @e[type=!player]"]
        server.set(*clear)

        def once(command, name="", kind="command_block[facing=east]", rows=True):
            server.row("case", command, name)
            raw = json.dumps(command, ensure_ascii=False)
            server.set("setblock 2 -60 2 air", f"setblock 2 -60 2 {kind}{{Command:{raw}{name},auto:1b}}")
            server.ask("data get block 2 -60 2")

        for root_name in sorted(tree):
            if root_name not in ("stop", "restart"):
                once(root_name)
        for command in (
            "/say slash", "say hello", "me waves", "msg L4 psst", "tellraw @a {selector:\"@s\"}", "say @s", "say @p",
            "teammsg hi", "list", "seed", "op L1", "ban L0", "kick L0", "whitelist list", "save-all", "publish",
            "tick query", "time set day", "gamemode survival @s", "gamemode creative L4", "setblock ~ ~2 ~ stone",
            "setblock ~ ~2 ~ stone", "fill ~ ~3 ~ ~1 ~3 ~ stone", "execute as @a run say me", "execute as L0 run seed",
            "execute as @a run setblock ~ ~2 ~ gold_block", "execute if block ~ ~ ~ command_block", "execute if block ~ ~ ~ air",
            "execute unless entity @s", "execute if entity @a", "scoreboard players set x n 7",
            "execute store result score y n run scoreboard players get x n", "return 7", "return fail",
            "return run say returned", "function minecraft:none", "tp @s ~ ~ ~", "tp L4 ~ ~5 ~", "summon pig ~ ~2 ~",
            "kill @e[type=pig]", "data get block ~ ~ ~ Command", "data get block ~ ~ ~", "give @a stick", "give @p stone",
            "effect give @a speed", "locate biome plains", "locate structure village_plains", "help", "trigger n",
            "damage L4 1", "tellraw L4 \"hi\"", "title @a title \"x\"", "say \u00a7c", "Searge", "searge", "#comment",
            "scoreboard players list", "gamerule", "gamerule keep_inventory", "gamerule keep_inventory true", "xp add L4 3",
            "data modify block ~ ~ ~ CustomName set value \"new\"", "/", " ", "say",
        ):
            once(command)
        for name in (',CustomName:"Bob"', ',CustomName:{text:"Red",color:"red",bold:true}', ',CustomName:""'):
            for command in ("say hi", "setblock ~ ~2 ~ dirt", "tellraw @a {selector:\"@s\"}", "msg L4 psst",
                            "seed", "nonsense"):
                server.set(*clear)
                once(command, name)
        for rule in ("command_block_output", "send_command_feedback", "log_admin_commands"):
            server.set(*clear, f"gamerule {rule} false")
            once("setblock ~ ~2 ~ dirt")
            once("seed")
            once("nonsense")
            server.set(f"gamerule {rule} true")
        for tracked in ("TrackOutput:0b", 'TrackOutput:0b,LastOutput:"kept"', "UpdateLastExecution:0b"):
            once("setblock ~ ~2 ~ gold_block", "," + tracked)
        for output in ('"plain"', '{text:"a",color:"red"}', '["a","b"]', '{translate:"chat.type.text",with:["x","y"]}', '7'):
            server.row("case", "LastOutput", output)
            server.set("setblock 2 -60 2 air", f"setblock 2 -60 2 command_block{{LastOutput:{output}}}")
            server.ask("data get block 2 -60 2")
        server.row("case", "bad data")
        server.set("setblock 2 -60 2 air", "setblock 2 -60 2 command_block{Command:7,auto:3,SuccessCount:\"x\",powered:1,"
                   "TrackOutput:2b,LastExecution:5,extra:1}")
        server.ask("data get block 2 -60 2")
    finally:
        server.stop()


def carts(work, binary, out):
    """Carts through the editor, as items and in what players are sent."""
    server = Probe(work / "server", out, binary, ["L4", "L0", "L1"])
    try:
        rail = "2 -60 2"
        clear = ["kill @e[type=!player]", f"setblock {rail} air", f"setblock {rail} rail"]
        for name in ("L4", "L1", "L0"):
            for mode in ("creative", "survival"):
                server.row("case", name, mode)
                server.set(*clear, f"gamemode {mode} {name}", f"clear {name}", f"tp {name} 0.5 -60 2.5 0 0")
                server.set('summon command_block_minecart 2.5 -59.9375 2.5 {Command:"say old",LastOutput:"was"}')
                entity = max(server.carts)
                server.act(name, "interact", var(entity) + var(0) + b"\0\0")
                server.act(name, "entity_tag_query", var(9) + var(entity))
                server.act(name, "set_command_minecart", var(entity) + string("/say new") + b"\1")
                server.ask("data get entity @e[type=command_block_minecart,limit=1]")
                server.act(name, "set_command_minecart", var(entity) + string("say quiet") + b"\0")
                server.ask("data get entity @e[type=command_block_minecart,limit=1]")
                server.act(name, "pick_item_from_entity", var(entity) + b"\1")
                server.ask(f"data get entity {name} Inventory")
                server.act(name, "attack", var(entity))
                server.ask("execute if entity @e[type=command_block_minecart]", "execute if entity @e[type=item]")
                for item in (stack("command_block_minecart"),
                             stack("command_block_minecart", entity_data=cart_data("say item")),
                             stack("minecart", entity_data=cart_data("say plain", "command_block_minecart"))):
                    server.set(*clear, f"clear {name}")
                    server.hold(name, item)
                    server.click(name, (2, -60, 2))
                    server.ask("execute as @e[type=!player,type=!item] run data get entity @s")
                server.set(*clear, f"clear {name}", f'give {name} command_block_minecart[entity_data='
                           '{id:"command_block_minecart",Command:"say given"}]')
                server.click(name, (2, -60, 2))
                server.ask("execute as @e[type=!player,type=!item] run data get entity @s")
        server.row("case", "dispenser")
        for item in ('command_block_minecart[entity_data={id:"command_block_minecart",Command:"say dispensed"}]',
                     'command_block[block_entity_data={id:"command_block",Command:"say block"}]'):
            server.set(*clear, "setblock 1 -60 2 air", "setblock 1 -60 2 dispenser[facing=east]",
                       f"item replace block 1 -60 2 container.0 with {item}", "setblock 1 -59 2 redstone_block")
            server.gather(0.5)
            server.ask("execute as @e[type=!player] run data get entity @s Command",
                       "execute if entity @e[type=item]")
            server.set("setblock 1 -59 2 air")
        server.row("case", "running")
        server.set("setblock 1 -60 2 air", "gamemode creative L4")
        for command, more in (("say hi", ""), ("setblock ~ ~3 ~ stone", ""), ("nonsense", ""), ("/seed", ""), ("Searge", ""),
                              ("say hi", ',CustomName:"Bob"'), ("setblock ~ ~3 ~ dirt", ',CustomName:"Bob"'),
                              ("setblock ~ ~3 ~ dirt", ""), ("setblock ~ ~3 ~ gold_block", ",TrackOutput:0b"),
                              ("data get entity @s Command", ""), ("tp @s ~ ~ ~", ""), ("function minecraft:none", ""),
                              ("return 3", ""), ("execute as @a run say me", "")):
            server.row("case", command, more)
            server.set(*clear, f"setblock {rail} activator_rail[powered=true]", "setblock 2 -61 2 redstone_block",
                       "gamerule command_blocks_work false",
                       f"summon command_block_minecart 2.5 -59.9375 2.5 {{Command:{json.dumps(command)}{more}}}")
            server.set("gamerule command_blocks_work true")
            server.gather(0.4)
            server.set("gamerule command_blocks_work false")
            server.ask("data get entity @e[type=command_block_minecart,limit=1]")
        server.set("gamerule command_blocks_work false")
        entity = max(server.carts)
        server.act("L4", "set_command_minecart", var(entity) + string("say off") + b"\1")
        server.act("L4", "set_command_minecart", var(entity + 9999) + string("say nobody") + b"\1")
    finally:
        server.stop()


def placing(work, binary, out):
    """Placing each kind from an item, and edits of a block that has power."""
    server = Probe(work / "server", out, binary, ["L4"])
    me = "L4"
    try:
        kinds = {"command_block": IMPULSE, "repeating_command_block": REPEAT, "chain_command_block": CHAIN}
        server.set("setblock 2 -57 2 air")
        for feedback in ("true", "false"):
            server.set(f"gamerule send_command_feedback {feedback}")
            for power in ("air", "redstone_block"):
                for kind in kinds:
                    for data_ in ({}, {"Command": "setblock ~ ~3 ~ glass"}, {"Command": "setblock ~ ~3 ~ glass", "auto": True},
                                  {"auto": False, "TrackOutput": False}, {"TrackOutput": True}):
                        server.row("case", feedback, power, kind, json.dumps(data_))
                        fresh(server, me, "creative")
                        server.set(f"setblock {NEXT} air", f"setblock 3 -60 2 {power}", "setblock 2 -57 2 air")
                        more = {"block_entity_data": var(identifier("block_entity_type", "command_block")) + nbt(data_)}
                        server.hold(me, stack(kind, **(more if data_ else {})))
                        server.click(me, (2, FLOOR, 2))
                        server.set("setblock 3 -60 2 air")
                        server.ask(*READ, "execute if block 2 -57 2 glass")
        server.set("gamerule send_command_feedback true")
        for yaw, pitch in ((0, 0), (90, 0), (180, 0), (-90, 0), (0, 80), (0, -80), (40, 44), (40, 46)):
            server.row("case", "look", yaw, pitch)
            fresh(server, me, "creative")
            server.set(f"setblock {NEXT} air", f"tp {me} 0.5 -60 2.5 {yaw} {pitch}")
            server.hold(me, stack("command_block"))
            server.click(me, (2, FLOOR, 2))
            server.ask(*(f"execute if block {NEXT} command_block[facing={way}]"
                         for way in ("north", "south", "east", "west", "up", "down")))
        for start in kinds:
            for auto in (0, 1):
                for mode in (CHAIN, REPEAT, IMPULSE):
                    for flags in (TRACK, TRACK | AUTO):
                        server.row("case", "powered", start, auto, mode, flags)
                        server.set("setblock 3 -60 2 air", f"setblock {NEXT} air",
                                   f'setblock {NEXT} {start}[facing=up]{{Command:"setblock ~ ~3 ~ stone",auto:{auto}b}}',
                                   "setblock 3 -60 2 redstone_block")
                        server.set("setblock 2 -57 2 air")
                        server.edit(me, BLOCK, "setblock ~ ~3 ~ glass", mode, flags)
                        server.set(f"data merge block {NEXT} {{Command:\"\"}}")
                        server.ask(f"data get block {NEXT}", "execute if block 2 -57 2 glass",
                                   "execute if block 2 -57 2 stone")
    finally:
        server.stop()


def restart(work, binary, out):
    """Forced chunks, chains that leave them, and a stop with ticks waiting."""
    server = Probe(work / "server", out, binary, [])
    try:
        server.set("forceload add 992 0 1151 0")
        server.gather(2)
        server.set('fill 1000 -60 2 1140 -60 2 chain_command_block[facing=east]{Command:"scoreboard players add z n 1",auto:1b}',
                   'setblock 999 -60 2 command_block[facing=east]{Command:"scoreboard players add x n 1"}',
                   "scoreboard objectives add n dummy", "gamerule command_block_output false")
        server.set("forceload remove all", "forceload add 999 2")
        server.gather(15)
        reach = ("execute if loaded 1000 -60 2", "execute if loaded 1040 -60 2", "execute if loaded 1140 -60 2")
        server.ask(*reach)
        server.set("data merge block 999 -60 2 {auto:1b}")
        server.gather(1)
        server.ask(*reach, "scoreboard players get x n", "scoreboard players get z n")
        server.set("forceload remove all", "forceload add 0 0")
        server.gather(1)
        server.set('setblock 4 -60 4 repeating_command_block[facing=east]{Command:"scoreboard players add y n 1",auto:1b}',
                   'setblock 5 -60 4 chain_command_block[facing=east]{Command:"scoreboard players add w n 1",auto:1b}')
    finally:
        server.stop()
    server.start(work / "server", out, binary, [], {})
    try:
        server.set("scoreboard players operation was n = y n")
        server.gather(1)
        server.ask("execute if score y n > was n", "execute if score y n = w n", "data get block 4 -60 4")
    finally:
        server.stop()


def watch(work, binary, out):
    """What others see of an operator's items, edits from afar and merges that change nothing."""
    server = Probe(work / "server", out, binary, ["L4", "L0"])
    secret = SECRET.decode()
    block = f'{{id:"minecraft:command_block",components:{{"minecraft:block_entity_data":{{id:"minecraft:command_block",Command:"{secret}"}}}}}}'
    try:
        # A block below that turns to dirt would make a command block read its power again.
        server.set("gamerule random_tick_speed 0", "gamerule spawn_mobs false", "difficulty easy", "gamemode creative L4", "tp L4 0.5 -60 2.5 0 0",
                   "tp L0 0.5 -60 7.5 180 0", f'setblock {NEXT} command_block{{Command:"{secret}",LastOutput:"{secret}"}}')
        server.row("case", "pick")
        server.act("L4", "pick_item_from_block", at(*BLOCK) + b"\1")
        server.row("case", "pairing")
        server.enter("L1")
        server.set("tp L1 0.5 -60 8.5 180 0", f"setblock {NEXT} air")
        drop = var(4) + at(0, 0, 0) + b"\0" + var(0)
        for label, item in (
            ("picked", None),
            ("shulker box", f"shulker_box[container=[{{slot:0,item:{block}}}]]"),
            ("bundle", f"bundle[bundle_contents=[{block}]]"),
            ("crossbow", f"crossbow[charged_projectiles=[{block}]]"),
            ("chest", f'chest[block_entity_data={{id:"minecraft:chest",Items:[{{Slot:0b,{block[1:]}]}}]'),
            ("cart", f'command_block_minecart[entity_data={{id:"command_block_minecart",Command:"{secret}"}}]'),
        ):
            server.row("case", label)
            if item:
                server.set(f"give L4 {item}")
            server.act("L4", "player_action", drop)
            server.set("kill @e[type=item]")
        for label, line in (
            ("mob", f"summon zombie 3.5 -60 4.5 {{NoAI:1b,equipment:{{mainhand:{block}}}}}"),
            ("frame", f"summon item_frame 4 -60 4 {{Facing:1b,block_pos:[I;4,-60,4],Item:{block}}}"),
            ("shelf", f"setblock 5 -60 4 oak_shelf{{Items:[{{Slot:0b,{block[1:]}]}}"),
            ("campfire", f"setblock 6 -60 4 campfire{{Items:[{{Slot:0b,{block[1:]}]}}"),
            ("pot", f"setblock 7 -60 4 decorated_pot{{item:{block}}}"),
            ("sand", f"setblock 8 -60 4 suspicious_sand{{item:{block}}}"),
        ):
            server.row("case", label)
            server.set(line)
        server.row("case", "arrives")
        server.quit("L1")
        server.enter("L1")

        for x in (30, 300):
            server.row("case", "far edit", x)
            server.set(f"forceload add {x} 2", f"tp L1 {x}.5 -60 6.5")
            server.gather(2)
            server.set(f"setblock {x} -60 2 command_block")
            server.edit("L4", (x, -60, 2), "say far", IMPULSE, TRACK)
            server.ask(f"data get block {x} -60 2")
            last = max(server.carts, default=0)
            server.set(f'summon command_block_minecart {x}.5 -60 4.5 {{Command:"say old"}}')
            # Nobody may have been told of the furthest one, but ids count up.
            tries = [max(server.carts)] if max(server.carts) > last else range(last + 1, last + 4)
            server.row("case", "far cart", x)
            for entity in tries:
                server.people["L4"].send("set_command_minecart", var(entity) + string("say far") + b"\1")
                server.gather(0.15)
            server.ask(f"data get entity @e[type=command_block_minecart,x={x},y=-60,z=4,distance=..3,limit=1]")

        server.row("case", "merges")
        for kind, more in (("command_block", '{Command:"say old"}'), ("chest", "{Lock:{count:3}}")):
            server.set(f"setblock {NEXT} air", f"setblock {NEXT} {kind}{more}")
            for change in ("{}", "{x:99}", "{y:3,z:4}", '{id:"minecraft:furnace"}', '{id:"furnace",x:1}', more,
                           '{x:99,CustomName:"new"}', "{keepPacked:0b}", "{keepPacked:1b}", "{extra:1}"):
                server.ask(f"data merge block {NEXT} {change}", f"data get block {NEXT}")

        server.row("case", "powered chain to repeat")
        for below in ("dirt", None):
            server.set("setblock 2 -57 2 air", "setblock 2 -61 2 grass_block", "setblock 3 -60 2 redstone_block",
                       f"setblock {NEXT} air",
                       f'setblock {NEXT} chain_command_block[facing=up]{{Command:"setblock ~ ~3 ~ stone",auto:1b}}')
            if below:
                server.set(f"setblock 2 -61 2 {below}")
            server.edit("L4", BLOCK, "setblock ~ ~3 ~ glass", REPEAT, TRACK)
            server.set(f'data merge block {NEXT} {{Command:""}}')
            server.ask(f"data get block {NEXT}", "execute if block 2 -57 2 glass")
    finally:
        server.stop()


MODES = {"players": players, "editor": editor, "commands": commands, "carts": carts, "placing": placing, "restart": restart,
         "watch": watch}

STAMP = re.compile(r"\x1b\[[0-9;]*m|^\S+Z\s+(INFO|WARN|ERROR) \S+: ")
ECHOES = ("block_update", "container_set_slot", "open_sign_editor", "set_held_slot")


def comparable(row):
    """What a server said, without what depends on the order of NBT keys."""
    kind, *fields = row.split("\t")
    if kind == "log":
        said = STAMP.sub("", STAMP.sub("", fields[1])).replace("keepPacked: 0b", "")
        return "System chat" in said and (kind, fields[0], *sorted(filter(None, map(str.strip, re.split(r"[,{}\[\]]", said)))))
    if fields[1] in ECHOES or "multiplayer.player." in row:
        return None
    body = json.loads(fields[2]) if fields[2][:1] in '{["' else fields[2]
    return kind, *fields[:2], json.dumps(body, sort_keys=True)


def steps(path):
    found = []
    for row in path.read_text().splitlines():
        if not row.startswith(("got\t", "log\t")):
            found.append((row, []))
        elif said := comparable(row):
            found[-1][1].append(said)
    return found


def compare(vanilla, glowberry):
    different = 0
    for (step, theirs), (other, ours) in zip(steps(vanilla), steps(glowberry), strict=True):
        missing = [said for said in theirs if said not in ours]
        extra = [said for said in ours if said not in theirs]
        if missing or extra:
            different += 1
            print(step, *(f"  vanilla {said}" for said in missing), *(f"  glowberry {said}" for said in extra), sep="\n")
    print(f"{different} steps differ")


if __name__ == "__main__":
    if sys.argv[1] == "compare":
        sys.exit(compare(Path(sys.argv[2]), Path(sys.argv[3])))
    work = Path(sys.argv[1]).resolve()
    work.mkdir(parents=True)
    with (work / f"{sys.argv[2]}.tsv").open("w") as out:
        MODES[sys.argv[2]](work, sys.argv[3] if len(sys.argv) > 3 else None, out)
