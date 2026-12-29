"""Record feature flags and experimental dust packets on a dedicated server."""
import json
import os
import shutil
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "admin-probe"))
from gamerules import connect_when_ready, data, free_port, start_server, stop_server, sync_all, var


def record(work, binary=None):
    work.mkdir(parents=True, exist_ok=True)
    os.environ["GLOWBERRY_WORLD"] = str(work / "world")
    port = free_port()
    proc, log = start_server(work, port, binary, "initial-enabled-packs=vanilla,redstone_experiments\n")
    registry = json.loads((data / "reports/registries.json").read_text())
    wire = registry["minecraft:debug_subscription"]["entries"]["minecraft:redstone_wire_orientations"]["protocol_id"]
    clients = []
    try:
        with (work / "packets.txt").open("w") as out:
            for name in ["Op4", "Op3", "Op2", "Guest"]:
                player = connect_when_ready(port, name, proc, work)
                player.chunks = set()
                clients.append(player)
                print(name, *sorted(player.features), file=out)

            def step(label, *commands, ticks=4):
                for player in clients:
                    player.clear()
                sync_all(proc, clients, *commands)
                for _ in range(ticks):
                    for player in clients:
                        player.barrier()
                for player in clients:
                    for kind, body, *_ in player.reactive:
                        if kind == "debug/block_value":
                            print(label, player.name, body, file=out, flush=True)

            def subscribe(player, active=True):
                player.send("debug_subscription_request", var(1) + var(wire) if active else var(0))
                player.barrier()

            step("arrive", "gamerule spawn_mobs false", "tp @a 0 -60 0", "tp Op2 256 -60 0", ticks=25)
            for player in clients:
                if player.name != "Op3":
                    subscribe(player)
            step("prepare", "fill 3 -60 0 7 -60 0 redstone_wire")
            step("rise", "setblock 2 -60 0 redstone_block")
            subscribe(clients[1])
            step("late", ticks=5)
            step("fall", "setblock 2 -60 0 air")
            step("expire", "tick rate 100", ticks=205)
            subscribe(clients[0], False)
            step("again", "setblock 2 -60 0 redstone_block")
            step("deop", "deop Op3")
            step("denied", "setblock 2 -60 0 air")
    finally:
        for player in clients:
            player.close()
        stop_server(proc, log)
    if not binary:
        print(work / "packets.txt")


if __name__ == "__main__":
    expected = os.getenv("GLOWBERRY_WIRE_VIEWERS")
    if expected:
        work = Path(tempfile.mkdtemp(prefix="wire-viewers-"))
        record(work, str(Path(sys.argv[1]).resolve()))
        if Path(expected).read_bytes() != (work / "packets.txt").read_bytes():
            sys.exit(f"wire packets differ, see {work}")
        shutil.rmtree(work)
        print("matches vanilla")
    else:
        record(Path(sys.argv[1]).resolve(), *sys.argv[2:])
