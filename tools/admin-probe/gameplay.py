"""Two listeners, light interactions, saved blast power and death effects."""
import io
import json
import os
from pathlib import Path
import struct
import sys
import tempfile
import time

from modes import Client, number, run, string, var
from tick_end import data


SOUNDS = {entry["protocol_id"]: name for name, entry in
          json.loads((data / "reports/registries.json").read_text())["minecraft:sound_event"]["entries"].items()}


def gameplay(alice, sync):
    bob = Client(alice.port, [], "Bob")
    sync("op Bob", "gamemode creative Alice", "tp Alice -1.5 -60 0.5", "tp Bob 3.5 -60 0.5",
         "gamerule random_tick_speed 0", "gamerule mob_griefing false",
         # Water leaving the wet lights would splash the players in whichever
         # row the machine had reached. It has a case of its own below.
         "tick freeze")
    events = [[], []]
    clock = []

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
            elif name == "system_chat" and b"commands.time.query" in body:
                clock.append(body)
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

    def age():
        alice.send("chat_command", string("time query gametime"))
        alice.until("system_chat", b"commands.time.query")
        return clock[-1]

    def step():
        """Runs one tick to its end."""
        before = age()
        sync("tick step 1")
        end = time.monotonic() + 30
        while age() == before:
            if time.monotonic() > end:
                raise TimeoutError("a stepped tick never ran")
            time.sleep(.01)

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

    def flying(name):
        return matches(f"entity @a[name={name},nbt={{abilities:{{flying:1b}}}}]")

    # Whether leaving Spectator for Creative ends the flight, by height.
    for label, y in (("near", -60), ("high", -50)):
        sync("gamemode spectator Alice", f"tp Alice -1.5 {y} 0.5")
        assert flying("Alice"), "a spectator has to fly"
        sync("gamemode creative Alice")
        alice.trace.append(["flight", label, flying("Alice")])
    sync("tp Alice -1.5 -60 0.5")

    # Water spreads to both players, who stay still in Creative. Every tick is
    # stepped by hand.
    for label, flies in (("standing", False), ("flying", True)):
        sync(*(f"gamemode {mode} {name}" for mode in ("survival", "creative") for name in ("Alice", "Bob")),
             "clear Alice", "setblock 1 -59 0 air", "setblock 1 -60 0 air")
        if flies:
            for client in (alice, bob):
                client.send("player_abilities", b"\2")
                client.barrier()

        def check():
            for name in ("Alice", "Bob"):
                assert flying(name) == flies, f"{name} should be {label}"

        for _ in range(10):
            step()
        check()
        sync("setblock 1 -60 0 water")
        splashes, others = [], set()
        for tick in range(1, 21):
            reset()
            step()
            sync()
            bob.barrier()
            heard = [[SOUNDS[row[1] - 1] for row in rows if row[0] == "sound"] for rows in events]
            splashes.append([tick, *(sum("splash" in name for name in names) for names in heard)])
            others.update(name for name in heard[0] if "splash" not in name)
        assert matches("block -2 -60 0 water") and matches("block 3 -60 0 water"), "the water never got there"
        check()
        alice.trace.append(["splashes", label, splashes])
        # Strokes against the current come on the players' own ticks, which
        # don't freeze, so only what Alice hears of Bob counts and not when.
        alice.trace.append(["current", label, sorted(others)])
        sync("fill -8 -60 -8 10 -60 8 air strict")

    sync("tp Bob 200.5 -60 0.5")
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
                    # A different case in its place is never a known difference.
                    named = want[0] in ("flight", "splashes", "current") and want[:2] == got[:2]
                    print("FAIL_CASE", ":".join(want[:2]) if named else f"row:{i}")
                    failed += 1
            print(f"DRIVE_RESULT {len(expected) - failed} {failed}")
            sys.exit(1 if failed else 0)
        else:
            (folder / "gameplay.json").write_text(json.dumps(actual) + "\n")
