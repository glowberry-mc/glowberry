"""Run target groups in functions so no effect or cooldown ages between commands."""
import io
import sys

from command_values import compare
from locations import Client, FLAT, Server, flatten, root, text

sys.path.insert(0, str(root / "tools/datapack-probe"))
from functions import pack  # noqa: E402


def record(work, binary):
    groups = {
        "speed": ["effect give Bob speed 30", "effect give @a[name=!Alice] speed 30",
                  "effect give @a[name=!Alice] speed 30"],
        "refresh": ["effect give @a[name=!Alice] speed 30", "effect clear @a speed"],
        "targets": ["scoreboard objectives add test dummy", "team add t", 'bossbar add a "title"'],
    }
    for command in (
        "gamemode creative {}", "gamemode survival {}", "give {} stone 3", "clear {} stone 0",
        "clear {} stone", "effect give {} speed 30", "effect clear {} speed", "effect clear {}",
        "experience add {} 2 levels", "experience set {} 0 levels", "xp add {} 2 points",
        "xp set {} 0 points", "spawnpoint {} 0 -60 0", "teleport {} 1 -60 1", "tp {} 1 -60 1",
        "tag {} add test", "tag {} list", "tag {} remove test", "title {} clear", "title {} reset",
        'title {} title "Hi"', 'title {} subtitle "Hi"', 'title {} actionbar "Hi"', "title {} times 1 2 3",
        'tellraw {} "Hi"', "msg {} hello", "w {} hi", "tell {} hello", "stopsound {}",
        "playsound minecraft:block.stone.break master {}", "particle flame ~ ~ ~ 0 0 0 0 1 force {}",
        "dialog clear {}", "swing {} mainhand", "recipe give {} stick", "recipe take {} stick",
        "advancement grant {} only story/root", "advancement revoke {} only story/root",
        "item replace entity {} weapon.mainhand with diamond_sword", "enchant {} sharpness 1",
        "loot give {} loot minecraft:blocks/stone", "team join t {}", "team leave {}",
        "bossbar set a players {}", "scoreboard players set {} test 7", "scoreboard players add {} test 1",
        "scoreboard players remove {} test 1", "scoreboard players operation {} test += Bob test",
        "scoreboard players reset {} test",
    ):
        groups["targets"].extend(command.format(t) for t in
                                 ("@a[tag=absent]", "Bob", "@a[name=!Alice]", "@a[name=!Alice]"))
    return run_groups(work, binary, groups, check_order=True)


def run_groups(work, binary, groups, check_order=False):
    files = {}
    for group, commands in groups.items():
        files["p:" + group] = "\n".join(
            f"execute store success storage p:{group} s{i} int 1 store result storage p:{group} n{i} int 1 run {line}"
            for i, line in enumerate(commands))
    pack(work / "world/datapacks", "targets", files)
    server = Server(work, io.StringIO(), binary, **FLAT, **{"function-permission-level": 4})
    rows = []
    try:
        server.join()
        bob, cal = Client(server.port, "Bob"), Client(server.port, "Cal")
        server.do("tp @a 0 -60 0")
        server.idle(2)
        for group, commands in groups.items():
            print(group, [text(b) for b in server.run("function p:" + group)], flush=True)
            server.idle(0.5)
            replies = server.run(f"data get storage p:{group}")
            reply, = [text(body) for body in replies if b"commands.data.storage.query" in body]
            fields = dict(pair.split(": ") for pair in flatten(reply["with"][-1]).strip("{}").split(", "))
            for i, command in enumerate(commands):
                rows.append([group, command, fields.get(f"s{i}"), fields.get(f"n{i}")])
                print(rows[-1], flush=True)
        order = ("place template minecraft:igloo/top 5 -57 5", "kick Cal") if check_order else ()
        for line in order:
            replies = [text(b) for b in server.run(line)]
            rows.append(["order", line, [r.get("translate") for r in replies]])
            print(rows[-1], flush=True)
            server.idle(1)
        bob.close()
        cal.close()
    finally:
        server.stop()
    return rows


if __name__ == "__main__":
    compare(record, "GLOWBERRY_COMMAND_TARGETS", "targets.json", 2)
