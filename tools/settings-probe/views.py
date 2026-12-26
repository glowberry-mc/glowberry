"""Record the last entities visible to clients with different view distances."""
import io
import json
import os
from pathlib import Path
import struct
import sys
import tempfile
import time

from settings import Player, Server, compare, data, number, rcon


def record(work, binary):
    registry = json.loads((data / "reports/registries.json").read_text())
    kinds = {entry["protocol_id"]: name for name, entry in registry["minecraft:entity_type"]["entries"].items()}
    with Server(work / "server", binary, view_distance=10, simulation_distance=10) as server:
        console = rcon(server)
        clients = [Player(server.port, f"Test{view}", watched=("add_entity",), view=view)
                   for view in (2, 3, 5, 10)]
        for line in ("gamemode creative @a", "gamerule spawn_mobs false", "tp @a 0 100 0"):
            console.run(line)
        # The tracker only considers chunks the viewer has already received.
        time.sleep(5)
        for client in clients:
            client.heard.clear()
        for row, kind in enumerate(("arrow", "pig", "armor_stand", "item")):
            extra = ',Item:{id:"stone"}' if kind == "item" else ""
            for edge in (32, 48, 64, 80, 96, 160):
                for x in (edge, edge + 1):
                    console.run(f"summon {kind} {x} {110 + row * 10} 0 {{NoGravity:1b,NoAI:1b{extra}}}")
        time.sleep(2)
        trace = {}
        for client in clients:
            client.close()
            seen = {}
            for _, packet, body in client.heard:
                if packet == "add_entity":
                    stream = io.BytesIO(body)
                    number(stream)
                    stream.read(16)
                    kind = kinds[number(stream)]
                    x = struct.unpack(">d", stream.read(8))[0]
                    seen.setdefault(kind, []).append(x)
            trace[client.name] = {kind: sorted(xs) for kind, xs in seen.items()}
        return trace


if __name__ == "__main__":
    if recording := os.getenv("GLOWBERRY_VIEW_TRACE"):
        with tempfile.TemporaryDirectory() as temp:
            actual = record(Path(temp), str(Path(sys.argv[1]).resolve()))
            sys.exit(bool(compare("views", json.loads(Path(recording).read_text()), actual)))
    work = Path(sys.argv[1]).resolve()
    work.mkdir(parents=True, exist_ok=True)
    (work / "views.json").write_text(json.dumps(record(work, None), indent=2) + "\n")
