"""Check empty arguments, trailing spaces and mixed-case criterion completions."""
import io
import json
import sys

from command_values import FLAT, Server, compare, components, field, string, text, var
from locations import root

sys.path.insert(0, str(root / "tools/datapack-probe"))
from functions import pack

LINES = [
    "scoreboard objectives add  dummy", "scoreboard objectives list",
    "scoreboard objectives add  dummy fake", "scoreboard objectives list",
    "scoreboard players set Bob  5", "scoreboard players list Bob",
    "execute if score Bob  matches 1", "execute if score Bob  matches 5",
    'team add  "foo"', "team list", "team add  foo", "team join  Bob", "team list",
    "ban-ip  192.0.2.4", "banlist ips", "execute align  run say hi",
    "team add blue ", "scoreboard objectives add red dummy ", "team list ",
    "scoreboard objectives list ", "scoreboard players set Bob  1 ",
    "team list", "scoreboard objectives list",
]


def record(work, binary):
    pack(work / "world/datapacks", "mixed", {
        "data/probe/advancement/mixed.json": json.dumps({
            "criteria": {"MixedCase": {"trigger": "minecraft:impossible"}}
        })
    })
    server = Server(work, io.StringIO(), binary, **FLAT)
    rows = []
    try:
        alice = server.join()
        for prefix in ["", "m", "Mixed", "mixedc"]:
            line = "advancement grant @s only probe:mixed " + prefix
            alice.send("command_suggestion", var(1) + string("/" + line))
            rows.append(["offer", line, alice.until("command_suggestions").hex()])
        for line in LINES:
            server.do("data merge storage probe:out {ok:-999,n:-999}")
            replies = server.run("execute store success storage probe:out ok int 1 "
                                 f"store result storage probe:out n int 1 run {line}")
            rows.append(["store", line, [components(text(body)) for body in replies],
                         [field(server, "storage probe:out", k) for k in ("ok", "n")]])
    finally:
        server.stop()
    return rows


if __name__ == "__main__":
    compare(record, "GLOWBERRY_COMMAND_SPACES", "spaces.json", 2)
