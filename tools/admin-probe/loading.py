"""Record hits with the two client acknowledgements sent independently."""
from pathlib import Path
import sys

from locations import Client, Server, field, text, var


def acknowledge(client, confirm, loaded):
    if confirm:
        client.accept_tp(client.last_tp_id)
    if loaded:
        client.send("player_loaded")
    client.barrier()


def arrive(client):
    client.until("respawn")
    client.until("player_position", auto_accept_tp=False)


def sample(server, name, confirm, loaded):
    bob = Client(server.port, name, acknowledge=False)
    try:
        for event in ("join", "respawn", "dimension"):
            if event != "join":
                bob.send("client_command", var(0))
                arrive(bob)
            if event == "dimension":
                acknowledge(bob, True, True)
                server.do(f"execute in minecraft:the_nether run tp {name} 0.5 130 0.5")
                arrive(bob)
            acknowledge(bob, confirm, loaded)
            server.idle(0.25)
            # Increasing amounts can get through a previous hit's cooldown.
            kinds = ("generic", "out_of_world", "starve", "on_fire", "ender_pearl", "kill")
            for amount, kind in enumerate(kinds, 1):
                command = f"kill {name}" if kind == "kill" else f"damage {name} {amount} {kind}"
                replies = [text(body) for body in server.run(command)]
                health = field(server, f"entity {name}", "Health")
                server.row("hit", event, int(confirm), int(loaded), kind, health, *replies)
            if health != "0.0f":
                acknowledge(bob, not confirm, not loaded)
                server.idle(0.2)
                server.do(f"kill {name}")
                server.row("after", event, field(server, f"entity {name}", "Health"))
            bob.until("player_combat_kill")
    finally:
        bob.close()


def timeout(server):
    """Count actual attempts before a hit lands, even when the server ticks slowly."""
    server.do("scoreboard objectives add attempts dummy")
    bob = Client(server.port, "Timer", acknowledge=False)
    try:
        for event in ("join", "respawn", "dimension"):
            if event == "respawn":
                server.do("kill Timer")
                bob.until("player_combat_kill")
                server.do("scoreboard players set Timer attempts 0")
                bob.send("client_command", var(0))
                arrive(bob)
            if event == "dimension":
                acknowledge(bob, True, True)
                server.do("scoreboard players set Timer attempts 0")
                server.do("execute in minecraft:the_nether run tp Timer 0.5 130 0.5")
                arrive(bob)
                server.do("effect give Timer instant_health 1 2")
            server.idle(5)
            health = field(server, "entity Timer", "Health")
            replies = server.run("scoreboard players get Timer attempts")
            server.row("timeout", event, health, *[text(body) for body in replies])
            if event == "dimension":
                acknowledge(bob, True, False)
                server.idle(0.5)
                server.row("confirmed", field(server, "entity Timer", "Health"))
    finally:
        bob.close()


work = Path(sys.argv[1])
pack = work / "world/datapacks/loading"
pack.mkdir(parents=True)
(pack / "pack.mcmeta").write_text('{"pack":{"description":"","min_format":[120,0],"max_format":1000}}')
for path, body in {
    "minecraft/tags/function/tick.json": '{"values":["probe:tick"]}',
    "probe/function/tick.mcfunction": "execute as @a[name=Timer,nbt={Health:20.0f}] run function probe:hit",
    "probe/function/hit.mcfunction": "scoreboard players add @s attempts 1\ndamage @s 1 out_of_world",
}.items():
    target = pack / "data" / path
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(body)
with (work / "loading.tsv").open("w") as out:
    server = Server(work, out, *sys.argv[2:], **{"level-type": "minecraft:flat",
                    "generate-structures": "false", "difficulty": "normal"})
    try:
        server.join()
        server.do("gamemode creative Alice")
        server.do("gamerule spawn_mobs false")
        server.do("kill @e[type=!player]")
        server.do("gamerule natural_health_regeneration false")
        for confirm in (False, True):
            for loaded in (False, True):
                sample(server, f"Bob{int(confirm)}{int(loaded)}", confirm, loaded)
        timeout(server)
    finally:
        server.stop()
