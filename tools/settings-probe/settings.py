"""Record what a stock server does with its remaining settings, then replay on Glowberry."""
from concurrent.futures import ThreadPoolExecutor
import io
import json
import os
from pathlib import Path
import re
import shutil
import struct
import sys
import tempfile
import time
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "remote-probe"))
from clients import Management, Rcon
from connections import admission
from players import Player, frame, legacy, status
from remote import MANAGEMENT, Server, compare
from modes import data, number, string, var

QUIET = {"enable_rcon": "false"}
REMOTE = MANAGEMENT | {"enable_rcon": "true"}
PACK = b'{"pack":{"description":"p","min_format":129,"max_format":129}}'


def together(jobs):
    """Runs named jobs side by side and gathers what each returned."""
    with ThreadPoolExecutor(2) as pool:
        running = {name: pool.submit(job) for name, job in jobs.items()}
        return {name: job.result() for name, job in running.items()}


def ready(server):
    """The first status arrives a moment after the port opens."""
    for _ in range(100):
        reply = status(server.port, wait=2)
        if len(reply) > 1:
            return reply
        time.sleep(.1)
    raise TimeoutError("no status")


def rcon(server):
    server.wait("RCON (running|listening)", 60)
    return Rcon(server.rcon)


def said(replies):
    """The text of an RCON reply."""
    return "".join(reply[2] for reply in replies)


def properties(server):
    lines = (server.work / "server.properties").read_text().splitlines()
    return dict(line.split("=", 1) for line in lines if "=" in line and line[0] != "#")


def png(width, height, noise=False):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    row = lambda y: bytes((x * 97 + y * 131 + x * y * 7) % 251 if noise else 200 for x in range(width * 4))
    pixels = b"".join(b"\0" + row(y) for y in range(height))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(pixels)) + chunk(b"IEND", b""))


def plain(reply):
    """A status with its sample in a steady order. The order changes with every reply."""
    for kind, value in (entry for entry in reply if len(entry) == 2):
        if kind == "status":
            value.pop("favicon", None)
            value["players"].get("sample", []).sort(key=lambda player: (player["name"], player["id"]))
    return reply


def sees(server, check):
    """Asks until the status shows it. Vanilla keeps one for a while."""
    for _ in range(80):
        reply = status(server.port)
        if len(reply) > 1 and check(reply[0][1]["players"]):
            return plain(reply)
        time.sleep(.1)
    return plain(reply)


def lists(work, binary):
    old = {"one byte": b"\xfe", "two bytes": b"\xfe\1",
           "with a host": b"\xfe\1\xfa" + struct.pack(">H", 11) + "MC|PingHost".encode("utf-16-be")
           + struct.pack(">HBH", 25, 78, 9) + "localhost".encode("utf-16-be") + struct.pack(">I", 25565)}
    request, ping = frame("status", "status_request"), frame("status", "ping_request", bytes(8))

    def main():
        with Server(work / "status", binary, motd="caf\\u00e9 \\u00a7ared", max_players=7,
                    status_contact_details=" admin@example.com ", **REMOTE) as server:
            ready(server)
            trace = {"empty": plain(status(server.port)),
                     "ping alone": status(server.port, ping),
                     "request twice": plain(status(server.port, request, request)),
                     "old": {name: legacy(server.port, data) for name, data in old.items()}}
            alice, bob = Player(server.port), Player(server.port, "Bob", listed=False)
            trace["players"] = sees(server, lambda players: players["online"] == 2)
            manage = Management(server.management)
            change = lambda name, value: manage.call(f"serversettings/{name}/set", [value])
            trace["hiding"] = change("hide_online_players", True)
            trace["hidden"] = sees(server, lambda players: "sample" not in players)
            trace["hidden, old"] = legacy(server.port, old["two bytes"])
            trace["silencing"] = change("status_replies", False)
            time.sleep(.5)
            trace["silent"] = [status(server.port), status(server.port, ping)]
            trace["silent, old"] = legacy(server.port, old["two bytes"])
            trace["speaking"] = change("status_replies", True)
            trace["again"] = sees(server, lambda players: players["online"] == 2)
            for player in (alice, bob):
                player.close()
            trace["file"] = {key: properties(server)[key] for key in ("enable-status", "hide-online-players")}
            return trace

    def without_old():
        with Server(work / "status-new", binary, enable_legacy_status="false", **QUIET) as server:
            ready(server)
            return [legacy(server.port, data) for data in old.values()]

    def address(shown):
        with Server(work / f"log-ips-{shown}", binary, log_ips=shown, **QUIET) as server:
            Player(server.port).close()
            server.wait("Alice")
            time.sleep(.5)
            return any("127.0.0.1" in line for line in server.text().splitlines() if "Alice" in line)

    icon = png(64, 64)
    icons = {"good": {"server-icon.png": icon}, "none": {}, "small": {"server-icon.png": png(32, 32)},
             "tall": {"server-icon.png": png(64, 128)}, "not a png": {"server-icon.png": b"hello"},
             "cut short": {"server-icon.png": icon[:40]}, "empty": {"server-icon.png": b""},
             "in the world": {"world/icon.png": icon}, "noise": {"server-icon.png": png(64, 64, True)},
             "bad beside the world's": {"server-icon.png": b"hello", "world/icon.png": icon}}

    def picture(name, files):
        with Server(work / f"icon {name}", binary, files, **QUIET) as server:
            found = ready(server)[0][1].get("favicon")
            return found and [len(found), zlib.crc32(found.encode())]

    jobs = {"status": main, "without old pings": without_old,
            "address logged": lambda: address("true"), "address hidden": lambda: address("false")}
    jobs |= {f"icon {name}": lambda name=name, files=files: picture(name, files)
             for name, files in icons.items()}
    return together(jobs)


def idle(work, binary):
    """One player for each thing a client can send, each sending nothing else for a minute."""
    still = lambda p, i: struct.pack(">dddB", *p.position, 1)
    aside = lambda p, i: struct.pack(">dddB", p.position[0] + i % 2 * .1, *p.position[1:], 1)
    feet = lambda p: tuple(int(value // 1) for value in p.position)

    def below(player, _):
        x, y, z = feet(player)
        spot = (x & 0x3ffffff) << 38 | (z & 0x3ffffff) << 12 | (y - 1) & 0xfff
        return b"\0" + struct.pack(">Q", spot) + b"\1" + struct.pack(">3f", .5, 1, .5) + b"\0\0" + var(0)

    const = lambda body: lambda *_: body
    at_wheel = lambda x, z: struct.pack(">dddffB", x, -60, z, 0, 0, 1)
    sent = {
        "nothing": None, "command": None, "teleported": None,
        "look": ("move_player_rot", lambda p, i: struct.pack(">ffB", i * 5 % 90, 0, 1)),
        "ground": ("move_player_status_only", const(b"\1")), "tick": ("client_tick_end", const(b"")),
        "stay": ("move_player_pos", still), "move": ("move_player_pos", aside),
        "punch": ("punch", const(b"")), "slot": ("set_carried_item", lambda p, i: struct.pack(">h", i % 9)),
        "input": ("player_input", const(b"\1")), "close": ("container_close", const(b"\0")),
        "suggest": ("command_suggestion", const(var(0) + string("/"))),
        "payload": ("custom_payload", const(string("a:b") + b"x")),
        "use": ("use_item", lambda p, i: b"\0" + var(i) + bytes(8)), "use on": ("use_item_on", below),
        "drop": ("player_action", const(b"\4" + bytes(9) + var(0))),
        "sprint": ("player_command", lambda p, i: var(1) + var(1 + i % 2) + var(0)),
        "abilities": ("player_abilities", const(b"\0")), "ping": ("ping_request", const(bytes(8))),
        "advancements": ("seen_advancements", const(var(1))), "stats": ("client_command", const(var(1))),
        "book": ("edit_book", const(var(0) + var(0) + b"\0")), "attack": ("attack", const(var(9999))),
        "interact": ("interact", const(var(9999) + bytes(3))), "paddle": ("paddle_boat", const(b"\1\1")),
        "click": ("container_click", const(var(0) + var(0) + b"\0\t\0" + var(0) + var(0) + b"\0")),
        "button": ("container_button_click", const(var(1) + var(0))),
        "rename": ("rename_item", const(string("x"))), "trade": ("select_trade", const(var(0))),
        "sign": ("sign_update", const(bytes(8) + string("") * 4 + var(1))),
        "recipe": ("place_recipe", const(var(0) + var(5) + b"\0")),
        "settings": ("client_information", const(string("en_us") + b"\x08\0\1\0\1\0\1\0")),
        "Alice": None,
        # Each at the front of a boat.
        "drive": ("move_vehicle", lambda p, i: at_wheel(40 + i % 2 * .1, 40)),
        "park": ("move_vehicle", lambda p, i: at_wheel(40, 50)),
        "ride": None,
        "walk": ("move_vehicle", lambda p, i: at_wheel(40 + i % 2 * .1, 70)),
    }
    with Server(work / "idle", binary, player_idle_timeout=1, max_players=60, spawn_protection=0) as server:
        console = rcon(server)
        players = {name: Player(server.port, name.replace(" ", "_")) for name in sent}
        for z, name in enumerate(("drive", "park", "ride", "walk"), 4):
            console.run(f"tp {name} 40 -60 {z * 10}")
            if name != "walk":
                console.run(f"summon oak_boat 40 -60 {z * 10} {{Tags:[{name}]}}")
                console.run(f"ride {name} mount @e[tag={name},limit=1]")
        last = time.monotonic()
        turn = 0
        while time.monotonic() < last + 64:
            turn += 1
            for name, player in players.items():
                if name == "command":
                    player.run("list")
                elif sent[name]:
                    packet, body = sent[name]
                    player.send(packet, body(player, turn))
                    if packet.startswith("move_player_pos"):
                        # A second one in the same client tick is refused.
                        player.send("client_tick_end")
            console.run(f"tp teleported {turn % 5} -60 0")
            time.sleep(2)
        ends = {name: player.end(.01) for name, player in players.items()}
        trace = {name: end and end[2].decode("latin-1") for name, end in ends.items()}
        for player in players.values():
            player.close()
        commands = ("setidletimeout", "setidletimeout -1", "setidletimeout 5", "setidletimeout 0")
        trace["commands"] = {line: said(console.run(line)) for line in commands}
        trace["file"] = properties(server)["player-idle-timeout"]
        return trace


def pause(work, binary):
    pack = {"world/datapacks/p/pack.mcmeta": PACK, "world/datapacks/p/data/p/function/f.mcfunction": b"say fired\n"}
    clock = lambda console: int(re.search(r"\d+", said(console.run("time query gametime"))).group())

    def still(console, seconds=1):
        """The game time, if it stands still that long."""
        before = clock(console)
        time.sleep(seconds)
        return before if clock(console) == before else None

    def standing(console):
        for _ in range(60):
            time.sleep(.2)
            if (at := still(console, .3)) is not None:
                return at
        raise TimeoutError("never paused")

    def main():
        with Server(work / "pause", binary, pack, pause_when_empty_seconds=3, **REMOTE) as server:
            console, manage = rcon(server), Management(server.management)
            trace = {"ticks before": standing(console)}
            trace["commands"] = [said(console.run(line)) for line in (
                "function p:f", "setblock 0 -60 0 stone", "forceload add 0 0", "schedule function p:f 1s", "weather rain")]
            trace["held by a forced chunk"] = still(console) is None
            listed = status(server.port)
            trace["listed"] = listed[0][1]["players"]["online"]
            trace["woken by a status"] = still(console) is None
            at = clock(console)
            player = Player(server.port)
            time.sleep(2)
            player.close()
            trace["woken by a join"] = clock(console) > at + 15
            trace["schedule fired"] = len(re.findall("fired", server.text()))
            standing(console)
            # Each ends in the same wait again.
            console.run("tick sprint 200")
            trace["sprint"] = standing(console) - at > 200
            manage.call("serversettings/pause_when_empty_seconds/set", [0])
            trace["runs at 0"] = still(console) is None
            manage.call("serversettings/pause_when_empty_seconds/set", [2])
            time.sleep(.3)
            trace["stands again at once"] = still(console) is not None
            trace["file"] = properties(server)["pause-when-empty-seconds"]
            return trace

    def survives():
        """What a kill during a pause leaves of a block set before it."""
        world = {}
        with Server(work / "pause-kill", binary, pause_when_empty_seconds=5) as server:
            console = rcon(server)
            console.run("forceload add 0 0")
            time.sleep(1)
            console.run("setblock 1 -50 1 gold_block")
            standing(console)
            time.sleep(1)
            server.process.kill()
            server.process.wait()
            world = files_of(server)
        with Server(work / "pause-killed", binary, world, pause_when_empty_seconds=0) as server:
            console = rcon(server)
            time.sleep(1)
            return said(console.run("execute if block 1 -50 1 gold_block"))

    def never():
        with Server(work / "pause-off", binary, pause_when_empty_seconds=-3) as server:
            console = rcon(server)
            time.sleep(4)
            return still(console) is None

    return together({"pause": main, "block after a kill": survives, "runs at -3": never})


def files_of(server):
    """The world folder, for another server to start from."""
    world = server.work / "world"
    return {f"world/{path.relative_to(world)}": path.read_bytes() for path in world.rglob("*")
            if path.is_file() and path.name != "session.lock"}


def updates(work, binary):
    """How far a line of redstone wire gets with each limit."""
    def line(limit):
        with Server(work / f"updates {limit}", binary, max_chained_neighbor_updates=limit) as server:
            console = rcon(server)
            console.run("forceload add 0 0 31 31")
            time.sleep(1.5)
            for x in range(1, 16):
                console.run(f"setblock {x} -60 8 redstone_wire")
            time.sleep(.5)
            before = len(server.text())
            console.run("setblock 0 -60 8 redstone_block")
            time.sleep(.5)
            power = [next((power for power in range(16) if "passed" in said(
                console.run(f"execute if block {x} -60 8 redstone_wire[power={power}]"))), None)
                for x in range(1, 16)]
            skipped = re.search(r"chained.neighbou?r.updates.*?(-?\d+, -?\d+, -?\d+)", server.text()[before:])
            return [power, skipped and skipped.group(1)]

    return together({str(limit): lambda limit=limit: line(limit) for limit in (-1, 0, 1, 7, 30, 100, 1000)})


SCHEMES = {1: "gzip", 2: "deflate", 3: "none", 4: "lz4"}


def schemes(server):
    """The compression of each chunk in the overworld's first region."""
    data = next((server.work / "world").rglob("region/r.0.0.mca")).read_bytes()
    found = {}
    for slot in range(1024):
        sector = int.from_bytes(data[slot * 4:slot * 4 + 3])
        if sector:
            found[f"{slot % 32} {slot // 32}"] = SCHEMES.get(data[sector * 4096 + 4] & 127)
    return found


def files(work, binary):
    def run(name, scheme, chunk, start=None):
        with Server(work / f"files {name}", binary, start, region_file_compression=scheme) as server:
            console = rcon(server)
            seen = said(console.run("forceload query"))
            time.sleep(1)
            kept = said(console.run("execute if block 1 -50 1 gold_block"))
            x = chunk * 16
            console.run(f"forceload add {x} {x}")
            time.sleep(1.5)
            console.run(f"setblock {x + 1} -50 {x + 1} gold_block")
            console.run("save-all flush")
            # Vanilla also writes chunk 0 0 again on the second visit. Glowberry leaves it as it is.
            result = {"scheme": schemes(server)[f"{chunk} {chunk}"], "block before": kept, "forced before": seen,
                      "file": properties(server)["region-file-compression"]}
            return result, files_of(server)

    def chain(first, second):
        name = f"{first} then {second}"
        one, world = run(name, first, 0)
        two, _ = run(name + " after", second, 1, world)
        return [one, two]

    pairs = [("deflate", "lz4"), ("lz4", "none"), ("none", "nonsense"), ("LZ4", "deflate")]
    return together({f"{a} then {b}": lambda a=a, b=b: chain(a, b) for a, b in pairs})


def packs(work, binary):
    """Which packs a new world starts with, and the same world with the lists changed."""
    folders = {f"world/datapacks/{name}/pack.mcmeta": PACK for name in ("a", "b")}

    def listed(server):
        console = rcon(server)
        return [said(console.run(f"datapack list {kind}")) for kind in ("enabled", "available")]

    def start(name, **lists):
        try:
            with Server(work / f"packs {name}", binary, folders, **lists) as server:
                first = listed(server)
                rcon(server).run("save-all flush")
                world = files_of(server)
            with Server(work / f"packs {name} after", binary, world,
                        initial_disabled_packs="file/a,file/b") as server:
                return [first, listed(server)]
        except RuntimeError:
            return "stopped"

    cases = {
        "default": {},
        "blank": {"initial_enabled_packs": ""},
        "one": {"initial_enabled_packs": "vanilla,file/a"},
        "backwards": {"initial_enabled_packs": "file/b, file/a ,vanilla"},
        "disabled": {"initial_disabled_packs": "file/a"},
        "both": {"initial_enabled_packs": "vanilla,file/a", "initial_disabled_packs": "file/a"},
        "vanilla off": {"initial_disabled_packs": "vanilla"},
        "unknown": {"initial_enabled_packs": "vanilla,file/nope", "initial_disabled_packs": "nope"},
        "carts": {"initial_enabled_packs": "vanilla,minecart_improvements"},
    }
    return together({name: lambda name=name, lists=lists: start(name, **lists) for name, lists in cases.items()})


def experiments(work, binary):
    def run(name, packs):
        def observe(server):
            console = rcon(server)
            return [said(console.run("datapack " + command)) for command in
                    ("list enabled", "list available", "enable trade_rebalance", "disable trade_rebalance",
                     "enable redstone_experiments", "disable redstone_experiments")]

        with Server(work / name, binary, initial_enabled_packs=packs) as server:
            first = observe(server)
            rcon(server).run("save-all flush")
            world = files_of(server)
        with Server(work / (name + " after"), binary, world) as server:
            return [first, observe(server)]

    return together({"trades": lambda: run("trades", "vanilla,trade_rebalance"),
                     "combined": lambda: run("combined", "vanilla,trade_rebalance,minecart_improvements"),
                     "wires": lambda: run("wires", "vanilla,redstone_experiments"),
                     "all": lambda: run("all", "vanilla,trade_rebalance,minecart_improvements,redstone_experiments")})


def ranges(work, binary):
    """The furthest of a row of entities a player hears of, at each percentage."""
    still = "NoGravity:1b,Motion:[0d,0d,0d]"
    pig, bat = f"NoAI:1b,{still}", f"NoAI:1b,BatFlags:0b,{still}"
    rows = {"pig": [("pig", pig)], "bat": [("bat", bat)], "item": [("item", f'Item:{{id:"stone"}},{still}')],
            "arrow": [("arrow", still)], "armor_stand": [("armor_stand", still)], "end_crystal": [("end_crystal", "")],
            "experience_orb": [("experience_orb", still)], "minecart": [("minecart", still)],
            # Each rides the one before it.
            "ridden bat": [("bat", bat), ("pig", pig)], "ridden pig": [("pig", pig), ("bat", bat)],
            "ridden cart": [("minecart", still), ("pig", pig)],
            "tower": [("bat", bat), ("bat", bat), ("minecart", still), ("pig", pig)],
            "tied": [("pig", pig)]}
    steps = (6, 9, 10, 12, 13, 15, 17, 31, 33, 39, 41, 47, 49, 63, 65, 79, 81, 95, 97, 111, 113, 127, 129, 143, 145, 159, 161)
    registries = json.loads((data / "reports/registries.json").read_text())
    kinds = {value["protocol_id"]: name.split(":")[1]
             for name, value in registries["minecraft:entity_type"]["entries"].items()}

    def tree(percentage, row, x, parts, depth=0):
        """The data of a stack of entities, each named by its UUID. A dying mob still holds its own."""
        (_, tags), *above = parts
        tags = f"UUID:[I;{row},{depth},{x},{percentage}]" + (tags and "," + tags)
        if above:
            tags += f",Passengers:[{{id:{above[0][0]},{tree(percentage, row, x, above, depth + 1)}}}]"
        return tags

    def added(entry):
        """The UUID, kind and x of an entity that came into view."""
        stream = io.BytesIO(entry[2])
        number(stream)
        uuid = struct.unpack(">4i", stream.read(16))
        return uuid, kinds[number(stream)], int(struct.unpack(">d", stream.read(8))[0])

    # Each row is on a level of its own, or carts pick up what they touch.
    heights = {name: 100 + 6 * index for index, name in enumerate(rows, 1)}
    fences = [f"setblock {x} {heights['tied']} 1 oak_fence" for x in steps]
    percentages = (100, 50, 10, 200)

    def summons(percentage):
        for row, (name, parts) in enumerate(rows.items()):
            for x in steps:
                lead = f",leash:[I;{x},{heights[name]},1]" if name == "tied" else ""
                yield f"summon {parts[0][0]} {x} {heights[name]} 0 {{{tree(percentage, row, x, parts)}{lead}}}"

    functions = {"fences": fences} | {f"rows_{percentage}": summons(percentage) for percentage in percentages}
    pack = {"world/datapacks/p/pack.mcmeta": PACK} | {
        f"world/datapacks/p/data/p/function/{name}.mcfunction": "\n".join(lines).encode()
        for name, lines in functions.items()}
    def all_sent(player):
        """What is in a chunk before it was sent may stay out of view until something moves."""
        time.sleep(1)
        while player.heard and time.monotonic() - player.heard[-1][0] < 1.5:
            time.sleep(.2)

    with Server(work / "ranges", binary, pack, view_distance=10, simulation_distance=10, **REMOTE) as server:
        console, manage = rcon(server), Management(server.management)
        player = Player(server.port, watched=("add_entity", "level_chunk_with_light"), view=10)
        for line in ("gamemode spectator Alice", "tp Alice 0 100 0", "gamerule spawn_mobs false"):
            console.run(line)
        while "passed" not in said(console.run(f"execute if block {steps[-1]} {heights['tied']} 1 oak_fence")):
            time.sleep(.5)
            console.run("function p:fences")
        all_sent(player)
        trace = {}
        for percentage in percentages:
            manage.call("serversettings/entity_broadcast_range/set", [percentage])
            player.heard.clear()
            console.run(f"function p:rows_{percentage}")
            time.sleep(2)
            # Before the kill, which leaves loot lying about.
            heard = [entry for entry in player.heard if entry[1] == "add_entity"]
            console.run("kill @e[type=!player]")
            time.sleep(1)
            seen = {}
            for (row, depth, _, mark), kind, x in map(added, heard):
                if mark == percentage or kind == "leash_knot":
                    name = kind if mark != percentage else f"{list(rows)[row]}, {depth} {kind}"
                    seen[name] = max(x, seen.get(name, 0))
            trace[str(percentage)] = dict(sorted(seen.items()))
        # Someone else in a cart, coming closer.
        bob = Player(server.port, "Bob")
        for line in ("gamemode creative Bob", "tp Bob 0 100 0", f"summon minecart 0 100 0 {{Tags:[cart],{still}}}",
                     "ride Bob mount @e[tag=cart,limit=1]"):
            console.run(line)
        for percentage in (100, 10):
            manage.call("serversettings/entity_broadcast_range/set", [percentage])
            console.run("tp Alice 170 100 0")
            all_sent(player)
            player.heard.clear()
            for x in reversed(steps):
                console.run(f"tp Alice {x} 100 0")
                if player.wait(lambda entry: entry[1] == "add_entity" and added(entry)[1] == "minecart", 1):
                    trace[str(percentage)]["cart with a player"] = x
                    break
        bob.close()
        player.close()
        return trace


def joins(work, binary):
    """Compare the bounds and spread, since the chosen columns vary."""
    def sample(server, name):
        player = Player(server.port, name)
        player.close()
        return player.position

    with Server(work / "joins", binary) as server:
        console = rcon(server)
        console.run("forceload add -16 -16 16 16")
        console.run("setworldspawn 0 -50 0")
        trace = {}
        for mode in ("survival", "creative", "adventure", "spectator"):
            console.run("defaultgamemode " + mode)
            positions = {sample(server, mode + str(i)) for i in range(6)}
            trace[mode] = {
                "spread": len(positions) > 1,
                "centre": all(x == z == .5 for x, _, z in positions),
                "heights": sorted({y for _, y, _ in positions}),
                "within radius": all(-10 <= v - .5 <= 10 and v % 1 == .5
                                     for x, _, z in positions for v in (x, z)),
            }
        console.run("defaultgamemode survival")
        console.run("gamerule respawn_radius 0")
        player = Player(server.port, "Zero")
        trace["zero"] = player.position
        console.run("tp Zero 12.5 -60 12.5")
        player.close()
        console.run("gamerule respawn_radius 3")
        console.run("fill -5 -60 -5 5 -59 5 water")
        trace["water"] = sample(server, "Water")
        trace["return"] = sample(server, "Zero")
        return trace


PARTS = {"joins": joins, "experiments": experiments, "lists": lists, "idle": idle, "pause": pause, "updates": updates, "files": files, "packs": packs,
         "ranges": ranges, "ids": lambda work, binary: admission(Server, work, binary)}


def main():
    recording = os.getenv("GLOWBERRY_SETTINGS_TRACE")
    parts = os.getenv("GLOWBERRY_SETTINGS_PARTS", ",".join(PARTS)).split(",")
    if not recording:
        out = Path(sys.argv[1]).resolve()
        out.mkdir(parents=True, exist_ok=True)
        for part in parts:
            trace = PARTS[part](out, None)
            (out / f"{part}.json").write_text(json.dumps(trace, indent=1) + "\n")
        return
    binary = str(Path(sys.argv[1]).resolve())
    work = Path(tempfile.mkdtemp(prefix="glowberry-settings-"))
    failed = False
    for part in parts:
        expected = json.loads((Path(recording) / f"{part}.json").read_text())
        actual = json.loads(json.dumps(PARTS[part](work, binary)))
        failed |= compare(part, expected, actual)
    if failed:
        sys.exit(f"differs from vanilla, logs kept in {work}")
    shutil.rmtree(work)
    print("matches vanilla")


if __name__ == "__main__":
    main()
