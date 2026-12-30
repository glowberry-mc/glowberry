"""Compare which commands survive a read-only score write and who hears the failure."""
import io
import time

from command_targets import Client, FLAT, Server, compare, flatten, pack, text
from replies import components


def mark(word):
    return f'data modify storage p:run log append value "{word}"'


def record(work, binary):
    fail = "scoreboard players operation a x >< b hp"
    store = "execute store result score b hp run "
    files = {
        "p:bad": "\n".join((mark("before"), fail, mark("after"))),
        "p:outer": "\n".join((mark("outer"), "function p:bad", mark("end"))),
        "p:returning": "\n".join(("return run " + fail, mark("after"))),
        "p:store": "\n".join((store + "return 3", mark("after"))),
        "p:value": "return 3",
        "p:call": "\n".join((store + "function p:value", mark("after"))),
        "p:wait": "\n".join((store + "locate poi minecraft:lodestone", mark("after"))),
        "p:edit": "\n".join((store + "setblock 2 -60 2 stone", mark("after"))),
        "p:tick": "\n".join(("execute if data storage p:run next run function p:next",
                              "execute if data storage p:run start run function p:first")),
        "p:first": "\n".join(("data remove storage p:run start", "data modify storage p:run next set value 1",
                               "function p:bad", mark("end"))),
        "p:next": "data remove storage p:run next\n" + mark("next"),
        "#minecraft:tick": ["p:tick"],
    }
    pack(work / "world/datapacks", "failures", files)
    server = Server(work, io.StringIO(), binary, **FLAT, **{"function-permission-level": 4})
    rows = []
    try:
        server.join()
        bob = Client(server.port, "Bob")
        server.do("tp @a 0 -60 0")
        server.do("scoreboard objectives add x dummy")
        server.do("scoreboard objectives add hp health")
        server.do("gamerule command_block_output false")
        server.do("gamerule command_blocks_work true")

        def check(line, until=None, deferred=False):
            server.do("data modify storage p:run log set value []")
            replies = [components(text(b)) for b in server.run(line)]
            for reply in replies:
                if reply.get("translate") == "commands.schedule.created.function":
                    reply["with"].pop()  # Absolute game time depends on login.
            if deferred and "command.failed" not in str(replies):
                body = server.client.until("system_chat")
                replies.append(components(text(body[:-1])))
            deadline = time.monotonic() + 10
            while True:
                for body in server.run("data get storage p:run log"):
                    if b"commands.data.storage.query" in body:
                        log = flatten(text(body)["with"][-1])
                    else:
                        replies.append(components(text(body)))
                if not until or until in log:
                    break
                if time.monotonic() > deadline:
                    raise AssertionError((line, log))
                server.idle(0.05)
            rows.append([line, replies, log])

        for name in ("bad", "outer", "returning", "store", "call", "edit"):
            check("function p:" + name)
        check("execute as @a store result score @s hp run function p:missing")
        check("execute store result score b hp run function p:value")
        check("function p:wait", deferred=True)
        server.do("scoreboard objectives add delayed health")
        server.do("tp Bob 3 -60 0")
        check("execute as @a[sort=nearest] store result score @s delayed run locate poi minecraft:lodestone",
              deferred=True)
        check("schedule function p:bad 1t", "before")
        check("data modify storage p:run start set value 1", "next")
        server.do('setblock 5 -60 4 chain_command_block[facing=east]{Command:\'' + mark("chain") + '\',auto:1b}')
        check('setblock 4 -60 4 command_block[facing=east]{Command:"function p:bad",auto:1b}', "chain")
        reply, = server.run("data get block 4 -60 4 LastOutput")
        output = flatten(text(reply)["with"][-1])
        rows.append(["block", output.count("command.failed"), "Cannot modify read-only score" in output])
        check("scoreboard players get Bob delayed")
        bob.close()
    finally:
        server.stop()
    return rows


if __name__ == "__main__":
    compare(record, "GLOWBERRY_COMMAND_FAILURES", "failures.json", 1)
