"""Compare scoreboard operation feedback and visible score changes in wire order."""
import io

from command_values import compare
from locations import Client, FLAT, Server, flatten, string, text
from replies import components


def operation(server, line):
    client = server.client
    server.do("data merge storage p:out {ok:-999,n:-999}")
    client.send("chat_command", string("execute store success storage p:out ok int 1 "
                                       "store result storage p:out n int 1 run " + line))
    client.send("chat_command", string("list"))
    result = []
    while True:
        name, body = client._read_packet()
        if name == "set_score":
            result.append(body.hex())
        elif name == "system_chat":
            if b"commands.list.players" in body:
                reply, = server.run("data get storage p:out")
                fields = flatten(text(reply)["with"][-1]).strip("{}")
                return [line, result, dict(pair.split(": ") for pair in fields.split(", "))]
            result.append(components(text(body[:-1])))


def record(work, binary):
    server = Server(work, io.StringIO(), binary, **FLAT)
    rows = []
    try:
        server.join()
        bob, cal = Client(server.port, "Bob"), Client(server.port, "Cal")
        server.do("tp Bob 1 -60 0")
        server.do("tp Cal 3 -60 0")
        server.do("scoreboard objectives add x dummy")
        server.do("scoreboard objectives setdisplay sidebar x")
        for line in ("* x = input x", "output x = * x", "output x = @a[tag=absent] x"):
            rows.append(operation(server, "scoreboard players operation " + line))
        players = "@a[name=!Alice,sort=nearest,x=0,y=-60,z=0]"
        for op in ("=", "+=", "-=", "*=", "/=", "%=", "<", ">", "><"):
            for who in ("@a[tag=absent]", "Bob", players):
                server.do("scoreboard players set Bob x 4")
                server.do("scoreboard players set Cal x -3")
                server.do("scoreboard players set input x 2")
                line = f"scoreboard players operation {who} x {op} input x"
                rows.extend(operation(server, line) for _ in range(2))
            server.do("scoreboard players set Bob x 4")
            server.do("scoreboard players set Cal x 0")
            server.do("scoreboard players set output x 17")
            rows.append(operation(server, f"scoreboard players operation output x {op} {players} x"))
            rows.append(operation(server, "scoreboard players get output x"))
        for line in ("new x = missing x", "new x += missing x", "new x >< missing x",
                     "other x /= zero x", "other x = zero x", "Bob x >< Bob x",
                     "left x >< right x", "same x >< same x", "new x >< unseen x"):
            rows.append(operation(server, "scoreboard players operation " + line))
        bob.close()
        cal.close()
    finally:
        server.stop()
    return rows


if __name__ == "__main__":
    compare(record, "GLOWBERRY_COMMAND_SCORES", "scores.json", 1)
