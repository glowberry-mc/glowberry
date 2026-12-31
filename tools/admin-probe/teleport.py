"""Record what vanilla's /teleport does to every kind of entity.

Usage: teleport.py <fresh directory> <mode> [server binary]
See MODES at the end for the modes. Set GLOWBERRY_SERVER_JAR to use another jar.

The world's ticks are frozen, so each command's effect is seen on its own and
`step` runs the world on by a counted number of ticks. Rows, besides those
locations.py writes: `state` is a value `data get entity` shows, `saw` is an
entity packet a client was sent, with its ids replaced by names.
"""
import hashlib
import io
import json
from pathlib import Path
import select
import struct
import sys
import time
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parent))
from locations import FLAT, Server, flatten, text  # noqa: E402
from tick_end import Client, number, string  # noqa: E402

KEYS = ("Pos", "Rotation", "Motion", "OnGround", "fall_distance", "PortalCooldown")
# One entity id first, a VarInt.
ENTITY = {"move_entity_pos", "move_entity_pos_rot", "move_entity_rot", "entity_position_sync", "rotate_head",
          "set_entity_motion", "teleport_entity", "animate", "hurt_animation", "swing_animation",
          "add_entity_motion", "move_minecart_along_track"}
WATCHED = ENTITY | {"add_entity", "remove_entities", "set_passengers", "set_entity_link", "player_position",
                    "player_look_at", "player_rotation", "respawn", "set_entity_data", "container_close",
                    "set_chunk_cache_center", "entity_event", "move_vehicle"}


def unpack(stream, shape):
    return struct.unpack(">" + shape, stream.read(struct.calcsize(">" + shape)))


class Viewer:
    """Names the entities a client is shown and keeps the packets about them."""

    def __init__(self, probe, name):
        self.probe = probe
        self.name = name
        self.ids = {}
        self.rows = []
        self.client = None

    def label(self, entity):
        return self.ids.get(entity, "?")

    def take(self, name, body):
        if name not in WATCHED:
            return
        s = io.BytesIO(body)
        if name == "add_entity":
            entity = number(s)
            self.ids[entity] = self.probe.name_of(uuid.UUID(bytes=s.read(16)))
            kind = number(s)
            row = [self.label(entity), kind, *unpack(s, "3d"), s.read().hex()]
        elif name == "remove_entities":
            row = [self.label(number(s)) for _ in range(number(s))]
        elif name == "set_passengers":
            row = [self.label(number(s)), "<", *(self.label(number(s)) for _ in range(number(s)))]
        elif name == "set_entity_link":
            row = [self.label(n) if n else "-" for n in unpack(s, "2i")]
        elif name == "entity_position_sync":
            row = [self.label(number(s))]
            # A mob's path is one step here, with its length in ticks.
            if number(s):
                assert number(s) == 1, body.hex()
                row += [*unpack(s, "3d")]
                number(s), s.read(1)
            else:
                row += [*unpack(s, "3d")]
            row += [*unpack(s, "3f?")]
        elif name == "teleport_entity":
            row = [self.label(number(s)), *unpack(s, "3d3d2f"), s.read().hex()]
        elif name == "player_position":
            number(s)
            row = [*unpack(s, "3d3d2fi")]
        elif name == "player_look_at":
            row = [number(s), *unpack(s, "3d")]
            if s.read(1) == b"\1":
                row += [self.label(number(s)), number(s)]
        elif name == "move_vehicle":
            row = [*unpack(s, "3d2f")]
        elif name == "respawn":
            row = []
        elif name == "set_chunk_cache_center":
            row = [number(s), number(s)]
        elif name == "entity_event":
            row = [self.label(unpack(s, "i")[0]), *s.read()]
        elif name in ("container_close", "player_rotation"):
            row = [body.hex()]
        else:
            row = [self.label(number(s)), s.read().hex()]
        if row and row[0] == "?":
            return
        self.rows.append((name, *row))

    def flush(self):
        for row in self.rows:
            self.probe.row("saw", self.name, *row)
        self.rows = []


def spy(client, viewer):
    """Shows a viewer every packet its client reads."""
    read = client._read_packet

    def reading(*args, **kwargs):
        name, body = read(*args, **kwargs)
        viewer.take(name, body)
        return name, body
    client._read_packet = reading
    viewer.client = client


def offline(name):
    digest = bytearray(hashlib.md5(f"OfflinePlayer:{name}".encode()).digest())
    digest[6] = digest[6] & 15 | 0x30
    digest[8] = digest[8] & 63 | 0x80
    return uuid.UUID(bytes=bytes(digest))


class Probe:
    watcher = Viewer

    def __init__(self, work, out, binary, functions=None, **properties):
        world = work / "server/world/datapacks/probe"
        if functions:
            world.mkdir(parents=True)
            (world / "pack.mcmeta").write_text(json.dumps(
                {"pack": {"description": "", "min_format": [120, 0], "max_format": 1000}}))
            for path, body in functions.items():
                target = world / "data" / path
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_text(body)
        self.names = {offline(name): name for name in ("Alice", "Bob")}
        self.server = Server(work / "server", out, binary, **(FLAT | {"view-distance": 5, "simulation-distance": 5}
                                                             | properties))
        self.row = self.server.row
        self.viewers = []
        self.count = 0

    def name_of(self, found):
        return self.names.get(found, "?")

    def join(self, name="Alice", at="0.5 -60 0.5"):
        viewer = self.watcher(self, name)
        if name == "Alice":
            client = self.server.join()
        else:
            self.row("join", name)
            client = Client(self.server.port, name)
        spy(client, viewer)
        self.viewers.append(viewer)
        self.do(f"gamemode creative {name}")
        self.do(f"tp {name} {at} 0 0")
        self.server.idle(1.5)
        client.barrier()
        # A client that hasn't sent its settings sees two chunks away.
        x, _, z = (int(float(n) // 16) for n in at.split())
        while not client.chunks.issuperset((x + i, z + j) for i in range(-2, 3) for j in range(-2, 3)):
            self.server.idle(0.1)
            client.barrier()
        return client

    def freeze(self):
        """Stops the world. The server still ticks its clients, quickly."""
        self.server.run("tick freeze")
        self.server.run("tick rate 100")
        self.server.run("gamerule mob_drops false")
        self.server.run("gamerule spawn_mobs false")
        self.server.run("difficulty easy")
        self.clear()

    def settle(self):
        """Lets everything the last command caused reach every client. An
        item's position goes out every 20 ticks, the slowest of them."""
        end = time.time() + 0.3
        while (left := end - time.time()) > 0:
            sockets = {v.client.socket: v.client for v in self.viewers}
            for ready in select.select(list(sockets), [], [], left)[0]:
                sockets[ready]._read_packet()
        for viewer in self.viewers:
            viewer.client.barrier()

    def clear(self):
        for viewer in self.viewers:
            viewer.rows = []

    def do(self, line):
        self.row("do", line)
        self.server.run(line)

    def summon(self, name, kind, at, nbt="", dimension="overworld"):
        """An entity with a UUID made from its name."""
        self.count += 1
        self.row("name", name, self.count)
        parts = [self.known(name, self.count), *([nbt] if nbt else [])]
        place = f"execute in minecraft:{dimension} run " if dimension != "overworld" else ""
        self.do(f"{place}summon {kind} {at} {{{','.join(parts)}}}")

    def known(self, name, count):
        """The NBT that gives an entity its UUID and tag."""
        self.names[uuid.UUID(bytes=struct.pack(">4i", 0, 0, 7, count))] = name
        return f"UUID:[I;0,0,7,{count}],Tags:[{name}]"

    def rider(self, name, kind, *riders):
        """A rider's NBT, for the Passengers of its mount."""
        self.count += 1
        self.row("name", name, self.count)
        nbt = f'id:"minecraft:{kind}",{self.known(name, self.count)},NoAI:1b'
        return "{" + nbt + (f",Passengers:[{','.join(riders)}]" if riders else "") + "}"

    def step(self, ticks=1):
        self.row("step", ticks)
        def clock():
            # A chat line can turn up late and be taken for the reply.
            while True:
                told = flatten(text(self.server.run("time query gametime")[0])["with"][-1])
                if told.isdecimal():
                    return int(told)
        end = clock() + ticks
        self.server.run(f"tick step {ticks}")
        while clock() < end:
            self.server.idle(0.01)
        self.see()

    def see(self):
        self.settle()
        for viewer in self.viewers:
            viewer.flush()

    def state(self, *names, keys=KEYS):
        asked = [(name, key) for name in names for key in keys]
        client = self.server.client
        for name, key in asked:
            who = name if name in ("Alice", "Bob") else f"@e[tag={name},limit=1]"
            client.send("chat_command", string(f"data get entity {who} {key}"))
        for name, key in asked:
            body = b""
            while not body:
                kind, body = client._read_packet()
                body = body if kind == "system_chat" else b""
            self.row("state", name, key, self.shown(text(body[:-1])))

    @staticmethod
    def shown(body):
        """The value in a reply, or nothing if it says there is none."""
        key = body.get("translate", "")
        return flatten(body["with"][-1]) if key == "commands.data.entity.query" else "-"

    def tp(self, command, *names, keys=KEYS, ticks=0):
        """Runs a command, then writes its reply, outcome and effects."""
        server = self.server
        server.run("data merge storage probe:out {ok:-1,n:-1}")
        self.clear()
        self.row("command", command)
        replies = server.run("execute store success storage probe:out ok int 1 "
                             f"store result storage probe:out n int 1 run {command}")
        for body in replies:
            self.row("reply", body.hex(), json.dumps(text(body)))
        got = [self.stored(key) for key in ("ok", "n")]
        self.row("outcome", *got)
        self.see()
        self.state(*names, keys=keys)
        if ticks:
            self.step(ticks)
            self.state(*names, keys=keys)

    def stored(self, key):
        """A value the command left in storage. What the cart Bob rides is told can turn up beside the answer."""
        replies = map(text, self.server.run(f"data get storage probe:out {key}"))
        answers = [reply for reply in replies if reply.get("translate") == "commands.data.storage.query"]
        assert len(answers) == 1, f"{len(answers)} answers for {key}"
        return flatten(answers[0]["with"][-1])

    def stop(self):
        self.server.stop()


def session(functions=None, **properties):
    """Runs a mode on a world with Alice in it and its ticks frozen."""
    def wrap(mode):
        def run(work, binary, out):
            probe = Probe(work, out, binary, functions, **properties)
            try:
                probe.join()
                probe.freeze()
                mode(probe)
            finally:
                probe.stop()
        return run
    return wrap


STILL = "NoAI:1b,NoGravity:1b,PersistenceRequired:1b"


@session()
def forms(p):
    """Every form of the command."""
    p.summon("pig", "pig", "3.5 -60 3.5", STILL + ",Rotation:[30f,10f]")
    p.summon("cow", "cow", "-3.5 -60 5.5", STILL + ",Rotation:[-100f,-20f]")
    p.summon("two", "sheep", "5.5 -60 -2.5", STILL + ",Rotation:[170f,0f]")
    pig, cow, two = (f"@e[tag={n},limit=1]" for n in ("pig", "cow", "two"))
    both = "@e[type=!player,sort=nearest]"
    keys = ("Pos", "Rotation")
    for command in (
            f"tp {pig} 1 -59 1", f"tp {pig} 1.0 -59 1.5", f"teleport {pig} 2.25 -58.5 -3",
            f"tp {pig} ~ ~1 ~", f"tp {pig} ~2 ~ ~-2", f"tp {pig} ^ ^ ^2", f"tp {pig} ^1 ^2 ^3",
            f"tp {pig} {cow}", f"tp {pig} {pig}", f"tp {pig} Alice", f"tp Alice {pig}", "tp Alice 0.5 -60 0.5 0 0",
            f"tp {pig} 4 -60 4 90 45", f"tp {pig} 4 -60 4 ~10 ~-5", f"tp {pig} 4 -60 4 ~ ~", f"tp {pig} 4 -60 4 400 100",
            f"tp {pig} 4 -60 4 -190 -100", f"tp {pig} 4 -60 4 180 90", f"tp {pig} 4 -60 4 -180 -90",
            f"tp {pig} 4 -60 4 540 0", f"tp {pig} 4 -60 4 ~", f"tp {pig} 4 -60 4 ^ ^",
            f"tp {pig} 4 -60 4 facing 0 -60 0", f"tp {pig} 4 -60 4 facing 4.5 -50 4.5",
            f"tp {pig} 4 -60 4 facing 4.5 -60 4.5", f"tp {pig} 4 -60 4 facing ~ ~ ~", f"tp {pig} 4 -60 4 facing ^ ^ ^5",
            f"tp {pig} 4 -60 4 facing entity {cow}", f"tp {pig} 4 -60 4 facing entity {cow} eyes",
            f"tp {pig} 4 -60 4 facing entity {cow} feet", f"tp {pig} 4 -60 4 facing entity Alice eyes",
            f"tp {pig} 4 -60 4 facing entity Alice", f"tp {pig} 4 -60 4 facing entity {pig} eyes",
            f"tp {pig} 4 -60 4 facing entity @e[type=!player] eyes", f"tp {pig} 4 -60 4 facing entity Nobody",
            f"tp {both} 5 -60 5", f"tp {both} ~ ~ ~3", f"tp {both} {cow}", f"tp {both} Alice",
            f"tp {both} 6 -60 6 facing entity {cow} eyes", f"tp {both} 6 -60 6 facing entity {pig} feet",
            f"tp {both} 6 -60 6 15 25", "tp @e 1 -60 1", "tp @a 0.5 -60 0.5 0 0",
            f"tp {cow} -3.5 -60 5.5", f"tp {two} 5.5 -60 -2.5"):
        p.tp(command, "pig", "cow", "two", "Alice", keys=keys)
    for command in (
            f"execute as {pig} run tp ~ ~1 ~", f"execute as {pig} at @s run tp ~ ~1 ~",
            f"execute as {pig} at @s run tp @s ~ ~ ~ ~15 ~", f"execute as {pig} at @s run tp @s ^ ^ ^1",
            f"execute as {pig} run tp {cow}", f"execute as {pig} run tp Alice", f"execute as {pig} run tp @s",
            f"execute at {cow} run tp {pig} ~ ~ ~", f"execute at {cow} run tp {pig} ~ ~ ~ ~ ~",
            f"execute at {cow} run tp {pig} ^ ^ ^1 ~5 ~5",
            f"execute positioned 8 -60 8 run tp {pig} ~ ~ ~", f"execute positioned 8 -60 8 rotated 45 30 run tp {pig} ^ ^ ^2",
            f"execute rotated 45 30 run tp {pig} ~ ~ ~ ~ ~", f"execute rotated as {cow} run tp {pig} ~ ~ ~ ~1 ~1",
            f"execute anchored eyes run tp {pig} ^ ^ ^", f"execute as {pig} at @s anchored eyes run tp @s ^ ^ ^1",
            f"execute as {pig} at @s anchored eyes run tp @s ~ ~ ~ facing 0 -60 0",
            f"execute as {pig} at @s anchored eyes run tp @s ~ ~ ~ facing entity {cow} eyes",
            f"execute at {cow} anchored eyes facing entity {pig} eyes run tp {pig} ^ ^ ^2",
            f"execute as @e[type=!player] at @s run tp ~ ~1 ~", f"execute as @e[type=!player] at @s run tp @s ~ ~ ~ ~90 0",
            f"execute as {pig} run tp 7 -60 7", f"execute as {pig} run teleport 7 -60 7",
            f"execute as {pig} run tp @s 7 -60 7 facing entity @s", "tp 0.5 -60 0.5", f"tp {cow}",
            "tp Alice", "tp @s @s"):
        p.tp(command, "pig", "cow", "two", "Alice", keys=keys)
    p.do("tp Alice 0.5 -60 0.5 0 0")
    p.do("tp @e[type=!player] 1 -60 1")
    for command in (
            "tp @e[tag=none] 0 0 0", "tp @e[tag=none] @e[tag=none]", f"tp {pig} @e[tag=none,limit=1]",
            f"tp {pig} Nobody", "tp Nobody 0 0 0", "tp @e[tag=none] 40000000 0 0", f"tp {pig} @e", f"tp {pig}",
            f"tp {pig} 0 0", f"tp {pig} 0 0 0 0", "tp", f"tp {pig} 30000000 -60 0", f"tp {pig} 29999999.9 -60 0",
            f"tp {pig} -30000000 -60 0", f"tp {pig} -30000001 -60 0", f"tp {pig} 0 -60 30000001",
            f"tp {pig} 0 20000000 0", f"tp {pig} 0 -20000001 0", f"tp {pig} 0 -20000000 0", f"tp {pig} 1 -60 1",
            f"tp {pig} 0 19999999 0", f"tp {pig} 1 -60 1", f"tp {pig} 0 1000 0", f"tp {pig} 0 -500 0", f"tp {pig} 1 -60 1",
            f"tp {both} 40000000 0 0", "tp @e[tag=none] 1 -60 1 facing entity @e[tag=none,limit=1]",
            f"tp {pig} 1 -60 1 facing entity @e[tag=none,limit=1]",
            f"tp {pig} 40000000 -60 1 facing entity @e[tag=none,limit=1]",
            f"tp {pig} 0 -60 0 facing 1 -60", "execute as @e[tag=none] run tp 0 0 0",
            "tp Alice 40000000 0 0"):
        if not p.server.run(f"data get entity {pig} Pos")[0].count(b"entity.query"):
            p.summon("pig", "pig", "3.5 -60 3.5", STILL)
        p.tp(command, "pig", keys=keys)
    for command in (f"tp {pig} 1 -60 1", f"tp {both} 1 -60 1", f"tp {pig} {cow}", f"tp {both} {cow}"):
        p.row("do", command)
        p.server.console(command)
        time.sleep(0.3)
    p.do(f"tp {pig} 1000 -60 0")
    p.summon("pig", "pig", "1.5 -60 1.5", STILL + ',CustomName:"Truffle"')
    p.do("team add reds")
    p.do("team modify reds color red")
    p.do(f"team join reds {cow}")
    for command in (f"tp {pig} 1 -60 1", f"tp {pig} {cow}", f"tp {cow} {pig}", f"tp Alice {cow}", f"tp {two} Alice"):
        p.tp(command, keys=keys)


# How each kind is summoned: something to tell apart from its defaults.
KINDS = {
    "pig": ("pig", "PersistenceRequired:1b"),
    "bat": ("bat", ""),
    "slime": ("slime", "Size:2"),
    "villager": ("villager", ""),
    "wither": ("wither", "NoAI:1b"),
    "shulker": ("shulker", ""),
    "item": ("item", 'Item:{id:"minecraft:stick",count:3},PickupDelay:32767s'),
    "orb": ("experience_orb", "Value:5"),
    "arrow": ("arrow", ""),
    "stuck": ("arrow", 'inGround:1b,inBlockState:"minecraft:grass_block"'),
    "trident": ("trident", ""),
    "boat": ("oak_boat", ""),
    "chest_boat": ("oak_chest_boat", ""),
    "cart": ("minecart", ""),
    "hopper_cart": ("hopper_minecart", ""),
    "falling": ("falling_block", 'BlockState:"minecraft:sand",Time:1'),
    "tnt": ("tnt", "fuse:80"),
    "frame": ("item_frame", "Facing:1b,block_pos:[I;4,-60,4]"),
    "glow_frame": ("glow_item_frame", "Facing:3b,block_pos:[I;4,-60,4]"),
    "painting": ("painting", 'facing:0b,variant:"minecraft:kebab",block_pos:[I;4,-60,4]'),
    "knot": ("leash_knot", ""),
    "snowball": ("snowball", ""),
    "pearl": ("ender_pearl", ""),
    "fireball": ("fireball", ""),
    "wind_charge": ("wind_charge", ""),
    "firework": ("firework_rocket", "LifeTime:40"),
    "eye": ("eye_of_ender", ""),
    "cloud": ("area_effect_cloud", "Radius:3f,Duration:200"),
    "crystal": ("end_crystal", ""),
    "fangs": ("evoker_fangs", "Warmup:20"),
    "ominous": ("ominous_item_spawner", 'item:{id:"minecraft:stick",count:1},spawn_item_after_ticks:100L'),
    "armor_stand": ("armor_stand", ""),
    "display": ("item_display", ""),
    "marker": ("marker", ""),
    "interaction": ("interaction", ""),
    "lightning": ("lightning_bolt", ""),
}


def kinds(start, end):
    """One of each kind: a hop, a turn, a long way and another dimension."""
    @session()
    def run(p):
        keys = (*KEYS, "block_pos", "Facing", "facing", "inGround", "Fuse", "fuse", "Time")
        # A spectator leaves orbs and items where they are.
        p.do("gamemode spectator Alice")
        ready_nether(p)
        for name, (kind, nbt) in list(KINDS.items())[start:end]:
            p.row("layout", name)
            at = f"@e[tag={name},limit=1]"
            hanging = "block_pos" in nbt
            if hanging:
                p.do("fill 0 -61 0 15 -61 15 grass_block")
                p.do("setblock 4 -60 3 stone")
            motion = "" if hanging else "Motion:[0.1d,0.2d,-0.05d],fall_distance:3.5d,Rotation:[30f,10f]"
            if name in ("cloud", "fangs"):
                motion = "Rotation:[30f,10f]"
            p.summon(name, kind, "4.5 -59.5 4.5", ",".join(filter(None, [nbt, motion])))
            p.see()
            p.state(name, keys=keys)
            p.tp(f"tp {at} 7.25 -58 6.75", name, keys=keys)
            p.tp(f"tp {at} ~ ~ ~", name, keys=keys)
            p.tp(f"tp {at} 7.25 -58 6.75 100 -20", name, keys=keys, ticks=1)
            p.tp(f"tp {at} 40.25 -58 6.75", name, keys=keys, ticks=1)
            p.tp(f"execute in minecraft:the_nether run tp {at} 8.5 104 8.5", name, keys=keys)
            p.tp(f"execute in minecraft:overworld run tp {at} 6.5 -59 6.5", name, keys=keys, ticks=2)
            if hanging or kind == "leash_knot":
                # Nothing holds it up here. It notices at its next check.
                p.step(110)
                p.state(name, keys=("Pos",))
            p.do(f"kill {at}")
            p.do("setblock 4 -60 3 air")
            p.step(25)
            p.clear()
    return run


def ready_nether(p):
    p.do("execute in minecraft:the_nether run forceload add 0 0")
    p.do("execute in minecraft:the_nether run fill 0 100 0 15 110 15 air")
    p.do("execute in minecraft:the_nether run fill 0 103 0 15 103 15 stone")
    p.server.idle(3)
    p.clear()


NETHER = "execute in minecraft:the_nether run "
BODY = (*KEYS, "sleeping_pos", "SleepTimer", "FallFlying")


class Plots:
    """Clears the ground for each layout and keeps a selector per entity."""

    def __init__(self, p):
        self.p = p
        self.at = {}
        p.join("Bob", "2.5 -60 9.5")
        ready_nether(p)

    def layout(self, name):
        p = self.p
        p.row("layout", name)
        p.do("kill @e[type=!player]")
        p.do("fill 0 -60 0 15 -50 15 air")
        p.do("tp Alice 0.5 -60 0.5 0 0")
        p.do("tp Bob 2.5 -60 9.5 0 0")
        p.step(25)
        p.clear()

    def add(self, name, kind, place, nbt=""):
        self.p.summon(name, kind, place, nbt)
        self.at[name] = f"@e[tag={name},limit=1]"

    def rider(self, name, kind, *riders):
        self.at[name] = f"@e[tag={name},limit=1]"
        return self.p.rider(name, kind, *riders)

    def pair(self):
        """A pig that holds a cow by a lead."""
        self.add("holder", "pig", "4.5 -60 4.5", STILL)
        self.add("led", "cow", "5.5 -60 5.5", STILL + ",leash:{UUID:[I;0,0,7,%d]}" % self.p.count)
        self.p.step(3)


@session()
def riders(p):
    """Mobs that fall, glide, run or ride."""
    plots = Plots(p)
    layout, add, at = plots.layout, plots.add, plots.at

    layout("falling mob")
    add("a", "pig", "4.5 -40 4.5")
    p.step(12)
    p.state("a")
    p.tp(f"tp {at['a']} ~ ~ ~", "a", ticks=1)
    p.tp(f"tp {at['a']} 4.5 -45 4.5", "a", ticks=1)
    p.tp(f"tp {at['a']} 5.5 -60 5.5", "a", ticks=1)

    layout("gliding mob")
    add("a", "zombie", "4.5 -20 4.5", 'FallFlying:1b,equipment:{chest:{id:"minecraft:elytra"}},Motion:[0.3d,0d,0d]')
    p.step(3)
    p.state("a", keys=BODY)
    p.tp(f"tp {at['a']} 4.5 -30 4.5", "a", keys=BODY, ticks=1)

    layout("moving mob")
    add("a", "pig", "4.5 -60 4.5", "Motion:[0.6d,0.3d,0.2d]")
    p.tp(f"tp {at['a']} 6.5 -60 6.5", "a", ticks=1)

    layout("spread")
    add("a", "pig", "4.5 -60 4.5", STILL + ",Motion:[0.6d,0.3d,0.2d],fall_distance:3.5d,Rotation:[30f,10f]")
    add("b", "item", "4.5 -58 4.5", 'Motion:[0.6d,0.3d,0.2d],Item:{id:"minecraft:stick",count:1}')
    p.see()
    p.tp("spreadplayers 6 6 0 3 false @e[type=!player]", "a", "b", keys=("Rotation", "Motion", "OnGround", "fall_distance"))

    def cart_and_pig():
        add("cart", "minecart", "4.5 -60 4.5", f"Passengers:[{plots.rider('rider', 'pig')}]")
        p.see()
        p.state("cart", "rider", keys=BODY)

    layout("rider")
    cart_and_pig()
    p.tp(f"tp {at['rider']} 8.5 -60 8.5", "cart", "rider", keys=BODY, ticks=1)
    for command in ("tp {cart} 6.5 -60 9.5", "tp {cart} 6.5 -60 9.5 45 0", "tp {cart} {rider}", "tp {rider} {cart}"):
        layout(command)
        cart_and_pig()
        p.tp(command.format(**at), "cart", "rider", keys=BODY, ticks=1)

    for command in ("tp {base} 9.5 -60 4.5", "tp {base} 40.5 -60 4.5", "tp {mid} 9.5 -60 9.5",
                    "tp @e[type=!player] 6.5 -60 6.5"):
        layout(command)
        add("base", "camel", "4.5 -60 4.5",
            STILL + f",Passengers:[{plots.rider('mid', 'pig', plots.rider('top', 'chicken'))},{plots.rider('side', 'cow')}]")
        p.see()
        p.tp(command.format(**at), "base", "mid", "top", "side", keys=BODY, ticks=1)


@session()
def players(p):
    """Players on mounts, and every form that moves a player."""
    plots = Plots(p)
    layout, add, at = plots.layout, plots.add, plots.at
    for mount, kind, nbt in (("cart", "minecart", ""),
                             ("horse", "horse", STILL + ',Tame:1b,equipment:{saddle:{id:"minecraft:saddle"}}')):
        for command in ("tp {m} 6.5 -60 9.5", "tp {m} 60.5 -60 9.5", "tp {m} 6.5 -60 9.5 50 0", "tp Bob 9.5 -60 9.5",
                        "tp Bob {m}", "tp Bob ~ ~ ~", "tp {m} Bob"):
            layout(f"{mount}: {command}")
            add(mount, kind, "4.5 -60 4.5", nbt)
            p.do(f"ride Bob mount {at[mount]}")
            p.step(1)
            p.tp(command.format(m=at[mount]), mount, "Bob", keys=BODY, ticks=1)

    for command in ("tp Bob ~ ~ ~", "tp Bob 9.5 -60 9.5", "tp Bob 9.5 -60 9.5 40 ~5", "tp Bob 9.5 -60 9.5 facing 0 -60 0",
                    "tp Bob 9.5 -60 9.5 facing entity Alice", "tp Bob 9.5 -60 9.5 facing entity Alice eyes",
                    "execute anchored eyes run tp Bob 9.5 -60 9.5 facing 0 -60 0",
                    "execute as Bob at @s run tp @s ~1 ~ ~", "execute as Bob at @s run tp @s ~1 ~ ~ ~10 ~",
                    "execute as Bob at @s run tp @s ^ ^ ^1", "tp Bob Alice"):
        layout(command)
        p.tp(command, "Bob", keys=BODY)



@session()
def leads(p):
    """Leads whose ends are moved apart."""
    plots = Plots(p)
    layout, add, at = plots.layout, plots.add, plots.at
    keys = (*KEYS, "leash")
    for command in ("tp {led} 7.5 -60 7.5", "tp {led} 12.5 -60 4.5", "tp {led} 40.5 -60 4.5", "tp {holder} 6.5 -60 4.5",
                    "tp {holder} 40.5 -60 4.5", "tp @e[type=!player] 40.5 -60 4.5", NETHER + "tp {led} 8.5 104 8.5",
                    NETHER + "tp {holder} 8.5 104 8.5", NETHER + "tp @e[type=!player] 8.5 104 8.5"):
        layout(command)
        plots.pair()
        p.tp(command.format(**at), "holder", "led", keys=keys)
        for _ in range(4):
            p.step(1)
            p.state("holder", "led", keys=keys)
    for command in ("tp {led} 7.5 -60 7.5", "tp {led} 40.5 -60 4.5", NETHER + "tp {led} 8.5 104 8.5"):
        layout("fence: " + command)
        p.do("setblock 4 -60 4 oak_fence")
        add("led", "cow", "5.5 -60 5.5", STILL + ",leash:[I;4,-60,4]")
        p.step(3)
        p.tp(command.format(**at), "led", keys=keys)
        for _ in range(4):
            p.step(1)
            p.state("led", keys=keys)
    layout("knot moves")
    p.do("setblock 4 -60 4 oak_fence")
    p.do("setblock 8 -60 8 oak_fence")
    add("led", "cow", "5.5 -60 5.5", STILL + ",leash:[I;4,-60,4]")
    p.step(3)
    for where in ("6.5 -60 6.5", "8.5 -60 8.5"):
        p.tp(f"tp @e[type=leash_knot] {where}", "led", keys=keys)
        p.step(3)
        p.state("led", keys=keys)


@session()
def sleepers(p):
    """A villager taken from its bed at night."""
    plots = Plots(p)
    p.do("time set midnight")
    for where in ("4.5 -59.4375 5.5", "8.5 -60 8.5", "4.5 -59.4375 5.6", "40.5 -60 8.5"):
        plots.layout(where)
        p.do("setblock 4 -60 4 red_bed[part=foot,facing=south]")
        p.do("setblock 4 -60 5 red_bed[part=head,facing=south]")
        plots.add("sleeper", "villager", "4.5 -59.4375 5.5",
                  "sleeping_pos:[I;4,-60,5],Brain:{memories:{\"minecraft:home\":{value:"
                  "{dimension:\"minecraft:overworld\",pos:[I;4,-60,5]}}}}")
        p.step(5)
        p.state("sleeper", keys=BODY)
        p.tp(f"tp {plots.at['sleeper']} {where}", "sleeper", keys=BODY)
        for _ in range(6):
            p.tp("execute if block 4 -60 5 red_bed[occupied=true]")
            p.step(4)
            p.state("sleeper", keys=("Pos", "sleeping_pos"))


@session()
def crossings(p):
    """Mounts and riders sent to another dimension."""
    plots = Plots(p)
    layout, add, at = plots.layout, plots.add, plots.at
    for command in ("tp {base} 8.5 104 8.5", "tp {mid} 8.5 104 8.5", "tp @e[type=!player] 8.5 104 8.5"):
        layout(command)
        add("base", "camel", "4.5 -60 4.5", STILL + f",Passengers:[{plots.rider('mid', 'pig', plots.rider('top', 'chicken'))}]")
        p.see()
        p.tp(NETHER + command.format(**at), "base", "mid", "top", keys=BODY, ticks=1)
        p.tp("tp @e[type=!player] 6.5 -60 6.5", "base", "mid", "top", keys=BODY, ticks=1)
    for kind, mount, command in (("minecart", "cart", "tp {m} 8.5 104 8.5"), ("horse", "horse", "tp {m} 8.5 104 8.5"),
                                 ("minecart", "cart", "tp Bob 8.5 104 8.5"), ("pig", "pig", "tp {m} Bob")):
        layout(f"{mount}: {command}")
        add(mount, kind, "4.5 -60 4.5", STILL + ",Tame:1b" if kind == "horse" else "")
        if "Bob" not in command or "{m}" not in command:
            p.do(f"ride Bob mount {at[mount]}")
        else:
            p.do(f"{NETHER}tp Bob 8.5 104 8.5")
            p.server.idle(1)
        p.step(1)
        p.tp(NETHER + command.format(m=at[mount]), mount, "Bob", keys=BODY)
        p.server.idle(1)
        p.step(1)
        p.state(mount, "Bob", keys=BODY)


@session()
def turns(p):
    """How a mount's turn carries over to its riders, and where eyes are."""
    plots = Plots(p)
    for command in ("tp {cart} 6.5 -60 9.5 45 30", "tp {cart} 6.5 -60 9.5 facing 0 -50 0", "tp {cart} 6.5 -60 9.5 ~30 ~"):
        plots.layout(command)
        nbt = plots.rider("rider", "pig").replace("NoAI:1b", "NoAI:1b,Rotation:[20f,5f]")
        plots.add("cart", "minecart", "4.5 -60 4.5", f"Rotation:[10f,0f],Passengers:[{nbt}]")
        p.see()
        p.tp(command.format(**plots.at), "cart", "rider", ticks=1)
    plots.layout("player turns")
    plots.add("cart", "minecart", "4.5 -60 4.5", "Rotation:[10f,0f]")
    p.do("tp Bob 2.5 -60 9.5 20 5")
    p.do(f"ride Bob mount {plots.at['cart']}")
    p.step(1)
    p.tp(f"tp {plots.at['cart']} 6.5 -60 9.5 45 30", "cart", "Bob")
    plots.layout("eyes")
    plots.add("pig", "pig", "4.5 -50 4.5", STILL)
    for name, (kind, nbt) in KINDS.items():
        if kind in ("pig", "lightning_bolt") or "block_pos" in nbt:
            continue
        plots.add(name, kind, "8.5 -50 4.5", nbt)
        p.tp(f"tp {plots.at['pig']} 4.5 -50 4.5 facing entity {plots.at[name]} eyes", "pig", keys=("Rotation",))


@session()
def views(p):
    """What a viewer is sent as a mob moves about and leaves its view."""
    keys = ("Pos",)
    for name, kind, nbt in (("mob", "pig", STILL), ("item", "item", 'NoGravity:1b,Item:{id:"minecraft:stick",count:1}'),
                            ("boat", "oak_boat", "NoGravity:1b"), ("cart", "minecart", "NoGravity:1b"),
                            ("arrow", "arrow", "NoGravity:1b"), ("tnt", "tnt", "NoGravity:1b,fuse:30000"),
                            ("orb", "experience_orb", "NoGravity:1b"), ("frame", "item_frame", "Facing:1b,Fixed:1b,block_pos:[I;4,-59,4]"),
                            ("cloud", "area_effect_cloud", "Radius:3f,Duration:20000"), ("crystal", "end_crystal", "")):
        p.row("layout", name)
        at = f"@e[tag={name},limit=1]"
        p.summon(name, kind, "4.5 -59 4.5", nbt)
        p.step(3)
        for where in ("4.6 -59 4.5", "4.7 -59 4.5", "4.7 -59 4.5", "5.5 -59 4.5", "12.4 -59 4.5", "20.5 -59 4.5",
                      "20.5 -59 4.5 90 0", "20.5 -59 4.5 91 0", "20.6 -59 4.5 120 30", "20.6 -40 4.5", "4.5 -59 4.5 0 0"):
            p.tp(f"tp {at} {where}", name, keys=keys, ticks=3)
        # Out past the view, back in, and out and back before a tick ends.
        p.tp(f"tp {at} 300.5 -59 4.5", name, keys=keys, ticks=3)
        p.do("forceload add 300 4")
        p.server.idle(2)
        p.clear()
        p.tp(f"tp {at} 4.5 -59 4.5", name, keys=keys, ticks=3)
        p.tp(f"tp {at} 300.5 -59 4.5", name, keys=keys, ticks=3)
        p.tp(f"tp {at} 5.5 -59 4.5", name, keys=keys, ticks=3)
        p.do(f"kill {at}")
        p.step(1)
        p.do(f"kill {at}")
        p.step(1)


SPIN = "execute as @e[tag=spun] at @s run tp @s ~0.05 ~ ~ ~5 ~\n"


@session(functions={"probe/function/spin.mcfunction": SPIN,
                    "probe/function/twice.mcfunction": "tp @e[tag=spun] 9.5 -59 9.5\ntp @e[tag=spun] 4.5 -59 4.5\n",
                    "probe/function/away.mcfunction": "tp @e[tag=spun] 9.5 -59 300.5\ntp @e[tag=spun] 4.5 -59 4.5\n",
                    "probe/function/cross.mcfunction": "execute in minecraft:the_nether run tp @e[tag=spun] 8.5 104 8.5\n"
                    "execute in minecraft:overworld run tp @e[tag=spun] 4.5 -59 4.5\n"})
def many(p):
    """Several moves a tick, and one each tick."""
    keys = ("Pos", "Rotation")
    p.do("execute in minecraft:the_nether run forceload add 0 0")
    p.do("forceload add 0 300")
    p.server.idle(3)
    for kind, nbt in (("pig", STILL), ("oak_boat", "NoGravity:1b"), ("minecart", "NoGravity:1b")):
        p.row("layout", kind)
        p.summon("spun", kind, "4.5 -59 4.5", nbt)
        p.step(3)
        for function in ("twice", "away", "cross"):
            p.tp(f"function probe:{function}", "spun", keys=keys, ticks=2)
        for _ in range(30):
            p.do("function probe:spin")
            p.step(1)
        p.state("spun", keys=keys)
        p.do("kill @e[tag=spun]")
        # A body still pushes what comes near it.
        p.step(25)


@session()
def far(p):
    """Destinations in chunks nobody has loaded, and past every edge."""
    keys = ("Pos", "Rotation", "Motion")
    pig = "@e[tag=pig,limit=1]"
    for where in ("1000.5 -60 0.5", "29999990.5 -60 0.5", "29999999.5 -60 0.5", "-30000000 -60 0.5", "4.5 -300 4.5", "4.5 1000 4.5"):
        p.row("layout", where)
        p.summon("pig", "pig", "4.5 -60 4.5", STILL)
        p.step(1)
        p.tp(f"tp {pig} {where}", "pig", keys=keys, ticks=1)
        x, _, z = where.split()
        p.tp(f"tp {pig} 5.5 -60 5.5", "pig", keys=keys)
        if abs(float(x)) < 29999900:
            p.do(f"forceload add {int(float(x))} {int(float(z))}")
            p.server.idle(2)
            p.step(1)
            p.state("pig", keys=keys)
            p.tp(f"tp {pig} 5.5 -60 5.5", "pig", keys=keys, ticks=1)
            p.do("forceload remove all")
        p.do("kill @e[type=!player]")
        p.do("kill @e[type=!player]")
        p.step(1)
    p.row("layout", "border")
    p.do("worldborder set 20")
    p.summon("pig", "pig", "4.5 -60 4.5", STILL)
    p.summon("item", "item", "4.5 -60 4.5", 'NoGravity:1b,Item:{id:"minecraft:stick",count:1}')
    p.tp(f"tp {pig} 15.5 -60 4.5", "pig", keys=keys, ticks=2)
    p.tp("tp @e[tag=item] 15.5 -60 4.5", "item", keys=keys, ticks=2)
    p.do("worldborder set 59999968")
    p.do("kill @e[type=!player]")
    for number_, tail in enumerate(("save-all flush", "stop")):
        p.row("layout", f"restart {tail}")
        p.summon("pig", "pig", "4.5 -60 4.5", STILL)
        p.step(1)
        p.tp(f"tp {pig} {2000 + 1000 * number_}.5 -60 0.5", "pig", keys=keys)
    p.server.console("save-all flush")
    time.sleep(3)


CROSS = ("execute in minecraft:the_nether run tp @e[tag={0}] 12.5 104 4.5\n"
         "execute in minecraft:overworld run tp @e[tag={0}] {1}\n")
CART_FUNCTIONS = {f"probe/function/{name}_and_back.mcfunction": CROSS.format(name, at) for name, at in (
    ("early", "8.5 -59 4.5"), ("late", "8.5 -59 8.5"), ("cart", "4.5 -60 4.5"), ("b", "4.5 -60 8.5"))} | {
    "probe/function/swap.mcfunction": "execute in minecraft:the_nether run tp @s 12.5 104 4.5\n"
    "summon command_block_minecart 4.5 -60 4.5 {Tags:[fresh]}\nsummon tnt 8.5 -59 12.5 {Tags:[fresh],fuse:500}\n"}
FUSE = ("Pos", "fuse")
ORDERS = ("Pos", "SuccessCount", "LastExecution", "LastOutput")
AWAY = "12.5 104 4.5"


class Carts(Plots):
    """A command cart on a rail with TNT before and after it in the list. A fuse counts the turns its TNT has had."""

    def __init__(self, p):
        super().__init__(p)
        p.do(f"{NETHER}fill 4 105 4 12 106 12 air")
        # They would be taken for a command's reply.
        p.do("gamerule show_advancement_messages false")

    def rail(self, dimension, x, y, z, power="grass_block"):
        at = f"execute in minecraft:{dimension} run setblock {x}"
        self.p.do(f"{at} {y} {z} air")
        self.p.do(f"{at} {y - 1} {z} {power}")
        self.p.do(f"{at} {y} {z} activator_rail")

    def cart(self, name, command, at="4.5 -60 4.5", dimension="overworld", extra=""):
        nbt = f'Command:"{command}"' + (f",{extra}" if extra else "")
        self.p.summon(name, "command_block_minecart", at, nbt, dimension)
        self.at[name] = f"@e[tag={name},limit=1]"

    def tnt(self, name, at, dimension="overworld"):
        self.p.summon(name, "tnt", at, "NoGravity:1b,fuse:500", dimension)

    def fire(self, watched, where="4 -61 4", dimension="overworld", ticks=2):
        """Powers the rail, so that the cart runs its command on the next tick."""
        p = self.p
        p.step(5)
        prefix = NETHER if dimension == "the_nether" else ""
        p.tp(f"{prefix}setblock {where} redstone_block")
        for _ in range(ticks):
            p.step(1)
            for name, keys in watched.items():
                p.state(name, keys=[key for key in keys if not key.startswith("Last")])
                if "LastExecution" in keys:
                    self.last(name)

    def last(self, name):
        """How long ago a cart ran, and whether it has kept anything it was told."""
        def ask(line):
            return text(self.p.server.run(line)[0])
        ran, said = (self.p.shown(ask(f"data get entity {self.at[name]} {key}")) for key in ("LastExecution", "LastOutput"))
        now = int(flatten(ask("time query gametime")["with"][-1]))
        self.p.row("state", name, "LastExecution", ran if ran == "-" else int(ran.rstrip("L")) - now)
        self.p.row("state", name, "LastOutput", said if said == "-" else "set")

    def run(self, label, command, extra="", dimension="overworld", watched=(), **more):
        self.layout(label)
        self.rail("overworld", 4, -60, 4)
        self.rail("the_nether", 8, 104, 8)
        self.tnt("early", "8.5 -59 4.5")
        self.tnt("nether_early", "4.5 104 12.5", "the_nether")
        self.cart("cart", command, *(("8.5 104 8.5", "the_nether") if dimension == "the_nether" else ()), extra=extra)
        self.tnt("late", "8.5 -59 8.5")
        self.tnt("later", "8.5 -59 12.5")
        self.tnt("nether_late", "8.5 104 12.5", "the_nether")
        everyone = {name: FUSE for name in ("early", "late", "later", "nether_early", "nether_late")} | {"cart": ORDERS}
        where = "8 103 8" if dimension == "the_nether" else "4 -61 4"
        self.fire(everyone | dict(watched), where, dimension, **more)


@session(functions=CART_FUNCTIONS)
def carts(p):
    """What a command cart does to the entities that have ticked and those still to."""
    run = Carts(p).run
    run("early leaves", f"{NETHER}tp @e[tag=early] {AWAY}")
    run("late leaves", f"{NETHER}tp @e[tag=late] {AWAY}")
    run("all leave", f"{NETHER}tp @e[type=tnt] {AWAY}")
    run("everything leaves", f"{NETHER}tp @e[type=!player] {AWAY}")
    run("early goes and comes back", "function probe:early_and_back", ticks=6)
    run("late goes and comes back", "function probe:late_and_back", ticks=6)
    run("everything ends", "kill @e[type=tnt]")
    run("one arrives", "summon tnt 12.5 -59 12.5 {Tags:[fresh],NoGravity:1b,fuse:500}", watched={"fresh": FUSE})


@session(functions=CART_FUNCTIONS)
def cart_trips(p):
    """A cart that sends itself away, and one in the Nether, which ticks after the overworld."""
    run = Carts(p).run
    run("the cart leaves", f"{NETHER}tp @s {AWAY}")
    run("the cart leaves for a powered rail in the_nether", f"{NETHER}tp @s 8.5 104 8.5", ticks=8)
    run("cart goes and comes back", "function probe:cart_and_back", ticks=6)
    run("another cart takes its place", "function probe:swap", watched={"fresh": FUSE})
    home = "execute in minecraft:overworld run tp"
    run("the_nether sends one home", f"{home} @e[tag=nether_late] 12.5 -59 12.5", dimension="the_nether")
    run("the_nether calls one that has ticked", f"{NETHER}tp @e[tag=early] {AWAY}", dimension="the_nether")
    run("the_nether cart goes home", f"{home} @s 12.5 -60 12.5", dimension="the_nether")


def aboard(cases):
    """A cart with a calf on it that has a chick on its back. Their ages count their turns."""
    @session(functions=CART_FUNCTIONS)
    def run(p):
        plots = Carts(p)
        young = "NoAI:1b,Age:-500"
        for label, command in cases.items():
            top = plots.rider("top", "chicken").replace("NoAI:1b", young)
            rider = plots.rider("rider", "cow", top).replace("NoAI:1b,Pass", f"{young},Pass")
            plots.run(label, command, extra=f"Passengers:[{rider}]",
                      watched={"rider": ("Pos", "Age"), "top": ("Pos", "Age")}, ticks=6 if "back" in label else 2)
    return run


@session(functions=CART_FUNCTIONS)
def cart_order(p):
    """Which carts still get their turn, in which order from then on, and players and mounts that leave."""
    plots = Carts(p)
    log = "data modify storage probe:log order append value '{}'"
    for label, command in (("a leaves for the_nether", f"{NETHER}tp @e[tag=a] 8.5 104 8.5"),
                           ("b leaves for the_nether", f"{NETHER}tp @e[tag=b] 8.5 104 8.5"),
                           ("b keeps going and coming back", "function probe:b_and_back"), ("nobody leaves", log.format("m"))):
        plots.layout(label)
        p.do("data modify storage probe:log order set value []")
        plots.rail("the_nether", 8, 104, 8, "redstone_block")
        for name, x, z in (("a", 4, 4), ("mover", 8, 4), ("b", 4, 8), ("c", 8, 8)):
            plots.rail("overworld", x, -60, z)
            plots.cart(name, command if name == "mover" else log.format(name), f"{x}.5 -60 {z}.5")
        p.step(5)
        p.tp("fill 3 -61 3 9 -61 9 redstone_block")
        for _ in range(3):
            p.step(4)
            p.tp("data get storage probe:log order")
        p.do("fill 3 -61 3 9 -61 9 grass_block")
    for label, command in (("mount leaves", f"{NETHER}tp @e[tag=mount] {AWAY}"),
                           ("cart leaves its mount", f"{NETHER}tp @s {AWAY}")):
        plots.layout(label)
        plots.rail("overworld", 4, -60, 4)
        rider = plots.rider("cart", "command_block_minecart").replace("NoAI:1b", f'Command:"{command}"')
        plots.add("mount", "interaction", "4.5 -60.1 4.5", f"width:0.1f,height:0.1f,Passengers:[{rider}]")
        plots.tnt("late", "8.5 -59 8.5")
        plots.fire({"cart": ORDERS, "mount": ("Pos",), "late": FUSE})
    for label, command in (("Bob rides into the_nether", f"{NETHER}tp @s {AWAY}"),
                           ("Bob is sent to the_nether", f"{NETHER}tp Bob {AWAY}")):
        plots.layout(label)
        plots.rail("overworld", 4, -60, 4)
        plots.tnt("early", "8.5 -59 4.5")
        plots.cart("cart", command)
        plots.tnt("late", "8.5 -59 8.5")
        p.do(f"ride Bob mount {plots.at['cart']}")
        plots.fire({"early": FUSE, "late": FUSE, "cart": ORDERS}, ticks=1)
        p.server.idle(1)
        p.state("Bob", keys=("Pos",))
        p.do("tp Bob 2.5 -60 9.5 0 0")
        p.server.idle(1)


MODES = {"forms": forms, "mobs": kinds(0, 6), "flying": kinds(6, 16), "placed": kinds(16, 25),
         "others": kinds(25, None), "riders": riders, "players": players, "leads": leads, "sleepers": sleepers,
         "crossings": crossings, "turns": turns,
         "views": views, "many": many, "far": far, "carts": carts, "cart_trips": cart_trips,
         "cart_riders": aboard({"the cart leaves with its rider": f"{NETHER}tp @s {AWAY}",
                                "its rider leaves": f"{NETHER}tp @e[tag=rider] {AWAY}",
                                "its rider's rider leaves": f"{NETHER}tp @e[tag=top] {AWAY}",
                                "picked apart": f"{NETHER}tp @e[tag=!early,type=!tnt,type=!player] {AWAY}"}),
         "cart_seats": aboard({"the cart ends itself": "kill @s", "its rider ends": "kill @e[tag=rider]",
                               "its rider gets off": "ride @e[tag=rider,limit=1] dismount",
                               "riders come back": "function probe:cart_and_back"}),
         "cart_order": cart_order}

if __name__ == "__main__":
    target = Path(sys.argv[1]).resolve()
    target.mkdir(parents=True, exist_ok=True)
    with (target / f"{sys.argv[2]}.tsv").open("x") as trace:
        MODES[sys.argv[2]](target, sys.argv[3] if len(sys.argv) > 3 else None, trace)
