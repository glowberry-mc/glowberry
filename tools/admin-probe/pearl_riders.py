"""A thrown pearl, its passenger and the player file that holds both."""
import hashlib
from pathlib import Path
import struct
import sys

from tick import Probe, var


def inspect(p):
    p.ask("data get entity @e[type=ender_pearl,limit=1]")
    p.ask("data get entity @e[type=pig,limit=1] Pos")
    p.ask("execute as @e[type=pig] on vehicle run data get entity @s Pos")
    p.ask("data get entity Alice ender_pearls")


def launch(p):
    p.join()
    p.join("Bob")
    p.do("gamerule spawn_mobs false")
    p.do("tp Alice 8 100 8")
    p.do("tp Bob 9 100 8")
    p.do("item replace entity Alice weapon.mainhand with ender_pearl 10")
    p.do("tick freeze")
    p.idle(1)
    p.client.send("use_item", var(0) + var(1) + struct.pack(">ff", 0, -80))
    p.idle(0.5)
    p.ask("summon pig 8 100 8 {NoAI:1b}")
    p.ask("ride @e[type=pig,limit=1] mount @e[type=ender_pearl,limit=1]")
    inspect(p)


def record(folder, mode):
    folder.mkdir(parents=True)
    with (folder / "trace.tsv").open("w") as out:
        def server():
            return Probe(folder / "server", out, None, None, **{"allow-flight": "true"})

        p = server()
        try:
            launch(p)
            if mode == "impact":
                p.do("tick step 2")
                p.idle(0.5)
                inspect(p)
                return
            if mode == "logout":
                p.part("Alice")
                p.client = None
                p.idle(1)
                p.join()
                p.idle(1)
                inspect(p)
                return
            # Keep Alice connected until the server saves the whole world.
            p.do("save-all flush")
            p.idle(2)
            p.console("stop")
            p.process.wait(timeout=120)
            p.client = None
        finally:
            p.stop()

        p = server()
        try:
            p.ready()
            p.console("tick freeze")
            p.join()
            p.idle(1)
            inspect(p)
            p.ask("ride @e[type=pig,limit=1] mount @e[type=ender_pearl,limit=1]")
            p.ask("execute as @e[type=ender_pearl] in the_nether run tp @s 10 80 10")
            p.idle(2)
            inspect(p)
            p.ask("execute in the_nether as @e[type=pig] on vehicle run data get entity @s Pos")
            uid = bytearray(hashlib.md5(b"OfflinePlayer:Alice").digest())
            uid[6] = uid[6] & 15 | 48
            uid[8] = uid[8] & 63 | 128
            owner = ",".join(map(str, struct.unpack(">iiii", uid)))
            p.ask(f"summon ender_pearl 10 100 10 {{NoGravity:1b,Owner:[I;{owner}],"
                  'Passengers:[{id:"minecraft:pig",NoAI:1b}]}')
            inspect(p)
            p.do("tick step 1")
            p.idle(0.5)
            inspect(p)
        finally:
            p.stop()


if __name__ == "__main__":
    for mode in ("impact", "logout", "restart"):
        record(Path(sys.argv[1]).resolve() / mode, mode)
