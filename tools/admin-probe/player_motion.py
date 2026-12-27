"""Record each step as seen by a second client on a flat world."""
import io
import json
from pathlib import Path
import socket
import struct
import sys

from input_order import frame
from tick_end import Client, number, packets, run


class Observer(Client):
    actor = None

    def __init__(self, port, name):
        self.name = name
        self.steps = []
        super().__init__(port, name)
        self.socket.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)

    def _read_packet(self, auto_accept_tp=True):
        name, body = super()._read_packet(auto_accept_tp)
        if name == "login" and self.name == "Alice":
            Observer.actor = int.from_bytes(body[:4], "big")
        if self.name == "Bob" and name in (
            "move_entity_pos", "move_entity_pos_rot", "move_entity_rot",
            "entity_position_sync", "rotate_head", "set_entity_motion",
        ):
            stream = io.BytesIO(body)
            if number(stream) == Observer.actor:
                kind = packets["play"]["clientbound"]["minecraft:" + name]["protocol_id"]
                self.steps.append([kind, list(stream.read())])
        return name, body


def walk(connect, sync):
    actor = connect()
    sync(actor, "tick rate 5", "gamerule spawn_mobs false", "tp Alice 0.5 -60 0.5 0 0")
    viewer = connect("Bob")

    def tick(*commands):
        sync(actor, *commands)
        viewer.until("disguised_chat", b"ready")
        steps, viewer.steps = viewer.steps, []
        return steps

    tick("tp Bob 3 -60 3")
    for _ in range(10):
        tick()
    # The grounded correction gives the replay a known sampling phase.
    tick("tp Alice 0.5 -60 0.5 0 0")
    full = packets["play"]["clientbound"]["minecraft:entity_position_sync"]["protocol_id"]
    for _ in range(12):
        if any(kind == full and body[-1] for kind, body in tick()):
            break
    else:
        raise RuntimeError("no grounded correction")

    rows = []
    heights = [.42, .7532, 1.0013, 1.166, 1.249, 1.252, 1.177, 1.024, .796, .495, .12, 0.]
    for i in range(80):
        height = 0.
        # Two equal launches, since repeats can be left out.
        for start in (40, 60):
            if start <= i < start + 12:
                height = heights[i - start]
        pos = [.5 + .21585 * (40 - abs(39 - i)), -60 + height, .5]
        rot = [11 * (i - 19), 2 * (i - 19)] if 12 <= i < 28 else [0, 0]
        body = struct.pack(">dddff?", *pos, *rot, not height)
        actor.socket.sendall(frame("move_player_pos_rot", body) + frame("client_tick_end"))
        rows.append([pos, rot, not height, tick()])
    actor.close()
    viewer.close()
    return rows


if __name__ == "__main__":
    folder = Path(sys.argv[1]).resolve()
    folder.mkdir(exist_ok=True)
    rows = run(folder / "visit", None, walk, Observer)
    path = folder / "motion.json"
    path.write_text(json.dumps(rows) + "\n")
    print(path)
