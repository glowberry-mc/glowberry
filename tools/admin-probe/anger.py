"""Record black-box vanilla neutral-mob anger traces on a fresh offline server.

Produces two JSON recordings in the output directory:
- `universal-anger.json`: `universal_anger` and `forgive_dead_players` matrix
  (replayed with `GLOWBERRY_ANGER_TRACE`).
- `pack-alerts.json`: tick-stepped pack alert timing for wolves, zombified
  piglins and bees in both summon orders (replayed with
  `GLOWBERRY_PACK_ALERT_TRACE`).

Usage: python3 tools/admin-probe/anger.py <out-dir>
"""
import io
import json
import os
from pathlib import Path
import re
import struct
import sys
import tempfile
import time
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parent))
import gamerules as g

ENTITY_TYPES = {
    v["protocol_id"]: k
    for k, v in json.loads(
        (g.data / "reports/registries.json").read_text()
    )["minecraft:entity_type"]["entries"].items()
}


def flat(component):
    if isinstance(component, str):
        return component
    if isinstance(component, (int, float)):
        return str(component)
    if isinstance(component, list):
        return "".join(flat(x) for x in component)
    if not isinstance(component, dict):
        return str(component)
    out = str(component.get("text", "")) + str(component.get("", ""))
    if "translate" in component:
        args = ",".join(flat(x) for x in component.get("with", []))
        out += f"{component['translate']}({args})"
    for extra in component.get("extra", []):
        out += flat(extra)
    return out


class ProbeClient(g.Client):
    def __init__(self, port, name):
        self.entities = {}
        self.health = []
        self.damaged = []
        super().__init__(port, name)

    def until(self, target, marker=b""):
        while True:
            raw = self.reader.read(g.number(self.reader))
            buf = io.BytesIO(raw)
            pid = g.number(buf)
            name = next(
                k.split(":")[1]
                for k, v in g.packets[self.phase]["clientbound"].items()
                if v["protocol_id"] == pid
            )
            body = raw[buf.tell() :]
            if name == "keep_alive":
                self.send(name, body)
            elif name == "player_position":
                teleport = g.var(g.number(buf))
                position = buf.read(24)
                buf.read(24)
                self.send("accept_teleportation", teleport + position + buf.read(8))
            elif name in ("disconnect", "login_disconnect"):
                raise RuntimeError(f"{self.name} disconnected: {body}")
            elif name == "login":
                self.entity_id, self.login_flags = g.parse_login_flags(body)
            elif name == "game_rule_values":
                self.rule_values.append(g.parse_game_rule_values(body))
            elif name == "system_chat":
                self.chats.append(g.normalise_chat(g.read_network_nbt(io.BytesIO(body))))
            elif name == "add_entity":
                eid = g.number(buf)
                buf.read(16)
                ty = g.number(buf)
                self.entities[eid] = ENTITY_TYPES.get(ty)
            elif name == "respawn" and self.phase == "play":
                self.send("player_loaded")
            elif name == "chunk_batch_finished":
                self.send("chunk_batch_received", struct.pack(">f", 25.0))
            elif name == "damage_event":
                self.damaged.append(g.number(buf))
            elif name == "set_health":
                self.health.append(struct.unpack(">f", body[:4])[0])
            if name == target and marker in body:
                return


class Harness:
    def __init__(self, work, names):
        self.work = Path(work)
        self.work.mkdir(parents=True, exist_ok=True)
        self.port = g.free_port()
        self.proc, self.log = g.start_server(self.work, self.port, None)
        self.clients = []
        for idx, name in enumerate(names):
            if idx == 0:
                for _ in range(3000):
                    if self.proc.poll() is not None:
                        raise RuntimeError((self.work / "console.log").read_text())
                    try:
                        self.clients.append(ProbeClient(self.port, name))
                        break
                    except ConnectionRefusedError:
                        time.sleep(0.05)
            else:
                self.clients.append(ProbeClient(self.port, name))
        self.sync()

    def sync(self, *cmds, wait=0.0):
        if wait:
            time.sleep(wait)
        g.sync_all(self.proc, self.clients, *cmds)

    def ticks(self, count):
        end = time.time() + count / 20.0
        while time.time() < end:
            self.sync(wait=0.25)

    def chat(self, client, command, wait=0.3):
        client.chats.clear()
        client.send("chat_command", g.string(command))
        self.sync(wait=wait)
        return list(client.chats)

    def stop(self):
        for client in self.clients:
            try:
                client.close()
            except Exception:
                pass
        g.stop_server(self.proc, self.log)


def record_matrix(harness, out_path):
    _c0, _c1, c2, c3, c4 = harness.clients
    result = {"universal_anger": {}}
    anger = result["universal_anger"]
    harness.sync(
        "gamerule spawn_mobs false",
        "gamerule advance_weather false",
        "weather clear",
        "gamerule advance_time false",
        "time set 18000",
        "difficulty normal",
        "kill @e[type=!player]",
        "gamemode spectator Op0",
        "gamemode spectator Op1",
        "gamemode spectator Op4",
        "tp Op0 2.5 -50 -12.5",
        "tp Op1 2.5 -50 -13.5",
        "tp Op4 2.5 -50 -14.5",
    )
    harness.sync(wait=2.0)
    cases = [
        ("creative", "false", "true"),
        ("creative", "true", "true"),
        ("dead", "false", "true"),
        ("dead", "false", "false"),
        ("dead", "true", "true"),
        ("dead", "true", "false"),
        ("spectator", "false", "true"),
        ("spectator", "true", "true"),
        ("blink", "false", "true"),
    ]
    mobs = os.getenv(
        "MOBS", "zombified_piglin,enderman,wolf,bee,iron_golem"
    ).split(",")
    reps = int(os.getenv("REPS", "2"))
    for rep in range(reps):
        for mob in mobs:
            for how, ua, forgive in cases:
                key = f"{mob}/{how}/ua={ua}/forgive={forgive}#{rep}"
                y = "-59.5" if mob == "bee" else "-60"
                # The last case's mob could kill Op2 again after the respawn.
                harness.sync("kill @e[type=!player]")
                c2.send("client_command", g.var(0))
                c3.send("client_command", g.var(0))
                harness.sync(wait=0.5)
                harness.sync(
                    "kill @e[type=!player]",
                    f"gamerule universal_anger {ua}",
                    f"gamerule forgive_dead_players {forgive}",
                    "gamemode survival Op2",
                    "gamemode survival Op3",
                    "effect clear Op2",
                    "effect clear Op3",
                    "tp Op2 2.5 -60 2.5 -90 0",
                    "tp Op3 6.5 -60 2.5",
                    "effect give Op2 instant_health 1 10",
                    "effect give Op3 instant_health 1 10",
                    "effect give Op2 resistance 60 2 true",
                    "effect give Op3 resistance 60 2 true",
                )
                harness.sync(wait=0.5)
                before = set(c2.entities)
                harness.sync(
                    f"summon {mob} 3.5 {y} 2.5 {{PersistenceRequired:1b}}"
                )
                new = []
                for _ in range(20):
                    harness.sync(wait=0.15)
                    new = [
                        e
                        for e, t in c2.entities.items()
                        if t == f"minecraft:{mob}" and e not in before
                    ]
                    if new:
                        break
                if not new:
                    anger[key] = "no entity seen"
                    continue
                mob_id = new[-1]
                landed = False
                for _ in range(4):
                    c2.send("attack", g.var(mob_id))
                    harness.sync(wait=0.3)
                    if mob_id in c2.damaged:
                        landed = True
                        break
                if how == "blink":
                    harness.sync("tp Op3 6.5 -60 40.5", "gamemode creative Op2")
                    harness.ticks(10)
                    harness.sync(
                        "gamemode survival Op2",
                        f"tp @e[type={mob}] 3.5 -60 2.5",
                        "tp Op2 2.5 -60 2.5",
                        "effect give Op2 instant_health 1 10",
                    )
                    harness.sync(wait=0.3)
                    c2.health.clear()
                    harness.ticks(80)
                    ah = min(c2.health) if c2.health else 20.0
                    alive = harness.chat(c4, f"execute if entity @e[type={mob}]")
                    anger[key] = {
                        "attack_landed": landed,
                        "bystander_hurt": False,
                        "angerer_hurt_later": ah < 19.5,
                        "mob_alive": "pass" in flat(alive),
                    }
                else:
                    harness.sync(
                        {
                            "creative": "gamemode creative Op2",
                            "spectator": "gamemode spectator Op2",
                            "dead": "kill Op2",
                        }[how]
                    )
                    for client in harness.clients:
                        client.health.clear()
                    harness.ticks(100)
                    bh = min(c3.health) if c3.health else 20.0
                    if how == "dead":
                        c2.send("client_command", g.var(0))
                        harness.sync(wait=0.5)
                    harness.sync(
                        "tp Op3 6.5 -60 40.5",
                        "gamemode survival Op2",
                        f"tp @e[type={mob}] 3.5 -60 2.5",
                        "tp Op2 2.5 -60 2.5",
                        "effect give Op2 instant_health 1 10",
                        # Dying took the last lot. Without it a golem can kill in one
                        # hit, before anyone is counting.
                        "effect give Op2 resistance 60 2 true",
                    )
                    harness.sync(wait=0.3)
                    c2.health.clear()
                    harness.ticks(80)
                    ah = min(c2.health) if c2.health else 20.0
                    alive = harness.chat(c4, f"execute if entity @e[type={mob}]")
                    anger[key] = {
                        "attack_landed": landed,
                        "bystander_hurt": bh < 19.5,
                        "angerer_hurt_later": ah < 19.5,
                        "mob_alive": "pass" in flat(alive),
                    }
                out_path.write_text(json.dumps(result, indent=1, sort_keys=True))


def record_pack_alerts(harness, out_path):
    _c0, _c1, c2, _c3, c4 = harness.clients
    names = ["Op2", "Op3", "Op4"]
    uuids = {g.offline_uuid(n): n for n in names}

    def holder(text):
        match = re.search(
            r"\[I;\s*(-?\d+),\s*(-?\d+),\s*(-?\d+),\s*(-?\d+)\]", text
        )
        if not match:
            return None
        raw = b"".join(struct.pack(">i", int(x)) for x in match.groups())
        return {"Op2": "A", "Op3": "B"}.get(
            uuids.get(str(uuid.UUID(bytes=raw))), "other"
        )

    def ask(cmds):
        replies = []
        for cmd in cmds:
            replies.append(flat(harness.chat(c4, cmd, wait=0.05)))
        return replies

    harness.sync(
        "gamerule spawn_mobs false",
        "gamerule advance_weather false",
        "weather clear",
        "gamerule advance_time false",
        "time set 18000",
        "difficulty normal",
        "kill @e[type=!player]",
        "gamerule universal_anger false",
        "gamemode spectator Op4",
        "tp Op4 2.5 -50 -14.5",
    )
    harness.sync(wait=2.0)

    steps_count = int(os.getenv("K", "6"))
    reps = int(os.getenv("PACK_REPS", "8"))
    mobs = os.getenv("PACK_MOBS", "wolf,zombified_piglin,bee").split(",")
    orders = os.getenv("PACK_ORDERS", "victim_first,mate_first").split(",")
    rows = []
    try:
        for mob in mobs:
            y = "-59.5" if mob == "bee" else "-60"
            for order in orders:
                mate_first = order == "mate_first"
                for rep in range(reps):
                    harness.sync(
                        "tick unfreeze",
                        "kill @e[type=!player]",
                        "gamemode survival Op2",
                        "gamemode survival Op3",
                        "effect clear Op2",
                        "effect clear Op3",
                        "tp Op2 2.5 -60 2.5 -90 0",
                        "tp Op3 6.5 -60 2.5",
                        "effect give Op2 instant_health 1 10",
                        "effect give Op3 instant_health 1 10",
                        "effect give Op2 resistance 60 4 true",
                        "effect give Op3 resistance 60 4 true",
                    )
                    before = set(c2.entities)
                    c1 = f'summon {mob} 3.5 {y} 2.5 {{PersistenceRequired:1b,Tags:["m1"]}}'
                    cm = f'summon {mob} 3.5 {y} 5.5 {{PersistenceRequired:1b,Tags:["m2"]}}'
                    harness.sync(*([cm, c1] if mate_first else [c1, cm]))
                    new = []
                    for _ in range(30):
                        harness.sync(wait=0.1)
                        new = sorted(
                            e
                            for e, t in c2.entities.items()
                            if t == f"minecraft:{mob}" and e not in before
                        )
                        if len(new) >= 2:
                            break
                    if len(new) < 2:
                        rows.append(
                            {
                                "mob": mob,
                                "order": order,
                                "mate_first": mate_first,
                                "rep": rep,
                                "error": "no entity",
                            }
                        )
                        continue
                    mob_id = new[1] if mate_first else new[0]
                    harness.sync(wait=0.4)
                    harness.sync("tick freeze")
                    harness.sync(wait=0.2)
                    h0 = ask(["data get entity @e[tag=m1,limit=1] Health"])[0]
                    c2.send("attack", g.var(mob_id))
                    harness.sync(wait=0.2)
                    h1 = ask(["data get entity @e[tag=m1,limit=1] Health"])[0]
                    steps = []
                    for tick in range(steps_count + 1):
                        if tick:
                            harness.sync("tick step 1")
                            time.sleep(0.12)
                            harness.sync()
                        queries = []
                        for tag in ("m1", "m2"):
                            queries += [
                                f"data get entity @e[tag={tag},limit=1] angry_at",
                                f"execute as @e[tag={tag},limit=1] on target run data get entity @s UUID",
                            ]
                            if mob == "bee":
                                queries.append(
                                    f"data get entity @e[tag={tag},limit=1] HasStung"
                                )
                        replies = ask(queries)
                        step = {}
                        idx = 0
                        for tag in ("m1", "m2"):
                            anger_val = holder(replies[idx]) or (
                                "calm"
                                if "found" in replies[idx] or replies[idx] == ""
                                else "unbound"
                            )
                            entry = {
                                "anger": anger_val,
                                "target": holder(replies[idx + 1]),
                            }
                            idx += 2
                            if mob == "bee":
                                entry["stung"] = "1b" in replies[idx]
                                idx += 1
                            step[tag] = entry
                        steps.append(step)
                    rows.append(
                        {
                            "mob": mob,
                            "order": order,
                            "mate_first": mate_first,
                            "rep": rep,
                            "ua": "false",
                            "pack": True,
                            "landed": h0 != h1,
                            "steps": steps,
                        }
                    )
                    out_path.write_text(json.dumps(rows))
    finally:
        try:
            harness.sync("tick unfreeze")
        except Exception:
            pass
        out_path.write_text(json.dumps(rows))


def main():
    if len(sys.argv) != 2:
        sys.exit(f"usage: {sys.argv[0]} <out-dir>")
    out_dir = Path(sys.argv[1]).resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    mode = os.getenv("MODE", "both")
    with tempfile.TemporaryDirectory(prefix="glowberry-anger-") as tmp:
        harness = Harness(Path(tmp) / "server", ["Op0", "Op1", "Op2", "Op3", "Op4"])
        try:
            if mode in ("both", "matrix"):
                record_matrix(harness, out_dir / "universal-anger.json")
            if mode in ("both", "pack"):
                record_pack_alerts(harness, out_dir / "pack-alerts.json")
        finally:
            harness.stop()


if __name__ == "__main__":
    main()
