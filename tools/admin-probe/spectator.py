"""Compare camera and teleport packets from two offline players."""
from modes import Client, run, number, var
import io
import json
import os
from pathlib import Path
import struct
import sys
import tempfile
import time


def cameras(client, sync):
    trace = client.trace
    ids = {}
    events = []
    menus = []

    def observe(name, body):
        buf = io.BytesIO(body)
        if name == "add_entity":
            entity = number(buf)
            ids[entity] = buf.read(16)
        if name == "system_chat" and b"container.spectatorCantOpen" in body:
            events.append("loot refused")
        if name == "open_screen":
            menus.append(number(buf))
        if name == "set_camera":
            events.append("self" if number(buf) == int.from_bytes(client.login_id, "big") else "target")
        if name == "player_position":
            number(buf)
            events.append(list(struct.unpack(">ddd", buf.read(24))))

    client.observe = observe
    sync("tp Alice 0 -60 0", "gamemode survival Alice")
    bob = Client(client.port, [], "Bob")
    sync("tp Bob 2 -60 0", "effect give Bob resistance infinite 5 true")
    alice = int.from_bytes(client.login_id, "big")
    visible = False

    def watch(name, body):
        nonlocal visible
        buf = io.BytesIO(body)
        if name == "remove_entities" and alice in [number(buf) for _ in range(number(buf))]:
            visible = False
        elif name == "add_entity" and number(buf) == alice:
            visible = True

    bob.observe = watch
    bob.barrier()
    bob.send("player_loaded")
    bob_id = int.from_bytes(bob.login_id, "big")
    while bob_id not in ids:
        client.until("add_entity")
    bob_uuid = ids[bob_id]
    events.clear()

    def record(label, *commands):
        client.barrier()
        sync(*commands)
        time.sleep(.2)
        client.barrier()
        trace.append([label, *events])
        events.clear()

    def aim():
        client.send("spectator_action", var(bob_id + 1))

    sync("item replace entity Alice hotbar.0 with dirt")
    for slot in (36, 1):
        client.send("container_click", var(0) + var(0) + struct.pack(">h", slot) + bytes(4))
        client.barrier()
    client.matched = False
    sync("execute if items entity Alice hotbar.* dirt run say matched")
    trace.append(["before switch", client.matched])
    aim()
    client.send("teleport_to_entity", bob_uuid)
    record("survival")
    record("mode", "gamemode spectator Alice")
    client.matched = False
    sync("execute if items entity Alice inventory.* dirt run say matched",
         "execute if items entity Alice hotbar.* dirt run say matched")
    trace.append(["returned grid", client.matched])
    bob.barrier()
    trace.append(["visible", visible])
    pos = struct.pack(">Q", (1 << 38) | (-60 & 4095))
    hit = bytes(1) + pos + bytes([1]) + struct.pack(">fff", .5, 1, .5) + bytes(2)
    for seq, block in enumerate(["chest", "barrel", "furnace", "crafting_table", "anvil",
            "hopper", "brewing_stand", "crafter", "beacon", "lectern[has_book=true]{Book:{id:'minecraft:writable_book',count:1}}",
            'chest{LootTable:"minecraft:chests/simple_dungeon"}'], 1):
        sync("setblock 1 -60 0 air", f"setblock 1 -60 0 {block}")
        time.sleep(.3)
        menus.clear()
        client.send("use_item_on", hit + var(seq))
        client.until("block_changed_ack", var(seq))
        time.sleep(.5)
        client.barrier()
        trace.append([block, bool(menus)])
        for menu in menus:
            client.send("container_close", var(menu))

    sync("setblock 1 -60 0 stone", "item replace entity Alice inventory.0 with stone")
    client.send("pick_item_from_block", pos + bytes(1))
    client.barrier()
    client.matched = False
    sync("execute if items entity Alice weapon.mainhand stone run say matched")
    trace.append(["pick", client.matched])
    sync("setblock 1 -60 0 air")
    for kind in ("chest_minecart", "hopper_minecart", "oak_chest_boat", "cow", "loot"):
        before = set(ids)
        if kind == "loot":
            sync('summon chest_minecart 1.5 -60 0.5 {Tags:[case],LootTable:"minecraft:chests/simple_dungeon"}')
        else:
            sync(f"summon {kind} 1.5 -60 0.5 {{NoAI:1b,Tags:[case]}}")
        while not ids.keys() - before:
            client.until("add_entity")
        entity = max(ids.keys() - before)
        menus.clear()
        events.clear()
        client.send("interact", var(entity) + bytes(3))
        time.sleep(.4)
        client.barrier()
        trace.append([kind, bool(menus), *events])
        events.clear()
        for menu in menus:
            client.send("container_close", var(menu))
        sync("kill @e[tag=case]", "kill @e[type=item]")
    sync("summon marker 2 -60 0 {Tags:[hidden]}")
    record("marker", "spectate @e[tag=hidden,limit=1] Alice")
    sync("summon pig 1.5 -60 0.5 {NoAI:1b,Tags:[camera]}")
    record("mob", "spectate @e[tag=camera,limit=1] Alice")
    record("switch", "spectate Bob Alice")
    record("back to pig", "spectate @e[tag=camera,limit=1] Alice")
    record("kill", "kill @e[tag=camera]")
    record("reset", "tp Alice 0 -60 0")
    client.send("attack", var(bob_id))
    record("attack")
    aim()
    record("attach")
    record("follow", "tp Bob 3 -60 0")
    client.send("player_input", bytes([32]))
    record("shift")
    client.send("player_input", bytes([0]))
    client.send("spectator_action", var(0))
    record("release")
    record("command", "spectate Bob Alice")
    record("exit", "gamemode creative Alice")
    bob.barrier()
    trace.append(["visible", visible])
    record("again", "gamemode spectator Alice", "tp Bob 10 -60 0")
    aim()
    record("distant")
    client.send("spectator_action", var(0))
    record("detach")
    client.send("teleport_to_entity", bob_uuid)
    record("teleport")
    aim()
    record("near")
    client.send("spectator_action", var(0))
    record("zero")
    aim()
    record("reattach")
    # The camera can only attach once Bob's new chunk and spawn arrive.
    ids.pop(bob_id, None)
    record("cross", "execute in the_nether run tp Bob 10 80 0")
    bob.send("player_loaded")
    bob.barrier()
    client.send("teleport_to_entity", bob_uuid)
    record("jump")
    client.send("player_loaded")
    while bob_id not in ids:
        client.until("add_entity")
    record("other side", "spectate Bob Alice")
    bob.close()
    record("logout")
    sync("execute in the_nether run summon pig 10.5 80 0.5 {NoAI:1b,NoGravity:1b,Tags:[traveller]}")
    record("watch traveller", "spectate @e[tag=traveller,limit=1] Alice")
    record("mob cross", "execute in overworld run tp @e[tag=traveller,limit=1] 1 -60 0")
    client.send("player_loaded")
    record("far", "gamerule spectators_generate_chunks false", "execute in overworld run tp Alice 10000 -60 10000")
    client.send("player_loaded")
    time.sleep(1)
    client.matched = False
    sync("execute if loaded 10032 -60 10000 run say matched")
    trace.append(["generation disabled", client.matched])


if __name__ == "__main__":
    replay = os.getenv("GLOWBERRY_SPECTATOR_TRACE")
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp) if replay else Path(sys.argv[1]).resolve()
        folder.mkdir(exist_ok=True)
        actual = run(folder / "camera", True, str(Path(sys.argv[1]).resolve()) if replay else None, cameras)
        print(actual)
        if replay:
            expected = json.loads((Path(replay) / "camera.json").read_text())
            if actual != expected:
                raise AssertionError((expected, actual))
        else:
            (folder / "camera.json").write_text(json.dumps(actual) + "\n")
