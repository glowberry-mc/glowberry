"""Join announcements, command replies and the corresponding server log."""
import io
import json
import os
from pathlib import Path
import re
import struct
import sys
import tempfile

from tick_end import Client, number, run, string, var


class Listener(Client):
    def __init__(self, port, name):
        self.arrival = []
        self.combat = []
        self.bundle = None
        self.shots = []
        self.pongs = []
        self.returns = []
        self.landings = []
        self.previous = None
        super().__init__(port, name)

    def _read_packet(self, auto_accept_tp=True):
        name, body = super()._read_packet(auto_accept_tp)
        if self.phase == "play":
            if name in ("add_entity", "projectile_power"):
                assert self.bundle is not None, name
            if name == "bundle_delimiter":
                assert not body
                if self.bundle is None:
                    self.bundle = []
                else:
                    if "projectile_power" in self.bundle:
                        self.shots.append(self.bundle)
                    self.bundle = None
            elif self.bundle is not None:
                self.bundle.append(name)
                if name in ("set_entity_motion", "projectile_power"):
                    buf = io.BytesIO(body)
                    self.bundle.append(number(buf))
                    if name == "projectile_power":
                        self.bundle.append(buf.read().hex())
            if name == "add_transient_block":
                assert self.previous == ("block_update", body)
                self.landings.append(body.hex())
            elif name == "set_player_inventory":
                self.returns.append(body.hex())
            self.previous = name, body
            if name in ("server_data", "pong_response"):
                (self.arrival if name == "server_data" else self.pongs).append([name, body.hex()])
            elif name in ("player_combat_enter", "player_combat_end"):
                self.combat.append([name, body.hex()])
            elif name in ("damage_event", "player_combat_kill"):
                self.combat.append(name)
            elif name == "system_chat" and b"multiplayer.player.joined" in body:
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
    for value in (-1, 0, 0x123456789abcdef):
        alice.send("ping_request", struct.pack(">q", value))
    alice.barrier()
    first = alice.arrival.copy()
    sync(alice, "op Alice", "gamerule spawn_mobs false", "gamerule respawn_radius 0")
    alice.arrival.clear()
    bob = connect("Bob")
    bob.until("add_entity")
    alice.until("add_entity")
    alice.barrier()
    result = [first, bob.arrival.copy(), alice.arrival.copy(), alice.pongs]
    sync(alice, "tp Alice 0 -60 0", "tp Bob 1 -60 0", "tick freeze",
         "summon fireball 0 -57 2 {Tags:[ball],acceleration_power:0.34d}", "tick step 2")
    alice.check_alive()
    bob.check_alive()
    sync(alice, "data merge entity @e[tag=ball,limit=1] {Motion:[0.01d,0d,0d],acceleration_power:0.42d}",
         "tick step 6")
    for viewer in (alice, bob):
        viewer.check_alive()
        motion, first_id, power, second_id, value = viewer.shots[0]
        assert first_id == second_id
        result.append([motion, power, value])
    sync(alice, "kill @e[tag=ball]", "tick unfreeze", "setblock 3 -58 0 gravel",
         "item replace entity Alice hotbar.0 with stone 4")
    for viewer in (alice, bob):
        viewer.until("add_transient_block")
        result.append(viewer.landings.copy())
    for slot in (36, 1):
        alice.send("container_click", var(0) + var(0) + struct.pack(">hb", slot, 0) + bytes(3))
        alice.barrier()
    alice.send("container_close", var(0))
    alice.barrier()
    result.append(alice.returns)
    for mode in ("peaceful", "easy", "normal", "hard"):
        line = "difficulty " + mode
        sync(alice, line, line)
        alice.send("chat_command", string(line))
        reply = alice.until("system_chat", b"commands.difficulty.failure")
        result.append(re.findall(rb"options\.difficulty\.\w+", reply)[0].decode())
    sync(alice, 'tellraw Bob "PrivateMarker"', "advancement grant Bob only story/mine_stone",
         "damage Bob 1 minecraft:player_attack by Alice", "kill Bob")
    bob.until("player_combat_kill")
    bob.barrier()
    result.extend([alice.combat.copy(), bob.combat.copy()])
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
