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
    kinds = "wolf cat parrot horse donkey mule llama nautilus zombie_nautilus wild offline".split()
    for i, kind in enumerate(kinds):
        animal = "wolf" if kind in ("wild", "offline") else kind
        owner = "[I;1,2,3,4]" if kind == "offline" else ALICE
        fields = "" if kind == "wild" else f",Owner:{owner},Tame:1b"
        server.do(f'summon {animal} 0 20 0 {{Tags:["killer{i}"],NoAI:1b{fields}}}')
        server.do(f'summon zombie 2 20 0 {{Tags:["victim{i}"],NoAI:1b}}')
        server.do(f"damage @e[tag=victim{i},limit=1] 1000 mob_attack by @e[tag=killer{i},limit=1]")
        rows[kind] = server.number("execute if entity @e[type=experience_orb]") > 0
        server.do("kill @e[type=experience_orb]")
    assert rows["wolf"] and not rows["wild"], rows
    for kind in ("wolf", "wild", "offline"):
        i = kinds.index(kind)
        server.do("kill @e[type=item]")
        server.do(f'summon breeze 2 20 0 {{Tags:["rod{i}"],NoAI:1b}}')
        server.do(f"damage @e[tag=rod{i},limit=1] 1000 mob_attack by @e[tag=killer{i},limit=1]")
        rows[f"rods/{kind}"] = server.number('execute if entity @e[type=item,nbt={Item:{id:"minecraft:breeze_rod"}}]') > 0


def expiry(server, rows):
    server.do("kill @e[type=!player]")
    step(server, 22)
    server.do("kill @e[type=experience_orb]")
    server.do(f'summon wolf 0 20 0 {{Owner:{ALICE},NoAI:1b,Tags:["helper"]}}')
    for tick in (99, 100):
        server.do(f'summon zombie 5 20 0 {{Tags:["timer{tick}"],NoAI:1b}}')
        server.do(f"damage @e[tag=timer{tick},limit=1] 1 mob_attack by @e[tag=helper,limit=1]")
    for tick, elapsed in ((99, 99), (100, 1)):
        step(server, elapsed)
        server.do(f"damage @e[tag=timer{tick},limit=1] 1000 generic")
        rows[f"credit/{tick}"] = server.number("execute if entity @e[type=experience_orb]") > 0
        server.do("kill @e[type=experience_orb]")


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
    server.do("kill @e[type=item]")
    server.do("kill @e[type=experience_orb]")
    travellers = ("cow", "item", "armor_stand", "minecart", "snowball", "oak_boat",
                  "arrow", "trident", "spectral_arrow", "tnt", "experience_orb")
    for i, kind in enumerate(travellers):
        x = i * 5 - 25
        server.do(f"setblock {x} 20 12 end_gateway{{ExactTeleport:1b,exit_portal:[I;{x},40,12]}}")
        extra = {
            "item": ',Item:{id:"minecraft:diamond",count:1},Motion:[0d,0d,0d]',
            "tnt": ",fuse:300",
            "experience_orb": ",Value:7",
        }.get(kind, "")
        server.do(f'summon {kind} {x+.5} 20.4 12.5 {{Tags:["gate{i}"],NoAI:1b{extra}}}')
    falling = ("area_effect_cloud", "eye_of_ender", "evoker_fangs", "item_frame", "glow_item_frame", "painting")
    for i, kind in enumerate(falling):
        server.do(f'summon {kind} {i * 4} -134 0 {{Duration:1000,WaitTime:0}}')
        assert server.number(f"execute if entity @e[type={kind}]")
    for tick in (1, 2, 3):
        step(server, 1)
        for i, kind in enumerate(travellers):
            rows[f"gateway/{kind}/{tick}"] = server.number(f"data get entity @e[tag=gate{i},limit=1] Pos[1] 1000")
        if tick == 1:
            for kind in falling:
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

                def paced(packet, *bodies):
                    time.sleep(.007 * max(1, len(bodies)))
                    send(packet, *bodies)

                server.client.send = paced
            for command in ("tick freeze", "gamemode creative", "tp @s 0 30 0", "time set midnight",
                            "gamerule spawn_mobs false", "forceload add -32 -32 31 31",
                            "fill -28 19 -28 28 19 28 stone", "kill @e[type=!player]"):
                server.do(command)
            step(server, 22)
            credit(server, rows)
            expiry(server, rows)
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
