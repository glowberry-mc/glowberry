"""Record and replay client_tick_end movement rules on fresh, offline dedicated servers."""
import io
import json
import os
from pathlib import Path
import select
import socket
import struct
import subprocess
import sys
import tempfile
import time

root = Path(__file__).resolve().parents[2]
data = root / "data/generated"
version = json.loads((data / "version.json").read_text())
packets = json.loads((data / "reports/packets.json").read_text())


def var(n):
    return bytes([n]) if n < 128 else bytes([128 | (n & 127)]) + var(n >> 7)


def string(s):
    b = s.encode()
    return var(len(b)) + b


def number(stream):
    n = 0
    for shift in range(0, 35, 7):
        b = stream.read(1)
        if not b:
            raise EOFError("server closed connection")
        n |= (b[0] & 127) << shift
        if b[0] < 128:
            return n
    raise ValueError("invalid VarInt")


class Disconnected(Exception):
    def __init__(self, raw_hex):
        super().__init__(raw_hex)
        self.raw_hex = raw_hex


class Client:
    def __init__(self, port, name="Alice", *, acknowledge=True):
        self.socket = socket.create_connection(("127.0.0.1", port), timeout=120)
        self.phase = "handshake"
        self.pos = (0.0, 0.0, 0.0)
        self.rot = (0.0, 0.0)
        self.last_tp_id = None
        self.chunks = set()

        self.send("intention", var(version["protocol_version"]) + string("localhost")
                  + struct.pack(">HB", port, 2))
        self.phase = "login"
        self.send("hello", string(name) + bytes(16))
        self.until("login_finished")
        self.send("login_acknowledged")
        self.phase = "configuration"
        self.until("select_known_packs")
        self.send("select_known_packs", b"\0")
        self.until("finish_configuration")
        self.send("finish_configuration")
        self.phase = "play"
        self.until("player_position", auto_accept_tp=acknowledge)
        if acknowledge:
            self.send("player_loaded")

    def close(self):
        try:
            self.socket.close()
        except Exception:
            pass

    def _recv_exact(self, n):
        buf = bytearray()
        while len(buf) < n:
            chunk = self.socket.recv(n - len(buf))
            if not chunk:
                raise EOFError("server closed connection")
            buf.extend(chunk)
        return bytes(buf)

    def _read_varint(self):
        n = 0
        for shift in range(0, 35, 7):
            b = self._recv_exact(1)[0]
            n |= (b & 127) << shift
            if b < 128:
                return n
        raise ValueError("invalid VarInt")

    def send(self, name, *bodies):
        """One packet, or one for each body in a single write."""
        packet = packets[self.phase]["serverbound"]["minecraft:" + name]
        frames = [var(packet["protocol_id"]) + body for body in bodies or (b"",)]
        self.socket.sendall(b"".join(var(len(frame)) + frame for frame in frames))

    def send_pos(self, x, y, z, flags=1):
        self.send("move_player_pos", struct.pack(">dddB", x, y, z, flags))

    def send_pos_rot(self, x, y, z, yaw=0.0, pitch=0.0, flags=1):
        self.send("move_player_pos_rot", struct.pack(">dddffB", x, y, z, yaw, pitch, flags))

    def send_rot(self, yaw=0.0, pitch=0.0, flags=1):
        self.send("move_player_rot", struct.pack(">ffB", yaw, pitch, flags))

    def send_status(self, flags=1):
        self.send("move_player_status_only", struct.pack(">B", flags))

    def send_tick_end(self):
        self.send("client_tick_end", b"")

    def send_vehicle(self, x, y, z, yaw=0.0, pitch=0.0, on_ground=True):
        self.send("move_vehicle", struct.pack(">dddff?", x, y, z, yaw, pitch, on_ground))

    def accept_tp(self, tp_id):
        x, y, z = self.pos
        yaw, pitch = self.rot
        self.send("accept_teleportation", var(tp_id) + struct.pack(">dddff", x, y, z, yaw, pitch))

    def barrier(self):
        self.send("chat_command", string("list"))
        self.until("system_chat", b"commands.list.players")

    def check_alive(self):
        # Wait a few server ticks so tick-flushed disconnects arrive before barrier.
        deadline = time.time() + 0.2
        while True:
            remaining = deadline - time.time()
            if remaining <= 0:
                break
            if not select.select([self.socket], [], [], remaining)[0]:
                break
            self._read_packet(auto_accept_tp=True)
        self.barrier()
        return ["alive", None]

    def _read_packet(self, auto_accept_tp=True):
        length = self._read_varint()
        raw = self._recv_exact(length)
        buf = io.BytesIO(raw)
        pid = number(buf)
        name = next(k.split(":")[1] for k, v in packets[self.phase]["clientbound"].items()
                    if v["protocol_id"] == pid)
        body = raw[buf.tell():]
        if name == "keep_alive":
            self.send(name, body)
        elif name == "level_chunk_with_light":
            self.chunks.add(struct.unpack(">ii", body[:8]))
        elif name == "chunk_batch_finished":
            # Until it hears back, vanilla sends no more chunks and hides what is in the rest.
            try:
                self.send("chunk_batch_received", struct.pack(">f", 64))
            except ConnectionError:
                pass  # It was kicked, and the reason is still to be read.
        elif name == "player_position":
            tp_id = number(buf)
            x, y, z = struct.unpack(">ddd", buf.read(24))
            buf.read(24)
            yaw, pitch = struct.unpack(">ff", buf.read(8))
            self.pos = (x, y, z)
            self.rot = (yaw, pitch)
            self.last_tp_id = tp_id
            if auto_accept_tp:
                self.accept_tp(tp_id)
        elif name in ("disconnect", "login_disconnect"):
            raise Disconnected(body.hex())
        return name, body

    def until_win(self):
        deadline = time.time() + 10
        while time.time() < deadline:
            name, body = self._read_packet(auto_accept_tp=False)
            if name == "game_event" and body[:1] == b"\x04":
                return body
        raise TimeoutError("no win_game")

    def until(self, target, marker=b"", auto_accept_tp=True):
        while True:
            name, body = self._read_packet(auto_accept_tp=auto_accept_tp)
            if name == target and marker in body:
                return body


def run(work, server, plot=None, client_type=Client):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    work.mkdir()
    (work / "eula.txt").write_text("eula=true\n")
    (work / "hosts").write_text("127.0.0.1 localhost\n")
    (work / "server.properties").write_text(f"""server-ip=127.0.0.1
server-port={port}
online-mode=false
white-list=false
network-compression-threshold=-1
generate-structures=false
level-type=minecraft:flat
level-seed=42
view-distance=3
simulation-distance=3
spawn-protection=0
difficulty=peaceful
allow-nether=true
""")
    env = dict(os.environ, GLOWBERRY_DATA_DIR=str(data))
    env.setdefault("GLOWBERRY_CACHE", str(work.parent / "cache"))
    jar = os.getenv("GLOWBERRY_SERVER_JAR", root / f"data/server-{version['id']}.jar")
    cmd = [server] if server else [
        "java", "-XX:ActiveProcessorCount=2", "-Xmx1G",
        "-Djdk.net.hosts.file=hosts", "-Dhttps.proxyHost=127.0.0.1",
        "-Dhttps.proxyPort=1", "-jar", jar, "nogui",
    ]
    trace = []
    with (work / "console.log").open("w") as log, subprocess.Popen(
            cmd, cwd=work, stdin=subprocess.PIPE, stdout=log, stderr=subprocess.STDOUT,
            text=True, env=env) as process:
        def command(line):
            print(line, file=process.stdin, flush=True)

        def sync(client, *commands):
            for line in commands:
                command(line)
            command("say ready")
            client.until("disguised_chat", b"ready")

        def connect(name="Alice"):
            for _ in range(3000):
                if process.poll() is not None:
                    raise RuntimeError("startup failed")
                try:
                    return client_type(port, name=name)
                except ConnectionRefusedError:
                    time.sleep(0.1)
            raise TimeoutError("startup")

        def record(label, fn, gamemode="survival", name="Alice"):
            client = connect(name=name)
            try:
                sync(client, f"op {name}", f"gamemode {gamemode} {name}", f"tp {name} 0.5 -60 0.5 0 0")
                client.send_tick_end()
                client.barrier()
                outcome = fn(client, lambda *cmds: sync(client, *cmds), command)
                trace.append([label, *outcome])
            except Disconnected as d:
                trace.append([label, "disconnect", d.raw_hex])
            except EOFError:
                trace.append([label, "eof", None])
            finally:
                client.close()
                time.sleep(0.2)

        try:
            if plot:
                return plot(connect, sync)
            record("pos_pos_same", lambda c, s, cmd: (
                c.send_pos(0.5, -60.0, 0.5),
                c.send_pos(0.5, -60.0, 0.5),
                c.check_alive(),
            )[-1])

            record("pos_pos_step", lambda c, s, cmd: (
                c.send_pos(0.55, -60.0, 0.5),
                c.send_pos(0.60, -60.0, 0.5),
                c.check_alive(),
            )[-1])

            record("pos_posrot", lambda c, s, cmd: (
                c.send_pos(0.55, -60.0, 0.5),
                c.send_pos_rot(0.60, -60.0, 0.5, 10.0, 0.0),
                c.check_alive(),
            )[-1])

            record("posrot_pos", lambda c, s, cmd: (
                c.send_pos_rot(0.55, -60.0, 0.5, 10.0, 0.0),
                c.send_pos(0.60, -60.0, 0.5),
                c.check_alive(),
            )[-1])

            record("posrot_posrot", lambda c, s, cmd: (
                c.send_pos_rot(0.55, -60.0, 0.5, 10.0, 0.0),
                c.send_pos_rot(0.60, -60.0, 0.5, 20.0, 0.0),
                c.check_alive(),
            )[-1])

            record("rot_x5", lambda c, s, cmd: (
                [c.send_rot(float(i * 10), 0.0) for i in range(5)],
                c.check_alive(),
            )[-1])

            record("status_x5", lambda c, s, cmd: (
                [c.send_status(i & 1) for i in range(5)],
                c.check_alive(),
            )[-1])

            record("rot_pos", lambda c, s, cmd: (
                c.send_rot(10.0, 0.0),
                c.send_pos(0.55, -60.0, 0.5),
                c.check_alive(),
            )[-1])

            record("pos_rot", lambda c, s, cmd: (
                c.send_pos(0.55, -60.0, 0.5),
                c.send_rot(10.0, 0.0),
                c.check_alive(),
            )[-1])

            record("status_pos", lambda c, s, cmd: (
                c.send_status(1),
                c.send_pos(0.55, -60.0, 0.5),
                c.check_alive(),
            )[-1])

            record("pos_status", lambda c, s, cmd: (
                c.send_pos(0.55, -60.0, 0.5),
                c.send_status(1),
                c.check_alive(),
            )[-1])

            record("pos_rot_pos", lambda c, s, cmd: (
                c.send_pos(0.55, -60.0, 0.5),
                c.send_rot(10.0, 0.0),
                c.send_pos(0.60, -60.0, 0.5),
                c.check_alive(),
            )[-1])

            record("pos_status_pos", lambda c, s, cmd: (
                c.send_pos(0.55, -60.0, 0.5),
                c.send_status(1),
                c.send_pos(0.60, -60.0, 0.5),
                c.check_alive(),
            )[-1])

            record("creative_pos_pos", lambda c, s, cmd: (
                c.send_pos(0.55, -60.0, 0.5),
                c.send_pos(0.60, -60.0, 0.5),
                c.check_alive(),
            )[-1], gamemode="creative")

            record("spectator_pos_pos", lambda c, s, cmd: (
                c.send_pos(0.55, -60.0, 0.5),
                c.send_pos(0.60, -60.0, 0.5),
                c.check_alive(),
            )[-1], gamemode="spectator")

            record("pos_tickend_pos", lambda c, s, cmd: (
                c.send_pos(0.55, -60.0, 0.5),
                c.send_tick_end(),
                c.send_pos(0.60, -60.0, 0.5),
                c.check_alive(),
            )[-1])

            record("pos_tickend_pos_pos", lambda c, s, cmd: (
                c.send_pos(0.55, -60.0, 0.5),
                c.send_tick_end(),
                c.send_pos(0.60, -60.0, 0.5),
                c.send_pos(0.65, -60.0, 0.5),
                c.check_alive(),
            )[-1])

            record("pos_wait300ms_pos", lambda c, s, cmd: (
                c.send_pos(0.55, -60.0, 0.5),
                time.sleep(0.3),
                c.send_pos(0.60, -60.0, 0.5),
                c.check_alive(),
            )[-1])

            def pos_tp_accept_pos(c, s, cmd):
                c.send_pos(0.55, -60.0, 0.5)
                c.barrier()
                cmd("tp Alice 2.5 -60 0.5 0 0")
                c.until("player_position", auto_accept_tp=True)
                c.send_pos(2.55, -60.0, 0.5)
                return c.check_alive()
            record("pos_tp_accept_pos", pos_tp_accept_pos)

            def awaiting_tp_pos_accept_pos(c, s, cmd):
                cmd("tp Alice 2.5 -60 0.5 0 0")
                c.until("player_position", auto_accept_tp=False)
                c.send_pos(0.55, -60.0, 0.5)
                c.accept_tp(c.last_tp_id)
                c.send_pos(2.55, -60.0, 0.5)
                return c.check_alive()
            record("awaiting_tp_pos_accept_pos", awaiting_tp_pos_accept_pos)

            def pos_respawn_pos(c, s, cmd):
                c.send_pos(0.55, -60.0, 0.5)
                c.barrier()
                cmd("kill Alice")
                c.until("player_combat_kill")
                c.send("client_command", b"\0")
                c.until("respawn")
                c.until("player_position", auto_accept_tp=True)
                c.send("player_loaded")
                c.send_pos(c.pos[0] + 0.05, c.pos[1], c.pos[2])
                return c.check_alive()
            record("pos_respawn_pos", pos_respawn_pos)

            def pos_dimchange_pos(c, s, cmd):
                c.send_pos(0.55, -60.0, 0.5)
                c.barrier()
                cmd("execute in minecraft:the_nether run tp Alice 0.5 64 0.5")
                c.until("respawn")
                c.until("player_position", auto_accept_tp=True)
                c.send("player_loaded")
                c.send_pos(c.pos[0] + 0.05, c.pos[1], c.pos[2])
                return c.check_alive()
            record("pos_dimchange_pos", pos_dimchange_pos)

            for label, count in (("fresh_login_1_pos", 1), ("fresh_login_2_pos", 2)):
                client = connect()
                try:
                    for i in range(count):
                        client.send_pos(client.pos[0] + i * 0.05, client.pos[1], client.pos[2])
                    trace.append([label, *client.check_alive()])
                except Disconnected as d:
                    trace.append([label, "disconnect", d.raw_hex])
                except EOFError:
                    trace.append([label, "eof", None])
                finally:
                    client.close()
                    time.sleep(0.2)

            record("unmounted_veh_veh", lambda c, s, cmd: (
                c.send_vehicle(0.55, -60.0, 0.5),
                c.send_vehicle(0.60, -60.0, 0.5),
                c.check_alive(),
            )[-1])

            def mount_boat(c, s):
                s("kill @e[type=oak_boat]", "summon oak_boat 0.5 -60 0.5",
                  "ride Alice mount @n[type=oak_boat]")
                c.send_tick_end()
                c.barrier()

            record("mounted_veh_veh", lambda c, s, cmd: (
                mount_boat(c, s),
                c.send_vehicle(0.55, -60.0, 0.5),
                c.send_vehicle(0.60, -60.0, 0.5),
                c.check_alive(),
            )[-1])

            record("mounted_pos_veh", lambda c, s, cmd: (
                mount_boat(c, s),
                c.send_pos(0.5, -60.0, 0.5),
                c.send_vehicle(0.55, -60.0, 0.5),
                c.check_alive(),
            )[-1])

            record("mounted_veh_pos", lambda c, s, cmd: (
                mount_boat(c, s),
                c.send_vehicle(0.55, -60.0, 0.5),
                c.send_pos(0.5, -60.0, 0.5),
                c.check_alive(),
            )[-1])

            record("mounted_pos_pos", lambda c, s, cmd: (
                mount_boat(c, s),
                c.send_pos(0.5, -60.0, 0.5),
                c.send_pos(0.5, -60.0, 0.5),
                c.check_alive(),
            )[-1])

            record("mounted_pos_veh_pos", lambda c, s, cmd: (
                mount_boat(c, s),
                c.send_pos(0.5, -60.0, 0.5),
                c.send_vehicle(0.55, -60.0, 0.5),
                c.send_pos(0.5, -60.0, 0.5),
                c.check_alive(),
            )[-1])

            def enter_end_credits(c, name, cmd):
                cmd("execute in minecraft:the_end run forceload add 0 0")
                cmd("execute in minecraft:the_end run setblock 0 100 0 minecraft:air")
                cmd(f"execute in minecraft:the_end run tp {name} 0.5 100 0.5 0 0")
                c.until("respawn")
                c.until("player_position", auto_accept_tp=True)
                c.send("player_loaded")
                c.send_tick_end()
                c.barrier()
                time.sleep(1.5)
                c.barrier()
                cmd("execute in minecraft:the_end run setblock 0 100 0 minecraft:end_portal")
                # The credits can start before a barrier would be answered.
                c.send_pos(0.5, 100.0, 0.5)
                c.until_win()

            def leave_end_credits(c):
                c.send("client_command", b"\0")
                c.until("respawn")
                c.until("player_position", auto_accept_tp=True)
                c.send("player_loaded")
                c.send_pos(c.pos[0] + 0.05, c.pos[1], c.pos[2])
                return c.check_alive()

            def credits_tickend_respawn_pos(c, s, cmd):
                enter_end_credits(c, "Credits1", cmd)
                c.send_tick_end()
                return leave_end_credits(c)
            record("credits_tickend_respawn_pos", credits_tickend_respawn_pos, name="Credits1")

            def credits_no_tickend_respawn_pos(c, s, cmd):
                enter_end_credits(c, "Credits2", cmd)
                return leave_end_credits(c)
            record("credits_no_tickend_respawn_pos", credits_no_tickend_respawn_pos, name="Credits2")

            def credits_tickend_pos_pos(c, s, cmd):
                enter_end_credits(c, "Credits3", cmd)
                c.send_tick_end()
                c.send_pos(0.5, 100.0, 0.5)
                c.send_pos(0.5, 100.0, 0.5)
                return c.check_alive()
            record("credits_tickend_pos_pos", credits_tickend_pos_pos, name="Credits3")

            def credits_pos_after_win(c, s, cmd):
                enter_end_credits(c, "Credits4", cmd)
                c.send_pos(0.5, 100.0, 0.5)
                return c.check_alive()
            record("credits_pos_after_win", credits_pos_after_win, name="Credits4")
        finally:
            if process.poll() is None:
                command("stop")
                process.wait(timeout=60)
    return trace


if __name__ == "__main__":
    replay = os.getenv("GLOWBERRY_TICK_END_TRACE")
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp) if replay else Path(sys.argv[1]).resolve()
        folder.mkdir(exist_ok=True)
        actual = run(folder / "tick_end", str(Path(sys.argv[1]).resolve()) if replay else None)
        print("tick_end", actual, flush=True)
        if replay:
            expected = json.loads((Path(replay) / "tick_end.json").read_text())
            if actual != expected:
                raise AssertionError((expected, actual))
        else:
            (folder / "tick_end.json").write_text(json.dumps(actual) + "\n")
