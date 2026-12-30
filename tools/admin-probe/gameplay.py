"""Two listeners, light interactions, saved blast power and death effects."""
import io
import json
import os
from pathlib import Path
import struct
import sys
import tempfile

from modes import Client, number, run, var


def gameplay(alice, sync):
    bob = Client(alice.port, [], "Bob")
    sync("op Bob", "gamemode creative Alice", "tp Alice -1.5 -60 0.5", "tp Bob 3.5 -60 0.5",
         "gamerule random_tick_speed 0", "gamerule mob_griefing false")
    events = [[], []]

    def watch(rows):
        def observe(name, body):
            if name == "level_event" and body[:4] == struct.pack(">i", 1023):
                rows.append(["wither", *struct.unpack(">iqi?", body)])
            elif name == "explode":
                rows.append(["blast", struct.unpack_from(">f", body, 24)[0]])
            elif name == "sound":
                buf = io.BytesIO(body)
                sound = number(buf)
                if sound:
                    rows.append(["sound", sound, number(buf)])
            elif name == "entity_event" and body[4] == 35:
                rows.append(["totem"])
            elif name == "player_position":
                rows.append(["teleport"])
            elif name in ("update_mob_effect", "remove_mob_effect"):
                buf = io.BytesIO(body)
                if number(buf) == int.from_bytes(alice.login_id, "big"):
                    rows.append([name, number(buf)])
        return observe

    alice.observe, bob.observe = map(watch, events)

    def reset():
        alice.barrier()
        bob.barrier()
        for rows in events:
            rows.clear()

    def record(*case):
        sync()
        bob.barrier()
        alice.trace.append([*case, *map(list, events)])

    def matches(condition):
        alice.matched = False
        sync(f"execute if {condition} run say matched")
        return alice.matched

    for seq, (mode, op, item, hand, level, wet, sneak) in enumerate([
        ("creative", True, "light", 0, 15, False, False),
        ("creative", True, "light", 0, 6, True, False),
        ("creative", True, "light", 1, 6, True, False),
        ("creative", True, "stick", 0, 6, False, False),
        ("creative", True, "air", 0, 6, False, False),
        ("creative", True, "stone", 0, 6, False, False),
        ("creative", True, "light", 0, 6, False, True),
        ("creative", True, "air", 0, 6, False, True),
        ("creative", False, "light", 0, 6, False, False),
        ("survival", True, "light", 0, 6, False, False),
        ("adventure", True, "light", 0, 6, False, False),
        ("spectator", True, "light", 0, 6, False, False),
    ], 1):
        slot = ("weapon.mainhand", "weapon.offhand")[hand]
        water = str(wet).lower()
        sync("clear Alice", f"gamemode {mode} Alice", "op Alice" if op else "deop Alice",
             "setblock 1 -59 0 air", f"setblock 1 -60 0 light[level={level},waterlogged={water}]",
             f"item replace entity Alice {slot} with {item}")
        alice.send("player_input", bytes([32 if sneak else 0]))
        reset()
        pos = struct.pack(">Q", (1 << 38) | (-60 & 4095))
        alice.send("use_item_on", var(hand) + pos + b"\1" + struct.pack(">fff", .5, 1, .5)
                   + bytes(2) + var(seq))
        alice.until("block_changed_ack", var(seq))
        result = next((n for n in (level, (level + 1) % 16)
                       if matches(f"block 1 -60 0 light[level={n},waterlogged={water}]")), None)
        record(mode, op, item, hand, level, wet, sneak, result, matches("block 1 -59 0 air"))

    sync("gamemode creative Alice", "tp Bob 200.5 -60 0.5", "tick freeze")
    for rule in ("true", "false"):
        reset()
        sync(f"gamerule global_sound_events {rule}", "summon wither 1 -50 0 {Invul:1}", "tick step 1")
        sync()
        record(rule)
        sync("kill @e[type=wither]")

    for power, saved in ((None, None), ("4f", None), ("0f", "0f"), ("-1f", "0f"),
                         ("2.5f", "2.5f"), ("3", "3f"), ("'bad'", None),
                         ("999f", "128f"), ("edit", "1.5f")):
        tag = "" if power in (None, "edit") else ",explosion_power:" + power
        sync("summon tnt 1 -40 0 {fuse:1s" + tag + "}")
        if power == "edit":
            sync("data merge entity @e[type=tnt,limit=1] {explosion_power:1.5f}")
        correct = (matches("entity @e[type=tnt,nbt={explosion_power:" + saved + "}]") if saved
                   else not matches("data entity @e[type=tnt,limit=1] explosion_power"))
        reset()
        if power == "999f":
            record(power, correct)
            sync("kill @e[type=tnt]")
        else:
            sync("tick step 1")
            sync()
            record(power, correct)

    sync("gamemode survival Alice", "effect give Alice speed 60",
         'item replace entity Alice weapon.mainhand with stick[death_protection={death_effects:['
         '{type:"play_sound",sound:"block.anvil.land"},{type:"remove_effects",effects:"speed"},'
         '{type:"teleport_randomly",diameter:4,directional_particles:false},'
         '{type:"apply_effects",effects:[{id:"haste",duration:200}]},'
         '{type:"play_sound",sound:"block.anvil.use"}]}]')
    reset()
    sync("damage Alice 100 minecraft:generic")
    record("protect")
    bob.close()


if __name__ == "__main__":
    replay = os.getenv("GLOWBERRY_GAMEPLAY_TRACE")
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp) if replay else Path(sys.argv[1]).resolve()
        folder.mkdir(exist_ok=True)
        actual = run(folder / "gameplay", True, str(Path(sys.argv[1]).resolve()) if replay else None, gameplay)
        for row in actual:
            print(json.dumps(row))
        if replay:
            expected = json.loads((Path(replay) / "gameplay.json").read_text())
            assert expected, "empty gameplay recording"
            failed = 0
            for i, (want, got) in enumerate(zip(expected, actual, strict=True)):
                if got != want:
                    print(f"FAIL_CASE row:{i}")
                    failed += 1
            print(f"DRIVE_RESULT {len(expected) - failed} {failed}")
            sys.exit(1 if failed else 0)
        else:
            (folder / "gameplay.json").write_text(json.dumps(actual) + "\n")
