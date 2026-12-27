"""A shared chest, then a named weapon in both players' death messages."""
import io
import json
import os
from pathlib import Path
import struct
import sys
import tempfile

from modes import Client, number, run, var


class View:
    def __init__(self, client):
        self.menu = 0
        self.slots = []
        self.cursor = 0
        self.messages = []
        client.observe = self.observe

    def observe(self, name, body):
        buf = io.BytesIO(body)

        def count():
            size = number(buf)
            if size:
                number(buf)
                assert number(buf) == number(buf) == 0
            return size

        if name == "open_screen":
            self.menu = number(buf)
        elif name == "container_set_content" and number(buf) == self.menu:
            number(buf)
            self.slots = [count() for _ in range(number(buf))]
            self.cursor = count()
        elif name == "set_cursor_item":
            self.cursor = count()
        elif name == "container_set_slot" and number(buf) == self.menu:
            number(buf)
            slot = struct.unpack(">h", buf.read(2))[0]
            self.slots[slot] = count()
        elif name in ("system_chat", "player_combat_kill") and b"death.attack.player.item" in body:
            self.messages.append([name, b"show_item" in body, b"minecraft:iron_sword" in body,
                                  body.count(b"Needle")])


def shared(alice, sync):
    bob = Client(alice.port, [], "Bob")
    sync("op Bob", "gamemode creative Alice", "gamemode survival Bob",
         "tp Alice 0.5 -60 0.5", "tp Bob 3.5 -60 0.5", "setblock 1 -60 0 chest")
    views = []
    for client in (alice, bob):
        client.barrier()
        view = View(client)
        views.append(view)
        client.send("use_item_on", bytes(1) + struct.pack(">QBfffBB", (1 << 38) | 4036,
                                                        1, .5, 1, .5, 0, 0) + var(1))
        client.until("block_changed_ack", var(1))
        assert view.menu

    for amounts in ((5, 0, 0), (20, 60, 62), (32, 64, 64), (1, 1, 1)):
        sync(*(f"item replace block 1 -60 0 container.{slot} with " + (f"stone {n}" if n else "air")
               for slot, n in enumerate(amounts)))
        for slot, button, mode in ((0, 0, 0), (-999, 8, 5), (1, 9, 5), (2, 9, 5),
                                   (-999, 10, 5), (-999, 0, 0)):
            alice.send("container_click", var(views[0].menu) + var(0) + struct.pack(">hb", slot, button)
                       + var(mode) + bytes(2))
            alice.barrier()
            if button == 10:
                sync()
                bob.barrier()
                alice.trace.append([list(amounts), *[[v.cursor, v.slots[:3]] for v in views]])
    for client, view in zip((alice, bob), views):
        client.send("container_close", var(view.menu))
        client.barrier()
    sync("gamemode survival Alice", "item replace entity Bob weapon.mainhand with iron_sword[custom_name='Needle']")
    sync("damage Alice 500 player_attack by Bob")
    bob.barrier()
    assert all(v.messages for v in views)
    alice.trace.append([v.messages for v in views])
    bob.close()


if __name__ == "__main__":
    replay = os.getenv("GLOWBERRY_SHARED_TRACE")
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp) if replay else Path(sys.argv[1]).resolve()
        folder.mkdir(exist_ok=True)
        binary = str(Path(sys.argv[1]).resolve()) if replay else None
        actual = run(folder / "world", True, binary, shared)
        print(json.dumps(actual))
        if replay:
            expected = json.loads((Path(replay) / "shared.json").read_text())
            assert actual == expected, expected
        else:
            (folder / "shared.json").write_text(json.dumps(actual) + "\n")
