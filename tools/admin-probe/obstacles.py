"""Place blocks into a second player and check the correction or placement."""
import io
import json
import os
from pathlib import Path
import struct
import sys
import tempfile

from modes import Client, number, run, var


def obstacles(alice, sync):
    bob = Client(alice.port, [], "Bob")
    sync("op Bob", "gamemode survival Alice", "gamemode survival Bob",
         "tp Alice -1.5 -60 0.5", "tp Bob 1.5 -60 0.5", "setblock 1 -61 0 stone")
    events = [[], []]

    def watch(rows):
        def observe(name, body):
            buf = io.BytesIO(body)
            if name == "block_update":
                rows.append(["block", *struct.unpack(">Q", buf.read(8)), number(buf)])
            if name == "sound":
                rows.append(["sound", number(buf), number(buf), *struct.unpack(">iii", buf.read(12))])
        return observe

    alice.observe, bob.observe = map(watch, events)
    for seq, item in enumerate(("oak_slab", "oak_stairs", "torch", "rail", "scaffolding", "oak_fence_gate"), 1):
        sync("setblock 1 -60 0 air", f"item replace entity Alice weapon.mainhand with {item} 2")
        sync()
        bob.barrier()
        for rows in events:
            rows.clear()
        pos = struct.pack(">Q", (1 << 38) | (-61 & 4095))
        alice.send("use_item_on", bytes(1) + pos + var(1) + struct.pack(">fff", .5, 1, .5)
                   + bytes(2) + var(seq))
        alice.until("block_changed_ack", var(seq))
        sync()
        bob.barrier()
        alice.matched = False
        sync("execute if items entity Alice weapon.mainhand *[count=1] run say matched")
        alice.trace.append([item, alice.matched, *map(list, events)])
    bob.close()


if __name__ == "__main__":
    replay = os.getenv("GLOWBERRY_OBSTACLE_TRACE")
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp) if replay else Path(sys.argv[1]).resolve()
        folder.mkdir(exist_ok=True)
        binary = str(Path(sys.argv[1]).resolve()) if replay else None
        actual = run(folder / "world", True, binary, obstacles)
        print(json.dumps(actual))
        if replay:
            expected = json.loads((Path(replay) / "obstacles.json").read_text())
            assert actual == expected, expected
        else:
            (folder / "obstacles.json").write_text(json.dumps(actual) + "\n")
