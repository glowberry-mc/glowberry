"""Record RCON, Query and the management server on a stock server, then replay on Glowberry."""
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
import modes

PASSWORD = "swordfish"


class Server:
    """One server on loopback, driven through its console and remote ports."""

    def __init__(self, work, binary, **properties):
        self.work = work
        work.mkdir()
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
            for _ in range(900):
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
        return re.findall(r"(?:System chat:|\[Not Secure\]).*", self.text())


def packet(ident, kind, body, end=b"\0\0"):
    content = struct.pack("<ii", ident, kind) + body + end
    return struct.pack("<i", len(content)) + content


LOGIN = packet(7, 3, PASSWORD.encode())


def connect(port):
    # The remote ports can open a moment after the game's.
    for _ in range(100):
        try:
            return socket.create_connection(("127.0.0.1", port), 10)
        except ConnectionRefusedError:
            time.sleep(.05)
    raise TimeoutError(f"nothing listens on {port}")


class Rcon:
    def __init__(self, port, login=True):
        self.socket = connect(port)
        self.reader = self.socket.makefile("rb")
        if login:
            assert self.exchange(LOGIN) == [7, 2, ""]

    def read(self):
        """One packet, or how the connection ended."""
        try:
            head = self.reader.read(4)
            if len(head) < 4:
                return "closed"
            content = self.reader.read(struct.unpack("<i", head)[0])
        except ConnectionError:
            return "closed"
        assert content[-2:] == b"\0\0"
        return [*struct.unpack("<ii", content[:8]), content[8:-2].decode()]

    def exchange(self, data):
        self.socket.sendall(data)
        return self.read()

    def run(self, command):
        """A whole reply. The unknown type behind it marks its end."""
        reply = [self.exchange(packet(9, 2, command.encode()))]
        self.socket.sendall(packet(10, 99, b""))
        while (part := self.read()) != [10, 0, "Unknown request 63"]:
            reply.append(part)
        return reply

    def close(self):
        self.reader.close()
        self.socket.close()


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
    seed = packet(9, 2, b"seed")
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


def rcon_commands(server):
    client = Rcon(server.rcon)
    trace = {}
    for command in [
            "seed", "list", "time set 1000", "time set 1000 extra", "say hello", "me waves",
            "difficulty peaceful", "difficulty easy", "summon pig 0 -40 0",
            "execute as @e[type=pig] at @s run setblock ~ ~3 ~ stone",
            "execute positioned as @e[type=pig] run setblock ~ ~3 ~ dirt",
            "execute if entity @e[type=pig]", "tp @e[type=pig] ~ ~20 ~",
            "kill @e[type=pig]", "kill @e[type=pig]",
            "gamerule send_command_feedback false", "time set 2000", "gamerule spawn_mobs",
            "gamerule send_command_feedback true", "gamerule log_admin_commands false",
            "time set 3000", "gamerule log_admin_commands true",
            "ban-ip 192.0.2.9 testing", "banlist ips", "pardon-ip 192.0.2.9", "msg @a hello"]:
        trace[command] = client.run(command)

    # Vanilla splits replies by UTF-16 units, wherever that falls in a character.
    client.run("gamerule log_admin_commands false")
    for size, filler in [(4095, "a"), (4096, "a"), (4097, "a"), (8192, "a"), (12289, "a"),
                         (5001, "\U0001f600"), (5002, "\U0001f600")]:
        client.run("data modify storage p:p v set value []")
        width = len(filler.encode("utf-16-le")) // 2
        left = size - len('Storage p:p has the following contents: []')
        while left:
            # Each entry costs its quotes and, but for the last, a comma and space.
            units = left - 2 if left <= 600 else 500
            left -= units + 2 + (2 if left > 600 else 0)
            text = filler * (units // width) + "b" * (units % width)
            client.run(f'data modify storage p:p v append value "{text}"')
        reply = client.run("data get storage p:p v")
        assert sum(len(part[2].encode("utf-16-le")) // 2 for part in reply) == size
        trace[f"{size} units of {ascii(filler)}"] = reply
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
        with Server(work / "rcon-quiet", binary, broadcast_rcon_to_ops="false") as server:
            return {"quiet feedback": rcon_feedback(server), "quiet log": server.chat_lines()}

    def blank():
        with Server(work / "rcon-blank", binary, **{"rcon.password": ""}) as server:
            time.sleep(1)
            with socket.socket() as probe:
                return {"blank password": probe.connect_ex(("127.0.0.1", server.rcon)) == 0}

    return together(main, quiet, blank)


class Query:
    """A UDP client. Replies stay as text, one character per byte."""
    magic = b"\xfe\xfd"

    def __init__(self, port):
        self.socket = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.socket.connect(("127.0.0.1", port))

    def exchange(self, data, timeout=5):
        self.socket.settimeout(timeout)
        self.socket.send(data)
        try:
            return self.socket.recv(65536)
        except TimeoutError:
            return None

    def token(self, session=b"\1\2\3\4"):
        reply = self.exchange(self.magic + b"\x09" + session)
        return struct.pack(">i", int(reply[5:-1]))

    def status(self, tail=b"", session=b"\1\2\3\4"):
        return self.exchange(self.magic + b"\0" + session + self.token() + tail)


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
    trace["status, another session"] = show(client.status(b"", b"\x09\x08\x07\x06"))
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


PARTS = {"rcon": rcon, "query": query}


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
