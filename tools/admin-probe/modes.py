"""Record and replay game mode changes on fresh, offline dedicated servers."""
import io
import json
import os
from pathlib import Path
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
    return var(len(s)) + s.encode()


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


class Client:
    def __init__(self, port, trace, username="Alice"):
        self.port = port
        self.trace = trace
        self.socket = socket.create_connection(("127.0.0.1", port), timeout=30)
        self.reader = self.socket.makefile("rb")
        self.phase = "handshake"
        self.send("intention", var(version["protocol_version"]) + string("localhost")
                  + struct.pack(">HB", port, 2))
        self.phase = "login"
        self.send("hello", string(username) + bytes(16))
        self.until("login_finished")
        self.send("login_acknowledged")
        self.phase = "configuration"
        self.until("select_known_packs")
        self.send("select_known_packs", b"\0")
        self.until("finish_configuration")
        self.send("finish_configuration")
        self.phase = "play"
        self.until("player_position")
        self.send("player_loaded")

    def observe(self, name, body):
        pass

    def barrier(self):
        # Console commands use a separate queue. Wait for the game thread to
        # handle earlier client packets before the console changes the plot.
        self.send("chat_command", string("list"))
        self.until("system_chat", b"commands.list.players")

    def close(self):
        self.reader.close()
        self.socket.close()

    def send(self, name, body=b""):
        packet = packets[self.phase]["serverbound"]["minecraft:" + name]
        frame = var(packet["protocol_id"]) + body
        self.socket.sendall(var(len(frame)) + frame)

    def until(self, target, marker=b""):
        while True:
            buf = io.BytesIO(self.reader.read(number(self.reader)))
            pid = number(buf)
            name = next(k.split(":")[1] for k, v in packets[self.phase]["clientbound"].items()
                        if v["protocol_id"] == pid)
            body = buf.getvalue()[buf.tell():]
            self.observe(name, body)
            if name == "keep_alive":
                self.send(name, body)
            elif name == "player_position":
                teleport = var(number(buf))
                position = buf.read(24)
                buf.read(24)
                self.send("accept_teleportation", teleport + position + buf.read(8))
            elif name in ("disconnect", "login_disconnect"):
                raise RuntimeError(body)
            elif name in ("login", "respawn"):
                if name == "login":
                    self.login_id = buf.read(4)
                    hardcore = number(buf)
                    for _ in range(number(buf)):
                        buf.read(number(buf))
                    for _ in range(4):
                        number(buf)
                    self.trace.append(["join", hardcore, number(buf)])
                    number(buf)
                number(buf)
                buf.read(number(buf))
                self.trace.append([name, number(buf), number(buf) - 1])
            elif name == "game_event" and body[0] == 3:
                self.trace.append(["mode", int(struct.unpack(">f", body[1:])[0])])
            elif name == "change_difficulty":
                self.trace.append(["difficulty", *body])
            elif name == "disguised_chat" and b"matched" in body:
                self.matched = True
            elif name == "player_combat_kill":
                self.trace.append(["death"])
            if name == target and marker in body:
                return


def adventure(client, sync, reconnect):
    def clear_hands():
        for action in (b"\4", b"\x08", b"\4"):
            client.send("player_action", action + bytes(9) + var(0))
        client.barrier()
        sync("kill @e[type=item]")

    def wait_plot():
        for _ in range(100):
            client.matched = False
            sync("execute if block 41 -61 42 grass_block run say matched")
            if client.matched:
                return
            time.sleep(.1)
        raise TimeoutError("adventure plot did not load")

    sync("gamerule block_drops false", "tp Alice 41.5 -60 39.0 180 0",
         "effect give Alice haste infinite 255 true")
    wait_plot()
    client.send("player_input", bytes([32]))
    pos = struct.pack(">Q", (41 << 38) | (42 << 12) | (-60 & 4095))
    hit = b"\0" + pos + b"\1" + struct.pack(">fff", .5, 1, .5) + bytes(2)
    cases = [
        ("empty", None), ("ordinary", ""),
        ("block", 'blocks:"minecraft:oak_sign"'),
        ("other", 'blocks:"minecraft:birch_sign"'),
        ("tag", 'blocks:"#minecraft:standing_signs"'),
        ("wrong_tag", 'blocks:"#minecraft:logs"'),
        ("property", 'state:{rotation:"3"}'),
        ("wrong_property", 'state:{rotation:"4"}'),
        ("entity", 'nbt:{is_waxed:1b}'),
        ("wrong_entity", 'nbt:{is_waxed:0b}'),
    ]
    sign = "oak_sign[rotation=3]{is_waxed:1b}"
    named = 'chest{CustomName:"Crate"}'
    component = 'components:{"minecraft:custom_name":"Box"}'
    extra = [
        ("named", component, named),
        ("unnamed", component, "chest"),
        ("sign", component, sign),
        ("custom_data", 'predicates:{"minecraft:custom_data":{a:1b}}', named),
    ]
    seq = 0
    for action, tool, check in [
            ("can_break", "diamond_axe", "41 -60 42 air"),
            ("can_place_on", "stone", "41 -59 42 stone")]:
        plots = [(label, predicate, sign) for label, predicate in cases]
        if action == "can_break":
            plots.extend(extra)
        for label, predicate, block in plots:
            seq += 1
            commands = ["setblock 41 -59 42 air", "setblock 41 -60 42 air",
                        f"setblock 41 -60 42 {block}"]
            if predicate is not None:
                patch = f"[{action}={{{predicate}}}]" if predicate else ""
                commands.append(f"give Alice {tool}{patch}")
            sync(*commands)
            if action == "can_break":
                client.send("player_action", b"\0" + pos + b"\1" + var(seq))
            else:
                client.send("use_item_on", hit + var(seq))
            client.until("block_changed_ack", var(seq))
            client.matched = False
            sync(f"execute if block {check} run say matched")
            client.trace.append([action, label, client.matched])
            client.send("player_action", b"\4" + bytes(9) + var(seq))
            client.barrier()
    client.send("player_input", b"\0")
    off_hit = b"\1" + pos + b"\1" + struct.pack(">fff", .5, 1, .5) + bytes(2)
    for mode in ("survival", "adventure"):
        sync(f"gamemode {mode} Alice", "setblock 41 -60 42 lever[face=floor]")
        seq += 1
        client.send("use_item_on", hit + var(seq))
        client.until("block_changed_ack", var(seq))
        client.matched = False
        sync("execute if block 41 -60 42 lever[powered=true] run say matched")
        client.trace.append(["lever", mode, client.matched])

        clear_hands()
        sync("setblock 41 -59 42 air", "setblock 41 -60 42 air",
             f"setblock 41 -60 42 {sign}", "give Alice stone")
        client.send("player_action", b"\x08" + bytes(9) + var(0))
        client.barrier()
        for click in (hit, off_hit):
            seq += 1
            client.send("use_item_on", click + var(seq))
            client.until("block_changed_ack", var(seq))
        client.matched = False
        sync("execute if block 41 -59 42 stone run say matched")
        client.trace.append(["waxed_sign_offhand", mode, client.matched])
        clear_hands()

        if mode == "survival":
            sync("setblock 41 -59 42 air", "setblock 41 -60 42 air",
                 f"setblock 41 -60 42 {sign}", "give Alice stone")
            seq += 1
            client.send("use_item_on", hit + var(seq))
            client.until("block_changed_ack", var(seq))
            client.matched = False
            sync("execute if block 41 -59 42 stone run say matched")
            client.trace.append(["waxed_sign_mainhand", mode, client.matched])
            clear_hands()

            def dig_sign(label):
                nonlocal seq
                # Straight after a teleport vanilla can still report the old
                # ground state for a tick or so, which made these rows flip
                # between runs. Record the settled state instead.
                time.sleep(0.25)
                sync("setblock 41 -59 42 air", "setblock 41 -60 42 air",
                     f"setblock 41 -60 42 {sign}")
                seq += 1
                client.send("player_action", b"\0" + pos + b"\1" + var(seq))
                client.until("block_changed_ack", var(seq))
                client.matched = False
                sync("execute if block 41 -60 42 air run say matched")
                client.trace.append(["stick_haste_sign", label, client.matched])
                client.send("player_action", b"\x02" + pos + b"\1" + var(seq))
                client.barrier()

            band_coords = [
                (39, -60, 41), (40, -60, 41), (41, -60, 41), (42, -60, 41), (43, -60, 41),
                (39, -60, 42), (40, -60, 42), (41, -60, 42), (42, -60, 42), (43, -60, 42),
            ]

            def dig_band(label, height):
                nonlocal seq
                # Vanilla sweeps gravity downward every tick from the player's
                # position. Below 0.0784 every tick lands; between 0.0784 and
                # terminal velocity the sweep hits the floor every few ticks,
                # so sample across 10 digs to classify ground, mixed or air
                # without phase jitter.
                sync(*(f"setblock {x} {y} {z} {sign}" for x, y, z in band_coords))
                sync(f"tp Alice 41.5 {-60.0 + height:.6f} 39.5 0 0")
                client.barrier()
                time.sleep(0.15)
                for idx, (x, y, z) in enumerate(band_coords):
                    packed = struct.pack(">Q", (x << 38) | (z << 12) | (y & 4095))
                    seq += 1
                    client.send("player_action", b"\0" + packed + b"\1" + var(seq))
                    client.until("block_changed_ack", var(seq))
                    client.send("player_action", b"\x02" + packed + b"\1" + var(seq))
                    # Mixing 35 ms and 85 ms (1 tick apart) visits every phase
                    # mod 2, 3 and 4 whether block_changed_ack lands early or
                    # late in a 50 ms tick.
                    time.sleep(0.085 if idx in (3, 7) else 0.035)
                broken = 0
                for x, y, z in band_coords:
                    client.matched = False
                    sync(f"execute if block {x} {y} {z} air run say matched")
                    broken += int(client.matched)
                kind = "ground" if broken == len(band_coords) else "air" if broken == 0 else "mixed"
                client.trace.append(["stick_haste_band", label, kind])
                sync(*(f"setblock {x} {y} {z} air" for x, y, z in band_coords))

            sync("tp Alice 41.5 -60 39.5 0 0", "give Alice stick")
            client.barrier()
            dig_sign("tp_floor")

            client.send("move_player_status_only", b"\0")
            client.barrier()
            dig_sign("status_floor_air")

            client = reconnect()
            sync("gamemode survival Alice")
            wait_plot()
            dig_sign("rejoin_floor")

            for label, height in [
                ("gap_0.05", 0.05),
                ("gap_0.075", 0.075),
                ("gap_0.09", 0.09),
                ("gap_0.12", 0.12),
                ("gap_0.15", 0.15),
                ("gap_0.20", 0.20),
                ("gap_0.30", 0.30),
                ("gap_2.0", 2.0),
            ]:
                dig_band(label, height)

            sync("tp Alice 41.5 -58 39.5 0 0")
            client.barrier()
            dig_sign("tp_air")

            sync("tp Alice 41.5 -58 39.5 0 0")
            client.barrier()
            time.sleep(0.15)
            client.send("move_player_status_only", b"\1")
            client.barrier()
            dig_sign("status_air_ground")

            client = reconnect()
            sync("gamemode survival Alice")
            wait_plot()
            dig_sign("rejoin_air")

            sync("setworldspawn 41 -60 39", "gamerule respawn_radius 0", "kill Alice")
            client.send("client_command", b"\0")
            client.until("respawn")
            client.until("player_position")
            client.send("player_loaded")
            sync("kill @e[type=item]", "effect give Alice haste infinite 255 true",
                 "give Alice stick")
            dig_sign("respawn_floor")

            clear_hands()
            # A pearl teleports to its position before the impact tick. At
            # 78 degrees even the full spread leaves it above the floor but
            # within one gravity step of it after the first tick.
            pitch = 78
            sync(f"tp Alice 41.5 -60 39.5 0 {pitch}", "give Alice ender_pearl")
            client.barrier()
            seq += 1
            client.send("use_item", b"\0" + var(seq) + struct.pack(">ff", 0, pitch))
            client.until("player_position")
            sync("kill @e[type=endermite]", "give Alice stick")
            dig_sign("pearl_floor")

            clear_hands()
            sync("tp Alice 41.5 -60 39.0 180 0")

    # The bucket uses the view ray. Hanging entities need a free face.
    sync("tp Alice 41.5 -60 40.5 0 50", "kill @e[type=item]")
    for item, support, entity in [
            ("item_frame", "stone", "item_frame"),
            ("painting", "stone", "painting"),
            ("minecart", "rail", "minecart"),
            ("pig_spawn_egg", "stone", "pig"),
            ("water_bucket", "grass_block", None)]:
        for allowed in (None, "air", support):
            patch = f'[can_place_on={{blocks:"minecraft:{allowed}"}}]' if allowed else ""
            commands = ["setblock 41 -60 42 air", f"give Alice {item}{patch}"]
            if entity:
                commands.extend([f"kill @e[type={entity}]", f"setblock 41 -60 42 {support}"])
                check = f"entity @e[type={entity}]"
            else:
                commands.append("setblock 41 -60 41 air")
                check = "block 41 -60 41 water"
            sync(*commands)
            seq += 1
            if entity:
                face = 2 if support == "stone" else 1
                client.send("use_item_on", b"\0" + pos + var(face)
                            + struct.pack(">fff", .5, .5, .0) + bytes(2) + var(seq))
            else:
                client.send("use_item", b"\0" + var(seq) + struct.pack(">ff", 0, 50))
            client.until("block_changed_ack", var(seq))
            client.matched = False
            sync(f"execute if {check} run say matched")
            client.trace.append([item, allowed, client.matched])
            client.send("player_action", b"\4" + bytes(9) + var(seq))
            client.barrier()
            sync("kill @e[type=item]")
        if entity:
            sync(f"kill @e[type={entity}]")


def run(work, forced, server, plot=None):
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
difficulty=easy
hardcore={str(not forced).lower()}
force-gamemode={str(forced).lower()}
""")
    env = dict(os.environ, GLOWBERRY_DATA_DIR=str(data))
    env.setdefault("GLOWBERRY_CACHE", str(work.parent / "cache"))
    jar = os.getenv("GLOWBERRY_SERVER_JAR", root / f"data/server-{version['id']}.jar")
    cmd = [server] if server else ["java", "-XX:ActiveProcessorCount=2", "-Xmx1G",
           "-Djdk.net.hosts.file=hosts", "-Dhttps.proxyHost=127.0.0.1",
           "-Dhttps.proxyPort=1", "-jar", jar, "nogui"]
    trace = []
    with (work / "console.log").open("w") as log, subprocess.Popen(
            cmd, cwd=work, stdin=subprocess.PIPE, stdout=log, stderr=subprocess.STDOUT,
            text=True, env=env) as process:
        def command(line):
            print(line, file=process.stdin, flush=True)

        def sync(*commands):
            for line in commands:
                command(line)
            command("say ready")
            client.until("disguised_chat", b"ready")

        def reconnect():
            nonlocal client
            client.close()
            time.sleep(.6)
            client = Client(port, trace)
            return client

        try:
            for _ in range(3000):
                if process.poll() is not None:
                    raise RuntimeError("startup failed")
                try:
                    client = Client(port, trace)
                    break
                except ConnectionRefusedError:
                    time.sleep(.1)
            else:
                raise TimeoutError("startup")
            # Slimes spawn near here by day and can hit Alice off the ground.
            sync("op Alice", "defaultgamemode adventure", "gamerule spawn_mobs false")
            if plot:
                plot(client, sync)
                client.close()
                return trace
            if forced:
                adventure(client, sync, reconnect)
            client.send("lock_difficulty", b"\1")
            client.until("change_difficulty")
            client.send("change_difficulty", b"\0")
            client.barrier()
            sync("difficulty normal", "gamemode survival Alice")
            client.send("change_game_mode", bytes([1]))
            client.until("game_event", struct.pack(">Bf", 3, 1.0))
            sync("gamemode survival Alice")
            if not forced:
                sync("kill Alice")
                client.send("client_command", b"\0")
                client.until("respawn")
                sync()
            client.close()
            time.sleep(.6)
            client = Client(port, trace)
            sync()
            client.close()
        finally:
            if process.poll() is None:
                command("stop")
                process.wait(timeout=60)
    prop = next(
        (line.split("=", 1)[1].strip()
         for line in (work / "server.properties").read_text().splitlines()
         if line.startswith("difficulty=")),
        None,
    )
    trace.append(["properties_difficulty", prop])
    return trace


if __name__ == "__main__":
    replay = os.getenv("GLOWBERRY_MODE_TRACE")
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp) if replay else Path(sys.argv[1]).resolve()
        folder.mkdir(exist_ok=True)
        for forced in (False, True):
            name = "forced" if forced else "hardcore"
            actual = run(folder / name, forced, str(Path(sys.argv[1]).resolve()) if replay else None)
            print(name, actual, flush=True)
            if replay:
                expected = json.loads((Path(replay) / (name + ".json")).read_text())
                if actual != expected:
                    raise AssertionError((expected, actual))
            else:
                (folder / (name + ".json")).write_text(json.dumps(actual) + "\n")
