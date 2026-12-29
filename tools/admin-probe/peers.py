"""Compare what players see of a friend, including a late arrival."""
import io
import json
import os
from pathlib import Path
import struct
import sys
import tempfile
import time

from tick_end import Client, data, number, run, var

registries = json.loads((data / "reports/registries.json").read_text())
speed = registries["minecraft:attribute"]["entries"]["minecraft:movement_speed"]["protocol_id"]
equip = registries["minecraft:sound_event"]["entries"]["minecraft:item.armor.equip_generic"]["protocol_id"] + 1


class Viewer(Client):
    alice = None

    def __init__(self, port, name):
        self.events = []
        self.hands = 0
        self.health = None
        super().__init__(port, name)

    def _read_packet(self, auto_accept_tp=True):
        name, body = super()._read_packet(auto_accept_tp)
        if name == "login":
            self.entity = int.from_bytes(body[:4], "big")
        elif name == "set_health":
            self.health, = struct.unpack(">f", body[:4])
        elif name == "sound":
            buf = io.BytesIO(body)
            if number(buf) == equip:
                self.events.append(["equip", buf.read()[:-8].hex()])  # Omit the random seed.
        elif self.phase == "play" and name in ("add_entity", "set_entity_data", "entity_event",
                                                "set_equipment", "update_attributes",
                                                "rotate_head", "swing_animation"):
            buf = io.BytesIO(body)
            target = int.from_bytes(buf.read(4), "big") if name == "entity_event" else number(buf)
            if target == Viewer.alice:
                self.record(name, buf)
        return name, body

    def record(self, name, buf):
        if name == "add_entity":
            self.events.append("spawn")
        elif name == "set_entity_data":
            # Vanilla can batch health with the last tick of instant health.
            while (slot := buf.read(1)[0]) != 255:
                kind = number(buf)
                if kind == 3:
                    value, = struct.unpack(">f", buf.read(4))
                    if slot == 9:
                        self.events.append(["health", value])
                elif kind == 17:
                    for _ in range(number(buf)):
                        number(buf)
                        buf.read(4)  # Coloured effect particle.
                elif kind == 0:
                    value = buf.read(1)[0]
                    if slot == 8 and self.hands != value:
                        self.hands = value
                        self.events.append(["hands", value])
                elif kind in (1, 8, 19, 20, 42):
                    number(buf)
                else:
                    raise ValueError((slot, kind))
        elif name == "update_attributes":
            for _ in range(number(buf)):
                attribute = number(buf)
                base = buf.read(8)
                modifiers = []
                for _ in range(number(buf)):
                    key = buf.read(number(buf)).decode()
                    modifiers.append([key, buf.read(9).hex()])
                if attribute == speed:
                    self.events.append(["speed", base.hex(), sorted(modifiers)])
        else:
            self.events.append([name, buf.read().hex()])


def visit(connect, sync):
    alice = connect()
    Viewer.alice = alice.entity
    sync(alice, "op Alice", "gamerule spawn_mobs false", "gamerule keep_inventory true",
         "gamerule natural_health_regeneration false", "tp Alice 0.5 -60 0.5 0 0")
    bob = connect("Bob")
    while "spawn" not in bob.events:
        bob.until("add_entity")
    viewers = [alice, bob]
    trace = []

    def marker(*commands):
        sync(alice, *commands)
        for viewer in viewers[1:]:
            viewer.until("disguised_chat", b"ready")

    def step(label, *commands, health=None, observed=None):
        marker(*commands)
        # Console replies can precede the tick that publishes the new vitals.
        if health is not None and alice.health != health:
            alice.until("set_health")
        marker()
        marker()
        # Console replies can all arrive before the next tracking pass.
        # Keep draining every client until both observers see this action.
        if observed is not None:
            deadline = time.monotonic() + alice.socket.gettimeout()
            while any(observed not in v.events for v in viewers[1:]):
                if time.monotonic() >= deadline:
                    raise TimeoutError((label, observed, [v.events for v in viewers]))
                marker()
        trace.append([label, *[v.events.copy() for v in viewers]])
        for viewer in viewers:
            viewer.events.clear()

    step("settle")
    trace.clear()
    for action in (1, 2):
        alice.send("player_command", var(alice.entity) + bytes([action, 0]))
        alice.barrier()
        step("sprint" if action == 1 else "stop")
    alice.send("punch")
    alice.barrier()
    step("punch")
    step("hurt", "damage Alice 6", health=14)
    step("speed", "effect give Alice speed 60 1 true")
    carol = connect("Carol")
    while "spawn" not in carol.events:
        carol.until("add_entity")
    viewers.append(carol)
    step("late arrival")
    step("clear", "effect clear Alice")
    step("equip", "item replace entity Alice weapon.mainhand with diamond_sword",
         "item replace entity Alice weapon.offhand with shield")
    for label in ("swap", "swap back"):
        alice.send("player_action", bytes([8]) + bytes(10))
        alice.barrier()
        step(label, observed=["entity_event", "37"])
    alice.send_rot(-10, 20)
    alice.barrier()
    step("turn", observed=["rotate_head", "f8"])
    alice.send("use_item", bytes([1, 1]) + struct.pack(">ff", 60, 0))
    alice.until("block_changed_ack", var(1))
    step("raise shield", observed=["rotate_head", "2a"])
    alice.send("player_action", bytes([6]) + bytes(10))
    alice.barrier()
    step("lower shield")
    step("heal", "effect give Alice instant_health 1 1", health=20)
    step("death", "kill Alice", health=0)
    for viewer in viewers:
        viewer.close()
    return trace


if __name__ == "__main__":
    replay = os.getenv("GLOWBERRY_PEER_TRACE")
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp) if replay else Path(sys.argv[1]).resolve()
        server = str(Path(sys.argv[1]).resolve()) if replay else None
        folder.mkdir(exist_ok=True)
        trace = run(folder / "visit", server, visit, Viewer)
        print(json.dumps(trace, indent=2))
        if replay:
            expected = json.loads((Path(replay) / "peers.json").read_text())
            if trace != expected:
                raise AssertionError(expected)
        else:
            (folder / "peers.json").write_text(json.dumps(trace) + "\n")
