"""Compare shift clicks and the distance at which an open menu closes."""
import io
import json
import os
from pathlib import Path
import struct
import sys
import tempfile

from modes import data, number, run, var


horse_id = json.loads((data / "reports/registries.json").read_text())[
    "minecraft:entity_type"]["entries"]["minecraft:horse"]["protocol_id"]


def plot(client, sync):
    menu = 0
    horse = None
    contents = None

    def observe(name, body):
        nonlocal menu, contents, horse
        buf = io.BytesIO(body)
        if name == "add_entity":
            entity = number(buf)
            buf.read(16)
            if number(buf) == horse_id:
                horse = entity
        elif name in ("open_screen", "mount_screen_open"):
            menu = number(buf)
        elif name == "container_close":
            menu = 0
        elif name == "container_set_content" and number(buf) == menu:
            number(buf)
            contents = buf.read().hex()

    client.observe = observe
    sync("gamemode survival Alice", "tp Alice 0.5 -60 0.5")

    def open_menu(block, items=()):
        nonlocal menu
        if menu:
            client.send("container_close", var(menu))
            client.barrier()
            menu = 0
        place = ("summon horse 1.5 -60 0.5 {Tame:1b,NoAI:1b}" if block == "horse"
                 else f"setblock 1 -60 0 {block}")
        sync("tp Alice 0.5 -60 0.5", "clear Alice", "setblock 1 -60 0 air", place,
             *(f"item replace entity Alice inventory.{i} with {item}"
               for i, item in enumerate(items)))
        client.barrier()
        if block == "horse":
            sync()
            client.barrier()
            assert horse is not None
            client.send("interact", var(horse) + bytes([0, 0, 1]))
            sync()
        else:
            client.send("use_item_on", bytes(1) + struct.pack(
                ">QBfffBB", (1 << 38) | 4036, 1, .5, 1, .5, 0, 0) + var(1))
            client.until("block_changed_ack", var(1))
        client.barrier()
        assert menu, block

    for block, reach, x, y in [
        ("chest", 4.5, 10.47, -60),
        ("chest", 4.5, 10.48, -60),
        ("chest", 4.5, 1.5, -52.13),
        ("chest", 4.5, 1.5, -52.11),
        ("crafting_table", 2, 8, -60),
        ("furnace", 8, 13, -60),
    ]:
        sync(f"attribute Alice minecraft:block_interaction_range base set {reach}")
        open_menu(block)
        sync(f"tp Alice {x} {y} 0.5")
        sync()
        sync()
        client.barrier()
        client.trace.append([block, reach, x, y, bool(menu)])
    sync("attribute Alice minecraft:block_interaction_range base set 4.5")

    for block, start, items in [
        ("anvil", 3, ["iron_sword", "iron_ingot 5", "dirt 8", "iron_ingot 64"]),
        ("loom", 4, ["white_banner", "red_banner", "black_dye", "red_dye", "dirt"]),
        ("stonecutter", 2, ["stone 27", "stone 62", "andesite 8", "dirt"]),
        ("cartography_table", 3, ["paper 3", "map 4", "glass_pane 3", "dirt"]),
        ("beacon", 1, ["iron_ingot 4", "diamond", "dirt"]),
        ("brewing_stand", 5, ["glass_bottle 5", "glass_bottle 3"]),
        ("horse", 2, ["saddle", "iron_horse_armor", "stick 12", "saddle"]),
    ]:
        open_menu(block, items)
        slots = list(range(start, start + len(items)))
        if block == "horse":
            slots.append(start + 27)
        for slot in [*slots, 0]:
            # A stale state asks for every slot and the cursor after this click.
            contents = None
            client.send("container_click", var(menu) + var(31000)
                        + struct.pack(">hb", slot, 0) + var(1) + bytes(2))
            client.until("container_set_content")
            assert contents
            client.trace.append([block, slot, contents])


if __name__ == "__main__":
    replay = os.getenv("GLOWBERRY_MENU_ROUTES")
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp) if replay else Path(sys.argv[1]).resolve()
        folder.mkdir(exist_ok=True)
        binary = str(Path(sys.argv[1]).resolve()) if replay else None
        actual = run(folder / "world", True, binary, plot)
        print(json.dumps(actual))
        if replay:
            expected = json.loads((Path(replay) / "routes.json").read_text())
            assert actual == expected, expected
        else:
            (folder / "routes.json").write_text(json.dumps(actual) + "\n")
