"""Which selectors see a multipart body and what a command can do with a part."""
import io
import re

from command_values import compare
from locations import FLAT, Server, field, flatten, text


def record(work, binary):
    server = Server(work, io.StringIO(), binary, **FLAT)
    rows = []
    try:
        server.join()
        for command in ("gamemode creative", "tp @s 0 -58 0", "tick freeze",
                        'summon ender_dragon 0 10 0 {NoAI:1b,Tags:["root"]}', "tick step 2"):
            server.do(command)
        server.idle(1)
        part = "@e[type=ender_dragon,tag=!root,distance=..100,limit=1]"

        def ask(command):
            server.do("data merge storage probe:out {ok:-1,n:-1}")
            replies = [text(b) for b in server.run("execute store success storage probe:out ok int 1 "
                                                   "store result storage probe:out n int 1 run " + command)]
            result = [field(server, "storage probe:out", k) for k in ("ok", "n")]
            keys = [r.get("translate") or r.get("extra", [{}])[0].get("translate") for r in replies]
            rows.append([command, result, keys])
            print(rows[-1], replies, flush=True)
            return replies

        for query in ("@e", "@e[type=ender_dragon]", "@e[distance=0..]", "@e[distance=..100]",
                      "@e[dx=100,dy=100,dz=100]", "@e[type=ender_dragon,distance=..100]",
                      "@e[type=!player,distance=..100,limit=3]", "@e[type=!player,distance=..100,sort=nearest,limit=2]",
                      "@e[type=!player,distance=..100,sort=furthest,limit=2]",
                      "@e[type=!player,distance=..100,nbt={Air:300s}]", "@e[distance=..100,tag=root]",
                      '@e[distance=..100,name="Ender Dragon"]', "@n[type=ender_dragon,tag=!root]",
                      "@n[type=ender_dragon,distance=..100,tag=!root]"):
            ask("execute if entity " + query)
        reply = ask("data get entity " + part)
        uuid = reply[0]["with"][0]["insertion"]
        ask("execute if entity " + uuid)
        rows[-1][0] = "execute if entity <part UUID>"
        for command in ("data get entity P Pos", "tag P add wing", "tag P add wing", "tag P list",
                        "execute if entity @e[distance=..100,tag=wing]",
                        "execute as P run data get entity @s Tags", "execute at P if entity @s[distance=..1]",
                        "execute positioned as P if entity @e[distance=..1,tag=wing]",
                        "execute as P on vehicle run data get entity @s Pos",
                        "effect give P speed", "damage P 4", "data get entity @e[tag=root,limit=1] Health",
                        "ride P mount Alice", "ride Alice mount P", "ride Alice dismount",
                        "ride P dismount", "tp P 1 5 2", "data get entity P Pos", "kill P",
                        "execute if entity @e[distance=..100,type=ender_dragon]"):
            reply = ask(re.sub(r"\bP\b", part, command))
            if command.endswith((" Pos", " Health")) and reply and "with" in reply[0]:
                rows[-1].append(flatten(reply[0]["with"][-1]))
    finally:
        server.stop()
    return rows


if __name__ == "__main__":
    compare(record, "GLOWBERRY_COMMAND_PARTS", "parts.json", 1)
