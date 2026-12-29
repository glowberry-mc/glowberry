"""Count world ticks between sprint start and report, even on a running world."""
import io
import sys

from command_values import compare
from locations import FLAT, Server, flatten, root, string, text

sys.path.insert(0, str(root / "tools/datapack-probe"))
from functions import pack  # noqa: E402


def record(work, binary):
    files = {"#minecraft:tick": ["p:count"], "p:count": 'tellraw @a "world tick"'}
    setups = {"stop": ["tick sprint 10000", "tick sprint stop"],
              "restart": ["tick sprint 10000", "tick sprint 10"],
              "steps": ["tick step 5", "tick sprint 1"]}
    for key, lines in setups.items():
        files["p:" + key] = "\n".join(
            f"execute store result storage p:s n{i} int 1 run {line}" for i, line in enumerate(lines))
    pack(work / "world/datapacks", "sprints", files)
    server = Server(work, io.StringIO(), binary, **FLAT, **{"function-permission-level": 4})
    rows = []
    try:
        alice = server.join()
        server.do("tick rate 10")
        for frozen in (True, False):
            for case in [0, 1, 10, 100, "stop", "restart", "steps"]:
                if not frozen and case == "steps":
                    continue
                server.do("tick freeze" if frozen else "tick unfreeze")
                server.do("data merge storage p:s {n0:-1,n1:-1}")
                command = (f"function p:{case}" if case in setups else
                           f"execute store result storage p:s n0 int 1 run tick sprint {case}")
                alice.send("chat_command", string(command))
                alice.send("chat_command", string("list"))
                events = []
                ticks = None
                listed = False
                while True:
                    packet, body = alice._read_packet()
                    if packet in ("ticking_state", "ticking_step"):
                        events.append([packet, body.hex()])
                        if ticks is None:
                            ticks = 0
                    if packet == "system_chat":
                        if b"commands.list.players" in body:
                            listed = True
                        if b"world tick" in body and ticks is not None:
                            ticks += 1
                        if b"commands.tick.sprint.report" in body:
                            print(case, text(body[:-1]), flush=True)
                            events.append(["report", ticks])
                        if b"commands.tick.status.sprinting" in body:
                            events.append(["sprinting"])
                    if listed and (case in (0, "stop") or any(e[0] == "report" for e in events)
                                   and events[-1][0] == "ticking_state"):
                        break
                server.idle(0.7 if case == "steps" else 0.15)
                values = []
                for key in ("n0", "n1"):
                    replies = server.run(f"data get storage p:s {key}")
                    result, = [text(b) for b in replies if b"commands.data.storage.query" in b]
                    values.append(flatten(result["with"][-1]))
                rows.append([frozen, case, values, events])
                print(rows[-1], flush=True)
    finally:
        server.stop()
    return rows


if __name__ == "__main__":
    compare(record, "GLOWBERRY_SPRINT_TRACE", "sprints.json", 2)
