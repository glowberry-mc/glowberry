"""Record survival tool clicks, including the last use and shield priority."""
from itertools import zip_longest
import io
import json
import os
from pathlib import Path
import struct
import sys
import tempfile

from modes import Client, number, run, var


def tools(alice, sync):
    bob = Client(alice.port, [], "Bob")
    sync("op Bob", "gamemode survival Alice", "tp Alice -1.5 -60 0.5", "tp Bob 3.5 -60 0.5",
         "gamerule random_tick_speed 0", "gamerule fire_spread_radius_around_player 0")
    events = [[], []]

    def watch(rows):
        def observe(name, body):
            if name == "entity_event" and body[:4] == alice.login_id:
                rows.append(["event", body[4]])
            elif name == "level_event":
                rows.append(["level", *struct.unpack(">iqi", body[:-1])])
            elif name == "sound":
                buf = io.BytesIO(body)
                sound = number(buf)
                if sound:
                    rows.append(["sound", sound, number(buf), *struct.unpack(">iii", buf.read(12))])
            elif name == "animate":
                rows.append(["swing", body[-1]])
            elif name == "level_particles":
                rows.append(["particles", number(io.BytesIO(body))])
        return observe

    alice.observe, bob.observe = map(watch, events)
    cases = (
        ("wooden_axe", 58, "oak_log", "stripped_oak_log"),
        ("wooden_axe", 58, "weathered_copper", "exposed_copper"),
        ("wooden_axe", 58, "waxed_copper_block", "copper_block"),
        ("wooden_hoe", 58, "dirt", "farmland"),
        ("wooden_shovel", 58, "grass_block", "dirt_path"),
        ("wooden_shovel", 58, "campfire", "campfire[lit=false]"),
        ("shears", 237, "pumpkin", "carved_pumpkin"),
        ("shears", 237, "twisting_vines[age=1]", "twisting_vines[age=25]"),
        ("shears", 237, "short_grass", "short_grass"),
        ("flint_and_steel", 63, "candle", "candle[lit=true]"),
        ("flint_and_steel", 63, "stone", "stone"),
        ("fire_charge", None, "campfire[lit=false]", "campfire[lit=true]"),
        ("fire_charge", None, "stone", "stone"),
        ("bone_meal", None, "wheat", "wheat[age=0]"),
        ("honeycomb", None, "copper_block", "waxed_copper_block"),
        ("bone_meal", None, "carrots", "carrots[age=0]"),
        ("bone_meal", None, "sweet_berry_bush[age=2]", "sweet_berry_bush[age=3]"),
        ("shears", 237, "sweet_berry_bush[age=3]", "sweet_berry_bush[age=1]"),
    )
    slots = ("weapon.mainhand", "weapon.offhand")
    clicks = [(*case, hand, None, False) for case in cases for hand in range(2)]
    for item, damage, block, result in (
        ("wooden_axe", 58, "birch_log", "stripped_birch_log"),
        ("wooden_axe", 58, "weathered_copper", "exposed_copper"),
        ("wooden_hoe", 58, "dirt", "farmland"),
        ("wooden_shovel", 58, "grass_block", "dirt_path"),
        ("honeycomb", None, "copper_block", "waxed_copper_block"),
    ):
        for hand, other, sneak in ((0, "shield", False), (0, "shield", True),
                                   (0, "shield[!blocks_attacks]", False),
                                   (0, "stick[blocks_attacks={}]", False), (1, "shield", False)):
            clicks.append((item, damage, block, result, hand, other, sneak))

    for seq, (item, damage, block, result, hand, other, sneak) in enumerate(clicks, 1):
        slot = slots[hand]
        stack = item if damage is None else f"{item}[damage={damage}]"
        support = "farmland" if block in ("wheat", "carrots") else "grass_block"
        sync("clear Alice", f"setblock 1 -61 0 {support}", "kill @e[type=item]", "setblock 1 -59 0 air",
             f"setblock 1 -60 0 {block}",
             f"item replace entity Alice {slot} with {stack}",
             f"scoreboard objectives add u{seq} minecraft.used:minecraft.{item}",
             f"scoreboard objectives add b{seq} minecraft.broken:minecraft.{item}")
        if other:
            sync(f"item replace entity Alice {slots[1 - hand]} with {other}")
        alice.send("player_input", bytes([32 if sneak else 0]))
        alice.barrier()
        sync()
        bob.barrier()
        for rows in events:
            rows.clear()
        pos = struct.pack(">Q", (1 << 38) | (-60 & 4095))
        alice.send("use_item_on", var(hand) + pos + bytes([1]) +
                   struct.pack(">fff", .5, 1, .5) + bytes(2) + var(seq))
        alice.until("block_changed_ack", var(seq))
        sync()
        bob.barrier()
        row = [item, block, hand, other, sneak, *map(sorted, events)]
        for condition in (f"block 1 -60 0 {result}", f"items entity Alice {slot} {item}",
                          f"score Alice u{seq} matches 1", f"score Alice b{seq} matches 1"):
            alice.matched = False
            sync(f"execute if {condition} run say matched")
            row.append(alice.matched)
        if block == "pumpkin":
            alice.matched = False
            sync("execute if entity @e[type=item,nbt={Item:{id:'minecraft:pumpkin_seeds',count:4}}] run say matched")
            row.append(alice.matched)
        alice.trace.append(row)
    bob.close()


if __name__ == "__main__":
    replay = os.getenv("GLOWBERRY_TOOL_TRACE")
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp) if replay else Path(sys.argv[1]).resolve()
        folder.mkdir(exist_ok=True)
        actual = run(folder / "tools", True, str(Path(sys.argv[1]).resolve()) if replay else None, tools)
        for row in actual:
            print(json.dumps(row))
        if replay:
            expected = json.loads((Path(replay) / "tools.json").read_text())
            for index, (want, got) in enumerate(zip_longest(expected, actual), 1):
                if want != got:
                    raise AssertionError(f"row {index}: expected {want}, got {got}")
        else:
            (folder / "tools.json").write_text(json.dumps(actual) + "\n")
