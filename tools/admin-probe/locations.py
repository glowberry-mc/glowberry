"""Record location searches, forced chunks and spreads on offline dedicated servers.

Usage: locations.py <fresh directory> <locate|force|poi|worlds|complete|surfaces|heights|spacing|teams|refusals|edges|dead|far> [server binary]
Set GLOWBERRY_SERVER_JAR to use another jar. Give a server binary to drive it
instead of vanilla, for reading the two side by side.

Every row the server is given is written down, so a test can play it back:
`do` and `wait` set things up, `command` is followed by its `reply` rows and
its `outcome`, `test` holds a condition and `at` where an entity ended up.
"""
import gzip
import io
import json
import os
from pathlib import Path
import select
import socket
import struct
import subprocess
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from tick_end import Client, data, root, string, var, version  # noqa: E402


def payload(stream, kind):
    """One NBT value without its name."""
    fixed = {1: ">b", 2: ">h", 3: ">i", 4: ">q", 5: ">f", 6: ">d"}
    if kind in fixed:
        return struct.unpack(fixed[kind], stream.read(struct.calcsize(fixed[kind])))[0]
    if kind in (7, 11, 12):
        count = struct.unpack(">i", stream.read(4))[0]
        cell = {7: ">b", 11: ">i", 12: ">q"}[kind]
        return [struct.unpack(cell, stream.read(struct.calcsize(cell)))[0] for _ in range(count)]
    if kind == 8:
        return stream.read(struct.unpack(">H", stream.read(2))[0]).decode("utf-8", "replace")
    if kind == 9:
        inner = stream.read(1)[0]
        return [payload(stream, inner) for _ in range(struct.unpack(">i", stream.read(4))[0])]
    if kind == 10:
        value = {}
        while tag := stream.read(1)[0]:
            key = payload(stream, 8)
            value[key] = payload(stream, tag)
        return value
    raise ValueError(f"NBT tag {kind}")


def text(body):
    stream = io.BytesIO(body)
    return payload(stream, stream.read(1)[0])


def saved(path):
    if not path.exists():
        return None
    stream = io.BytesIO(gzip.decompress(path.read_bytes()))
    kind = stream.read(1)[0]
    payload(stream, 8)
    return payload(stream, kind)


def waiting(what, patience=120):
    """Comes round again for as long as it is worth waiting for something."""
    end = time.monotonic() + patience
    while time.monotonic() < end:
        yield
        time.sleep(0.05)
    raise TimeoutError(f"gave up on {what} after {patience} seconds")


class Server:
    """A dedicated server with an operator named Alice."""

    def __init__(self, work, out, binary=None, **properties):
        self.work = work
        self.out = out
        self.row("start", json.dumps(properties))
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            self.port = sock.getsockname()[1]
        work.mkdir(parents=True, exist_ok=True)
        (work / "eula.txt").write_text("eula=true\n")
        (work / "hosts").write_text("127.0.0.1 localhost\n")
        settings = {
            "server-ip": "127.0.0.1", "server-port": self.port, "online-mode": "false",
            "white-list": "false", "network-compression-threshold": -1, "level-seed": 42,
            "view-distance": 3, "simulation-distance": 3, "spawn-protection": 0,
            "difficulty": "peaceful", "pause-when-empty-seconds": -1, "max-tick-time": -1, "op-permission-level": 4,
        } | properties
        (work / "server.properties").write_text(
            "".join(f"{key}={value}\n" for key, value in settings.items()))
        env = dict(os.environ, GLOWBERRY_DATA_DIR=str(data))
        env.setdefault("GLOWBERRY_CACHE", str(work.parent / "cache"))
        command = [binary] if binary else [
            "java", "-XX:ActiveProcessorCount=2", "-Xmx2G", "-Djdk.net.hosts.file=hosts",
            "-Dhttps.proxyHost=127.0.0.1", "-Dhttps.proxyPort=1", *self.vanilla(), "nogui",
        ]
        self.log = (work / "console.log").open("a+")
        self.began = self.log.seek(0, os.SEEK_END)
        self.process = subprocess.Popen(
            ["nice", "-n", "15", *command], cwd=work, stdin=subprocess.PIPE, stdout=self.log,
            stderr=subprocess.STDOUT, text=True, env=env)
        self.client = None

    def vanilla(self):
        """What Java is told to run."""
        return ["-jar", str(os.getenv("GLOWBERRY_SERVER_JAR", root / f"data/server-{version['id']}.jar"))]

    def row(self, *cells):
        self.out.write("\t".join(map(str, cells)) + "\n")
        self.out.flush()

    def console(self, line):
        print(line, file=self.process.stdin, flush=True)

    def ready(self):
        """Wait until the world ticks. A login before that can be lost."""
        while True:
            log = (self.work / "console.log").read_bytes()[self.began:]
            if b"Done (" in log or f"listening on 127.0.0.1:{self.port}".encode() in log:
                return
            if self.process.poll() is not None:
                raise RuntimeError(f"startup failed, see {self.work}/console.log")
            time.sleep(0.2)

    def join(self):
        self.ready()
        self.client = Client(self.port, "Alice")
        self.client.socket.settimeout(600)
        self.row("join", "Alice")
        self.console("op Alice")
        # A build that reaches into a chunk still loading fails without a word.
        near = " ".join(f"if loaded ~{x} ~ ~{z}" for x in (-16, 16) for z in (-16, 16))
        for _ in waiting("the chunks around Alice"):
            self.console(f"execute at Alice {near} run say near")
            self.console("say ready")
            if b"near" in self.client.until("disguised_chat"):
                self.client.until("disguised_chat", b"ready")
                return self.client

    def leave(self):
        self.row("leave", "Alice")
        self.client.close()
        self.client = None
        time.sleep(0.5)

    def run(self, command):
        """The chat packets one command sends its player, up to a `list`."""
        self.client.send("chat_command", string(command))
        self.client.send("chat_command", string("list"))
        replies = []
        while True:
            name, body = self.client._read_packet()
            if name != "system_chat":
                continue
            if b"commands.list.players" in body:
                return replies
            replies.append(body[:-1])

    def do(self, line):
        """A command whose reply doesn't matter."""
        self.row("do", line)
        if self.client:
            self.run(line)
        else:
            self.console(line)

    def wait(self, seconds):
        self.row("wait", seconds)
        self.idle(seconds)

    def wait_ticks(self, count):
        """Wait on the world's clock, however slowly it runs."""
        def now():
            return int(flatten(text(self.run("time query gametime")[0])["with"][-1]))

        self.row("wait", count / 20)
        start, limit = now(), time.time() + count / 20 + 120
        while (ran := now() - start) < count:
            if time.time() > limit:
                raise TimeoutError(f"only {ran} of {count} ticks ran in {count / 20 + 120:.0f} seconds")
            self.idle(0.05)

    def idle(self, seconds):
        """Keep answering the server while its world runs on."""
        end = time.time() + seconds
        while (left := end - time.time()) > 0:
            if self.client is None:
                time.sleep(left)
            elif select.select([self.client.socket], [], [], left)[0]:
                self.client._read_packet()

    def matches(self, test):
        """A console-only test, so it also works with no players online."""
        mark = f"probe{time.time_ns()}"
        self.console(f"execute {test} run say {mark} yes")
        self.console(f"say {mark} done")
        while True:
            self.idle(0.05)
            log = (self.work / "console.log").read_text(errors="replace")
            if f"{mark} done" in log:
                found = f"{mark} yes" in log
                self.row("test", test, found)
                return found

    def stop(self, patience=60):
        if self.client:
            self.leave()
        if self.process.poll() is None:
            self.console("stop")
            try:
                self.process.wait(timeout=patience)
            except subprocess.TimeoutExpired:
                # A world with chunks at its very edge never finishes saving.
                self.process.kill()
                self.process.wait()
        self.log.close()


def record(server, command):
    out = server.out
    began = time.time()
    replies = server.run(command)
    out.write(f"command\t{command}\n")
    for body in replies:
        out.write(f"reply\t{body.hex()}\t{json.dumps(text(body))}\n")
    print(f"{time.time() - began:7.3f}s {command}")
    for body in replies:
        print("        ", json.dumps(text(body)))
    out.flush()


def names(kind, folder="worldgen"):
    base = data / "data/minecraft" / folder / kind
    return sorted("minecraft:" + str(p.relative_to(base))[:-5] for p in base.rglob("*.json"))


def locate(work, binary, out):
    server = Server(work / "server", out, binary)
    try:
        server.join()
        origins = {
            "overworld": [(0, 64, 0), (-1000, 70, 731), (10007, 12, -8003)],
            "the_nether": [(0, 64, 0), (-517, 100, 1203)],
            "the_end": [(0, 64, 0), (1500, 70, -900)],
        }
        structures = names("structure") + ["#" + n for n in names("structure", "tags/worldgen")]
        biomes = names("biome") + ["#" + n for n in names("biome", "tags/worldgen")]
        only = os.getenv("PROBE_DIMENSION")
        for dimension, places in origins.items():
            if only and dimension != only:
                continue
            for x, y, z in places:
                at = f"execute in minecraft:{dimension} positioned {x} {y} {z} run locate"
                for name in structures:
                    record(server, f"{at} structure {name}")
                for name in biomes:
                    record(server, f"{at} biome {name}")
        for tail in ("structure minecraft:absent", "structure #minecraft:absent", "biome absent",
                     "biome #minecraft:absent", "poi absent", "poi #absent", "structure", "biome", "poi", ""):
            record(server, f"locate {tail}".strip())
    finally:
        server.stop()


FLAT = {"level-type": "minecraft:flat", "generate-structures": "false"}


def value(server, command):
    """Record a command with its success and result."""
    out = server.out
    server.run("data merge storage probe:out {ok:-1,n:-1}")
    out.write(f"command\t{command}\n")
    replies = server.run("execute store success storage probe:out ok int 1 "
                         f"store result storage probe:out n int 1 run {command}")
    for body in replies:
        out.write(f"reply\t{body.hex()}\t{json.dumps(text(body))}\n")
    got = [field(server, "storage probe:out", key) for key in ("ok", "n")]
    out.write(f"outcome\t{got[0]}\t{got[1]}\n")
    out.flush()
    print(command, got, *(json.dumps(text(body)) for body in replies), sep="\n    ")


def field(server, target, path):
    replies = server.run(f"data get {target} {path}")
    found = text(replies[0])["with"]
    last = found[-1]
    return flatten(last)


def flatten(part):
    if isinstance(part, dict):
        return "".join(flatten(part.get(key, "")) for key in ("", "text")) + "".join(
            flatten(child) for child in part.get("extra", []))
    return str(part)


def plot(server, cx, cz, dimension, floor):
    """Give each chunk going east from a forced one the same set of clocks."""
    for ring in range(4):
        x, z = (cx + ring) * 16, cz * 16
        for line in (
            f"fill {x + 1} {floor} {z + 1} {x + 14} {floor} {z + 14} grass_block",
            f"fill {x + 1} {floor + 1} {z + 1} {x + 14} {floor + 9} {z + 14} air",
            f"fill {x + 2} {floor + 1} {z + 2} {x + 4} {floor + 1} {z + 4} stone",
            f"setblock {x + 7} {floor + 1} {z + 3} repeater[facing=west]",
            f"setblock {x + 6} {floor + 1} {z + 3} redstone_block",
            f"setblock {x + 10} {floor + 1} {z + 3} piston[facing=up]",
            f"setblock {x + 11} {floor + 1} {z + 3} redstone_block",
            f"setblock {x + 7} {floor + 1} {z + 7} chest",
            f"setblock {x + 7} {floor + 2} {z + 7} hopper[facing=down]"
            "{Items:[{Slot:0b,id:\"minecraft:diamond\",count:1}]}",
            f"setblock {x + 11} {floor + 1} {z + 11} lava",
            f"fillbiome {x} {floor} {z} {x + 15} {floor + 9} {z + 15} snowy_plains",
            f"summon item {x + 3}.5 {floor + 8} {z + 11}.5 {{Tags:[ring{ring}],"
            "Item:{id:\"minecraft:stick\",count:1}}",
        ):
            server.do(f"execute in {dimension} run {line}")


def ticked(server, cx, cz, dimension, floor, saved=False):
    rows = {}
    for ring in range(4):
        x, z = (cx + ring) * 16, cz * 16
        at = f"in {dimension} positioned {x + 3}.5 {floor + 1} {z + 11}.5"
        rows[ring] = {name: server.matches(f"{at} {test}") for name, test in {
            "loaded": f"if loaded {x} {floor} {z}",
            "random": f"if block {x + 3} {floor} {z + 3} dirt",
            "scheduled": f"if block {x + 7} {floor + 1} {z + 3} repeater[powered=true]",
            "event": f"if block {x + 10} {floor + 1} {z + 3} piston[extended=true]",
            "hopper": f"if items block {x + 7} {floor + 1} {z + 7} container.* diamond",
            "snow": f"if block {x + 13} {floor + 1} {z + 13} snow",
            "fluid": f"if block {x + 11} {floor + 1} {z + 10} lava",
            "entity": f"if entity @e[tag=ring{ring},distance=..2]",
        }.items() if not (saved and name == "event")}
        server.do(f"execute in {dimension} run kill @e[tag=ring{ring}]")
    return rows


def force(work, binary, out):
    pause = int(os.getenv("PROBE_PAUSE", "-1"))
    server = Server(work / "server", out, binary, **FLAT, **{"pause-when-empty-seconds": pause})
    files = {}

    def show(label, rows):
        for ring, row in rows.items():
            print(label, ring, row)

    def trial(label, at, dimension="minecraft:overworld", floor=-61):
        plot(server, *at, dimension, floor)
        server.wait(4)
        show(label, ticked(server, *at, dimension, floor))

    try:
        server.join()
        server.do("gamerule random_tick_speed 1500")
        server.do("weather rain")
        server.do("tp Alice 0.5 -60 0.5")
        if pause < 0:
            for tail in ("query", "query 0 0", "add 0 0", "add 0 0", "add 5 5 6 6", "query 0 0", "add 0 0 16 0", "remove 16 0 32 0",
                         "query 16 0", "query", "add 0 0 40 20", "query", "add -1 -1", "query",
                         "add 100 100 -100 -100", "query", "remove 0 0", "remove 0 0",
                         "remove 0 0 100 100", "query", "remove all", "remove all", "query",
                         "add 0 0 255 255", "remove all", "add 0 0 256 255", "add 0 0 4095 0",
                         "remove 0 0 4096 0", "remove 0 0 4095 0", "add 30000000 0", "add 29999999 0",
                         "add 0 -30000001", "add -30000000 0", "remove all", "query 30000000 0",
                         "query -30000001 0", "add ~20 ~-20", "query", "query ~20 ~-20",
                         "remove ~20.9 ~-20", "query 1.5 1.5", "add ^ ^", "add 1", "remove", "add"):
                value(server, f"forceload {tail}")
            server.do("tp Alice 100.5 -60 200.5")
            for tail in ("query ^ ^", "query ^5 ^5", "query ^ ~", "query ~ ^", "query ~", "query 5 ", "query a a"):
                value(server, f"forceload {tail}")
            for turn in ("0 0", "90 0", "30 0", "0 45", "-120 -60"):
                for tail in ("^20 ^40", "^ ^40", "^-33 ^"):
                    value(server, f"execute rotated {turn} run forceload query {tail}")
            server.do("tp Alice 0.5 -60 0.5")
            value(server, "execute in minecraft:the_nether run forceload query")
            value(server, "execute in minecraft:the_nether run forceload add 32 48")
            value(server, "execute in minecraft:the_nether run forceload query")
            value(server, "execute in minecraft:the_nether run forceload remove all")
        for line in ("forceload add 1000 1000", "forceload add -320 0 -300 0",
                     "execute in minecraft:the_nether run forceload add 160 160"):
            server.do(line)
        server.wait(5)
        trial("online", (62, 62))
        trial("nether online", (10, 10), "minecraft:the_nether", 100)
        server.leave()
        server.wait(max(pause, 0) + 2)
        trial("empty", (62, 62))
        server.wait(20)
        trial("empty later", (62, 62))
        trial("nether empty", (10, 10), "minecraft:the_nether", 100)
        plot(server, 62, 62, "minecraft:overworld", -61)
        # The Nether's tickets come last.
        server.stop(600)
        for path in sorted((work / "server/world").rglob("*.dat")):
            if "ticket" in path.name or "chunks" in path.name or "forced" in path.name:
                files[str(path.relative_to(work / "server/world"))] = saved(path)
        server.row("files", json.dumps(files))
        print(files)
        server = Server(work / "server", out, binary, **FLAT, **{"pause-when-empty-seconds": pause})
        server.ready()
        server.wait(10)
        # The stop can come before or after a queued block event, which isn't saved.
        show("restart", ticked(server, 62, 62, "minecraft:overworld", -61, saved=True))
        trial("restart later", (62, 62))
        trial("restart nether", (10, 10), "minecraft:the_nether", 100)
        server.join()
        for dimension in ("overworld", "the_nether"):
            value(server, f"execute in minecraft:{dimension} run forceload query")
    finally:
        server.stop()


def worlds(work, binary, out):
    """Searches in worlds without noise terrain or without structures."""
    for name, properties in {
        "flat": FLAT,
        "flat villages": FLAT | {"generate-structures": "true"},
        "no structures": {"generate-structures": "false"},
    }.items():
        server = Server(work / name.replace(" ", "-"), out, binary, **properties)
        try:
            server.join()
            server.row("world", name)
            for x, y, z in ((0, 64, 0), (1003, -60, -777), (5, -200, 9), (5, 900, 9), (29999000, 64, 0)):
                at = f"execute positioned {x} {y} {z} run locate"
                for tail in ("structure village_plains", "structure #village", "structure stronghold",
                             "biome plains", "biome desert", "biome #is_overworld"):
                    record(server, f"{at} {tail}")
        finally:
            server.stop()


COMPLETIONS = ["forceload ", "forceload remove ", "forceload remove a", "forceload add ", "locate ", "locate structure ",
               "locate structure #", "locate structure fort", "locate structure #vi", "locate structure minecraft:st",
               "locate biome ", "locate biome #", "locate biome des", "locate poi ", "locate poi #", "locate poi be",
               "spreadplayers 0 0 0 1 ", "spreadplayers 0 0 0 1 under ", "spreadplayers 0 0 0 1 u",
               "spreadplayers 0 0 0 1 under 5 ", "spreadplayers 0 0 0 1 true "]


def complete(work, binary, out):
    server = Server(work / "server", out, binary, **FLAT)
    try:
        client = server.join()
        server.do("tp Alice 0.5 -60 0.5")
        for n, line in enumerate(COMPLETIONS, 1):
            client.send("command_suggestion", var(n) + string("/" + line))
            body = client.until("command_suggestions")
            out.write(f"complete\t{line}\t{body.hex()}\n")
            print(line, body)
    finally:
        server.stop()


def poi(work, binary, out):
    """What a point of interest search reaches, how it breaks ties and what it reads from unloaded chunks."""
    server = Server(work / "server", out, binary, **FLAT)

    def ask(kind, *at):
        where = " ".join(map(str, at))
        record(server, f"execute positioned {where} run locate poi minecraft:{kind}")

    def put(kind, *at):
        server.do(f"setblock {' '.join(map(str, at))} {kind}")

    def clear():
        for at in placed:
            server.do(f"setblock {' '.join(map(str, at))} air")
        placed.clear()

    placed = []

    def layout(label, origin, *cells, block="lodestone", kind="lodestone"):
        server.row("layout", label)
        for at in cells:
            put(block, *at)
            placed.append(at)
        ask(kind, *origin)
        clear()

    try:
        server.join()
        server.do("gamemode creative Alice")
        server.do("tp Alice 0.5 -60 0.5")
        server.do("forceload add -112 -112 111 111")
        server.do("forceload add 200 0 300 40")
        server.do("forceload add 200 200 300 220")
        server.wait(5)
        layout("none", (0, -50, 0))
        layout("one", (0, -50, 0), (30, -50, 40))
        layout("height", (0, -50, 0), (3, 200, 4))
        layout("height against distance", (0, -50, 0), (3, 100, 4), (90, -50, 0))
        layout("fraction", (0.9, -50, 0.9), (10, -50, 0))
        # Equal distances, in every pair of placing orders.
        around = [(20, -50, 0), (-20, -50, 0), (0, -50, 20), (0, -50, -20), (0, -30, 0)]
        for first in around:
            for second in around:
                if first != second:
                    layout("tie", (0, -50, 0), first, second)
        near = [(5, -50, 0), (0, -50, 5), (3, -50, 4), (4, -50, 3), (0, -45, 0)]
        for first in near:
            for second in near:
                if first != second:
                    layout("tie within a chunk", (0, -50, 0), first, second)
        layout("tie over all", (0, -50, 0), *around)
        # The edge of the reach, along an axis and on the diagonal.
        for x in (254, 255, 256, 257, 258, 270, 271, 272):
            layout(f"edge {x}", (0, -50, 0), (x, -50, 0))
        for x, z in ((254, 30), (256, 16), (255, 22), (256, 1)):
            layout(f"edge {x} {z}", (0, -50, 0), (x, -50, z))
        for x, z in ((201, 200), (210, 210)):
            layout(f"corner {x} {z}", (0, -50, 0), (x, -50, z))
        layout("edge below", (0, 206, 0), (0, -50, 0))
        layout("edge below", (0, 207, 0), (0, -50, 0))
        # Types and tags.
        layout("bell", (0, -50, 0), (9, -50, 9), block="bell", kind="meeting")
        for kind in ("home", "nether_portal", "beehive", "bee_nest", "lightning_rod", "farmer"):
            block = {"home": "red_bed[part=head]", "farmer": "composter"}.get(kind, kind)
            layout(kind, (0, -50, 0), (9, -50, 9), block=block, kind=kind)
        put("composter", 9, -50, 9)
        put("bell", 5, -50, 9)
        put("red_bed[part=head]", 3, -50, 9)
        for tag in ("village", "acquirable_job_site", "bee_home"):
            record(server, f"execute positioned 0 -50 0 run locate poi #minecraft:{tag}")
        # A claimed bell or job site still counts.
        server.do("summon villager 9 -49 8")
        server.wait(20)
        ask("farmer", 0, -50, 0)
        # Far away, and unloaded, saved and restarted.
        server.do("forceload add 3000 3000")
        server.wait(4)
        put("lodestone", 3003, -50, 3003)
        ask("lodestone", 2900, -50, 3000)
        server.do("forceload remove 3000 3000")
        server.wait(5)
        ask("lodestone", 2900, -50, 3000)
        ask("lodestone", 2800, -50, 3000)
        ask("lodestone", 2700, -50, 3000)
        server.stop()
        server = Server(work / "server", out, binary, **FLAT)
        server.join()
        ask("lodestone", 2900, -50, 3000)
        ask("lodestone", 3003, 100, 3003)
        for tail in ("poi lodestone", "poi minecraft:lodestone", "poi #minecraft:lodestone", "poi #village"):
            record(server, f"locate {tail}")
    finally:
        server.stop()


SURFACES = """stone water lava fire magma_block campfire soul_campfire powder_snow oak_leaves oak_slab snow
    snow[layers=8] white_carpet cobweb glass torch seagrass ice barrier light structure_void oak_fence
    scaffolding slime_block honey_block bubble_column rail tripwire oak_stairs[half=top] oak_trapdoor[open=true]
    oak_slab[waterlogged=true] oak_leaves[waterlogged=true] bedrock farmland tinted_glass moving_piston
    redstone_wire tall_grass oak_sign white_banner stone_pressure_plate stone_button lever skeleton_skull
    chest cake flower_pot iron_chain hopper bell bamboo sugar_cane""".split()


def spread(part):
    """Each part has a server to itself, so they can run side by side."""
    def run(work, binary, out):
        server = Server(work / "server", out, binary, **FLAT)
        others = []

        def pigs(count):
            server.do("kill @e[type=pig]")
            for n in range(count):
                server.do(f"summon pig 0 -60 {n} {{NoAI:1b,Tags:[a,p{n}]}}")
            return [f"@e[tag=p{n},limit=1]" for n in range(count)]

        def place(label, command, tags):
            value(server, command)
            for tag in tags:
                pos = field(server, f"entity {tag}", "Pos")
                server.row("at", label, tag, pos)
                print("   ", label, tag, pos)

        try:
            server.join()
            server.do("gamemode creative Alice")
            server.do("tp Alice 0.5 -60 0.5")
            server.do("forceload add 816 816 1071 1071")
            server.do("forceload add 1072 816 1239 1071")
            server.do("forceload add 816 1072 1071 1239")
            server.do("forceload add 1072 1072 1239 1239")
            server.do("forceload add 0 0 111 111")
            server.wait(4)
            PARTS[part](server, place, pigs, others)
        finally:
            for client in others:
                client.close()
            server.stop()
    return run


def surfaces(server, place, pigs, others):
    # Growth would update the plants placed here without support.
    server.do("gamerule random_tick_speed 0")
    for i, name in enumerate(SURFACES):
        x, z = 8 + 8 * (i % 12), 8 + 8 * (i // 12)
        server.do(f"fill {x - 3} 60 {z - 3} {x + 3} 60 {z + 3} stone")
        server.do(f"fill {x - 3} 61 {z - 3} {x + 3} 61 {z + 3} {name} strict")
        place(f"surface {name}", f"spreadplayers {x} {z} 0 1 false @e[tag=a]", pigs(1))


def heights(server, place, pigs, others):
    # A roof at 80, a two block gap, a floor at 77 and the ground.
    for y in (77, 80, 82, 90, 319):
        server.do(f"fill 1000 {y} 1000 1040 {y} 1040 stone")
    for under in (-65, -64, -63, -61, -60, -59, 76, 77, 78, 79, 80, 81, 82, 83, 84, 85, 90, 91, 92, 300,
                  317, 318, 319, 320, 321, 322, 5000):
        place(f"under {under}", f"spreadplayers 1020 1020 0 5 under {under} false @e[tag=a]", pigs(1))
    place("roof", "spreadplayers 1020 1020 0 5 false @e[tag=a]", pigs(1))
    server.do("fill 1000 319 1000 1040 319 1040 air")
    server.do("fill 1000 318 1000 1040 318 1040 stone")
    place("below roof", "spreadplayers 1020 1020 0 5 false @e[tag=a]", pigs(1))


def spacing(server, place, pigs, others):
    for _ in range(30):
        place("edges", "spreadplayers 1020 1020 0 1 false @e[tag=a]", pigs(1))
        place("fraction", "spreadplayers 1020.5 1019.25 0 1.5 false @e[tag=a]", ["@e[tag=p0,limit=1]"])
    five = pigs(5)
    for apart, reach in ((0, 1), (5, 20), (10, 12), (8, 9), (20, 21), (12, 30), (100, 200)):
        for _ in range(3):
            place(f"spacing {apart} {reach}", f"spreadplayers 1020 1020 {apart} {reach} false @e[tag=a]", five)
    for apart, reach in ((5, 5), (5, 5.5), (5, 6)):
        place(f"spacing {apart} {reach}", f"spreadplayers 1020 1020 {apart} {reach} false @e[tag=a]", five)
    twelve = pigs(12)
    for apart, reach in ((10, 11), (14, 14), (30, 31)):
        for _ in range(3):
            place(f"crowded {apart} {reach}", f"spreadplayers 1020 1020 {apart} {reach} false @e[tag=a]", twelve[:1])


def teams(server, place, pigs, others):
    five = pigs(5)
    server.do("team add red")
    server.do("team add blue")
    server.do("team join red @e[tag=p2]")
    server.do("team join blue @e[tag=p3]")
    place("mob teams", "spreadplayers 1020 1020 5 20 true @e[tag=a]", five)
    place("one team", "spreadplayers 1020 1020 5 20 true @e[tag=p1]", five[1:2])
    for name in ("Bob", "Cat", "Dan", "Eve"):
        server.row("join", name)
        others.append(Client(server.port, name))
    people = ["Alice", "Bob", "Cat", "Dan", "Eve"]
    server.do("team join red Alice")
    server.do("team join red Bob")
    server.do("team join blue Cat")
    for respect in ("true", "false"):
        for _ in range(3):
            place(f"teams {respect}", f"spreadplayers 1020 1020 5 20 {respect} @a", people)
    for _ in range(3):
        place("teams wide", "spreadplayers 1020 1020 5 300 true @a", people)
    place("teams crowded", "spreadplayers 1020 1020 90 31 true @a", people)
    place("pigs and people", "spreadplayers 1020 1020 5 60 true @e", people + five)


def refusals(server, place, pigs, others):
    five = pigs(5)
    server.do("tp Alice 1010.25 -60 1015.75")
    for tail in ("1020 1020 -1 5 false @e[tag=a]", "1020 1020 0 0 false @e[tag=a]", "1020 1020 0 0.5 false @e[tag=a]",
                 "1020 1020 0 5 false @e[tag=nobody]", "1020 1020 0 5 maybe @e[tag=a]", "1020 1020 0 5 under",
                 "~ ~ 0 5 false @e[tag=a]", "~3 1020.75 0 5 false @e[tag=a]", "", "1020", "1020 1020", "1020 1020 0",
                 "1020 1020 0 5", "1020 1020 0 5 false", "1020 1020 0 5 under 70", "1020 1020 0 5 under 70 false"):
        value(server, f"spreadplayers {tail}".strip())
    server.do("worldborder center 1020 1020")
    server.do("worldborder set 11")
    for _ in range(20):
        place("border", "spreadplayers 1020 1020 0 30 false @e[tag=p0]", five[:1])
    for _ in range(3):
        place("border five", "spreadplayers 1020 1020 4 30 false @e[tag=a]", five)
    for _ in range(3):
        place("border outside", "spreadplayers 1050 1050 0 5 false @e[tag=p0]", five[:1])
    place("border crowded", "spreadplayers 1020 1020 10 30 false @e[tag=a]", five)
    server.do("worldborder set 59999968")
    # These leave for places no selector reaches afterwards.
    five = pigs(5)
    for n, command in enumerate((
            "execute in minecraft:the_nether run spreadplayers 0 0 0 20 false @e[tag=p0]",
            "execute in minecraft:the_nether run spreadplayers 0 0 0 40 under 120 false @e[tag=p1]",
            "execute in minecraft:the_end run spreadplayers 400 400 0 5 false @e[tag=p2]",
            "spreadplayers 29999990 0 0 5 false @e[tag=p3]", "spreadplayers 30000000 0 0 5 false @e[tag=p4]")):
        value(server, command)
    server.wait(1)
    for name in ("overworld", "the_nether", "the_end"):
        for n in range(5):
            found = server.matches(f"in minecraft:{name} positioned 0 60 0 if entity @e[tag=p{n},distance=0..]")
            print(f"p{n}", name, found)
    value(server, "execute in minecraft:the_nether run spreadplayers 0 0 0 20 false @s")
    server.row("at", "nether", "Alice", field(server, "entity @s", "Pos"))
    value(server, "execute in minecraft:the_nether run spreadplayers 0 0 0 40 under 120 false @s")
    server.row("at", "nether under", "Alice", field(server, "entity @s", "Pos"))


HUGE = "100000000000000000000"


def edges(server, place, pigs, others):
    """Spreads around, across and far beyond the edge of the world.

    Vanilla crashes when it lands around x or z 33553000, so nothing here aims there."""
    alice = ["Alice"]

    def settled(label, command, names):
        value(server, command)
        # The next move puts a player who landed outside on the edge.
        for client in others:
            client.barrier()
        server.idle(0.2)
        for name in names:
            pos = field(server, f"entity {name}", "Pos")
            server.row("at", label, name, pos)
            print("   ", label, name, pos)

    for center in ("30000100 0", "-30000100 0", "0 30000100", "0 -30000100", "30000004 -30000004", "33000000 0",
                   "30000000 30000000", "29999996 -29999996", "34000000 0", "0 -34000000", "2147483647 0",
                   f"{HUGE} 0", f"0 -{HUGE}", f"{HUGE} {HUGE}"):
        for _ in range(3):
            settled(f"centre {center}", f"spreadplayers {center} 0 5 false Alice", alice)
    for reach in (30000000, 100000000, HUGE):
        for _ in range(4):
            settled(f"range {reach}", f"spreadplayers 0 0 0 {reach} false Alice", alice)
    settled("under", "spreadplayers 30000100 0 0 5 under 0 false Alice", alice)
    settled("far corner", f"spreadplayers {HUGE} {HUGE} 0 {HUGE} false Alice", alice)
    # A mob has no client to correct it.
    server.do("tp Alice 29999990.5 -60 0.5")
    for _ in waiting("the chunk at the edge"):
        if b"conditional.pass" in b"".join(server.run("execute if loaded 29999985 -60 0")):
            break
    server.do("summon pig 29999985.5 -60 0.5 {NoAI:1b,Tags:[a,p0]}")
    settled("mob", "spreadplayers 30000010 0 0 5 false @e[tag=p0]", ["@e[tag=p0,limit=1]"])
    server.row("join", "Bob")
    others.append(Client(server.port, "Bob"))
    # The world border would kill him out there.
    server.do("gamemode creative Bob")
    for center, apart, reach in (
            ("30000100 0", 0, 5), ("30000100 0", 6, 5), ("30000000 30000000", 3, 5), ("0 0", 1000, 30000000),
            ("0 0", 0, HUGE), ("0 0", HUGE, HUGE), ("0 0", HUGE, 5), (f"{HUGE} 0", 3, 5)):
        settled(f"two {center} {apart} {reach}", f"spreadplayers {center} {apart} {reach} false @a", ["Alice", "Bob"])


def dead(server, place, pigs, others):
    """A spread naming a player who has died and hasn't respawned."""
    server.row("join", "Bob")
    bob = Client(server.port, "Bob")
    others.append(bob)

    def seen(label):
        """What Bob's client was told to do about its position."""
        # A ping doesn't count towards the limit on how much he can say.
        bob.send("ping_request", bytes(8))
        names = []
        while True:
            name, body = bob._read_packet()
            if name in ("player_position", "respawn", "player_combat_kill"):
                names.append(name)
            if name == "pong_response":
                break
        server.row("seen", label, " ".join(names) or "-")
        print("   ", label, names)

    def ask(label, command):
        place(label, command, ["Bob"])
        server.row("health", "Bob", field(server, "entity Bob", "Health"))
        server.row("in", label, "Bob", field(server, "entity Bob", "Dimension"))
        seen(label)

    def die(label):
        # Vanilla ignores a client that has loaded before it has arrived, and
        # then nothing can hurt the player for a few seconds.
        seen(f"{label} arrives")
        server.row("loaded", "Bob")
        bob.send("player_loaded")
        server.wait_ticks(20)
        server.do("tp Bob 5.5 -60 5.5")
        seen(f"{label} waits")
        # The answer to that position has to land before the death does.
        seen(f"{label} settles")
        server.row("confirmed", "Bob")
        server.do("kill Bob")

    server.do("gamemode survival Bob")
    ask("alive", "spreadplayers 1020 1020 0 5 false Bob")
    ask("alive nether", "execute in minecraft:the_nether run spreadplayers 0 0 0 20 false Bob")
    server.do("execute in minecraft:overworld run tp Bob 5.5 -60 5.5")
    nether = "execute in minecraft:the_nether run spreadplayers 0 0 3 20"
    here = "spreadplayers 1020 1020 3 5"
    # The body goes a second after a death, which decides whether it travels.
    for age in ("fresh", "gone"):
        for label, tail in (("name", "false Bob"), ("all", "false @a"), ("entities", "false @e[type=player,name=Bob]")):
            for place_label, command in (("here", here), ("nether", nether)):
                die(f"{age} {label} {place_label}")
                if age == "gone":
                    server.wait_ticks(40)
                ask(f"{age} {label} {place_label}", f"{command} {tail}")
                bob.send("client_command", var(0))
                server.row("respawn", "Bob")
                server.wait_ticks(10)
                seen(f"{age} {label} {place_label} respawns")
                server.do("execute in minecraft:overworld run tp Alice 0.5 -60 0.5")


def far(work, binary, out):
    """Searches and forced chunks from beyond the edge of the world."""
    for name, properties in {"flat": FLAT, "normal": {}}.items():
        server = Server(work / name, out, binary, **properties)
        try:
            server.join()
            server.row("world", name)
            if name == "flat":
                server.do("forceload add 29999990 0 29999999 0")
                server.do("forceload add -30000000 -30000000")
                server.wait(4)
                server.do("setblock 29999992 -50 3 lodestone")
                server.do("setblock -29999998 -50 -29999998 lodestone")
            for x, z in ((29999999, 0), (30000000, 0), (30000100, 0), (-30000100, -30000100), (2147480000, 0),
                         (2147483647, 2147483647), (-2147483648, 0), (HUGE, 0), (f"-{HUGE}", HUGE)):
                at = f"execute positioned {x} 64 {z} run"
                for tail in ("structure village_plains", "structure stronghold", "biome plains", "biome desert",
                             "poi lodestone"):
                    record(server, f"{at} locate {tail}")
                if name == "flat":
                    for tail in ("query ~ ~", "add ~ ~", "add 0 0 ~ ~", "remove ~ ~"):
                        value(server, f"{at} forceload {tail}")
            if name == "flat":
                for tail in ("query", f"add {HUGE} 0", "add 2147483647 0", "add 2147483648 0", f"add ~{HUGE} 0",
                             f"query ~{HUGE} ~-{HUGE}", "add -2147483648 -2147483648 2147483647 2147483647",
                             f"remove ~{HUGE} 0", "query"):
                    value(server, f"forceload {tail}")
        finally:
            server.stop()


PARTS = {"surfaces": surfaces, "heights": heights, "spacing": spacing, "teams": teams, "refusals": refusals,
         "edges": edges, "dead": dead}


MODES = {"locate": locate, "force": force, "poi": poi, "complete": complete, "worlds": worlds, "far": far} | {name: spread(name) for name in PARTS}

if __name__ == "__main__":
    target = Path(sys.argv[1]).resolve()
    target.mkdir(parents=True, exist_ok=True)
    with (target / f"{sys.argv[2]}.tsv").open("x") as trace:
        MODES[sys.argv[2]](target, sys.argv[3] if len(sys.argv) > 3 else None, trace)
