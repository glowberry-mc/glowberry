"""Observe play actions either side of a command in one TCP write."""
import io
import json
import os
from pathlib import Path
import struct
import sys
import tempfile
import time

from tick_end import number, packets, run, string, var


def frame(name, body=b""):
    raw = var(packets["play"]["serverbound"]["minecraft:" + name]["protocol_id"]) + body
    return var(len(raw)) + raw


def message(name, text):
    body = string(text)
    if name != "chat_command":
        body += struct.pack(">q", int(time.time() * 1000)) + bytes(14)
    return frame(name, body)


def plot(connect, sync):
    c = connect()
    # A cow that is killed would drop something that looks like the next one.
    sync(c, "op Alice", "tick rate 5", "gamemode creative Alice", "tp Alice 0.5 -60 0.5", "gamerule mob_drops false")
    c.barrier()
    trace = {}
    pos = struct.pack(">Q", 2 << 38 | (-60 & 4095))
    end = frame("client_tick_end")
    slot = frame("set_carried_item", b"\0\1")

    def chat(body):
        return next(word for word in ("first", "second") if word.encode() in body)

    def observe(batch, times=None):
        c.socket.sendall(batch + message("chat_command", "list"))
        seen = []
        while True:
            name, body = c._read_packet()
            if name == "system_chat":
                if b"commands.list.players" in body:
                    return seen
                if b"commands.time.query" in body:
                    times.append(body)
                if b"observed" in body:
                    seen.append("command")
            if name == "command_suggestions":
                seen.append("suggestions")
            if name == "player_chat":
                seen.append(chat(body))

    clock = "time query gametime"

    def check(label, action, condition, *setup):
        for kind, boundary in (("chat_command", False), ("chat_command_signed", False),
                               ("chat_command", True)):
            for _ in range(20):
                sync(c, "clear Alice", "tp Alice 0.5 -60 0.5", *setup)
                c.send("set_carried_item", bytes(2))
                c.send_tick_end()
                # The console could overtake these, but not once a later command is answered.
                c.barrier()
                sync(c)
                query = f'execute if {condition} run tellraw @s "observed"'
                if label == "attack":
                    c.send("chat_command", string("summon cow 2 -60 0.5 {NoAI:1b}"))
                    entity = number(io.BytesIO(c.until("add_entity")))
                    action = frame("attack", var(entity))
                    sync(c)
                times = []
                before = observe(message("chat_command", clock) + action + (end if boundary else b"")
                                 + message(kind, query) + message(kind, clock) + end, times)
                # A command vanilla has never run can take longer than a tick to
                # load. That splits the batch, so it has to be set up again.
                if times[0] == times[1]:
                    break
                if label == "attack":
                    sync(c, "kill @e[type=cow]")
            else:
                raise TimeoutError(f"{label}: a tick ran through all 20 batches, so this machine is too slow to record on")
            sync(c)
            after = observe(message("chat_command", query))
            trace[label + " " + ("next" if boundary else kind)] = [before, after]
            if label == "attack":
                sync(c, "kill @e[type=cow]")

    # Finish the initial chunk burst and the change of tick rate before
    # measuring movement. The first teleport also needs its acknowledgement.
    sync(c)
    c.barrier()
    sync(c)
    check("move", frame("move_player_pos", struct.pack(">dddB", 1.5, -60, .5, 1)),
          "entity @s[x=1.5,y=-60,z=0.5,distance=..0.2]")
    item = "item replace entity Alice hotbar.1 with stone"
    check("slot", slot, "items entity @s weapon.mainhand stone", item)
    sync(c)
    c.send("set_carried_item", bytes(2))
    c.barrier()
    trace["separate write"] = observe(message("chat_command", 'execute if items entity @s weapon.mainhand stone run tellraw @s "observed"'))
    check("click", frame("container_click", b"\0\0\0%\0\2\0\0"),
          "items entity @s hotbar.0 stone", item)
    check("dig", frame("player_action", b"\0" + pos + b"\1\1"),
          "block 2 -60 0 air", "setblock 2 -60 0 stone")
    check("block", frame("use_item_on", b"\0" + pos + b"\1" + struct.pack(">fff??", .5, 1, .5, False, False) + b"\2"),
          "block 2 -60 0 composter[level=0]", "setblock 2 -60 0 composter[level=8]")
    sync(c, "gamemode survival Alice")
    check("use", frame("use_item", b"\0\3" + bytes(8)),
          "items entity @s hotbar.0 snowball", "item replace entity Alice hotbar.0 with snowball")
    sync(c, "setblock 2 -60 0 air", "kill @e[type=!player]")
    check("attack", None, "entity @e[type=cow,nbt={Health:10.0f}]")
    sync(c)
    # Vanilla checks chat on another thread, so a command can land either side of
    # the message before it. Keep every order it gives.
    for kind in ("chat_command", "chat_command_signed"):
        orders = set()
        for _ in range(20):
            sync(c)
            messages = observe(message("chat", "first") + message(kind, 'tellraw @s "observed"')
                               + message("chat", "second") + end)
            while len(messages) < 3:
                messages.append(chat(c.until("player_chat")))
            orders.add(tuple(messages))
        trace["chat " + kind] = sorted(map(list, orders))
    sync(c)
    trace["completion"] = observe(frame("command_suggestion", var(1) + string("/gamem")))
    c.close()
    return trace


if __name__ == "__main__":
    replay = os.getenv("GLOWBERRY_INPUT_ORDER_TRACE")
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp) if replay else Path(sys.argv[1]).resolve()
        folder.mkdir(exist_ok=True)
        actual = run(folder / "order", str(Path(sys.argv[1]).resolve()) if replay else None, plot)
        print(actual)
        path = Path(replay or folder) / "order.json"
        if replay:
            expected = json.loads(path.read_text())
            assert actual.keys() == expected.keys()
            wrong = [name for name in expected if actual[name] != expected[name]
                     and not (name.startswith("chat ") and all(order in expected[name] for order in actual[name]))]
            for name in wrong:
                print(f"{name}: {actual[name]}, vanilla {expected[name]}")
                print(f"FAIL_CASE {name.replace(' ', '_')}")
            print(f"DRIVE_RESULT {len(expected) - len(wrong)} {len(wrong)}")
            sys.exit(bool(wrong))
        else:
            path.write_text(json.dumps(actual, indent=2) + "\n")
            print(path)
