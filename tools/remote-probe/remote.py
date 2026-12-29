"""Record remote administration and joining on a stock server, then replay on Glowberry."""
from concurrent.futures import ThreadPoolExecutor
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "admin-probe"))
import joining
import modes
from clients import LOGIN, PASSWORD, SECRET, Management, Query, Rcon, notice, packet

MANAGEMENT = {
    "enable_rcon": "false", "management_server_enabled": "true",
    "management_server_secret": SECRET, "management_server_tls_enabled": "false",
    "management_server_allowed_origins": "https://other.example,https://panel.example",
}


class Server:
    """One server on loopback, driven through its console and remote ports."""

    def __init__(self, work, binary, files=None, **properties):
        self.vanilla = not binary
        self.work = work
        work.mkdir()
        for name, content in (files or {}).items():
            (work / name).parent.mkdir(parents=True, exist_ok=True)
            (work / name).write_bytes(content)
        ports = []
        holds = [socket.socket() for _ in range(3)]
        for hold in holds:
            hold.bind(("127.0.0.1", 0))
            ports.append(hold.getsockname()[1])
        for hold in holds:
            hold.close()
        self.port, self.rcon, self.management = ports
        settings = {
            "server-ip": "127.0.0.1", "server-port": self.port, "online-mode": "false",
            "white-list": "false", "network-compression-threshold": -1,
            "generate-structures": "false", "level-type": "minecraft\\:flat", "level-seed": 42,
            "view-distance": 3, "simulation-distance": 3, "difficulty": "peaceful",
            "enable-rcon": "true", "rcon.port": self.rcon, "rcon.password": PASSWORD,
            "query.port": self.port,
            "management-server-port": self.management,
        } | {key.replace("_", "-"): value for key, value in properties.items()}
        (work / "eula.txt").write_text("eula=true\n")
        (work / "hosts").write_text("127.0.0.1 localhost\n")
        (work / "server.properties").write_text(
            "".join(f"{key}={value}\n" for key, value in settings.items()))
        # A lookup by name would try Mojang, so the operator is set up by hand.
        digest = bytearray(hashlib.md5(b"OfflinePlayer:Alice").digest())
        digest[6] = digest[6] & 15 | 48
        digest[8] = digest[8] & 63 | 128
        self.alice = str(uuid.UUID(bytes=bytes(digest)))
        if not (work / "ops.json").exists():
            (work / "ops.json").write_text(json.dumps(
                [{"uuid": self.alice, "name": "Alice", "level": 4, "bypassesPlayerLimit": False}]))
        env = dict(os.environ, GLOWBERRY_DATA_DIR=str(modes.data))
        env.setdefault("GLOWBERRY_CACHE", str(work.parent / "cache"))
        jar = os.getenv("GLOWBERRY_SERVER_JAR",
                        modes.root / f"data/server-{modes.version['id']}.jar")
        command = [binary] if binary else [
            "java", "-XX:ActiveProcessorCount=2", "-Xmx1G", "-Djdk.net.hosts.file=hosts",
            "-Dhttps.proxyHost=127.0.0.1", "-Dhttps.proxyPort=1", "-jar", jar, "nogui"]
        self.log = work / "console.log"
        self.process = subprocess.Popen(
            command, cwd=work, stdin=subprocess.PIPE, stdout=self.log.open("w"),
            stderr=subprocess.STDOUT, text=True, env=env)

    def __enter__(self):
        try:
            for _ in range(3000):
                if self.process.poll() is not None:
                    raise RuntimeError(f"server stopped: {self.log.read_text()[-2000:]}")
                try:
                    socket.create_connection(("127.0.0.1", self.port), .2).close()
                    self.wait(r"Done \(|listening")
                    return self
                except OSError:
                    time.sleep(.1)
            raise TimeoutError("server did not start")
        except BaseException:
            self.__exit__()
            raise

    def __exit__(self, *_):
        if self.process.poll() is None:
            try:
                self.command("stop")
                self.process.wait(30)
            except (subprocess.TimeoutExpired, OSError):
                self.process.kill()
                self.process.wait()
        self.process.stdin.close()

    def command(self, line):
        self.process.stdin.write(line + "\n")
        self.process.stdin.flush()

    def text(self):
        return re.sub(r"\x1b\[[0-9;]*m", "", self.log.read_text(errors="replace"))

    def wait(self, pattern, timeout=30):
        deadline = time.monotonic() + timeout
        while not re.search(pattern, self.text()):
            if time.monotonic() > deadline:
                raise TimeoutError(pattern)
            time.sleep(.02)

    def chat_lines(self):
        """What the log says about commands, without either server's prefix."""
        lines = re.findall(r"(?:System chat:|\[Not Secure\]).*", self.text())
        return [line for line in lines if not line.endswith("joined the game")]


def rcon_logins(server):
    cases = {
        "accepted": [LOGIN],
        "wrong": [packet(5, 3, b"nope")],
        "blank": [packet(5, 3, b"")],
        "prefix": [packet(5, 3, b"swordfis")],
        "longer": [packet(5, 3, b"swordfish1")],
        "second try": [packet(5, 3, b"nope"), packet(6, 3, b"swordfish"), packet(8, 2, b"seed")],
        "command first": [packet(9, 2, b"seed"), LOGIN, packet(9, 2, b"seed")],
        "other type first": [packet(9, 99, b"x")],
        "logged out": [LOGIN, packet(11, 3, b"nope"), packet(9, 2, b"seed")],
        "logged in twice": [LOGIN, packet(11, 3, b"swordfish"), packet(9, 2, b"seed")],
    }
    trace = {}
    for name, packets in cases.items():
        client = Rcon(server.rcon, login=False)
        trace[name] = [client.exchange(data) for data in packets]
        client.close()
    return trace


def rcon_frames(server):
    long = lambda size: packet(9, 2, b"x" * (size - 14))
    cases = {
        "slash": packet(9, 2, b"/seed"),
        "empty": packet(9, 2, b""),
        "leading space": packet(9, 2, b" seed"),
        "trailing space": packet(9, 2, b"seed "),
        "unknown": packet(9, 2, b"nope a b"),
        "incomplete": packet(9, 2, b"gamerule nope"),
        "utf-8": packet(9, 2, "nop\u00e9 \U0001f600".encode()),
        "invalid utf-8": packet(9, 2, b"x\xff\xfe"),
        "response type": packet(9, 0, b"x"),
        "unknown type": packet(9, 99, b"x"),
        "negative type": packet(9, -1, b"x"),
        "negative id": packet(-1, 2, b"seed"),
        "no terminator": packet(9, 2, b"seed", b""),
        "one terminator": packet(9, 2, b"seed", b"\0"),
        "text after nul": packet(9, 2, b"seed\0list"),
        "largest": long(1460),
        "too large": long(1461),
        "zero length": struct.pack("<i", 0),
        "negative length": struct.pack("<i", -5) + b"abcdefghijkl",
        "short length": struct.pack("<iii", 8, 9, 2),
        "huge length": struct.pack("<iii", 0x7fffffff, 9, 2) + b"seed\0\0",
    }
    trace = {}
    for name, data in cases.items():
        client = Rcon(server.rcon)
        trace[name] = client.exchange(data)
        client.close()
    return trace


def units(part):
    return len(part[2].encode("utf-16-le")) // 2


def rcon_commands(server):
    client = Rcon(server.rcon)
    trace = {}
    for command in [
            "seed", "list", "time set 1000", "time set 1000 extra", "say hello", "me waves",
            "difficulty easy", "execute if entity @e[type=pig]",
            "execute unless entity @e[type=pig] run time set 1500", "kill @e[type=pig]",
            "gamerule send_command_feedback false", "time set 2000", "gamerule spawn_mobs",
            "gamerule send_command_feedback true", "gamerule log_admin_commands false",
            "time set 3000", "gamerule log_admin_commands true",
            "ban-ip 192.0.2.9 testing", "banlist ips", "pardon-ip 192.0.2.9", "msg @a hello"]:
        trace[command] = client.run(command)

    # Vanilla splits replies by UTF-16 units, wherever that falls in a character.
    client.run("gamerule log_admin_commands false")
    client.run("team add t")
    for filler, sizes in {"a": (4095, 4096, 4097, 8192, 12289), "\U0001f600": (5001, 5002)}.items():
        width = len(filler.encode("utf-16-le")) // 2
        members = 0
        client.run("team empty t")
        for size in sizes:
            while (members + 1) * 602 + 50 < size:
                client.run(f"team join t {chr(65 + members)}{filler * (598 // width)}b")
                members += 1
            # The name makes up the rest, whatever order the members come in.
            client.run('team modify t displayName ""')
            missing = size - sum(units(part) for part in client.run("team list t"))
            client.run(f'team modify t displayName "{"n" * missing}"')
            reply = client.run("team list t")
            # The sizes come first: a long reply is cut short when it is shown.
            trace[f"{size} units of {ascii(filler)}"] = [
                [units(part) for part in reply],
                [re.sub("[A-Z]", "#", part[2]) for part in reply]]
    client.close()
    return trace


def rcon_feedback(server):
    """What an operator in the game and the log see of commands over RCON."""
    seen = []
    alice = modes.Client(server.port, [])
    client = Rcon(server.rcon)
    client.run("time set 4000")
    client.run("seed")
    client.run("say end")
    while True:
        name, body = alice_next(alice)
        if name == "system_chat" and b"chat.type.admin" in body:
            seen.append([b"Rcon" in body, b"commands.time.set" in body])
        if name == "disguised_chat":
            seen.append(["announcement", b"Rcon" in body])
            break
    alice.close()
    client.close()
    # Both callers read the log next. Closing the socket only queues the departure.
    server.wait(r"System chat: Alice left the game")
    return seen


def alice_next(client):
    """The next play packet, by name. Reuses the client's own framing."""
    frame = io.BytesIO(client.reader.read(modes.number(client.reader)))
    ident = modes.number(frame)
    names = modes.packets["play"]["clientbound"]
    name = next(key.split(":")[1] for key, value in names.items()
                if value["protocol_id"] == ident)
    body = frame.read()
    if name == "keep_alive":
        client.send(name, body)
    return name, body


def rcon_stop(server):
    client = Rcon(server.rcon)
    # A stock server hangs up once it has saved, which a busy disk holds back.
    client.socket.settimeout(60)
    reply = client.exchange(packet(9, 2, b"stop"))
    after = client.read()
    client.close()
    server.process.wait(30)
    return [reply, after]


def rcon(work, binary):
    def main():
        with Server(work / "rcon", binary) as server:
            return {
                "logins": rcon_logins(server),
                "frames": rcon_frames(server),
                "commands": rcon_commands(server),
                "feedback": rcon_feedback(server),
                "log": server.chat_lines(),
                "stop": rcon_stop(server),
            }

    def quiet():
        with Server(work / "rcon-quiet", binary, broadcast_rcon_to_ops="false",
                    op_permission_level=-1) as server:
            trace = {"quiet feedback": rcon_feedback(server), "quiet log": server.chat_lines()}
            Rcon(server.rcon).run("op Bob")
            levels = [entry["level"] for entry in json.loads((server.work / "ops.json").read_text())]
            return trace | {"operator levels": sorted(levels)}

    def blank():
        with Server(work / "rcon-blank", binary, **{"rcon.password": ""}) as server:
            time.sleep(1)
            with socket.socket() as probe:
                return {"blank password": probe.connect_ex(("127.0.0.1", server.rcon)) == 0}

    return together(main, quiet, blank)


def query_replies(server):
    client = Query(server.port)
    ports = {str(server.port).encode(): b"<port>",
             struct.pack("<H", server.port) + b"127.0.0.1": b"<port>127.0.0.1"}

    def show(reply):
        for port, name in ports.items():
            reply = reply and reply.replace(port, name)
        return reply and reply.decode("latin-1")

    magic = client.magic
    sid = b"\1\2\3\4"
    trace = {}
    # Tokens are random, so only their shape is recorded.
    for name, session in {"plain": sid, "high bytes": b"\xff\xfe\x80\x7f", "extra": sid + b"zz"}.items():
        reply = client.exchange(magic + b"\x09" + session).decode("latin-1")
        trace[f"challenge, {name}"] = re.sub(r"\d+\x00$", "<token>", reply)
    for name, tail in {"basic": b"", "full": bytes(4), "any four bytes": b"abcd", "one byte": b"\0",
                       "three bytes": bytes(3), "five bytes": bytes(5)}.items():
        trace[f"status, {name}"] = show(client.status(tail))
    token = client.token()
    trace["token used twice"] = [show(client.exchange(magic + b"\0" + sid + token)) for _ in "12"]
    other = Query(server.port)
    silent = {
        "no token": magic + b"\0" + sid,
        "wrong token": magic + b"\0" + sid + struct.pack(">i", struct.unpack(">i", token)[0] ^ 1),
        "magic": b"\xfe\xfe\x09" + sid, "type": magic + b"\5" + sid, "short": magic,
        "empty": b"",
    }
    trace["no reply"] = {name: client.exchange(data, .3) is None for name, data in silent.items()}
    trace["no reply"]["another port"] = \
        other.exchange(magic + b"\0" + sid + token, .3) is None
    return trace, show


def query(work, binary):
    def main():
        with Server(work / "query", binary, enable_query="true", enable_rcon="false",
                    motd="caf\\u00e9 \\u00a7ared", max_players=7) as server:
            server.wait("Query (running|listening)")
            trace, show = query_replies(server)
            client = Query(server.port)
            alice = modes.Client(server.port, [])
            time.sleep(.5)
            trace["basic with a player"] = show(client.status())
            # Vanilla keeps the full reply for five seconds.
            time.sleep(5.1)
            trace["full with a player"] = show(client.status(bytes(4)))
            alice.close()
            return trace

    def every_address():
        with Server(work / "query-any", binary, server_ip="", enable_query="true",
                    enable_rcon="false") as server:
            server.wait("Query (running|listening)")
            reply = Query(server.port).status()
            return {"address without server-ip": reply.split(b"\0")[-2][2:].decode()}

    return together(main, every_address)


def together(*jobs):
    """Runs servers side by side, two at most."""
    with ThreadPoolExecutor(2) as pool:
        jobs = [pool.submit(job) for job in jobs]
        return {key: value for job in jobs for key, value in job.result().items()}


def management_handshakes(server):
    origin = {"Origin": "https://panel.example"}
    offer = lambda secret: {"Sec-WebSocket-Protocol": f"minecraft-v1, {secret}"}
    cases = {
        "accepted": {},
        "no secret": {"secret": None},
        "wrong secret": {"secret": SECRET[::-1]},
        "short secret": {"secret": SECRET[:-1]},
        "not a bearer": {"secret": None, "headers": {"Authorization": SECRET}},
        "lower case bearer": {"secret": None, "headers": {"Authorization": f"bearer {SECRET}"}},
        "origin with a header": {"headers": {"Origin": "https://evil.example"}},
        "page": {"secret": None, "headers": origin | offer(SECRET)},
        "page, wrong secret": {"secret": None, "headers": origin | offer(SECRET[::-1])},
        "page, no origin": {"secret": None, "headers": offer(SECRET)},
        "page, other origin": {"secret": None, "headers": {"Origin": "https://evil.example"} | offer(SECRET)},
        "page, other origin and secret": {"secret": None, "headers": {"Origin": "https://evil.example"} | offer("x")},
        "page, no space": {"secret": None, "headers": origin | {
            "Sec-WebSocket-Protocol": f"minecraft-v1,{SECRET}"}},
        "no upgrade": {"headers": {"Upgrade": None}},
        "no key": {"headers": {"Sec-WebSocket-Key": None}},
        "other version": {"headers": {"Sec-WebSocket-Version": "99"}},
        "post": {"request": "POST / HTTP/1.1"},
    }

    def attempt(options):
        client = Management(server.management, **options)
        client.close()
        headers = {name: value for name, value in client.headers.items()
                   if name in ("sec-websocket-accept", "sec-websocket-protocol", "sec-websocket-version")}
        return [client.status, headers, client.body]

    return {name: attempt(options) for name, options in cases.items()}


def management_messages(server):
    """Raw messages. Null stands for no reply, seen by what a later ping gets."""
    raw = lambda text: [(0x81, text.encode())]
    cases = {
        "result": raw('{"jsonrpc":"2.0","id":"a","method":"minecraft:serversettings/autosave"}'),
        "bare name": raw('{"id":1,"method":"serversettings/autosave","params":[]}'),
        "null id": raw('{"id":null,"method":"serversettings/autosave"}'),
        "no id": raw('{"method":"serversettings/autosave"}'),
        "array id": raw('{"id":[1],"method":"serversettings/autosave"}'),
        "unknown method": raw('{"id":1,"method":"nope"}'),
        "notice as a method": raw('{"id":1,"method":"notification/server/saved"}'),
        "no method": raw('{"id":1}'),
        "number": raw("5"),
        "answer": raw('{"id":1,"result":2}'),
        "batch": raw('[{"id":1,"method":"serversettings/autosave"},{"id":2,"method":"nope"},'
                     '{"method":"serversettings/autosave"}]'),
        "empty batch": raw("[]"),
        "fragments": [(0x01, b'{"id":1,"method":'), (0x89, b""), (0x80, b'"serversettings/autosave"}')],
        "binary": [(0x82, b'{"id":1,"method":"serversettings/autosave"}')],
        "not utf-8": [(0x81, b"\xff")],
        "reserved kind": [(0x83, b"x")],
        "lone continuation": [(0x80, b"x")],
        "close": [(0x88, struct.pack(">H", 1000))],
    }
    trace = {}
    for name, frames in cases.items():
        client = Management(server.management)
        for kind, content in frames:
            client.frame(content, kind)
        client.frame(b"end", 0x89)
        trace[name] = []
        while (reply := client.read()) not in (["pong", "end"], "closed"):
            if isinstance(reply, dict) and "method" in reply:
                continue
            trace[name].append(reply)
            # A stock server sends a second close after some errors.
            if isinstance(reply, list) and reply[:1] == ["close"]:
                break
        client.close()
    client = Management(server.management)
    client.frame(b"{}", masked=False)
    trace["unmasked"] = client.read()
    client.close()
    return trace


def management_params(server):
    client = Management(server.management)
    trace = {}
    for method, params in [
            ("serversettings/autosave", {}), ("serversettings/autosave", [1]),
            ("serversettings/autosave/set", []), ("serversettings/autosave/set", [True, True]),
            ("serversettings/autosave/set", True), ("serversettings/autosave/set", {"on": True}),
            ("serversettings/autosave/set", {"enable": True, "extra": 1}),
            ("serversettings/autosave/set", [1]), ("serversettings/motd/set", [5]),
            ("serversettings/max_players/set", ["20"]), ("serversettings/max_players/set", [20.5]),
            ("serversettings/difficulty/set", ["Hard"]), ("allowlist/add", [{}]),
            ("allowlist/add", [[5]]), ("allowlist/add", [[{"id": "zz"}]]), ("allowlist/add", [[{}]])]:
        trace[f"{method} {json.dumps(params)}"] = client.call(method, params)
    # Vanilla words these after its own codecs, so only the code counts.
    for method, params in [
            ("operators/add", [[{}]]), ("ip_bans/set", [[{}]]),
            *(("bans/add", [[{"player": {"name": "Alice"}, "expires": date}]]) for date in [
                "soon", "9999-12-31T23:59:59-23:59", "0000-01-01T00:00:00+23:59",
                "2099-01-01T00:00:00+18:01"]),
            ("server/system_message", [{"message": {"literal": "x"}}]),
            ("gamerules/update", [{"key": "nope", "value": True}]),
            ("gamerules/update", [{"key": "minecraft:keep_inventory"}]),
            ("gamerules/update", [{"key": "minecraft:keep_inventory", "value": 1}]),
            ("gamerules/update", [{"key": "minecraft:random_tick_speed", "value": -5}])]:
        reply = client.call(method, params)
        trace[f"{method} {json.dumps(params)}"] = [reply["code"], reply["message"]]
    client.close()
    return trace


def management_settings(server):
    client = Management(server.management)
    trace = {}

    def run(method, *params):
        trace[f"{len(trace)} {method} {json.dumps(params)}"] = client.call(method, *params)

    for name, values in {
            "accept_transfers": [True, False], "entity_broadcast_range": [75, 100],
            "hide_online_players": [True, False], "pause_when_empty_seconds": [30, 60],
            "player_idle_timeout": [5, 0], "status_replies": [False, True],
            "autosave": [False, True], "difficulty": ["hard", "easy"],
            "enforce_allowlist": [True, False], "use_allowlist": [True, False],
            "max_players": [5, 20], "allow_flight": [True, False],
            "motd": ["caf\u00e9: \\ \u00a7a", " leading"], "spawn_protection_radius": [0, 16],
            "force_game_mode": [True, False], "game_mode": ["creative", "survival"],
            "view_distance": [5, 3], "simulation_distance": [5, 3],
            "status_heartbeat_interval": [60, 0], "operator_user_permission_level": [9, -1, 2]}.items():
        run(f"serversettings/{name}")
        for value in values:
            run(f"serversettings/{name}/set", [value])
            run(f"serversettings/{name}")
    run("gamerules")
    run("gamerules/update", [{"key": "minecraft:keep_inventory", "value": True}])
    run("gamerules/update", [{"key": "minecraft:keep_inventory", "value": True}])
    run("gamerules/update", [{"key": "random_tick_speed", "value": 7.9}])
    run("gamerules/update", [{"key": "minecraft:random_tick_speed", "value": 3}])
    trace["heard"] = [notice for notice in client.notices() if notice[0] == "gamerules/updated"]
    client.close()
    return trace


def saved_settings(server):
    """What the calls above left in server.properties."""
    names = ["difficulty", "enforce-whitelist", "white-list", "max-players", "allow-flight", "motd",
             "spawn-protection", "force-gamemode", "gamemode", "view-distance",
             "simulation-distance", "status-heartbeat-interval", "op-permission-level",
             "accepts-transfers", "entity-broadcast-range-percentage", "hide-online-players",
             "pause-when-empty-seconds", "player-idle-timeout", "enable-status"]
    lines = (server.work / "server.properties").read_text().splitlines()
    return sorted(line for line in lines if line.split("=")[0] in names)


def management_lists(server):
    client = Management(server.management)
    alice = modes.Client(server.port, [])
    trace = {}

    def run(method, *params):
        trace[f"{len(trace)} {method} {json.dumps(params)}".replace(server.alice, "<alice>")] = \
            json.loads(json.dumps(client.call(method, *params)).replace(server.alice, "<alice>"))

    def heard(name):
        trace[f"heard, {name}"] = json.loads(
            json.dumps(client.notices()).replace(server.alice, "<alice>"))

    def disconnected():
        nonlocal alice
        while True:
            name, body = alice_next(alice)
            if name == "disconnect":
                alice.close()
                return body.decode("latin-1")

    client.notices()
    person = {"name": "Alice"}
    exact = {"id": server.alice, "name": "Alice"}
    for method, *params in [
            ("server/status",), ("players",),
            ("allowlist/add", [[{"id": None, "name": "Alice"}]]),
            ("allowlist/add", [[person]]), ("allowlist/add", [[exact]]),
            ("allowlist/set", [[person]]), ("allowlist/remove", [[person]]),
            ("allowlist/remove", [[person]]), ("allowlist/set", [[person]]), ("allowlist/clear",),
            # Alice starts as an operator.
            ("operators",), ("operators/add", [[{"player": person}]]),
            ("operators/add", [[{"player": person, "permissionLevel": 9}]]),
            ("operators/add", [[{"player": person, "permissionLevel": 2, "bypassesPlayerLimit": True}]]),
            ("operators/add", [[{"player": person, "permissionLevel": 3}]]),
            ("operators/set", [[{"player": person, "permissionLevel": 3, "bypassesPlayerLimit": True}]]),
            ("operators/set", [[{"player": person, "permissionLevel": 1}]]),
            ("operators/remove", [[person]]), ("operators/add", [[{"player": person}]]),
            ("operators/clear",),
            ("ip_bans/add", [[{"ip": "192.0.2.1"}, {"ip": "nope"}, {}]]),
            ("ip_bans/add", [[{"ip": "192.0.2.2", "reason": "spam", "source": "panel",
                               "expires": "2099-01-01T02:00:00+02:00"}]]),
            ("ip_bans/set", [[{"ip": "192.0.2.1"}, {"ip": "192.0.2.3"}]]),
            ("ip_bans/add", [[{"ip": "192.0.2.1"}]]),
            ("ip_bans/remove", [["192.0.2.3", "192.0.2.4"]]), ("ip_bans/clear",),
            ("ip_bans/add", [[{"ip": "192.0.2.7", "expires": "2001-02-03T04:05:06Z"},
                              {"ip": "192.0.2.8", "expires": "2099-01-01T01:02:03.1Z"}]]),
            ("ip_bans",), ("ip_bans/clear",),
            ("ip_bans/add", [[{"ip": "192.0.2.5", "expires": "9999-12-31T23:59:59Z"},
                              {"ip": "192.0.2.6", "expires": "2099-01-01T00:00:00+18:00"}]]),
            ("ip_bans/remove", [["192.0.2.5", "192.0.2.6"]]),
            ("server/system_message", [{"message": {"literal": "hi"}, "overlay": False}]),
            ("server/system_message", [{"message": {}, "overlay": False}]),
            ("server/system_message", [{"message": {
                "translatable": "commands.banlist.entry", "translatableParams": ["a", "b", "c"],
                "literal": "both"}, "overlay": True, "receivingPlayers": [person]}]),
            ("server/system_message", [{"message": {"literal": "no one"}, "overlay": False,
                                        "receivingPlayers": [{"name": "Bob"}]}]),
            ("server/system_message", [{"message": {"literal": "empty"}, "overlay": False,
                                        "receivingPlayers": []}]),
            ("players/kick", [[{"player": {"name": "Bob"}}, {"player": {}}]])]:
        run(method, *params)
    heard("lists")
    client.call("server/system_message", [{"message": {"literal": "end"}, "overlay": False}])
    seen = []
    while not seen or b"end" not in seen[-1][1]:
        name, body = alice_next(alice)
        if name == "system_chat" and not re.search(b"advancement|player.joined", body):
            seen.append((name, body))
    # Text components come in hash order too. The last byte is the overlay flag.
    trace["seen by the player"] = [
        [sorted(re.findall(r"[\w.]+", body[:-1].decode("latin-1"))), body[-1]] for _, body in seen]

    for name, method, params in [
            ("kick", "players/kick", [[{"player": {"name": "ALICE", "extra": 1}}]]),
            ("kick with a message", "players/kick", [[{
                "player": {"id": server.alice.upper(), "name": "Else"}, "message": {"literal": "bye"}}]]),
            ("ban", "bans/add", [[{"player": person, "reason": "spam",
                                   "expires": "2099-01-01T00:00:00.123456789Z"}]]),
            ("ip ban", "ip_bans/add", [[{"player": person}]])]:
        run(method, params)
        trace[f"disconnect, {name}"] = disconnected()
        # A player leaves a tick or so later, among whatever comes next.
        heard(name)
        if name == "ban":
            run("bans")
            run("bans/set", [[{"player": person, "reason": "again"}]])
            run("bans/add", [[{"player": person}]])
            run("bans/add", [[{"player": person}]])
            run("bans/set", [[{"player": person}]])
            run("bans/remove", [[person]])
            run("bans/add", [[{"player": person}]])
            run("bans/clear")
        if name == "ip ban":
            run("ip_bans/clear")
        heard(f"lifting {name}")
        alice = modes.Client(server.port, [])
        heard(f"back from {name}")
    run("serversettings/enforce_allowlist/set", [True])
    run("serversettings/use_allowlist/set", [True])
    trace["disconnect, allowlist"] = disconnected()
    run("serversettings/use_allowlist/set", [False])
    heard("allowlist")
    client.close()
    return trace


def management_notices(server):
    """What clients hear of changes made elsewhere."""
    client = Management(server.management)
    client.notices()
    trace = {}
    for line in ["whitelist add Alice", "whitelist remove Alice", "op Alice", "deop Alice",
                 "ban Alice spam", "pardon Alice", "ban-ip 192.0.2.9", "pardon-ip 192.0.2.9",
                 "gamerule keep_inventory false", "save-all flush", "defaultgamemode creative",
                 "difficulty hard"]:
        server.command(line)
        notices = client.notices(1.5 if line.startswith("save") else .7)
        trace[line] = json.loads(re.sub(r"[0-9a-f-]{36}", "<id>", json.dumps(notices)).replace(
            "alice", "Alice"))
    trace["save"] = client.call("server/save", [True])
    trace["after the save"] = client.notices()
    client.call("serversettings/status_heartbeat_interval/set", [1])
    trace["heartbeat"] = notice(client.read())
    client.call("serversettings/status_heartbeat_interval/set", [0])
    client.notices()
    trace["stop"] = client.call("server/stop")
    first = client.read()
    trace["stopping"] = notice(first) if isinstance(first, dict) else first
    client.close()
    server.process.wait(30)
    return trace


def management(work, binary):
    def main():
        with Server(work / "management", binary, op_permission_level="invalid", **MANAGEMENT) as server:
            return {
                "handshakes": management_handshakes(server),
                "messages": management_messages(server),
                "params": management_params(server),
                "settings": management_settings(server),
                "saved settings": saved_settings(server),
            }

    def players():
        with Server(work / "management-players", binary, **MANAGEMENT) as server:
            return {
                "lists": management_lists(server),
                "notices": management_notices(server),
            }

    def refused():
        trace = {}
        for name, settings in {
                "short secret": {"management_server_secret": "swordfish"},
                "tls without a keystore": {"management_server_tls_enabled": "true"},
                "tls with a missing keystore": {"management_server_tls_enabled": "true",
                                                "management_server_tls_keystore": "nope.p12"}}.items():
            try:
                with Server(work / f"management {name}", binary, **MANAGEMENT | settings):
                    trace[name] = "started"
            except RuntimeError:
                trace[name] = "stopped"
        return trace

    return together(main, players, refused)


PARTS = {
    "client-commands": lambda work, binary: joining.client_commands(Server, work, binary),
    "rcon": rcon, "query": query, "management": management,
    "joining": lambda work, binary: joining.record(Server, together, work, binary),
}


def main():
    recording = os.getenv("GLOWBERRY_REMOTE_TRACE")
    parts = os.getenv("GLOWBERRY_REMOTE_PARTS", ",".join(PARTS)).split(",")
    if not recording:
        out = Path(sys.argv[1]).resolve()
        out.mkdir(parents=True, exist_ok=True)
        for part in parts:
            trace = PARTS[part](out, None)
            (out / f"{part}.json").write_text(json.dumps(trace, indent=1) + "\n")
        return
    binary = str(Path(sys.argv[1]).resolve())
    work = Path(tempfile.mkdtemp(prefix="glowberry-remote-"))
    failed = False
    for part in parts:
        expected = json.loads((Path(recording) / f"{part}.json").read_text())
        actual = json.loads(json.dumps(PARTS[part](work, binary)))
        failed |= compare(part, expected, actual)
    if failed:
        sys.exit(f"differs from vanilla, logs kept in {work}")
    shutil.rmtree(work)
    print("matches vanilla")


def compare(path, expected, actual):
    if expected == actual:
        return False
    if isinstance(expected, dict) and isinstance(actual, dict):
        keys = expected.keys() | actual.keys()
        return any([compare(f"{path} / {key}", expected.get(key), actual.get(key))
                    for key in sorted(keys)])
    show = lambda value: json.dumps(value)[:1500]
    print(f"{path}\n  vanilla   {show(expected)}\n  glowberry {show(actual)}")
    return True


if __name__ == "__main__":
    main()
