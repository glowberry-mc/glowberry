"""Who hears an item start, stop or launch, and on which volume slider."""
import io
import json
import os
from pathlib import Path
import struct
import sys
import tempfile

from modes import Client, number, run, var


def using(alice, sync):
    bob = Client(alice.port, [], "Bob")
    sync("op Bob", "gamemode survival @a", "tp Alice 0.5 -60 0.5", "tp Bob 3.5 -60 0.5")
    heard = [[], []]

    def watch(rows):
        def observe(name, body):
            buf = io.BytesIO(body)
            if name == "sound":
                sound, source = number(buf), number(buf)
                if struct.unpack(">iii", buf.read(12)) == (4, -480, 4):
                    rows.append([sound, source, *struct.unpack(">f", buf.read(4))])
            elif name == "cooldown":
                rows.append([buf.read(number(buf)).decode(), number(buf)])
        return observe

    alice.observe, bob.observe = map(watch, heard)
    items = ("spyglass", "spyglass", "spyglass", "snowball", "egg", "experience_bottle",
             "splash_potion", "lingering_potion", "wind_charge", "ender_pearl")
    for seq, item in enumerate(items, 1):
        alice.send("set_carried_item", bytes(2))
        alice.barrier()
        sync("clear Alice", f"item replace entity Alice weapon.mainhand with {item}")
        bob.barrier()
        for rows in heard:
            rows.clear()
        alice.send("use_item", var(0) + var(seq) + struct.pack(">ff", 0., -90.))
        alice.until("block_changed_ack", var(seq))
        if seq == 1:
            alice.send("set_carried_item", bytes([0, 1]))
        elif seq in (2, 3):
            alice.send("player_action", bytes([8 if seq == 2 else 6]) + bytes(10))
        alice.barrier()
        sync()
        bob.barrier()
        alice.trace.append([item, *map(list, heard)])
        sync("kill @e[type=!player]")
    bob.close()


if __name__ == "__main__":
    replay = os.getenv("GLOWBERRY_USING_TRACE")
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp) if replay else Path(sys.argv[1]).resolve()
        folder.mkdir(exist_ok=True)
        binary = str(Path(sys.argv[1]).resolve()) if replay else None
        actual = run(folder / "world", True, binary, using)
        print(json.dumps(actual))
        if replay:
            expected = json.loads((Path(replay) / "using.json").read_text())
            assert actual == expected, expected
        else:
            (folder / "using.json").write_text(json.dumps(actual) + "\n")
