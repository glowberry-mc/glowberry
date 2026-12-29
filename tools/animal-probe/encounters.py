"""Compare player credit, feeding and travel on offline dedicated servers."""
import io
import json
import os
from pathlib import Path
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "admin-probe"))
from tick import Probe, flatten, text
from tick_end import data, number, var

ALICE = "[I;278005000,-707248403,-1814916367,-1817188393]"
TYPES = json.loads((data / "reports/registries.json").read_text())["minecraft:entity_type"]["entries"]


def step(server, ticks):
    before = server.clock()
    server.do(f"tick step {ticks}")
    server.idle(ticks / 20)
    while (elapsed := server.clock() - before) < ticks:
        server.idle(.05)
    assert elapsed == ticks


def credit(server, rows):
    for i, kind in enumerate("wolf cat parrot horse donkey mule llama nautilus zombie_nautilus wild offline".split()):
        animal = "wolf" if kind in ("wild", "offline") else kind
        owner = "[I;1,2,3,4]" if kind == "offline" else ALICE
        fields = "" if kind == "wild" else f",Owner:{owner},Tame:1b"
        server.do(f'summon {animal} 0 20 0 {{Tags:["killer{i}"],NoAI:1b{fields}}}')
        server.do(f'summon zombie 2 20 0 {{Tags:["victim{i}"],NoAI:1b}}')
        server.do(f"damage @e[tag=victim{i},limit=1] 1000 mob_attack by @e[tag=killer{i},limit=1]")
        rows[kind] = server.number("execute if entity @e[type=experience_orb]") > 0
        server.do("kill @e[type=experience_orb]")
    assert rows["wolf"] and not rows["wild"], rows
    for i in (0, 10, 9):
        server.do("kill @e[type=item]")
        server.do(f'summon breeze 2 20 0 {{Tags:["rod{i}"],NoAI:1b}}')
        server.do(f"damage @e[tag=rod{i},limit=1] 1000 mob_attack by @e[tag=killer{i},limit=1]")
        rows[f"rods/{i}"] = server.number('execute if entity @e[type=item,nbt={Item:{id:"minecraft:breeze_rod"}}]') > 0


def feed(server, rows):
    server.do("tp @s .5 20 .5 -90 20")
    server.do("gamemode survival")
    server.idle(.4)
    server.watched = {"add_entity"}
    for i, (kind, food, baby) in enumerate((
        ("horse", "carrot", True), ("donkey", "carrot", True), ("mule", "carrot", False),
        ("llama", "wheat", True), ("llama", "hay_block", True),
        ("nautilus", "cod_bucket", False), ("nautilus", "salmon_bucket", False),
        ("nautilus", "cod", True), ("nautilus", "cooked_salmon", True),
        ("wolf", "rabbit_stew", False),
    )):
        server.seen.clear()
        server.do("clear @s")
        server.do(f"item replace entity @s weapon.mainhand with {food}")
        server.do(f'summon {kind} 2.5 20 .5 {{Tags:["meal{i}"],NoAI:1b,Health:1f,'
                  f'Age:{-12345 if baby else 0},Tame:1b,Owner:{ALICE}}}')
        server.flush()
        target = f"@e[tag=meal{i},limit=1]"
        type_id = TYPES["minecraft:" + kind]["protocol_id"]
        for _ in range(40):
            server.idle(.05)
            for _, packet, body in server.seen:
                if packet == "add_entity":
                    buf = io.BytesIO(bytes.fromhex(body))
                    entity = number(buf)
                    buf.read(16)
                    if number(buf) == type_id:
                        break
            else:
                continue
            break
        else:
            raise AssertionError(f"{kind} never appeared")
        server.client.send("interact", var(entity) + bytes(3))
        server.idle(.15)
        values = {}
        fields = ["Health", "Age", "ForcedAge", "InLove"]
        if kind not in ("wolf", "nautilus"):
            fields.append("Temper")
        for field in fields:
            values[field] = server.number(f"data get entity {target} {field}")
        replies = server.run("data get entity @s SelectedItem.id")
        reply = text(replies[-1])
        values["hand"] = (flatten(reply["with"][-1]).strip('"')
                          if reply.get("translate") == "commands.data.entity.query" else None)
        rows[f"{kind}/{food}"] = values
        server.do(f"kill {target}")
    server.watched = set()
    server.do("gamemode creative")


def travel(server, rows):
    server.do("tp @s 0 30 0")
    server.do("kill @e[type=!player]")
    step(server, 22)
    for i, kind in enumerate(("cow", "item", "armor_stand", "minecart", "snowball", "oak_boat")):
        x = i * 5
        server.do(f"setblock {x} 20 0 end_gateway{{ExactTeleport:1b,exit_portal:[I;{x},40,0]}}")
        extra = ',Item:{id:"minecraft:diamond",count:1},Motion:[0d,0d,0d]' if kind == "item" else ""
        server.do(f'summon {kind} {x+.5} 20.4 .5 {{Tags:["gate{i}"],NoAI:1b{extra}}}')
    for kind in ("area_effect_cloud", "eye_of_ender"):
        server.do(f'summon {kind} 0 -134 0 {{Duration:1000,WaitTime:0}}')
        assert server.number(f"execute if entity @e[type={kind}]")
    for tick in (1, 2, 3):
        step(server, 1)
        for i in range(6):
            rows[f"gateway/{i}/{tick}"] = server.number(f"data get entity @e[tag=gate{i},limit=1] Pos[1] 1000")
        if tick == 1:
            for kind in ("area_effect_cloud", "eye_of_ender"):
                rows[f"void/{kind}"] = server.number(f"execute if entity @e[type={kind}]")


def heads(server, rows):
    for i, (kind, head) in enumerate((
        ("zombie", "zombie_head"), ("skeleton", "skeleton_skull"), ("creeper", "creeper_head"),
        ("piglin", "piglin_head"), ("wither_skeleton", "wither_skeleton_skull"),
    )):
        server.do(f'summon creeper 0 20 0 {{NoAI:1b,powered:1b,Tags:["charged{i}"]}}')
        server.do(f'summon {kind} 2 20 0 {{NoAI:1b,Tags:["head{i}"]}}')
        server.do(f"damage @e[tag=head{i},limit=1] 1000 explosion by @e[tag=charged{i},limit=1]")
        rows[head] = server.number(f'execute if entity @e[type=item,nbt={{Item:{{id:"minecraft:{head}"}}}}]')


def run(folder, binary):
    os.environ["GLOWBERRY_WORLD"] = "world"
    rows = {}
    with (folder / "commands").open("x") as log:
        server = Probe(folder / "server", log, binary, None, difficulty="normal")
        try:
            server.join()
            if binary:
                # Keep the two commands per query inside the server packet budget.
                send = server.client.send

                def paced(packet, body=b""):
                    time.sleep(.007)
                    send(packet, body)

                server.client.send = paced
            for command in ("tick freeze", "gamemode creative", "tp @s 0 30 0", "time set midnight",
                            "gamerule spawn_mobs false", "forceload add -32 -32 31 31",
                            "fill -28 19 -28 28 19 28 stone", "kill @e[type=!player]"):
                server.do(command)
            step(server, 22)
            credit(server, rows)
            feed(server, rows)
            travel(server, rows)
            heads(server, rows)
        finally:
            server.stop()
    return rows


if __name__ == "__main__":
    reference = os.getenv("GLOWBERRY_ENCOUNTERS")
    if reference:
        with tempfile.TemporaryDirectory() as folder:
            actual = run(Path(folder), Path(sys.argv[1]).resolve())
        expected = json.loads(Path(reference).read_text())
        assert actual == expected, {key: (value, actual.get(key)) for key, value in expected.items()
                                    if value != actual.get(key)}
        print(f"Matched {len(actual)} observations")
    else:
        folder = Path(sys.argv[1])
        with (folder / "encounters.json").open("x") as out:
            json.dump(run(folder, None), out, indent=2)
