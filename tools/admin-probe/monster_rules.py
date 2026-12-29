"""Exercise the live monster setting through commands, management and restart."""
from contextlib import closing
from pathlib import Path
import os
import socket
import sys

from command_values import compare
from tick import Probe

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "remote-probe"))
from clients import Management, SECRET


def step(p, ticks):
    end = p.clock() + ticks
    p.do(f"tick step {ticks}")
    p.idle(ticks / 100)
    while (now := p.clock()) < end:
        p.idle(.05)
    assert now == end, (now, end)


def record(work, binary):
    rows = []
    os.environ["GLOWBERRY_WORLD"] = "world"
    for restart in (False, True):
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        settings = {"management-server-enabled": "true", "management-server-host": "127.0.0.1",
                    "management-server-port": port, "management-server-secret": SECRET,
                    "management-server-tls-enabled": "false", "difficulty": "normal"}
        with (work / "commands.txt").open("a") as log:
            p = Probe(work / "server", log, binary, None, **settings)
            try:
                p.join()
                for line in ("tick freeze", "tick rate 100", "gamemode creative", "tp @s 152 -60 152",
                             "gamerule advance_time false", "time set midnight", "gamerule mob_drops false"):
                    p.do(line)
                p.idle(2)

                def sample(label):
                    p.do("kill @e[type=!player]")
                    step(p, 40)
                    # Slimes can split after /kill. Only count fresh night spawns.
                    count = sum(p.number(f"execute if entity @e[type={kind},distance=..130]")
                                for kind in ("skeleton", "creeper", "zombie"))
                    print(label, count, flush=True)
                    rows.append([label, count > 0])

                if restart:
                    sample("restart")
                    continue
                with closing(Management(port)) as panel:
                    def remote(method, value):
                        p.flush()
                        reply = panel.call(method, [value])
                        print(method, reply, flush=True)
                        assert not isinstance(reply, dict) or "code" not in reply

                    sample("initial")
                    p.do("gamerule spawn_mobs false")
                    p.do("difficulty hard")
                    p.do("gamerule spawn_mobs true")
                    sample("difficulty with spawning off")
                    p.do("difficulty hard")
                    p.do("gamerule spawn_monsters true")
                    sample("unchanged values")
                    remote("serversettings/difficulty/set", "hard")
                    sample("remote same difficulty")
                    p.do("gamerule spawn_mobs false")
                    remote("serversettings/difficulty/set", "easy")
                    p.do("gamerule spawn_mobs true")
                    sample("remote change")
                    for enabled in (False, True):
                        remote("gamerules/update", {"key": "minecraft:spawn_monsters", "value": enabled})
                    sample("remote toggle")
                    p.do("gamerule spawn_mobs false")
                    p.do("gamerule spawn_monsters false")
                    p.do("gamerule spawn_monsters true")
                    p.do("gamerule spawn_mobs true")
                    sample("toggle with spawning off")
                    p.do("execute in the_nether run difficulty normal")
                    sample("Nether change")
                    p.do("gamerule spawn_mobs false")
                    p.do("execute in the_end run difficulty hard")
                    p.do("gamerule spawn_mobs true")
                    sample("End change")
            finally:
                p.stop()
    return rows


if __name__ == "__main__":
    compare(record, "GLOWBERRY_MONSTER_RULES", "rules.json", 1)
