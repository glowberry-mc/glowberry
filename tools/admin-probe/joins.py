"""Join announcements, command replies and the corresponding server log."""
import io
import json
import os
from pathlib import Path
import re
import sys
import tempfile

from tick_end import Client, number, run, string


class Listener(Client):
    def __init__(self, port, name):
        self.arrival = []
        super().__init__(port, name)

    def _read_packet(self, auto_accept_tp=True):
        name, body = super()._read_packet(auto_accept_tp)
        if self.phase == "play":
            if name == "system_chat" and b"multiplayer.player.joined" in body:
                self.arrival.append("joined")
            elif name == "player_info_update":
                buf = io.BytesIO(body[1:])
                if body[0] & 1:
                    count = number(buf)
                    buf.read(16)
                    self.arrival.append([name, count, buf.read(number(buf)).decode() if count else None])
            elif name in ("login", "commands", "player_position", "add_entity"):
                self.arrival.append(name)
        return name, body


def visit(connect, sync):
    alice = connect()
    alice.barrier()
    first = alice.arrival.copy()
    sync(alice, "op Alice", "gamerule spawn_mobs false", "gamerule respawn_radius 0")
    alice.arrival.clear()
    bob = connect("Bob")
    bob.until("add_entity")
    alice.until("add_entity")
    alice.barrier()
    result = [first, bob.arrival, alice.arrival.copy()]
    for mode in ("peaceful", "easy", "normal", "hard"):
        line = "difficulty " + mode
        sync(alice, line, line)
        alice.send("chat_command", string(line))
        reply = alice.until("system_chat", b"commands.difficulty.failure")
        result.append(re.findall(rb"options\.difficulty\.\w+", reply)[0].decode())
    sync(alice, 'tellraw Bob "PrivateMarker"', "advancement grant Bob only story/mine_stone",
         "kill Bob")
    bob.until("player_combat_kill")
    bob.close()
    alice.until("system_chat", b"multiplayer.player.left")
    carol = connect("Carol")
    carol.barrier()
    sync(alice, "team add hidden", "team join hidden Carol",
         "team modify hidden deathMessageVisibility never", "kill Carol")
    carol.barrier()
    carol.close()
    sync(alice, "gamerule show_death_messages false", "gamerule show_advancement_messages false",
         "advancement grant Alice only story/mine_stone", "kill Alice")
    alice.close()
    return result


if __name__ == "__main__":
    replay = os.getenv("GLOWBERRY_JOIN_TRACE")
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp) if replay else Path(sys.argv[1]).resolve()
        work = folder / "visit"
        trace = run(work, str(Path(sys.argv[1]).resolve()) if replay else None, visit, Listener)
        log = (work / "console.log").read_text()
        trace.append(re.findall(r"(?:Bob|Alice) (?:joined the game|was killed|has made the advancement .*?\])"
                                r"|Bob left the game|Carol was killed|PrivateMarker|already set to \w+", log))
        print(trace)
        if replay:
            expected = json.loads((Path(replay) / "joins.json").read_text())
            if trace != expected:
                raise AssertionError(expected)
        else:
            (folder / "joins.json").write_text(json.dumps(trace) + "\n")
