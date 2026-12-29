"""Record and replay game rule defaults, bounds, permissions, client updates
and persistence across restarts on fresh offline dedicated servers.
"""
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
import uuid

from tick_end import data, number, packets, root, string, var, version


def read_str(stream):
    return stream.read(number(stream)).decode()


def read_nbt_payload(buf, tag):
    if tag == 1:
        return struct.unpack(">b", buf.read(1))[0]
    if tag == 2:
        return struct.unpack(">h", buf.read(2))[0]
    if tag == 3:
        return struct.unpack(">i", buf.read(4))[0]
    if tag == 4:
        return struct.unpack(">q", buf.read(8))[0]
    if tag == 5:
        return struct.unpack(">f", buf.read(4))[0]
    if tag == 6:
        return struct.unpack(">d", buf.read(8))[0]
    if tag == 7:
        return list(buf.read(struct.unpack(">i", buf.read(4))[0]))
    if tag == 8:
        return buf.read(struct.unpack(">H", buf.read(2))[0]).decode()
    if tag == 9:
        elem = buf.read(1)[0]
        count = struct.unpack(">i", buf.read(4))[0]
        return [read_nbt_payload(buf, elem) for _ in range(count)]
    if tag == 10:
        out = {}
        while True:
            t = buf.read(1)[0]
            if t == 0:
                return out
            k = buf.read(struct.unpack(">H", buf.read(2))[0]).decode()
            out[k] = read_nbt_payload(buf, t)
    if tag == 11:
        count = struct.unpack(">i", buf.read(4))[0]
        return list(struct.unpack(f">{count}i", buf.read(4 * count)))
    if tag == 12:
        count = struct.unpack(">i", buf.read(4))[0]
        return list(struct.unpack(f">{count}q", buf.read(8 * count)))
    raise ValueError(f"unknown NBT tag {tag}")


def read_network_nbt(buf):
    return read_nbt_payload(buf, buf.read(1)[0])


def offline_uuid(name):
    digest = bytearray(hashlib.md5(f"OfflinePlayer:{name}".encode()).digest())
    digest[6] = (digest[6] & 0x0F) | 0x30
    digest[8] = (digest[8] & 0x3F) | 0x80
    return str(uuid.UUID(bytes=bytes(digest)))


def parse_game_rule_values(raw):
    buf = io.BytesIO(raw)
    count = number(buf)
    values = {}
    for _ in range(count):
        key = read_str(buf)
        val = read_str(buf)
        values[key] = val
    if buf.read():
        raise ValueError("trailing bytes in game_rule_values")
    return dict(sorted(values.items()))


def parse_set_time_rates(raw):
    buf = io.BytesIO(raw)
    buf.read(8)  # game_time
    count = number(buf)
    rates = []
    for _ in range(count):
        _clock_id = number(buf)
        _total_ticks = number(buf)
        buf.read(4)  # partial_tick
        rate = struct.unpack(">f", buf.read(4))[0]
        rates.append(rate)
    return rates


def parse_login_flags(raw):
    buf = io.BytesIO(raw)
    entity_id = struct.unpack(">i", buf.read(4))[0]
    _hardcore = buf.read(1)[0]
    for _ in range(number(buf)):
        read_str(buf)
    _max_players = number(buf)
    _view_dist = number(buf)
    _sim_dist = number(buf)
    reduced_debug = bool(buf.read(1)[0])
    show_death_screen = bool(buf.read(1)[0])
    limited_crafting = bool(buf.read(1)[0])
    return entity_id, [reduced_debug, show_death_screen, limited_crafting]


def normalise_chat(nbt):
    """Strip player-specific hover/click metadata from chat.type.admin sender."""
    if isinstance(nbt, dict) and nbt.get("translate") == "chat.type.admin":
        who = nbt["with"][0]
        if isinstance(who, dict):
            who = who.get("text") or who.get("") or who.get("translate")
        return {
            "translate": "chat.type.admin",
            "color": nbt.get("color"),
            "italic": nbt.get("italic"),
            "with": [who, nbt["with"][1]],
        }
    return nbt


class Client:
    # Overlay recordings need the full view, including chunks sent after the first batch.
    chunks = None

    def __init__(self, port, name):
        self.name = name
        self.entity_id = None
        self.login_flags = None
        self.last_clock_rates = None
        self.chats = []
        self.rule_values = []
        self.reactive = []
        self._seq = 0
        self._command_pending = False
        self.socket = socket.create_connection(("127.0.0.1", port), timeout=30)
        self.reader = self.socket.makefile("rb")
        self.phase = "handshake"
        self.send(
            "intention",
            var(version["protocol_version"])
            + string("localhost")
            + struct.pack(">HB", port, 2),
        )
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
        self.until("player_position")
        self.send("player_loaded")

    def send(self, name, body=b""):
        if name in ("chat_command", "chat_command_signed"):
            self._command_pending = True
        pid = packets[self.phase]["serverbound"]["minecraft:" + name]["protocol_id"]
        frame = var(pid) + body
        self.socket.sendall(var(len(frame)) + frame)

    def clear(self):
        self.chats.clear()
        self.rule_values.clear()
        self.reactive.clear()

    def _command_barrier(self):
        """Wait for earlier chat_command packets from this client to finish."""
        # Vanilla handles chat_command on an async chain separate from the
        # play-packet queue, so player_action / block_changed_ack can overtake
        # it. An unknown command stays on the same command chain, always
        # returns a two-line error to the sender regardless of op level or
        # send_command_feedback, and has no side effects on other players.
        self._seq += 1
        marker = f"__probe_barrier_{self._seq}__"
        self.send("chat_command", string(marker))
        self._command_pending = False
        self.until("system_chat", marker.encode())
        assert error_head(self.chats[-2:-1]) == {
            "color": "red",
            "translate": "command.unknown.command",
            "with": None,
        }
        del self.chats[-2:]

    def barrier(self):
        """Wait for the game thread to process earlier packets from this client."""
        if self._command_pending:
            self._command_barrier()
        self._seq += 1
        # AbortDestroyBlock (1) has no world or chat side effects and always
        # returns block_changed_ack at tick end regardless of op level or
        # send_command_feedback.
        self.send("player_action", b"\x01" + bytes(9) + var(self._seq))
        self.until("block_changed_ack", var(self._seq))

    def until(self, target, marker=b""):
        while True:
            raw = self.reader.read(number(self.reader))
            buf = io.BytesIO(raw)
            pid = number(buf)
            name = next(
                k.split(":")[1]
                for k, v in packets[self.phase]["clientbound"].items()
                if v["protocol_id"] == pid
            )
            body = raw[buf.tell():]
            if name == "keep_alive":
                self.send(name, body)
            elif name == "player_position":
                teleport = var(number(buf))
                position = buf.read(24)
                buf.read(24)
                self.send("accept_teleportation", teleport + position + buf.read(8))
            elif name in ("disconnect", "login_disconnect"):
                raise RuntimeError(f"{self.name} disconnected: {body}")
            elif name == "update_enabled_features":
                self.features = [read_str(buf) for _ in range(number(buf))]
            elif name == "login":
                self.entity_id, self.login_flags = parse_login_flags(body)
            elif name == "game_rule_values":
                self.rule_values.append(parse_game_rule_values(body))
            elif name == "system_chat":
                self.chats.append(normalise_chat(read_network_nbt(io.BytesIO(body))))
            elif name == "level_chunk_with_light" and self.chunks is not None:
                self.chunks.add(struct.unpack(">ii", body[:8]))
            elif name == "respawn" and self.chunks is not None:
                self.chunks.clear()
            elif name == "chunk_batch_finished" and self.chunks is not None:
                self.send("chunk_batch_received", struct.pack(">f", 64))
            elif name == "debug_sample" or name.startswith("debug/"):
                self.reactive.append([name, body.hex()])
            elif name == "game_event":
                kind = body[0]
                if kind in (11, 12):
                    self.reactive.append(
                        ["game_event", kind, struct.unpack(">f", body[1:])[0]]
                    )
            elif name == "entity_event":
                eid, ev = struct.unpack(">ib", body)
                if eid == self.entity_id and ev in (22, 23):
                    self.reactive.append(["entity_event", ev])
            elif name == "set_time":
                rates = parse_set_time_rates(body)
                if rates and rates != self.last_clock_rates:
                    self.last_clock_rates = rates
                    self.reactive.append(["set_time", rates])
            elif name == "waypoint":
                op = body[0]
                if op in (0, 1):
                    self.reactive.append(["waypoint", op])
            if name == target and marker in body:
                return

    def close(self):
        self.reader.close()
        self.socket.close()


def start_server(work, port, server, extra_props=""):
    (work / "eula.txt").write_text("eula=true\n")
    (work / "hosts").write_text("127.0.0.1 localhost\n")
    (work / "server.properties").write_text(
        f"""server-ip=127.0.0.1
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
op-permission-level=4
{extra_props}"""
    )
    ops = [
        {
            "uuid": offline_uuid(f"Op{lvl}"),
            "name": f"Op{lvl}",
            "level": lvl,
            "bypassesPlayerLimit": False,
        }
        for lvl in (1, 2, 3, 4)
    ]
    (work / "ops.json").write_text(json.dumps(ops))
    env = dict(os.environ, GLOWBERRY_DATA_DIR=str(data))
    env.setdefault("GLOWBERRY_CACHE", str(work.parent / "cache"))
    jar = os.getenv("GLOWBERRY_SERVER_JAR", root / f"data/server-{version['id']}.jar")
    cmd = (
        [server]
        if server
        else [
            "java",
            "-XX:ActiveProcessorCount=2",
            "-Xmx1G",
            "-Djdk.net.hosts.file=hosts",
            "-Dhttps.proxyHost=127.0.0.1",
            "-Dhttps.proxyPort=1",
            "-jar",
            str(jar),
            "nogui",
        ]
    )
    log = (work / "console.log").open("a")
    proc = subprocess.Popen(
        cmd,
        cwd=work,
        stdin=subprocess.PIPE,
        stdout=log,
        stderr=subprocess.STDOUT,
        text=True,
        env=env,
    )
    return proc, log


def connect_when_ready(port, name, proc, work):
    for _ in range(3000):
        if proc.poll() is not None:
            raise RuntimeError(
                f"startup failed:\n{(work / 'console.log').read_text()}"
            )
        try:
            return Client(port, name)
        except ConnectionRefusedError:
            time.sleep(0.05)
    raise TimeoutError("server startup timed out")


def stop_server(proc, log):
    try:
        if proc.poll() is None:
            print("stop", file=proc.stdin, flush=True)
            proc.wait(timeout=60)
    finally:
        log.close()


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def sync_all(proc, clients, *commands):
    for line in commands:
        print(line, file=proc.stdin, flush=True)
    print("say SYNC_MARK", file=proc.stdin, flush=True)
    for client in clients:
        client.until("disguised_chat", b"SYNC_MARK")


def summarise_reactive(events):
    """Deduplicate waypoint bursts and periodic set_time repeats while keeping order."""
    out = []
    for ev in events:
        if ev[0] == "waypoint":
            if ev not in out:
                out.append(ev)
        elif ev not in out:
            out.append(ev)
    return out


def error_head(chats):
    """First error line's translation key and args (ignoring context snippet)."""
    if not chats:
        return None
    first = chats[0]
    if isinstance(first, dict) and "extra" in first and first["extra"]:
        inner = first["extra"][0]
        return {
            "color": first.get("color"),
            "translate": inner.get("translate"),
            "with": inner.get("with"),
        }
    return first


def run_stock(work, server):
    work.mkdir()
    port = free_port()
    trace = {}

    proc, log = start_server(work, port, server)
    try:
        clients = [connect_when_ready(port, "Op0", proc, work)]
        for lvl in (1, 2, 3, 4):
            clients.append(Client(port, f"Op{lvl}"))
        c0, c1, c2, c3, c4 = clients
        sync_all(proc, clients)
        for c in clients:
            c.clear()

        # 1. RequestGameRules permissions and defaults (58 stock rules).
        req_perms = {}
        defaults = None
        for lvl, client in enumerate(clients):
            client.send("client_command", var(2))
            client.barrier()
            sync_all(proc, clients)
            if client.rule_values:
                req_perms[str(lvl)] = len(client.rule_values[0])
                if defaults is None:
                    defaults = client.rule_values[0]
            else:
                req_perms[str(lvl)] = 0
            for c in clients:
                c.clear()
        trace["request_permissions"] = req_perms
        trace["stock_defaults"] = defaults

        # 2. /gamerule command permissions (levels 0..4).
        cmd_perms = {}
        for lvl, client in enumerate(clients):
            client.send("chat_command", string("gamerule advance_time"))
            client.barrier()
            sync_all(proc, clients)
            cmd_perms[str(lvl)] = (
                error_head(client.chats) if lvl < 2 else list(client.chats)
            )
            for c in clients:
                c.clear()
        trace["command_permissions"] = cmd_perms

        # 3. Query & set feedback (bare & namespaced) + reactive packets for all 58 rules.
        rule_feedback = {}
        reactive_changes = {}
        non_defaults = {}
        for rule_id, default_val in defaults.items():
            bare = rule_id.split(":", 1)[-1]
            if default_val in ("true", "false"):
                alt = "false" if default_val == "true" else "true"
            else:
                cur = int(default_val)
                alt = str(cur + 1) if cur < 8 else str(cur - 1)
            non_defaults[rule_id] = alt

            c2.send("chat_command", string(f"gamerule {bare}"))
            c2.send("chat_command", string(f"gamerule {rule_id}"))
            c2.barrier()
            sync_all(proc, clients)
            queries = list(c2.chats)
            for c in clients:
                c.clear()

            c2.send("chat_command", string(f"gamerule {bare} {alt}"))
            c2.barrier()
            sync_all(proc, clients)
            set_chat = list(c2.chats)
            op1_admin = list(c1.chats)
            op0_chat = list(c0.chats)
            r_set_0 = summarise_reactive(c0.reactive)
            r_set_2 = summarise_reactive(c2.reactive)
            for c in clients:
                c.clear()

            c2.send("chat_command", string(f"gamerule {rule_id} {default_val}"))
            c2.barrier()
            sync_all(proc, clients)
            restore_chat = list(c2.chats)
            r_res_0 = summarise_reactive(c0.reactive)
            r_res_2 = summarise_reactive(c2.reactive)
            for c in clients:
                c.clear()

            rule_feedback[bare] = {
                "queries": queries,
                "set": set_chat,
                "restore": restore_chat,
                "op1_admin": op1_admin,
                "op0_chat": op0_chat,
            }
            if r_set_0 or r_set_2 or r_res_0 or r_res_2:
                reactive_changes[bare] = {
                    "set": [r_set_0, r_set_2],
                    "restore": [r_res_0, r_res_2],
                }
        trace["rule_feedback"] = rule_feedback
        trace["reactive_changes"] = reactive_changes

        # 3b. Setting a rule to its current value via /gamerule fails with not_set.
        same_value = {}
        for label, cmd in [
            ("bool", "gamerule keep_inventory false"),
            ("int", "gamerule random_tick_speed 3"),
        ]:
            c2.send("chat_command", string(cmd))
            c2.barrier()
            sync_all(proc, clients)
            same_value[label] = {
                "sender": list(c2.chats),
                "op1_admin": list(c1.chats),
            }
            for c in clients:
                c.clear()
        trace["same_value_command"] = same_value

        # 4. Bounds checks for all stock int rules + disabled max_minecart_speed.
        bounds_cases = [
            "gamerule max_minecart_speed",
            "gamerule minecraft:max_minecart_speed",
            "gamerule fire_spread_radius_around_player -2",
            "gamerule max_block_modifications 0",
            "gamerule max_command_forks -1",
            "gamerule max_command_sequence_length -1",
            "gamerule max_entity_cramming -1",
            "gamerule max_snow_accumulation_height -1",
            "gamerule max_snow_accumulation_height 9",
            "gamerule players_nether_portal_creative_delay -1",
            "gamerule players_nether_portal_default_delay -1",
            "gamerule players_sleeping_percentage -1",
            "gamerule random_tick_speed -1",
            "gamerule respawn_radius -1",
        ]
        bounds = {}
        for line in bounds_cases:
            c2.send("chat_command", string(line))
            c2.barrier()
            sync_all(proc, clients)
            bounds[line] = error_head(c2.chats)
            for c in clients:
                c.clear()
        trace["bounds"] = bounds

        # 5. execute store result/success return values for query, set & same-value set.
        sync_all(
            proc,
            clients,
            "scoreboard objectives add res dummy",
            "execute store result score q_true res run gamerule advance_time",
            "execute store result score s_false res run gamerule advance_time false",
            "execute store result score q_false res run gamerule advance_time",
            "execute store result score s_true res run gamerule advance_time true",
            "execute store result score s_int res run gamerule random_tick_speed 7",
            "execute store result score q_int res run gamerule random_tick_speed",
            "execute store result score same_res res run gamerule keep_inventory false",
            "execute store success score same_succ res run gamerule keep_inventory false",
            "gamerule random_tick_speed 3",
        )
        for c in clients:
            c.clear()
        store_results = {}
        for holder in (
            "q_true",
            "s_false",
            "q_false",
            "s_true",
            "s_int",
            "q_int",
            "same_res",
            "same_succ",
        ):
            c2.send("chat_command", string(f"scoreboard players get {holder} res"))
            c2.barrier()
            sync_all(proc, clients)
            score = c2.chats[0]["with"][1]
            store_results[holder] = score[""] if isinstance(score, dict) else score
            for c in clients:
                c.clear()
        trace["store_results"] = store_results

        # 6. set_game_rule client packets: permissions, edge cases & reactive updates.
        set_pkt_perms = {}
        for lvl, client in enumerate(clients):
            val = "true" if lvl % 2 == 0 else "false"
            client.send(
                "set_game_rule",
                var(1) + string("minecraft:keep_inventory") + string(val),
            )
            client.barrier()
            sync_all(proc, clients)
            set_pkt_perms[str(lvl)] = {
                "op0": list(c0.chats),
                "op1": list(c1.chats),
                "op2": list(c2.chats),
            }
            for c in clients:
                c.clear()
        trace["set_packet_permissions"] = set_pkt_perms

        edge_cases = [
            ("same_value", [("minecraft:keep_inventory", "true")]),
            ("bare_name", [("keep_inventory", "false")]),
            ("invalid_bool", [("minecraft:keep_inventory", "notabool")]),
            ("invalid_int_oob", [("minecraft:max_snow_accumulation_height", "9")]),
            ("invalid_int_neg", [("minecraft:fire_spread_radius_around_player", "-2")]),
            ("invalid_int_plus", [("minecraft:random_tick_speed", "+5")]),
            ("unknown_rule", [("minecraft:does_not_exist", "true")]),
            (
                "multi_mixed",
                [
                    ("minecraft:keep_inventory", "true"),
                    ("minecraft:max_snow_accumulation_height", "99"),
                    ("minecraft:pvp", "false"),
                ],
            ),
        ]
        edge_trace = {}
        for label, entries in edge_cases:
            payload = var(len(entries)) + b"".join(
                string(k) + string(v) for k, v in entries
            )
            c2.send("set_game_rule", payload)
            c2.barrier()
            sync_all(proc, clients)
            edge_trace[label] = {
                "op0": list(c0.chats),
                "op1": list(c1.chats),
                "op2": list(c2.chats),
            }
            for c in clients:
                c.clear()
        trace["set_packet_edges"] = edge_trace

        # set_game_rule still notifies ops even when send_command_feedback is false.
        sync_all(proc, clients, "gamerule send_command_feedback false")
        for c in clients:
            c.clear()
        c2.send(
            "set_game_rule",
            var(1) + string("minecraft:keep_inventory") + string("false"),
        )
        c2.until("system_chat", b"commands.gamerule.set")
        sync_all(proc, clients)
        trace["set_packet_no_feedback"] = {
            "op0": list(c0.chats),
            "op1": list(c1.chats),
            "op2": list(c2.chats),
        }
        sync_all(proc, clients, "gamerule send_command_feedback true")
        for c in clients:
            c.clear()

        # Reactive packets via set_game_rule.
        set_pkt_reactive = {}
        for rule_id, val in [
            ("minecraft:advance_time", "false"),
            ("minecraft:reduced_debug_info", "true"),
            ("minecraft:immediate_respawn", "true"),
            ("minecraft:limited_crafting", "true"),
            ("minecraft:locator_bar", "false"),
            ("minecraft:locator_bar", "true"),
        ]:
            c2.send("set_game_rule", var(1) + string(rule_id) + string(val))
            c2.barrier()
            sync_all(proc, clients)
            set_pkt_reactive[f"{rule_id}={val}"] = [
                summarise_reactive(c0.reactive),
                summarise_reactive(c2.reactive),
            ]
            for c in clients:
                c.clear()
        trace["set_packet_reactive"] = set_pkt_reactive

        # 7. Persist every stock rule at a non-default value and restart the server.
        sync_all(
            proc,
            clients,
            *[f"gamerule {k} {v}" for k, v in sorted(non_defaults.items())],
        )
        for c in clients:
            c.close()
    finally:
        stop_server(proc, log)

    # Restart on the exact same world directory.
    port = free_port()
    proc, log = start_server(work, port, server)
    try:
        c2 = connect_when_ready(port, "Op2", proc, work)
        sync_all(proc, [c2])
        trace["restart_login_flags"] = c2.login_flags
        c2.clear()
        c2.send("client_command", var(2))
        c2.until("game_rule_values")
        trace["restart_values"] = c2.rule_values[0]
        c2.close()
    finally:
        stop_server(proc, log)

    return trace


def run_improved(work, server, seed_dir):
    work.mkdir()
    if server is not None:
        # Copy the vanilla-created level.dat and world_gen_settings.dat carrying
        # minecraft:minecart_improvements without any saved game_rules.dat.
        world_dir = work / "world"
        (world_dir / "data/minecraft").mkdir(parents=True)
        shutil.copy2(seed_dir / "level.dat", world_dir / "level.dat")
        shutil.copy2(
            seed_dir / "world_gen_settings.dat",
            world_dir / "data/minecraft/world_gen_settings.dat",
        )
    extra = "initial-enabled-packs=vanilla,minecart_improvements\n"
    port = free_port()
    trace = {}
    proc, log = start_server(work, port, server, extra_props=extra)
    try:
        c2 = connect_when_ready(port, "Op2", proc, work)
        sync_all(proc, [c2])
        c2.clear()

        c2.send("client_command", var(2))
        c2.until("game_rule_values")
        values = c2.rule_values[0]
        trace["count"] = len(values)
        trace["default"] = values.get("minecraft:max_minecart_speed")
        c2.clear()

        c2.send("chat_command", string("gamerule max_minecart_speed"))
        c2.send("chat_command", string("gamerule minecraft:max_minecart_speed"))
        c2.barrier()
        trace["queries"] = list(c2.chats)
        c2.clear()

        bounds = {}
        for bad in ("0", "1001"):
            c2.send("chat_command", string(f"gamerule max_minecart_speed {bad}"))
            c2.barrier()
            bounds[bad] = error_head(c2.chats)
            c2.clear()
        trace["bounds"] = bounds

        c2.send("chat_command", string("gamerule max_minecart_speed 20"))
        c2.barrier()
        trace["set"] = list(c2.chats)
        c2.close()
    finally:
        stop_server(proc, log)

    if server is None:
        seed_dir.mkdir(parents=True, exist_ok=True)
        shutil.copy2(work / "world/level.dat", seed_dir / "level.dat")
        shutil.copy2(
            work / "world/data/minecraft/world_gen_settings.dat",
            seed_dir / "world_gen_settings.dat",
        )

    # Restart and verify max_minecart_speed=20 survived.
    port = free_port()
    proc, log = start_server(work, port, server, extra_props=extra)
    try:
        c2 = connect_when_ready(port, "Op2", proc, work)
        sync_all(proc, [c2])
        c2.clear()
        c2.send("client_command", var(2))
        c2.until("game_rule_values")
        trace["restart_value"] = c2.rule_values[0].get("minecraft:max_minecart_speed")
        c2.close()
    finally:
        stop_server(proc, log)

    return trace


def diff(expected, actual, path=""):
    if type(expected) is not type(actual):
        return f"{path}: type {type(expected).__name__} != {type(actual).__name__} ({expected!r} vs {actual!r})"
    if isinstance(expected, dict):
        if expected.keys() != actual.keys():
            return f"{path}: keys {sorted(expected.keys())} != {sorted(actual.keys())}"
        for k in expected:
            d = diff(expected[k], actual[k], f"{path}.{k}")
            if d:
                return d
        return None
    if isinstance(expected, list):
        if len(expected) != len(actual):
            return f"{path}: len {len(expected)} != {len(actual)} ({expected!r} vs {actual!r})"
        for i, (e, a) in enumerate(zip(expected, actual)):
            d = diff(e, a, f"{path}[{i}]")
            if d:
                return d
        return None
    if expected != actual:
        return f"{path}: {expected!r} != {actual!r}"
    return None


if __name__ == "__main__":
    replay = os.getenv("GLOWBERRY_GAMERULE_TRACE")
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp) if replay else Path(sys.argv[1]).resolve()
        folder.mkdir(exist_ok=True)
        server = str(Path(sys.argv[1]).resolve()) if replay else None
        seed_dir = (Path(replay) if replay else folder) / "improved-seed"

        for name, runner in [
            ("stock", lambda w: run_stock(w, server)),
            ("improved", lambda w: run_improved(w, server, seed_dir)),
        ]:
            actual = runner(folder / name)
            if replay:
                expected = json.loads((Path(replay) / f"{name}.json").read_text())
                mismatch = diff(expected, actual, name)
                if mismatch:
                    raise AssertionError(mismatch)
                print(f"{name}: OK", flush=True)
            else:
                (folder / f"{name}.json").write_text(
                    json.dumps(actual, indent=2, sort_keys=True) + "\n"
                )
                print(f"{name}: recorded", flush=True)
