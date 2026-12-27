"""Use held utility items over the play protocol and inspect the results."""
from modes import Client, run, number, var
import io
import json
import os
from pathlib import Path
import struct
import sys
import tempfile


def held(client, sync):
    trace = client.trace
    seq = 0
    events = []

    menus = []

    def observe(name, body):
        if name == "open_screen":
            menus.append(number(io.BytesIO(body)))
            events.append("menu")
        if name == "system_chat" and b"item.minecraft.debug_stick." in body:
            events.append(next(key for key in ("select", "update", "empty") if key.encode() in body))
        elif name == "recipe_book_add":
            events.append(["recipes", number(io.BytesIO(body))])
        elif name == "cooldown":
            buf = io.BytesIO(body)
            events.append(["cooldown", buf.read(number(buf)).decode(), number(buf)])
        elif name in ("sound", "sound_entity"):
            buf = io.BytesIO(body)
            sound = number(buf)
            if sound and (source := number(buf)) == 2:
                events.append([name, sound, source, *struct.unpack(">ff", body[-16:-8])])

    def check(label, *conditions):
        sync()
        row = [label, *events]
        events.clear()
        for condition in conditions:
            client.matched = False
            sync(f"execute if {condition} run say matched")
            row.append(client.matched)
        trace.append(row)

    def use(hand=0, action="use"):
        nonlocal seq
        seq += 1
        pos = struct.pack(">Q", (1 << 38) | (-60 & 4095))
        if action == "use":
            client.send("use_item", var(hand) + var(seq) + bytes(8))
        elif action == "select":
            client.send("player_action", bytes(1) + pos + bytes([1]) + var(seq))
        else:
            client.send("use_item_on", var(hand) + pos + bytes([1]) + struct.pack(">fff", .5, 1, .5) + bytes(2) + var(seq))
        client.until("block_changed_ack", var(seq))

    sync("tp Alice 0 -60 0", "gamemode survival Alice", "gamerule block_drops false")
    client.observe = observe
    for mode in ("survival", "creative"):
        sync(f"gamemode {mode} Alice")
        for hand, slot in enumerate(("weapon.mainhand", "weapon.offhand")):
            for recipes in ('[]', '["minecraft:diamond_block"]', '["minecraft:diamond_block","test:bad"]'):
                sync("recipe take Alice diamond_block", f"item replace entity Alice {slot} with knowledge_book[recipes={recipes}]")
                events.clear()
                use(hand)
                check([mode, slot, recipes], f"items entity Alice {slot} knowledge_book")
    sync("scoreboard objectives add learnt minecraft.used:minecraft.knowledge_book",
         "item replace entity Alice weapon.mainhand with knowledge_book")
    use()
    check("empty stat", "score Alice learnt matches 1")
    sync("item replace entity Alice weapon.mainhand with knowledge_book[recipes=['minecraft:diamond_block']]")
    use()
    check("valid stat", "score Alice learnt matches 1")
    sync("clear Alice", "item replace entity Alice weapon.mainhand with debug_stick",
         "setblock 1 -60 0 oak_stairs[facing=north,half=bottom]")
    for action in ("change", "select", "select", "change"):
        use(0, action)
        check(action, "block 1 -60 0 oak_stairs[facing=south]", "block 1 -60 0 oak_stairs[half=top]")
    client.send("player_input", bytes([32]))
    use(0, "change")
    check("back", "block 1 -60 0 oak_stairs[half=bottom]")

    client.send("player_input", bytes([0]))
    sync("setblock 1 -60 0 stone")
    use(0, "select")
    check("empty", "block 1 -60 0 stone")
    sync("setblock 1 -60 0 oak_log", "gamemode survival Alice")
    use(0, "change")
    check("survival stick", "block 1 -60 0 oak_log[axis=y]")
    sync("gamemode creative Alice", "deop Alice")
    use(0, "change")
    use(0, "select")
    sync("op Alice")
    check("no permission", "block 1 -60 0 oak_log[axis=y]")
    sync("item replace entity Alice weapon.offhand with debug_stick",
         "setblock 1 -60 0 oak_log[axis=y]")
    use(1, "change")
    check("offhand", "block 1 -60 0 oak_log[axis=z]")
    for role in ("operator", "creative", "survival"):
        mode = "survival" if role == "survival" else "creative"
        sync(f"gamemode {mode} Alice", "op Alice" if role == "operator" else "deop Alice")
        for shift in (False, True):
            client.send("player_input", bytes([32 if shift else 0]))
            for block in ("chest", "lever", "stone"):
                sync("setblock 1 -60 0 air", f"setblock 1 -60 0 {block}" + ("[face=floor]" if block == "lever" else ""))
                use(0, "change")
                conditions = ["block 1 -60 0 lever[powered=true]"] if block == "lever" else []
                check([role, shift, block], *conditions)
                for menu in menus:
                    client.send("container_close", var(menu))
                menus.clear()
    client.send("player_input", bytes(1))
    sync("op Alice", "gamemode creative Alice", "setblock 1 -60 0 oak_log",
         "item replace entity Alice weapon.mainhand with debug_stick[!debug_stick_state]")
    use(0, "change")
    check("removed state", "block 1 -60 0 oak_log[axis=z]")
    sync("gamemode survival Alice")
    bob = Client(client.port, [], "Bob")
    far = Client(client.port, [], "Far")
    sync("tp Bob 200.5 -60 0.5", "tp Far 256.5 -60 0.5", "item replace entity Alice weapon.mainhand with goat_horn")
    bob.barrier()
    far.barrier()
    bob.observe = far.observe = observe
    sync("setblock 0 -60 3 sculk_sensor")

    use()
    check("horn")
    bob.barrier()
    check("listener")
    far.barrier()
    check("out of range")
    # The vibration takes three game ticks to reach the sensor.
    for _ in range(5):
        sync()
    check("instrument vibration", "data block 0 -60 3 {last_vibration_frequency:3}")
    bob.close()
    far.close()
    use()
    check("cooling")
    client.send("player_action", bytes([6]) + bytes(10))
    sync("item replace entity Alice weapon.offhand with spyglass",
         "scoreboard objectives add spy minecraft.used:minecraft.spyglass")
    use(1)
    check("spyglass", "score Alice spy matches 1")

    client.send("player_action", bytes([6]) + bytes(10))
    sync("setblock 1 -60 0 stone", "item replace entity Alice weapon.mainhand with pig_spawn_egg[entity_data={id:'minecraft:pig',UUID:[I;1,2,3,4],Passengers:[{id:'minecraft:chicken'}]}]")
    use(0, "change")
    check("egg", "entity @e[type=pig]", "entity @e[type=pig,nbt={UUID:[I;1,2,3,4]}]", "entity @e[type=chicken]")
    sync("setblock 1 -60 0 trial_spawner", "item replace entity Alice weapon.mainhand with cow_spawn_egg")
    use(0, "change")
    check("trial", "items entity Alice weapon.mainhand cow_spawn_egg",
          "data block 1 -60 0 normal_config.spawn_potentials[0].data.entity{id:'minecraft:cow'}")


if __name__ == "__main__":
    replay = os.getenv("GLOWBERRY_HELD_TRACE")
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp) if replay else Path(sys.argv[1]).resolve()
        folder.mkdir(exist_ok=True)
        actual = run(folder / "held", True, str(Path(sys.argv[1]).resolve()) if replay else None, held)
        print(actual)
        if replay:
            expected = json.loads((Path(replay) / "held.json").read_text())
            if actual != expected:
                raise AssertionError((expected, actual))
        else:
            (folder / "held.json").write_text(json.dumps(actual) + "\n")
