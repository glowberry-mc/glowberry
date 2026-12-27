"""Record diagnostics permissions with five clients on a stock dedicated server."""
import json
from pathlib import Path
import sys

from gamerules import Client, connect_when_ready, error_head, free_port, start_server, stop_server, string, sync_all, var


def record(work):
    work.mkdir(parents=True)
    port = free_port()
    proc, log = start_server(work, port, None)
    clients = []
    try:
        clients.append(connect_when_ready(port, "Op0", proc, work))
        clients.extend(Client(port, f"Op{level}") for level in range(1, 5))
        sync_all(proc, clients)
        with (work / "permissions.tsv").open("w") as out:
            for line in ("debug stop", "debug function test:missing", "perf stop"):
                for level, client in enumerate(clients):
                    client.clear()
                    client.send("chat_command", string(line))
                    client.barrier()
                    print(level, line, json.dumps(error_head(client.chats)), sep="\t", file=out)
        for client in clients:
            client.clear()
            client.send("debug_subscription_request", var(1) + var(0))
        for _ in range(5):
            for client in clients:
                client.barrier()
        with (work / "charts.tsv").open("w") as out:
            for level, client in enumerate(clients):
                print(level, sum(row[0] == "debug_sample" for row in client.reactive), sep="\t", file=out)
        sync_all(proc, clients, "tp @a 0 -60 0", "gamerule spawn_mobs false", "kill @e[type=!player]")
        for client in clients:
            client.clear()
            client.send("debug_subscription_request", var(2) + var(14) + var(15))
            client.barrier()
        with (work / "events.tsv").open("w") as out:
            hit = "damage @e[tag=target,limit=1] 1"
            for line in ("tick freeze", "setblock 1 -60 1 stone",
                         "summon pig 2 -60 2 {Tags:[target],NoAI:1b}", hit,
                         "setblock 5 -60 2 sculk_sensor",
                         "summon pig 3 -60 2 {Tags:[second],NoAI:1b}",
                         "damage @e[tag=second,limit=1] 1", "setblock 1 -60 1 air destroy",
                         "kill @e[tag=target]"):
                sync_all(proc, clients, line)
                for level, client in enumerate(clients):
                    client.barrier()
                    events = [body for kind, body, *_ in client.reactive if kind == "debug/event"]
                    print(level, line, *events, sep="\t", file=out)
                    client.clear()
    finally:
        for client in clients:
            client.close()
        stop_server(proc, log)


if __name__ == "__main__":
    record(Path(sys.argv[1]).resolve())
