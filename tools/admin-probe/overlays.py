"""Record debug values while the operator changes subscriptions and views."""
import json
from pathlib import Path
import sys

from gamerules import connect_when_ready, data, free_port, start_server, stop_server, sync_all, var


def record(work, server=None, *, wires=False, paths=False):
    registry = json.loads((data / "reports/registries.json").read_text())
    entries = registry["minecraft:debug_subscription"]["entries"]
    skip = {"minecraft:dedicated_server_tick_time", "minecraft:neighbor_updates", "minecraft:game_events"}
    ids = sorted(v["protocol_id"] for key, v in entries.items() if key not in skip)
    noisy = {entries["minecraft:" + key]["protocol_id"] for key in
             ("brains", "goal_selectors", "entity_paths", "entity_block_intersections")}
    work.mkdir(parents=True)
    port = free_port()
    props = "generate-structures=true\n"
    if wires:
        props += "initial-enabled-packs=vanilla,redstone_experiments\n"
    proc, log = start_server(work, port, server, props)
    try:
        client = connect_when_ready(port, "Op4", proc, work)
        client.chunks = set()
        with (work / "values.tsv").open("w") as out:
            def sample(label, *commands, subscribe=None, ticks=4):
                client.clear()
                if subscribe is not None:
                    client.send("debug_subscription_request", var(len(subscribe)) + b"".join(map(var, subscribe)))
                sync_all(proc, [client], *commands)
                if label in ("death", "cross_death"):
                    client.send("client_command", var(0))
                    client.until("respawn")
                    client.send("player_loaded")
                for _ in range(ticks):
                    client.barrier()
                if label in ("dimension", "return"):
                    for _ in range(1200):
                        if (0, 0) in client.chunks:
                            break
                        client.barrier()
                    else:
                        raise TimeoutError(f"{label}: origin chunk never arrived")
                    client.barrier()
                for kind, body, *_ in client.reactive:
                    if kind.startswith("debug/") or kind == "debug_sample":
                        print(label, kind, body, sep="\t", file=out, flush=True)

            sample("arrive", "effect give Op4 resistance infinite 4", "tp @a 0 -60 0",
                   "gamerule spawn_mobs false", ticks=25)
            if paths:
                # One may wander off before it notices the player.
                for _ in range(5):
                    sample("setup", "kill @e[type=!player]", "time set midnight",
                           "summon husk 9 -60 0 {PersistenceRequired:1b}",
                           subscribe=[entries["minecraft:entity_paths"]["protocol_id"]])
                    sample("chase", ticks=50)
                sample("stop", "gamemode spectator Op4", ticks=120)
                client.close()
                print(work / "values.tsv")
                return
            if wires:
                wire = entries["minecraft:redstone_wire_orientations"]["protocol_id"]
                sample("subscribe", subscribe=[wire])
                sample("wire", "fill 3 -60 0 10 -60 0 redstone_wire",
                       "setblock 2 -60 0 redstone_block")
                sample("remove", "setblock 2 -60 0 air")
                client.close()
                print(work / "values.tsv")
                return
            sample("setup", "kill @e[type=!player]",
                   "setblock 1 -60 1 beehive", "setblock 3 -60 3 sculk_sensor",
                   "summon bee 2 -58 2", "summon breeze 3 -60 2", "summon villager 4 -60 2",
                   "setblock 6 -60 2 white_bed", "setblock 2 -61 1 campfire", "setblock 2 -60 1 bee_nest",
                   "setblock 6 -60 3 calibrated_sculk_sensor", "setblock 8 -60 2 bell", ticks=25)
            sample("subscribe", subscribe=ids)
            sample("repeat", subscribe=ids)
            sample("change", "setblock 1 -60 1 beehive[honey_level=4]",
                   "setblock 5 -60 2 redstone_wire", "setblock 5 -60 3 redstone_block",
                   "setblock 2 -60 1 bee_nest[honey_level=3]", "setblock 4 -60 3 sculk_shrieker",
                   "summon pig 5 -60 3", "damage @e[type=pig,limit=1] 1", ticks=15)
            sample("listeners", "setblock 7 -60 3 sculk_sensor", "setblock 8 -60 3 calibrated_sculk_sensor",
                   "setblock 9 -60 3 sculk_catalyst", "setblock 10 -60 3 jukebox",
                   "summon bee 4 -59 6 {NoAI:1b,hive_pos:[I;1,-60,1],flower_pos:[I;4,-60,6],TicksSincePollination:720}",
                   "summon breeze 3 -60 4 {NoAI:1b}", "summon allay 4 -58 5", ticks=10)
            sample("narrow", subscribe=[i for i in ids if i not in noisy])
            sample("forage", "summon bee 17 -58 1 {HasNectar:1b,hive_pos:[I;1,-60,1]}", ticks=60)
            sample("village", "kill @e[type=breeze]", "time set night", "setblock 5 -60 5 red_bed[part=head]",
                   "setblock 5 -60 6 red_bed[part=foot]", "summon villager 5 -60 5", ticks=60)
            sample("raid", "effect give Op4 bad_omen 60", "tick rate 100", ticks=640)
            sample("remove", "tick rate 20", "setblock 7 -60 3 air", "setblock 8 -60 3 air", "setblock 9 -60 3 air",
                   "setblock 4 -60 3 air", "setblock 1 -60 1 air", "setblock 3 -60 3 air",
                   "setblock 8 -60 2 air", "kill @e[type=!player]", "gamerule raids false", ticks=25)
            sample("away", "tp @a 1000 -60 0", ticks=25)
            sample("back", "tp @a 0 -60 0", ticks=25)
            sample("off", subscribe=[])
            sample("again", subscribe=ids)
            sample("dimension", "execute in the_nether run tp @a 0 80 0", ticks=30)
            sample("return", "execute in overworld run tp @a 0 -60 0", ticks=30)
            sample("before_death", "spawnpoint Op4 0 -60 0", subscribe=sorted(v["protocol_id"] for v in entries.values()))
            sample("death", "kill Op4", ticks=30)
            sample("after_death", "setblock 11 -60 3 sculk_sensor", "setblock 12 -60 3 beehive",
                   "summon breeze 3 -60 4 {NoAI:1b}", "summon pig 4 -60 4", "damage @e[type=pig,limit=1] 1")
            sample("dimension", "execute in the_nether run tp @a 0 80 0", ticks=30)
            sample("renew", subscribe=sorted(v["protocol_id"] for v in entries.values()))
            sample("cross_death", "kill Op4", ticks=30)
            sample("after_cross", "setblock 13 -60 3 sculk_sensor", "setblock 14 -60 3 beehive",
                   "summon breeze 3 -60 4 {NoAI:1b}", "summon pig 4 -60 4", "damage @e[type=pig,limit=1] 1")
            sample("deop", "deop Op4", "setblock 7 -60 1 beehive")
            sample("denied", "setblock 9 -60 1 beehive", subscribe=ids)
        client.close()
    finally:
        stop_server(proc, log)
    print(work / "values.tsv")


if __name__ == "__main__":
    args = sys.argv[2:]
    record(Path(sys.argv[1]).resolve(), *(arg for arg in args if arg not in ("--wires", "--paths")),
           wires="--wires" in args, paths="--paths" in args)
