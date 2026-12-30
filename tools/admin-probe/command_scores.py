"""Compare scoreboard operation feedback and visible score changes in wire order."""
import io

from command_values import compare
from locations import Client, FLAT, Server, flatten, payload, string, text
from replies import components
from tick_end import number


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
            # Compound keys have no wire order guarantee.
            stream = io.BytesIO(body)
            holder = stream.read(number(stream)).decode()
            objective = stream.read(number(stream)).decode()
            value = number(stream)
            display = payload(stream, stream.read(1)[0]) if stream.read(1) == b"\x01" else None
            result.append([holder, objective, value, display, stream.read().hex()])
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
        for line in ("execute if score * x matches 0", "execute store result score * x run list"):
            rows.append(operation(server, line))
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
        server.do("scoreboard players set Bob x 4")
        server.do("scoreboard players set Cal x 0")
        server.do("scoreboard players set output x 17")
        for line in (f"execute as {players} run scoreboard players operation output x /= @s x",
                     "scoreboard players get output x",
                     "execute store result score output x run scoreboard players operation output x += Bob x",
                     "execute store success score output x run scoreboard players operation output x /= Cal x",
                     "execute store result score output x run scoreboard players get Cal x"):
            rows.append(operation(server, line))

        for who in ("Bob", "Cal", players, players, "fresh"):
            rows.append(operation(server, f"scoreboard players set {who} x 4"))
        rows.append(operation(server, "scoreboard players set Cal x 5"))
        rows.append(operation(server, f"scoreboard players set {players} x 4"))
        for who in ("fresh", "fresh", players, players, "new_zero"):
            rows.append(operation(server, f"scoreboard players set {who} x 0"))
        server.do("scoreboard objectives modify x displayautoupdate true")
        server.do("team add t")
        server.do("team join t " + players)
        for name in ("Bob", "Cal"):
            server.do(f"scoreboard players set {name} x 4")
        for colour, line in (("red", "scoreboard players operation Bob x = Cal x"),
                             ("blue", "scoreboard players operation Bob x >< Cal x"),
                             ("green", "execute store result score Bob x run scoreboard players get Cal x")):
            server.do("team modify t color " + colour)
            rows.extend(operation(server, line) for _ in range(2))

        for key, criterion in (("hp", "health"), ("food", "food"), ("air", "air"),
                               ("xp", "xp"), ("lvl", "level"), ("armor", "armor")):
            server.do(f"scoreboard objectives add {key} {criterion}")
            rows.append(operation(server, f"scoreboard players get Bob {key}"))
        for name, value in (("Bob", 7), ("missing", 0)):
            server.do(f"scoreboard players set {name} x {value}")
            for line in (f"operation {name} x >< {name} hp", f"get {name} x", f"get {name} hp"):
                rows.append(operation(server, "scoreboard players " + line))
        for line in ("execute store result score Bob hp run scoreboard players get Cal x",
                     "scoreboard players get Bob hp",
                     "scoreboard players set Bob x 0", "scoreboard players add Bob x 0",
                     "scoreboard players remove Bob x 0",
                     f"execute as {players} run scoreboard players operation @s x >< @s hp"):
            rows.append(operation(server, line))
        rows.append(operation(server, "scoreboard players get Cal x"))
        server.do("experience add Bob 2 levels")
        server.idle(0.5)
        rows.append(operation(server, "scoreboard players get Bob lvl"))
        bob.close()
        cal.close()
    finally:
        server.stop()
    return rows


if __name__ == "__main__":
    compare(record, "GLOWBERRY_COMMAND_SCORES", "scores.json", 1)
