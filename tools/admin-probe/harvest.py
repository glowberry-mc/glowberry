"""Record item spawns and immediate pickups for both clients."""
import io
import json
import os
from pathlib import Path
import struct
import sys
import tempfile

from modes import Client, number, run, var, data

ITEM = json.loads((data / "reports/registries.json").read_text())["minecraft:entity_type"]["entries"]["minecraft:item"]["protocol_id"]


def harvest(alice, sync):
    bob = Client(alice.port, [], "Bob")
    sync("op Bob", "gamemode survival Alice", "tp Alice -2.5 -60 0.5", "tp Bob 4.5 -60 0.5",
         "gamerule random_tick_speed 0", "gamerule advance_weather false")
    events = [[], []]

    def watch(rows):
        def observe(name, body):
            buf = io.BytesIO(body)
            if name == "add_entity":
                number(buf)
                buf.read(16)
                kind = number(buf)
                if kind == ITEM:
                    rows.append([*struct.unpack(">ddd", buf.read(24)), buf.read().hex()])
            elif name == "take_item_entity":
                number(buf)
                rows.append(["pickup", number(buf) == int.from_bytes(alice.login_id), number(buf)])
        return observe

    alice.observe, bob.observe = map(watch, events)
    seq = 0
    for block, tool, count in (
        ("pumpkin", "shears", 32),
        ("beehive[honey_level=5]", "shears", 3),
        ("cave_vines[berries=true]", "shears", 3),
        ("sweet_berry_bush[age=3]", "shears", 3),
        ("rooted_dirt", "wooden_hoe", 3),
    ):
        sync("setblock 1 -59 0 " + ("stone" if block.startswith("cave") else "air"))
        for face, (dx, dz) in enumerate(((0, -1), (0, 1), (-1, 0), (1, 0)), 2):
            for trial in range(count + 1):
                seq += 1
                near = trial == count
                x, z = (1.5 + dx, 0.5 + dz) if near else (-2.5, 0.5)
                sync("kill @e[type=item]", "clear Alice", f"tp Alice {x} -60 {z}",
                     f"setblock 1 -60 0 {block}", f"item replace entity Alice weapon.mainhand with {tool}")
                alice.barrier()
                bob.barrier()
                for rows in events:
                    rows.clear()
                pos = struct.pack(">Q", (1 << 38) | (-60 & 4095))
                alice.send("use_item_on", bytes(1) + pos + var(face) +
                           struct.pack(">fff", .5 + dx / 2, .5, .5 + dz / 2) + bytes(2) + var(seq))
                alice.until("block_changed_ack", var(seq))
                sync()
                bob.barrier()
                alice.trace.append([block, face, near, *map(list, events)])
    bob.close()


def check(trace):
    for block, face, near, actor, viewer in trace:
        if actor != viewer or not actor:
            raise AssertionError((block, face, actor, viewer))
        dx, dz = ((0, -1), (0, 1), (-1, 0), (1, 0))[face - 2]
        for row in actor:
            if row[0] == "pickup":
                continue
            x, y, z, raw = row
            # Compact velocity splits its low 16 bits from a big endian word.
            wire = bytes.fromhex(raw)
            bits = int.from_bytes(wire[:2], "little") | int.from_bytes(wire[2:6], "big") << 16
            assert bits & 7 == 1
            velocity = [((bits >> shift) & 32767) - 16383 for shift in (3, 18, 33)]
            vx, vy, vz = velocity
            if block == "pumpkin":
                assert [x, y, z] == [1.5 + .65 * dx, -59.9, .5 + .65 * dz]
                assert vy == round(.05 * 16383)
                for v, direction in ((vx, dx), (vz, dz)):
                    low = .05 * direction
                    assert round(low * 16383) <= v <= round((low + .02) * 16383)
            elif block == "rooted_dirt":
                assert (x if dx else z) == (1.5 if dx else .5) + .625 * (dx or dz)
                assert (vx if dx else vz) == round((dx or dz) * .1 * 16383)
                assert 0 <= vy <= round(.1 * 16383)
            else:
                assert vy == round(.2 * 16383)
        pickups = [row for row in actor if row[0] == "pickup"]
        assert pickups == ([["pickup", True, 4]] if near and block == "pumpkin" else [])


if __name__ == "__main__":
    replay = os.getenv("GLOWBERRY_HARVEST_TRACE")
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp) if replay else Path(sys.argv[1]).resolve()
        folder.mkdir(exist_ok=True)
        binary = str(Path(sys.argv[1]).resolve()) if replay else None
        actual = run(folder / "world", True, binary, harvest)
        rows = [row for row in actual if len(row) == 5]
        check(rows)
        if replay:
            expected = json.loads((Path(replay) / "harvest.json").read_text())
            reference = [row for row in expected if len(row) == 5]
            check(reference)
            assert [r[:3] for r in rows] == [r[:3] for r in reference]
        else:
            (folder / "harvest.json").write_text(json.dumps(actual) + "\n")
        print(len(rows), "harvest clicks")
