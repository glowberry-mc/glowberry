"""Compare command callbacks, parse failures and server completion packets."""
import io
import json
import os
from pathlib import Path
import sys
import tempfile

from locations import Client, FLAT, Server, field, string, text, var
from replies import components

VALUES = [
    "experience set @a 13 levels", "experience query Bob levels", "xp query Bob points",
    "experience set @a 0 levels", "xp query Bob levels", "experience add Nobody 2 levels",
    "gamemode creative @a", "gamemode creative @a", "gamemode survival Bob",
    "defaultgamemode creative", "weather clear", "weather thunder 37", "weather rain 3s",
    "spawnpoint @a 0 -60 0", "spawnpoint Bob 0 -60 0", "setworldspawn 0 -60 0",
    "team list", "team add a", "team add b", "team list", "team list a",
    "team join a @a", "team join a @a", "team list a", "team modify a color red",
    "team modify a color red", 'team modify a prefix "hello"', "team leave @a",
    "team leave @a", "team join b @a", "team empty b", "team remove a", "team remove b",
    "bossbar list", 'bossbar add a "a"', 'bossbar add b "b"', "bossbar list",
    "bossbar set a color red", "bossbar set a visible false", "bossbar get a visible",
    "bossbar set a visible true", "bossbar get a visible", "bossbar set a players @a",
    "bossbar get a players", "bossbar set a players", "bossbar set a max 30",
    "bossbar set a value 17", "bossbar remove a", "bossbar remove b",
    "scoreboard objectives list", "scoreboard objectives add x dummy",
    "scoreboard objectives add y dummy", "scoreboard objectives list",
    "scoreboard players set @a x 7", "scoreboard players add @a x 2",
    "scoreboard players list", "scoreboard players list Bob",
    "scoreboard players operation @a x += Bob x", "scoreboard players reset @a x",
    "scoreboard objectives remove x", "scoreboard objectives remove y",
    "banlist", "banlist ips", "banlist players", "whitelist list", "whitelist add @a",
    "whitelist list", "whitelist remove @a", "ban-ip 192.0.2.4", "banlist", "pardon-ip 192.0.2.4",
    "seed", "difficulty easy", "difficulty", "recipe give @a stick", "recipe take @a stick",
    "advancement grant @a only story/root", "advancement revoke @a only story/root",
    "give @a stone 3", "clear @a stone", "title @a clear", "tellraw @a \"hello\"",
    "return run weather clear", "return run team list",
]
ERRORS = [
    "summon unknown", "summon player", "summon unknown ~ ~ bad", "summon player ~ ~ bad",
    "scoreboard objectives add x fake", "scoreboard objectives add x fake extra",
    "scoreboard objectives setdisplay fake", "scoreboard players operation x out ? y out",
    "fill 0 -60 0 30 40 30 air", "fill 0 -60 0 500 40 500 air",
    "spawnpoint Bob 0 -60 0", "spawnpoint @a 0 -60 0", "setworldspawn 0 -60 0",
]
OFFERS = [
    "ba", "gamemode ", "gamemode c", "defaultgamemode ", "give Bob dia",
    "give Bob minecraft:dia", "give Bob sword", "give Bob ", "clear Bob dia",
    "clear Bob #log", "item replace entity Bob weapon.mainhand with dia",
]


def record(work, binary):
    server = Server(work / "server", io.StringIO(), binary, **FLAT)
    rows = []
    try:
        alice = server.join()
        bob = Client(server.port, "Bob")
        try:
            server.do("tp @a 0 -60 0")
            server.idle(2)
            for role, client in [("operator", alice), ("player", bob)]:
                for line in OFFERS:
                    server.idle(0.12)
                    client.send("command_suggestion", var(1) + string("/" + line))
                    rows.append([role, line, client.until("command_suggestions").hex()])
            for line in ERRORS:
                rows.append(["reply", line, [components(text(body)) for body in server.run(line)]])
            for line in VALUES + ERRORS:
                server.do("data merge storage probe:out {ok:-999,n:-999}")
                server.do("execute store success storage probe:out ok int 1 "
                          f"store result storage probe:out n int 1 run {line}")
                rows.append(["store", line, [field(server, "storage probe:out", k) for k in ("ok", "n")]])
        finally:
            bob.close()
    finally:
        server.stop()
    return rows


def compare(record, key, filename, fields):
    """Replay every row exactly, reporting the command before large payloads."""
    if trace := os.getenv(key):
        expected = json.loads(Path(trace).read_text())
        assert expected, f"empty {filename} recording"
        with tempfile.TemporaryDirectory() as work:
            actual = record(Path(work), str(Path(sys.argv[1]).resolve()))
        failed = 0
        for want, got in zip(expected, actual, strict=True):
            if want != got:
                print(want[:fields], "vanilla", str(want[fields:])[:500],
                      "glowberry", str(got[fields:])[:500])
                label = ":".join(str(x).replace(" ", "_") for x in want[:fields])
                print(f"FAIL_CASE {label}")
                failed += 1
        print(f"DRIVE_RESULT {len(expected) - failed} {failed}")
        sys.exit(1 if failed else 0)
    folder = Path(sys.argv[1]).resolve()
    (folder / filename).write_text(json.dumps(record(folder, None), indent=2) + "\n")


if __name__ == "__main__":
    compare(record, "GLOWBERRY_COMMAND_VALUES", "values.json", 2)
