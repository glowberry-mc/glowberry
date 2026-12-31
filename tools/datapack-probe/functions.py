"""Record functions, /return and /schedule on offline dedicated servers.

Usage: functions.py <fresh directory> <run|macros|limits|depth|forks|ticks|loading|levels|high_levels|bad_levels|contexts|queues|pending|long|overflow_calls|
                    overflow_lines|overflow_tags|overflow_ifs> [server binary]
Set GLOWBERRY_SERVER_JAR to use another jar. Give a server binary to drive it
instead of vanilla, for reading the two side by side.

Rows are those of the admin probe's locations.py. `value` is a command run
under two stores, followed by its success and result, or -1 for a store that
was never written. `storage` sets command storage, `heard` is chat the server
sent on its own and `log` is a line of the server's own log.
"""
import json
import os
from pathlib import Path
import re
import shutil
import socket
import struct
import sys
import time
from zipfile import ZipFile

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "admin-probe"))
from locations import FLAT, Server, flatten, saved, text  # noqa: E402
from tick_end import root, string, var, version  # noqa: E402

MAJOR = 129


def pack(folder, name, files, meta=None):
    """Write a pack. Function lines are given as one string per file."""
    base = folder / name
    base.mkdir(parents=True)
    meta = meta or {"pack": {"description": name, "min_format": MAJOR, "max_format": MAJOR}}
    (base / "pack.mcmeta").write_text(json.dumps(meta))
    for path, body in files.items():
        if path.startswith("#"):
            space, tag = path[1:].split(":")
            path = f"data/{space}/tags/function/{tag}.json"
            body = body if isinstance(body, (str, dict)) else {"values": body}
            body = body if isinstance(body, str) else json.dumps(body)
        elif ":" in path:
            space, tag = path.split(":")
            path = f"data/{space}/function/{tag}.mcfunction"
        file = base / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_bytes(body if isinstance(body, bytes) else body.encode())


def say(*words):
    return "\n".join(f'tellraw @a "{word}"' for word in words)


class Probe(Server):
    """Records every chat line in the order the client got it."""

    # Whether functions run a tick after a command, so batches must fit in one.
    prompt = False

    def __init__(self, work, out, binary, packs, **properties):
        world = work / "world/datapacks"
        if packs is not None:
            for name, files in packs.items():
                pack(world, name, files)
            # The replay opens a world with the same packs.
            shutil.copytree(world, work.parent / "packs" / work.name)
            out.write(f"world\t{work.name}\n")
        self.pending = []
        self.client = None
        super().__init__(work, out, binary, **FLAT, **properties)

    def vanilla(self):
        """Datagen's unpacked classes, when they are there, start far sooner."""
        jar = root / f"data/server-{version['id']}.jar"
        unpacked = root / "data/datagen-work"
        if os.getenv("GLOWBERRY_SERVER_JAR") or not unpacked.exists():
            return super().vanilla()
        with ZipFile(jar) as bundle:
            lists = {folder: bundle.read(f"META-INF/{folder}.list").decode() for folder in ("versions", "libraries")}
        jars = [unpacked / folder / line.split("\t")[2] for folder, lines in lists.items() for line in lines.splitlines() if line]
        # What piles up in the `overflow` modes takes gigabytes.
        return ["-Xmx3G", "-XX:TieredStopAtLevel=1", "-cp", os.pathsep.join(map(str, jars)), "net.minecraft.server.Main"]

    def later(self, command, done):
        """Queue a command. `done` gets the chat it sent. Rows keep their order."""
        self.pending.append((command, done))
        if len(self.pending) >= 40:
            self.flush()

    def flush(self):
        """Send what is queued in one write, with a mark after each that the
        feedback rules leave alone. A tick between a command and its mark would
        add what the tick said to the reply."""
        pending, self.pending = self.pending, []
        lines = [line for line, _ in pending if line is not None]
        early = []
        if lines:
            end = string('tellraw @s "probe end"')
            if self.prompt:
                # The answer comes as a tick ends, which leaves the batch a whole one.
                self.client.send("chat_command", end)
                early = self.said()
            self.client.send("chat_command", *(body for line in lines for body in (string(line), end)))
        for line, done in pending:
            replies = []
            if line is not None:
                replies, early = early + self.said(), []
            done(replies)

    def said(self):
        """The chat up to the next mark."""
        said = []
        while True:
            name, body = self.client._read_packet()
            if name != "system_chat":
                continue
            if b"probe end" in body:
                return said
            # The tick may announce one between a command and its reply.
            if b"chat.type.advancement." in body:
                continue
            said.append(body[:-1])

    def run(self, command):
        got = []
        self.later(command, got.extend)
        self.flush()
        return got

    def row(self, *cells):
        self.later(None, lambda _: Server.row(self, *cells))
        if self.client is None:
            self.flush()

    def do(self, line):
        self.row("do", line)
        if self.client:
            self.later(line, lambda _: None)
        else:
            self.console(line)

    def idle(self, seconds):
        self.flush()
        super().idle(seconds)

    def stop(self):
        self.flush()
        super().stop()

    def heard(self, kind, bodies):
        for body in bodies:
            Server.row(self, kind, body.hex(), json.dumps(text(body)))
            print("        ", kind, flat(body))

    def command(self, line):
        def done(replies):
            Server.row(self, "command", line)
            print(line)
            self.heard("reply", replies)
        self.later(line, done)

    def value(self, line):
        def done(replies):
            Server.row(self, "value", line)
            print("value", line)
            self.heard("reply", replies)
        got = []
        self.later("data merge storage probe:out {ok:-1,n:-1}", lambda _: None)
        self.later("execute store success storage probe:out ok int 1 "
                   f"store result storage probe:out n int 1 run {line}", done)
        for key in ("ok", "n"):
            self.later(f"data get storage probe:out {key}", lambda r: got.append(flatten(text(r[0])["with"][-1])))

        def outcome(_):
            Server.row(self, "outcome", *got)
            print("        ", got)
        self.later(None, outcome)

    def both(self, line):
        self.command(line)
        self.value(line)

    def store(self, name, snbt):
        self.later(f"data remove storage {name} a", lambda _: None)
        self.later(f"data merge storage {name} {snbt}", lambda _: None)
        self.row("storage", name, snbt)

    def where(self, label, target):
        """Where an entity is and which way it looks."""
        for key in ("Pos", "Rotation"):
            self.later(f"data get entity {target} {key}", lambda r, key=key: Server.row(
                self, "at", label, key, flatten(text(r[0])["with"][-1])))

    def listen(self, seconds):
        """Chat the server sends on its own."""
        self.flush()
        end = time.time() + seconds
        self.client.socket.settimeout(0.1)
        self.out.write(f"listen\t{seconds}\n")
        while time.time() < end:
            try:
                name, body = self.client._read_packet()
            except (TimeoutError, socket.timeout):
                continue
            if name == "system_chat":
                self.heard("heard", [body[:-1]])
        self.client.socket.settimeout(600)

    def logged(self, wanted=r"."):
        """The log so far, without times, thread names or stack frames."""
        self.flush()
        log = (self.work / "console.log").read_text(errors="replace")[self.began:]
        for line in log.splitlines():
            line = re.sub(r"^\[[\d:]+\] \[[^\]]*/(\w+)\]: ", r"\1 ", line)
            if re.match(r"\s*(at |\.\.\.|Unpacking|WARNING:)", line) or not re.search(wanted, line):
                continue
            self.row("log", line)
            print("   log", line)

    def complete(self, *lines):
        self.flush()
        for n, line in enumerate(lines, 1):
            self.client.send("command_suggestion", var(n) + string("/" + line))
            body = self.client.until("command_suggestions")
            self.out.write(f"complete\t{line}\t{body.hex()}\n")
            print("complete", line, body)


def flat(body):
    part = text(body)
    if isinstance(part, dict) and "translate" in part:
        return part["translate"], [flatten(w) for w in part.get("with", [])], part.get("extra", "")
    return flatten(part) if not isinstance(part, dict) else (part.get("text"), part.get("extra", ""))


BASIC = {
    "t:plain": say("plain 1", "plain 2"),
    "t:one": say("one"),
    "t:empty": "# nothing\n\n",
    "t:five": say("five") + "\nreturn 5\n" + say("unreachable"),
    "t:three": "return 3",
    "t:zero": "return 0",
    "t:minus": "return -3",
    "t:fail": say("fail") + "\nreturn fail\n" + say("unreachable"),
    "t:run_function": "return run function t:five\n" + say("unreachable"),
    "t:run_plain": "return run function t:plain\n" + say("after run_plain"),
    "t:run_empty": "return run function t:empty\n" + say("after run_empty"),
    "t:run_missing": "return run function t:missing\n" + say("after run_missing"),
    "t:run_tellraw": "return run tellraw @a \"told\"\n" + say("unreachable"),
    "t:run_count": "return run execute if entity @e[tag=p]\n" + say("unreachable"),
    "t:run_none": "return run execute if entity @e[tag=nobody]\n" + say("unreachable"),
    "t:run_error": "return run kill @e[tag=nobody]\n" + say("unreachable"),
    "t:run_return": "return run return 9\n" + say("unreachable"),
    "t:run_return_fail": "return run return fail\n" + say("unreachable"),
    "t:run_fork": "return run execute as @e[tag=p] run return 4\n" + say("unreachable"),
    "t:run_fork_function": "return run execute as @e[tag=p] run function t:who\n" + say("unreachable"),
    "t:run_fork_value": "return run execute as @e[tag=p] run function t:rank\n" + say("unreachable"),
    "t:run_fork_none": "return run execute as @e[tag=nobody] run function t:rank\n" + say("after no forks"),
    "t:run_filtered": "return run execute if entity @e[tag=nobody] run return 4\n" + say("after filter"),
    "t:run_tag": "return run function #t:values\n" + say("unreachable"),
    "t:fork_return": "execute as @e[tag=p] run return 4\n" + say("after fork_return"),
    "t:fork_return_rank": "execute as @e[tag=p] run return run function t:rank\n" + say("after fork_return_rank"),
    "t:fork_return_if": "execute as @e[tag=p] if entity @s[tag=p2] run return 8\n" + say("unreachable"),
    "t:fork_return_say": "execute as @e[tag=p] run return run tellraw @a \"forked\"\n" + say("unreachable"),
    "t:fork_function": "execute as @e[tag=p] run function t:who\n" + say("after fork_function"),
    "t:if_return": "execute if entity @e[tag=p] run return 6\n" + say("unreachable"),
    "t:who": "\n".join(f'execute if entity @s[tag=p{n}] run tellraw @a "p{n} {part}"'
                       for part in "ab" for n in range(3)),
    "t:rank": "\n".join(f"execute if entity @s[tag=p{n}] run return {n + 1}" for n in range(3)),
    "t:is_p1": "tellraw @a \"asked\"\nreturn run execute if entity @s[tag=p1]",
    "t:nested": say("n1") + "\nfunction t:plain\n" + say("n2") + "\nfunction t:missing\n" + say("n3")
                + "\nfunction t:five\n" + say("n4") + "\nfunction #t:mixed\n" + say("n5"),
    "t:errors": "kill @e[tag=nobody]\n" + say("after error") + "\nscoreboard players get nobody o\n"
                + "execute if entity @e[tag=nobody]\nexecute if entity @e[tag=p]\n" + say("end"),
    "t:feedback": "scoreboard players set a o 4\nscoreboard players get a o\ntime query gametime\nfunction t:five\n"
                  "say said\nme waves\n",
    "t:stores": "execute store result score r o run function t:five\n"
                "execute if score r o matches 5 run tellraw @a \"stored 5\"\n"
                "scoreboard players set r o 77\n"
                "execute store result score r o run function t:plain\n"
                "execute if score r o matches 77 run tellraw @a \"plain left it\"\n"
                "execute if score r o matches 0 run tellraw @a \"plain stored 0\"\n"
                "execute store success score r o run function t:fail\n"
                "execute if score r o matches 0 run tellraw @a \"fail stored 0\"\n"
                "scoreboard players set r o 77\n"
                "execute store result score r o run function t:missing\n"
                "execute if score r o matches 77 run tellraw @a \"missing left it\"\n"
                "execute if score r o matches 0 run tellraw @a \"missing stored 0\"\n"
                "scoreboard players set r o 77\n"
                "execute store result score r o as @e[tag=p] run function t:seen\n"
                "execute if score r o matches 3 run tellraw @a \"last fork stored\"",
    "t:seen": "\n".join(f'execute if score r o matches {n} run tellraw @a "r was {n}"' for n in (77, 1, 2, 3))
              + "\nreturn run function t:rank",
    "t:conditions": "execute if function t:five run tellraw @a \"if five\"\n"
                    "execute unless function t:five run tellraw @a \"unless five\"\n"
                    "execute if function t:zero run tellraw @a \"if zero\"\n"
                    "execute unless function t:zero run tellraw @a \"unless zero\"\n"
                    "execute if function t:plain run tellraw @a \"if plain\"\n"
                    "execute unless function t:plain run tellraw @a \"unless plain\"\n"
                    "execute if function t:missing run tellraw @a \"if missing\"\n"
                    "execute unless function t:missing run tellraw @a \"unless missing\"\n"
                    "execute as @e[tag=p] if function t:is_p1 run function t:who\n"
                    "execute as @e[tag=p] unless function t:is_p1 run function t:who",
    "t:at": "summon pig ~ ~ ~ {NoAI:1b,Tags:[where]}\ntp @e[tag=where] ~ ~ ~ ~ ~",
    "t:deep/er/path_x.y-z": say("deep"),
    "other:plain": say("other"),
    "t:run_fork_say": "return run execute as @e[tag=p] run tellraw @a \"forked\"\n" + say("unreachable"),
    "t:run_fork_errors": "return run execute as @e[tag=p] run kill @e[tag=nobody]\n" + say("unreachable"),
    "t:run_fork_second": "return run execute as @e[tag=p] run execute if entity @s[tag=p1]\n" + say("unreachable"),
    "t:run_fork_missing": "return run execute as @e[tag=p] run function t:missing\n" + say("after missing forks"),
    "t:run_fork_void": "return run execute as @e[tag=p] run function t:one\n" + say("unreachable"),
    "t:run_none_tag": "return run function #t:none\n" + say("after no tag"),
    "t:run_voids": "return run function #t:voids\n" + say("after voids"),
    "t:run_failing": "return run function #t:failing\n" + say("after failing"),
    "t:run_if": "return run execute if function t:five run return 2\n" + say("after run_if"),
    "t:run_if_not": "return run execute unless function t:five run return 2\n" + say("after run_if_not"),
    "t:run_if_missing": "return run execute if function t:missing run return 2\n" + say("after run_if_missing"),
    "t:store_return": "execute store result score r o run return 5\n" + say("unreachable"),
    "t:store_return_run": "execute store result score r o run return run function t:three\n" + say("unreachable"),
    "t:run_store": "return run execute store result score r o run function t:three\n" + say("unreachable"),
    "t:store_fork": "execute as @e[tag=p] store result score @s o run return run function t:rank\n" + say("unreachable"),
    "t:self": "scoreboard players add depth o 1\nexecute if score depth o matches ..4 run function t:self\n"
              + say("unwound"),
    "t:run_if_error": "return run execute if block 90000 0 0 air run return 2\n" + say("after run_if_error"),
    "t:run_limit": "return run execute as @e[tag=p] as @e[tag=p] run return 2\n" + say("after run_limit"),
    "t:needs": "$tellraw @a '$(v)'\n$return $(v)",
    "t:run_macro": "return run function t:needs {v:6}\n" + say("unreachable"),
    "t:run_bad_macro": "return run function t:needs {w:1}\n" + say("after run_bad_macro"),
    "t:run_unparsed_macro": "return run function t:needs {v:x}\n" + say("after run_unparsed_macro"),
    "t:run_macro_tag": "return run function #t:macro_mid {w:1}\n" + say("after run_macro_tag"),
    "t:run_no_data": "return run function t:needs with storage p:none a\n" + say("after run_no_data"),
    "#t:macro_mid": ["t:one", "t:needs", "t:three"],
    "#t:values": ["t:three", "t:five"],
    "#t:mixed": ["t:one", "t:three"],
    "#t:failing": ["t:fail", "t:three"],
    "#t:fails": ["t:fail", "t:fail"],
    "#t:voids": ["t:one", "t:plain"],
    "#t:twice": ["t:one", "#t:mixed", "t:one"],
    "#t:none": [],
    "#t:single": ["t:three"],
    "#t:optional": [{"id": "t:missing", "required": False}, "t:one"],
    "#t:two": ["t:tag_two", "t:void"],
    "#t:asked": ["t:if_tag", "t:void", "t:void"],
    "#t:broken": ["t:missing", "t:one"],
    "#t:minus": ["t:five", "t:minus", "t:minus", "t:minus"],
}

RUNS = ["t:plain", "t:one", "t:empty", "t:five", "t:three", "t:zero", "t:minus", "t:fail", "t:run_function", "t:run_plain",
        "t:run_empty", "t:run_missing", "t:run_tellraw", "t:run_count", "t:run_none", "t:run_error", "t:run_return",
        "t:run_return_fail", "t:run_fork", "t:run_fork_function", "t:run_fork_value", "t:run_fork_none",
        "t:run_filtered", "t:run_tag", "t:fork_return", "t:fork_return_rank", "t:fork_return_if", "t:fork_return_say",
        "t:fork_function", "t:run_fork_say", "t:run_fork_errors", "t:run_fork_second", "t:run_fork_missing", "t:run_fork_void",
        "t:run_none_tag", "t:run_voids", "t:run_failing", "t:run_if", "t:run_if_not", "t:run_if_missing", "t:run_if_error",
        "t:run_macro", "t:run_bad_macro", "t:run_unparsed_macro", "t:run_macro_tag", "t:run_no_data", "t:if_return", "t:nested", "t:errors", "t:feedback", "t:stores", "t:conditions",
        "t:deep/er/path_x.y-z", "other:plain", "plain", "t:missing", "missing", "#t:values", "#t:mixed", "#t:failing",
        "#t:fails", "#t:voids", "#t:twice", "#t:none", "#t:single", "#t:optional", "#t:broken", "#t:minus", "#t:absent",
        "#absent", "", "#", "T:Plain", "t:a:b", "t:plain#", "#T", "t:plain extra", "t: ", ":x"]


def plots(server):
    server.do("scoreboard objectives add o dummy")
    server.do("tp Alice 0.5 -60 0.5")
    for n in range(3):
        server.do(f"summon pig {n * 2} -60 4 {{NoAI:1b,Tags:[p,p{n}]}}")


def run(work, binary, out):
    server = Probe(work / "server", out, binary, {"basic": BASIC})
    try:
        server.join()
        plots(server)
        for name in RUNS:
            server.both(f"function {name}".rstrip())
        for name in ("store_return", "store_return_run", "run_store", "store_fork"):
            server.do("scoreboard players set r o -1")
            server.do("scoreboard players set @e[tag=p] o -1")
            server.value(f"function t:{name}")
            for who in ("r", "@e[tag=p0,limit=1]", "@e[tag=p1,limit=1]"):
                server.value(f"scoreboard players get {who} o")
        server.do("scoreboard players set depth o 0")
        server.command("function t:self")
        for tail in ("return 5", "return fail", "return run function t:five", "return run tellraw @a \"x\"", "return",
                     "return run", "return x", "return 99999999999", "return run return 3", "return run function t:plain",
                     "execute as @e[tag=p] run return 3", "execute as @e[tag=p] run return run function t:who",
                     "return run execute as @e[tag=p] run function t:who", "return run kill @e[tag=nobody]",
                     "return run function t:missing", "return run function #t:absent",
                     "return run function #t:values", "return run function #t:voids", "return run function #t:failing",
                     "return run function #t:macro_mid {w:1}", "return run execute if block 90000 0 0 air run return 2",
                     "execute if block 90000 0 0 air run function t:five",
                     "return run execute if entity @e[tag=nobody] run return 4",
                     "return run execute as @e[tag=p] run tellraw @a \"z\"", "execute as @e[tag=p] run return run tellraw @a \"z\"",
                     "execute as @e[tag=p] run return run scoreboard players get @s o",
                     "return run execute as @e[tag=p] run kill @e[tag=nobody]", "execute as @e[tag=p] run return fail"):
            server.both(tail)
        for tail in ("run function t:five", "run function t:plain", "run function t:who", "run function t:rank",
                     "run function t:fail", "run function t:missing", "run function #t:mixed", "run function #t:values",
                     "run function #t:none", "if function t:rank run function t:who",
                     "if function t:is_p1 run function t:who", "unless function t:is_p1 run function t:who",
                     "if function t:fail run function t:who", "unless function t:fail run function t:who",
                     "if function t:plain run function t:who", "unless function t:plain run function t:who",
                     "if function t:missing run function t:who", "unless function t:missing run function t:who",
                     "if function #t:values run tellraw @a \"y\"", "unless function #t:values run tellraw @a \"y\"",
                     "if function #t:failing run tellraw @a \"y\"", "unless function #t:failing run tellraw @a \"y\"",
                     "if function #t:voids run tellraw @a \"y\"", "unless function #t:voids run tellraw @a \"y\"",
                     "if function #t:none run tellraw @a \"y\"", "unless function #t:none run tellraw @a \"y\"",
                     "if function #t:absent run tellraw @a \"y\"", "unless function #t:absent run tellraw @a \"y\"",
                     "if function t:five", "if function t:zero", "unless function t:zero",
                     "run return run function t:rank"):
            server.both(f"execute as @e[tag=p] {tail}")
            server.both(f"execute {tail}")
        server.both("execute if function t:five if function t:three run tellraw @a \"y\"")
        server.both("execute if function t:five store result storage probe:in x int 1 run function t:three")
        server.both("execute as @e[tag=nobody] run function t:five")
        server.both("execute as @e[tag=nobody] if function t:five run function t:five")
        for rule in ("true", "false"):
            server.do(f"gamerule send_command_feedback {rule}")
            server.command("function t:feedback")
            server.command("function t:plain")
            server.command("function t:five")
        server.do("gamerule send_command_feedback true")
        server.do("gamerule max_command_forks 5")
        server.both("function t:run_limit")
        server.both("return run execute as @e[tag=p] as @e[tag=p] run return 2")
        server.do("gamerule max_command_forks 65536")
        server.do("execute in the_nether run forceload add 0 0")
        server.wait(4)
        for label, prefix in (("here", ""), ("moved", "execute positioned 10.5 -50 3.25 rotated 30 40 run "),
                              ("nether", "execute in the_nether positioned 5 100 5 run "),
                              ("as", "execute as @e[tag=p1] run "), ("as at", "execute as @e[tag=p1] at @s run ")):
            server.do("kill @e[tag=where]")
            server.do(f"{prefix}function t:at")
            server.where(label, "@e[tag=where,limit=1]")
        server.complete("function ", "function t", "function t:r", "function p", "function #", "function #t:m",
                        "function ot", "function t:plain ", "function t:plain w", "function t:plain with ",
                        "function t:plain with storage ", "return ", "return r", "return run func", "schedule ",
                        "schedule function ", "schedule function t:pl", "schedule function #", "schedule function t:plain 5",
                        "schedule function t:plain 5t ", "schedule clear ", "execute if function ",
                        "execute if function t:pl", "execute if function #t:")
        server.logged(r"t:|function|WARN|ERROR")
    finally:
        server.stop()


ARGUMENTS = ["1", "1b", "1s", "1L", "-5", "true", "false", "1.0f", "0.1f", "0.1d", "0.1", "1.0", "100.0", "1e10", "1e7", "123456789.0",
             "12345678.9f", "1e-5", "0.001", "1e-4f", "3.0e38f", "1e300", "-0.0", "-1e-20", "-0.5", "-2.25f", "0.0000000000000005", "0.0000000000000015", "0.0000000000000025",
             "0.1234567890123455", "123456.7890123456789", "4.35", "1e15", "1.7976931348623157e308", "0.30000001192092896", "1.23456789012345678",
             "\"text\"", "text", "'single'", "\"two words\"", "\"\"", "\"it's\"", "\"a\\\\b\"", "[]", "[1,2]", "[1b,2b]",
             "[\"a\",\"b c\"]", "[B;1b,2b]", "[I;1,2]", "[L;1L,2L]", "{}", "{a:1,b:\"c\"}", "{\"odd key\":[{x:1.5d}]}",
             "[1.5f,2.0f]", "2147483648L", "9999999999999999.0", "\"$(v)\""]

MACROS = {
    "t:show": "$tellraw @a '$(v)'",
    "t:pair": "$tellraw @a '$(a)-$(b)-$(a)'\n" + say("constant") + "\n$return $(r)",
    "t:number": "$return $(v)",
    "t:command": say("before") + "\n$$(v)\n" + say("after"),
    "t:nest": "$function t:show {v:$(v)}\n$function $(f) {v:nested}",
    "t:plain": say("plain"),
    "t:five": "return 5",
    "t:adjacent": "$tellraw @a '$(a)$(b)'",
    "t:dollars": "$tellraw @a '$ $$(v) $x ( ) $(v)$'",
    "t:continued": "$tellraw @a \\\n    '$(v)'",
    "t:loop": "$scoreboard players remove $(who) o 1\n$execute if score $(who) o matches 1.. run function t:loop {who:$(who)}\n"
              "$execute if score $(who) o matches 0 run tellraw @a \"done $(who)\"",
    "t:selector": "$execute as @e[tag=$(tag)] run tellraw @a \"found\"\n$tag @e[tag=$(tag)] add m",
    "t:entity": "$tellraw @a '$(Tags) $(NoAI) $(Health)'",
    "t:block": "$tellraw @a '$(id) $(x) $(y) $(z)'",
    "t:digits": "$tellraw @a '$(_a1)$(1)$(A)'",
    "t:calls": "function t:show\n" + say("after bare") + "\nfunction t:show {v:7}\nfunction t:show {w:7}\n" + say("after missing")
               + "\nfunction t:number {v:x}\n" + say("after bad") + "\nfunction t:show with storage p:s nothing\n" + say("end"),
    "#t:mixed": ["t:plain", "t:show", "t:five"],
}


def macros(work, binary, out):
    server = Probe(work / "server", out, binary, {"macros": MACROS})
    try:
        server.join()
        plots(server)
        for value in ARGUMENTS:
            server.command(f"function t:show {{v:{value}}}")
        for value in ("5", "5b", "fail", "\"5\"", "5.0", "x", "run function t:five", "\"run function t:five\"", "[]"):
            server.both(f"function t:number {{v:{value}}}")
        for line in ("function t:show", "function t:show {}", "function t:show {w:1}", "function t:show {v:1,w:2}",
                     "function t:pair {a:1,b:2,r:3}", "function t:pair {a:1,b:2}", "function t:pair {a:1,b:2,r:x}",
                     "function t:pair", "function t:plain {}", "function t:plain {v:1}", "function t:five {v:1}",
                     "function #t:mixed {v:tagged}", "function #t:mixed", "function #t:mixed {w:1}",
                     "function t:nest {v:1,f:\"t:show\"}", "function t:nest {v:1,f:\"t:missing\"}",
                     "function t:nest {v:\"{a:1}\",f:\"#t:mixed\"}", "function t:adjacent {a:x,b:y}",
                     "function t:dollars {v:5}", "function t:continued {v:5}", "function t:digits {_a1:1,1:2,A:3}",
                     "function t:selector {tag:p}", "function t:selector {tag:\"\"}", "function t:selector {tag:\"p]\"}",
                     "execute as @e[tag=p] run function t:show {v:1}", "execute as @e[tag=p] run function t:show {w:1}",
                     "execute as @e[tag=p] run function t:number {v:3}", "execute as @e[tag=p] run function t:number {v:x}",
                     "execute if function t:show run tellraw @a \"y\"", "execute if function t:number run tellraw @a \"y\"",
                     "execute unless function t:number run tellraw @a \"y\"",
                     "function t:calls", "return run function t:show {v:1}", "return run function t:show {w:1}",
                     "function t:missing {v:1}", "function t:show {v:1", "function t:show v", "function t:show {v:1} x"):
            server.both(line)
        for line in ("tellraw @a \"ok\"", "return 4", "", "# comment", "nonsense", "tellraw", "say hi", "$say hi",
                     "function t:command {v:\\\"return 3\\\"}", "kill @e[tag=nobody]", "/tellraw @a 1", " tellraw @a 1",
                     "tellraw @a \\\"a\\\\nb\\\""):
            server.command(f"function t:command {{v:\"{line}\"}}")
        server.do("scoreboard players set i o 3")
        server.command("function t:loop {who:i}")
        server.store("p:s", "{v:top,a:{v:inner,n:1,list:[{v:zero},{v:one}],word:x,b:{v:deep}}}")
        for tail in ("storage p:s", "storage p:s a", "storage p:s a.b", "storage p:s a.list[0]", "storage p:s a.list[-1]",
                     "storage p:s a.list[]", "storage p:s a.list", "storage p:s a.n", "storage p:s a.word",
                     "storage p:s nothing", "storage p:s a.b{v:deep}", "storage p:s a.b{v:other}", "storage p:absent",
                     "storage p:absent a", "storage s", "entity @s", "entity @e[tag=nobody]", "entity @e[tag=p]", "",
                     "storage", "entity"):
            server.both(f"function t:show with {tail}".rstrip())
        for tail in ("entity @e[tag=p1,limit=1]", "entity @e[tag=nobody,limit=1]"):
            server.command(f"function t:entity with {tail}")
        server.do("setblock 3 -60 7 barrel")
        for tail in ("block 3 -60 7", "block 3 -60 8", "block 3 -60 7 Items", "block 90000 -60 7"):
            server.both(f"function t:block with {tail}")
        server.command("function #t:mixed with storage p:s a")
        server.logged(r"t:|WARN|ERROR")
    finally:
        server.stop()


COUNT = "\n".join("scoreboard players add n o 1" for _ in range(20))
LIMITS = {
    "t:count": COUNT,
    "t:twice": "function t:three\nscoreboard players add n o 1\nfunction t:three\nscoreboard players add n o 1",
    "t:three": "\n".join(["scoreboard players add n o 1"] * 3),
    "t:empties": "function t:empty\n" * 6 + "scoreboard players add n o 1",
    "t:empty": "",
    "t:executes": "\n".join(["execute if score n o matches 0.. run scoreboard players add n o 1"] * 10),
    "t:chains": "\n".join(["execute as Alice at @s positioned ~ ~ ~ if score n o matches 0.. run "
                           "scoreboard players add n o 1"] * 10),
    "t:filtered": "execute if score n o matches ..-1 run say never\n" * 6 + COUNT,
    "t:forks": "\n".join(["execute as @e[tag=p] run scoreboard players add n o 1"] * 6),
    "t:fork_calls": "execute as @e[tag=p] run function t:three\n" * 3 + "scoreboard players add n o 100",
    "t:fork_returns": "\n".join(["execute as @e[tag=p] run function t:returns"] * 4) + "\nscoreboard players add n o 100",
    "t:returns": "scoreboard players add n o 1\nreturn 1",
    "t:return_runs": "scoreboard players add n o 1\nreturn run function t:return_runs",
    "t:ifs": "execute if function t:returns run scoreboard players add n o 10\n" * 6,
    "t:tail": "scoreboard players add n o 1\nfunction t:tail",
    "t:deep": "scoreboard players add n o 1\nfunction t:deep\nscoreboard players add m o 1",
    "t:tree": "scoreboard players add n o 1\nfunction t:tree\nfunction t:tree",
    "t:if_deep": "scoreboard players add n o 1\nexecute if function t:if_deep run scoreboard players add m o 1\nreturn 1",
    "t:fork_deep": "scoreboard players add n o 1\nexecute as @e[tag=p] run function t:fork_deep",
    "t:macro": "$scoreboard players add n o $(v)\n$function t:macro {v:$(v)}",
    "t:tag_deep": "scoreboard players add n o 1\nfunction #t:deep",
    "t:wide": "execute as @e[tag=p] as @e[tag=p] run scoreboard players add n o 1\n" + say("after wide"),
    "t:wide_calls": "execute as @e[tag=p] as @e[tag=p] run function t:three\n" + say("after wide"),
    "#t:deep": ["t:tag_deep", "t:three"],
}


DEEP = ("tail", "deep", "tree", "if_deep", "return_runs", "fork_deep", "tag_deep")


def counted(part):
    """A server that runs commands under the limits and counts what got through."""
    def record(work, binary, out):
        server = Probe(work / "server", out, binary, {"limits": LIMITS})

        def count(line):
            server.do("scoreboard players set n o 0")
            server.do("scoreboard players set m o 0")
            server.value(line)
            for name in "nm":
                server.command(f"scoreboard players get {name} o")

        try:
            server.join()
            plots(server)
            part(server, count)
            server.logged(r"t:|ERROR|limit|stopped")
        finally:
            server.stop()
    return record


@counted
def limits(server, count):
    for limit in (0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 20, 25, 30, 40):
        server.do(f"gamerule max_command_sequence_length {limit}")
        for name in ("count", "twice", "empties", "executes", "chains", "filtered", "forks", "fork_calls",
                     "fork_returns", "return_runs", "ifs"):
            count(f"function t:{name}")
        count("function #t:deep")
        count("execute as @e[tag=p] run function t:three")
        count("execute as @e[tag=p] run scoreboard players add n o 1")
        count("execute as @e[tag=p] if function t:returns run function t:three")
        count("scoreboard players add n o 1")


@counted
def depth(server, count):
    for limit in (100, 1000, 65536, 300000):
        server.do(f"gamerule max_command_sequence_length {limit}")
        for name in DEEP:
            count(f"function t:{name}")
        count("function t:macro {v:1}")


@counted
def forks(server, count):
    for limit in (0, 1, 2, 3, 8, 9, 10):
        server.do(f"gamerule max_command_forks {limit}")
        for line in ("function t:wide", "function t:wide_calls", "function t:forks", "function t:count",
                     "execute as @e[tag=p] as @e[tag=p] run function t:three",
                     "execute as @e[tag=p] run function t:three", "return run execute as @e[tag=p] run function t:three",
                     "execute as @e[tag=p] if function t:returns run function t:three"):
            count(line)


def log_line(name, extra=""):
    """Tell how many ticks after `start` this ran."""
    return f"""execute store result score now o run time query gametime
scoreboard players operation now o -= start o
execute store result storage p:c t int 1 run scoreboard players get now o
function t:tell_{name} with storage p:c
{extra}"""


TICKERS = ["a", "b", "c", "z", "tick_1", "tick_2", "again", "late", "again_append", "moved", "cleared", "console", "player", "load_1", "load_2",
           "m_first", "in_tick", "gone"]

STATE = {
    # What the world looks like from inside a function.
    "day": "execute store result storage p:c day int 1 run time query day",
    "repeater": "execute store success storage p:c repeater int 1 if block 4 -60 20 repeater[powered=true]",
    "piston": "execute store success storage p:c piston int 1 if block 8 -60 20 piston[extended=true]",
    "lava": "execute store success storage p:c lava int 1 if block 12 -60 21 water",
    "hopper": "execute store success storage p:c hopper int 1 if items block 16 -60 20 container.* diamond",
    "item": "execute store result storage p:c item int 1 run data get entity @e[tag=drop,limit=1] Pos[1] 1000",
    "border": "execute in the_nether store result storage p:c nether int 1 run worldborder get\n"
              "execute store result storage p:c border int 1 run worldborder get",
}
SHOW = " ".join(f"{key}=$({key})" for key in ("t", "day", "repeater", "piston", "lava", "hopper", "item", "border", "nether"))

TICKS = {
    **{f"t:tell_{name}": f"$tellraw @a '$(t) {name}'" for name in TICKERS},
    **{f"t:{name}": log_line(name) for name in TICKERS},
    "t:again": log_line("again", "execute if score now o matches ..12 run schedule function t:again 3t"),
    "t:order": "\n".join((
        "execute store result score start o run time query gametime",
        "schedule function t:z 5t", "schedule function t:a 5t", "schedule function t:c 4t", "schedule function t:b 5t",
        "schedule function t:c 6t append", "schedule function t:a 5t append", "schedule function t:again 2t",
        "schedule function #t:pair 5t", "schedule function t:cleared 5t", "schedule clear t:cleared",
        "schedule function t:moved 5t", "schedule function t:late 5t", "schedule function t:moved 7t",
        "schedule function t:in_tick 1t", "schedule function t:two_steps 3t")),
    "t:two_steps": "schedule function t:b 1t\nschedule function t:z 2t append\nschedule function t:a 2t append",
    "t:values": "$execute store result score r o run schedule function t:late $(t)\nexecute store result score now o run time query gametime\n"
                "scoreboard players operation r o -= now o\nexecute store result storage p:c r int 1 run scoreboard players get r o\n"
                "function t:tell_value with storage p:c\nschedule clear t:late",
    "t:tell_value": "$tellraw @a 'value $(r)'",
    "t:where": "summon pig ~ ~ ~ {NoAI:1b,Tags:[where]}\ntp @e[tag=where] ~ ~ ~ ~ ~\n"
               "execute if entity @s run tellraw @a \"has an entity\"\nexecute unless entity @s run tellraw @a \"no entity\"\n"
               "execute if dimension overworld run tellraw @a \"overworld\"\nsay hello\nscoreboard players get start o\n"
               "kill @e[tag=nobody]\nfunction t:missing\ntellraw @a \"end where\"",
    "t:needs": "$tellraw @a '$(v)'",
    "t:begin": "execute store result score start o run time query gametime\nscoreboard players set watch o 14\n"
               "schedule function t:plot 1t\nschedule function t:sample_schedule 1t",
    "t:plot": "\n".join((
        "fill 0 -60 18 20 -58 24 air", "setblock 4 -60 20 repeater[facing=west,delay=2]", "setblock 3 -60 20 redstone_block",
        "setblock 8 -60 20 piston[facing=up]", "setblock 9 -60 20 redstone_block", "setblock 12 -60 20 water",
        "setblock 16 -60 20 chest", "setblock 16 -59 20 hopper[facing=down]{Items:[{Slot:0b,id:\"minecraft:diamond\",count:1}]}",
        "summon item 18.5 -50 20.5 {Tags:[drop],Item:{id:\"minecraft:stick\",count:1}}",
        "worldborder set 1000", "worldborder set 900 5s", "execute in the_nether run worldborder set 1000",
        "execute in the_nether run worldborder set 900 5s")),
    "t:sample": "\n".join(STATE.values()),
    "t:sample_schedule": "execute if score watch o matches 1.. run schedule function t:sample_schedule 1t\n"
                         "execute if score watch o matches 1.. run function t:clock\nfunction t:sample\n"
                         "execute if score watch o matches 1.. run function t:show_schedule with storage p:c",
    "t:sample_tick": "scoreboard players remove watch o 1\nexecute if score watch o matches 1.. run function t:clock\n"
                     "execute if score watch o matches 1.. run function t:sample\n"
                     "execute if score watch o matches 1.. run function t:show_tick with storage p:c",
    "t:clock": "execute store result score now o run time query gametime\nscoreboard players operation now o -= start o\n"
               "execute store result storage p:c t int 1 run scoreboard players get now o",
    "t:show_schedule": f"$tellraw @a 'schedule {SHOW}'",
    "t:show_tick": f"$tellraw @a 'tick {SHOW}'",
    "t:persist": "execute store result score start o run time query gametime\nschedule function t:z 200t\n"
                 "schedule function t:a 200t append\nschedule function #t:pair 200t\nschedule function t:gone 200t\n"
                 "schedule function t:late 260t\nschedule function t:late 230t append\nschedule function t:where 1000d",
    "t:load_1": "scoreboard objectives add o dummy\nscoreboard players add loads o 1\nscoreboard players set order o 1\n"
                "execute store result score loaded_at o run time query gametime",
    "t:load_2": "scoreboard players operation order o *= order o\nscoreboard players add order o 1",
    "t:first_tick": "scoreboard players add ticks o 1\nexecute if score ticks o matches 1 run function t:first",
    "t:first": "scoreboard players operation ticked_after_loads o = loads o\n"
               "execute store result score ticked_at o run time query gametime",
    "#minecraft:load": ["t:load_1", "t:load_2"],
    "#minecraft:tick": ["t:first_tick", "t:sample_tick"],
    "#t:pair": ["t:tick_1", "t:tick_2"],
    "#t:none": [],
}


def ticks(work, binary, out):
    server = Probe(work / "server", out, binary, {"ticks": TICKS})
    server.prompt = True
    try:
        server.join()
        for name in ("loads", "order", "loaded_at", "ticked_after_loads", "ticked_at"):
            server.command(f"scoreboard players get {name} o")
        server.do("tp Alice 0.5 -60 0.5")
        server.do("gamerule advance_time true")
        server.do("weather clear")
        server.wait(2)
        server.row("tick")
        server.command("function t:order")
        server.listen(2)
        # Vanilla fails to answer these while a tag is scheduled.
        for name in ("late", "gone"):
            server.command(f"schedule function t:{name} 1d")
        server.complete("schedule clear ", "schedule clear t", "schedule clear g", "schedule clear #")
        for name in ("late", "gone"):
            server.command(f"schedule clear t:{name}")
        for line in ("schedule function t:late 5t", "schedule function t:late 1s", "schedule function t:late 1d",
                     "schedule function t:late 1d append", "schedule function t:late 2d append", "schedule clear t:late",
                     "schedule clear t:late", "schedule function t:late 0", "schedule function t:late 0t", "schedule function t:late -1t",
                     "schedule function t:late 0.4t", "schedule function t:late 0.5t", "schedule function t:late 1.5s",
                     "schedule function t:late 5x", "schedule function t:late", "schedule function t:late 5t both",
                     "schedule function t:missing 5t", "schedule function #t:absent 5t", "schedule function #t:none 5t",
                     "schedule clear #t:none", "schedule clear #t:absent", "schedule clear t:never", "schedule clear T:x",
                     "schedule clear", "schedule clear late", "schedule clear #late",
                     "schedule function #t:pair 1d", "schedule clear #t:pair", "schedule clear t:tick_1", "schedule function t:needs 1d",
                     "schedule clear t:needs", "schedule", "execute as @e[tag=nobody] run schedule function t:late 5t",
                     "schedule function t:late 3000000d", "schedule function t:late 99999999d", "schedule clear t:late",
                     "schedule function t:late 1d replace", "schedule function t:late 1d append", "schedule clear t:late"):
            server.command(line)
        for t in ("5t", "1s", "2d", "0.5t", "1.5s", "0t", "0.4t"):
            server.command(f"function t:values {{t:\"{t}\"}}")
        server.command("execute in the_nether positioned 5 90 5 run schedule function t:where 1t")
        server.listen(1)
        server.where("scheduled", "@e[tag=where,limit=1]")
        server.command("schedule function t:needs 1t")
        server.listen(1)
        server.command("function t:begin")
        server.listen(2)
        server.do("worldborder set 59999968")
        server.do("execute in the_nether run worldborder set 59999968")
        server.do("schedule clear t:sample_schedule")
        # Where a command from the console or a player falls between two ticks.
        server.command("function t:persist")
        server.stop()
        world = work / "server/world"
        for path in sorted(world.rglob("*.dat")):
            if "schedule" in path.name:
                server_file = saved(path)
                out.write(f"file\t{path.relative_to(world)}\t{path.read_bytes().hex()}\t{json.dumps(server_file)}\n")
                print(path, server_file)
        level = saved(world / "level.dat")
        out.write(f"level\t{json.dumps(sorted(level['Data']))}\n")
        (world / "datapacks/ticks/data/t/function/gone.mcfunction").unlink()
        server = Probe(work / "server", out, binary, None)
        server.join()
        server.listen(16)
        for name in ("loads", "order"):
            server.command(f"scoreboard players get {name} o")
        server.logged(r"t:|WARN|ERROR")
    finally:
        server.stop()


BROKEN = {
    "l:good": say("good"),
    "l:crlf": 'tellraw @a "crlf 1"\r\ntellraw @a "crlf 2"\r\n',
    "l:indented": '    tellraw @a "indented"   \n\t\ttellraw @a "tabbed"\t\n  # comment\n',
    "l:comments": '# one\n#two\n   #three\n\n#say no\ntellraw @a "#four"',
    "l:continued": 'tellraw @a \\\n  "joined"\ntellraw @a "a\\\n   b"\n# comment \\\ntellraw @a "swallowed?"\ntellraw @a "end"',
    "l:continued_many": 'tellraw \\\n@a \\\n\\\n"many"',
    "l:continued_space": 'tellraw @a \\ \n"space"',
    "l:continued_end": 'tellraw @a "x"\\',
    "l:continued_comment": 'tellraw @a \\\n# not a comment\n"x"',
    "l:slash": '/tellraw @a "slash"',
    "l:slashes": "//wand",
    "l:slash_space": "/ say x",
    "l:unknown": say("before") + "\nfrobnicate 5\n" + say("after"),
    "l:incomplete": "tellraw @a",
    "l:trailing": "time query gametime extra",
    "l:unicode": 'tellraw @a "caf\u00e9 \u2603 \U0001f600"',
    "l:not_utf8": b'tellraw @a "\xff\xfe"',
    "l:bom": b'\xef\xbb\xbftellraw @a "bom"',
    "l:macro_no_variable": "$say hi",
    "l:macro_empty_name": "$say $()",
    "l:macro_bad_name": "$say $(a-b)",
    "l:macro_space": "$say $( a )",
    "l:macro_open": "$say $(a",
    "l:macro_open_two": "$say $(a) $(b",
    "l:macro_indented": "   $tellraw @a '$(v)'",
    "l:macro_slash": "$/tellraw @a '$(v)'",
    "l:macro_unknown": "$frobnicate $(v)",
    "l:macro_plain": 'tellraw @a "$(v)"',
    "l:level_3": "op Alice",
    "l:level_4": "stop",
    "l:message": "say @e[type=pig] hello",
    "l:long": 'tellraw @a "' + "x" * 3000 + '"',
    "l:very_long": 'tellraw @a "' + "x" * 2100000 + '"',
    "l:return_tail": "return run",
    "l:second_bad": say("a", "b", "c") + "\nkill @e[type=nonsense]",
    "l:calls_bad": say("calls") + "\nfunction l:unknown\n" + say("called"),
    "l:selector_bad": "kill @e[tag=",
    "l:Upper": say("upper"),
    "l:nul": b'tellraw @a "a\x00b"',
    "l:separators": 'tellraw @a "a\u2028b"\rtellraw @a "cr"',
    "l:nbsp": '\u00a0tellraw @a "nbsp"\n\u3000tellraw @a "wide"',
    "l:execute_fork": 'execute as @e[type=pig] run tellraw @a "pig"',
    "data/l/functions/legacy.mcfunction": say("legacy"),
    "data/l/function/wrong.txt": say("wrong"),
    "data/l/tags/functions/legacy.json": '{"values":["l:good"]}',
    "#l:good": ["l:good"],
    "#l:with_bad": ["l:good", "l:unknown"],
    "#l:optional_bad": ["l:good", {"id": "l:unknown", "required": False}],
    "#l:nested": ["#l:good", "#l:optional_bad"],
    "#l:nested_bad": ["l:good", "#l:with_bad"],
    "#l:nested_optional": ["l:good", {"id": "#l:with_bad", "required": False}],
    "#l:cycle_a": ["l:good", "#l:cycle_b"],
    "#l:cycle_b": ["#l:cycle_a"],
    "#l:not_json": "{",
    "#l:not_tag": '{"values":5}',
    "#l:bad_id": ["l:Good"],
    "#l:stacked": ["l:good"],
    "#l:replaced": ["l:good"],
    "#minecraft:load": ["l:loads", "l:unknown"],
    "l:loads": "say loaded",
    "l:overridden": say("first pack"),
    "l:hidden_by_bad": say("first pack"),
}
OVER = {
    "l:overridden": say("second pack"),
    "l:hidden_by_bad": "frobnicate",
    "l:over": say("over"),
    "#l:stacked": ["l:over", "l:good"],
    "#l:replaced": {"replace": True, "values": ["l:over"]},
}
LOADED = sorted(name for name in BROKEN if name.startswith("l:")) + ["l:legacy", "l:wrong", "l:over", "l:upper"] + sorted(
    name for name in BROKEN if name.startswith("#l:")) + ["#l:legacy"]


def loading(work, binary, out):
    server = Probe(work / "server", out, binary, {"a": BROKEN, "b": OVER})
    try:
        server.join()
        server.do("summon pig 2 -60 2 {NoAI:1b}")
        for name in LOADED:
            server.command(f"function {name}" + (" {v:1}" if "macro" in name else ""))
        server.complete("function l:", "function #l:")
        server.logged(r"l:|WARN|ERROR|Exception|loaded|function")
        # What a reload picks up.
        base = work / "server/world/datapacks/a/data"
        (base / "l/function/new.mcfunction").write_text(say("new"))
        (base / "l/function/good.mcfunction").write_text(say("changed"))
        (base / "l/function/overridden.mcfunction").unlink()
        server.row("reload")
        server.run("reload")
        server.listen(4)
        for name in ("l:new", "l:good", "l:overridden"):
            server.command(f"function {name}")
        server.logged(r"\[Server\] loaded|Reload")
    finally:
        server.stop()


LEVELS = {
    "v:none": "me waves",
    "v:two": say("two"),
    "v:three": "op Alice\n" + say("three"),
    "v:four": "save-off\n" + say("four"),
    "v:selector": "tell Alice @s\n" + say("selector"),
    "v:calls": "function v:two\n" + say("calls"),
    "v:returns": say("returns") + "\nreturn 3",
    "v:macro_three": "$op $(v)\n" + say("macro three"),
    "v:macro_two": "$tellraw @a '$(v)'",
    "v:scheduled": say("scheduled") + "\nfunction v:three",
    "#minecraft:load": ["v:returns", "v:three"],
}


def levels(work, binary, out, settings=("0", "2")):
    for level in settings:
        server = Probe(work / f"level{level}", out, binary, {"levels": LEVELS}, **{"function-permission-level": level})
        try:
            server.join()
            server.row("level", level)
            for name in LEVELS:
                if name.startswith("v:"):
                    server.command(f"function {name}" + (" {v:Alice}" if "macro" in name else ""))
            server.command("schedule function v:scheduled 1t")
            server.listen(1)
            server.logged(r"v:|WARN|ERROR|Exception")
        finally:
            server.stop()


def high_levels(work, binary, out):
    levels(work, binary, out, ("3", "5"))


def bad_levels(work, binary, out):
    levels(work, binary, out, ("-1",))


CONTEXTS = {
    **BASIC,
    "t:me": "execute if entity @s[type=player] run tellraw @a \"a player\"\nexecute unless entity @s run tellraw @a \"nobody\"\n"
            "say spoken\nscoreboard players set a o 4\nfunction t:at",
    "t:broken_macro": "$tellraw @a '$(v)'",
    "data/t/advancement/reward.json": json.dumps({"criteria": {"never": {"trigger": "minecraft:impossible"}},
                                                  "rewards": {"function": "t:me"}}),
    "data/t/advancement/missing.json": json.dumps({"criteria": {"never": {"trigger": "minecraft:impossible"}},
                                                   "rewards": {"function": "t:missing"}}),
}


def contexts(work, binary, out):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        rcon = sock.getsockname()[1]
    server = Probe(work / "server", out, binary, {"contexts": CONTEXTS}, **{
        "enable-rcon": "true", "rcon.port": rcon, "rcon.password": "probe", "broadcast-rcon-to-ops": "true"})
    lines = ["function t:five", "function t:plain", "function t:fail", "function t:missing", "function #t:values", "function t:me",
             "function t:errors", "function t:broken_macro {w:1}", "return 4", "return run function t:five", "function t:run_error",
             "execute as @e[tag=p] run function t:rank", "schedule function t:one 1t", "function t:feedback"]
    try:
        server.join()
        plots(server)
        server.do("tp Alice 6.5 -60 1.5 30 10")
        for name in ("reward", "missing"):
            server.command(f"advancement grant Alice only t:{name}")
            server.listen(0.3)
        server.where("reward", "@e[tag=where,limit=1]")
        server.do("kill @e[tag=where]")
        for line in lines:
            server.row("console", line)
            server.flush()
            print("console", line)
            mark = (work / "server/console.log").stat().st_size
            server.console(line)
            server.listen(0.4)
            log = (work / "server/console.log").read_bytes()[mark:].decode(errors="replace")
            for got in log.splitlines():
                server.row("log", re.sub(r"^\[[\d:]+\] \[[^\]]*/(\w+)\]: ", r"\1 ", got))
                print("   log", got)
        for line in lines:
            server.row("rcon", line)
            print("rcon", line)
            with socket.create_connection(("127.0.0.1", rcon), timeout=20) as link:
                def ask(kind, body):
                    frame = struct.pack("<ii", 7, kind) + body.encode() + b"\0\0"
                    link.sendall(struct.pack("<i", len(frame)) + frame)
                    size = struct.unpack("<i", link.recv(4, socket.MSG_WAITALL))[0]
                    return link.recv(size, socket.MSG_WAITALL)[8:-2].decode()
                ask(3, "probe")
                answer = ask(2, line)
            server.row("answer", json.dumps(answer))
            print("   answer", answer)
            server.listen(0.3)
        for n, line in enumerate(lines):
            x = 2 * n
            server.do("kill @e[tag=where]")
            server.do(f"setblock {x} -60 2 oak_sign{{allow_op_features:1b,front_text:{{messages:[{{text:\"go\",click_event:{{action:run_command,"
                      f"command:'{line}'}}}},\"\",\"\",\"\"]}}}}")
            server.do(f"tp Alice {x}.5 -60 0.5")
            server.row("sign", line)
            server.flush()
            print("sign", line)
            position = ((x & 0x3FFFFFF) << 38) | ((2 & 0x3FFFFFF) << 12) | (-60 & 0xFFF)
            server.client.send("use_item_on", var(0) + struct.pack(">Q", position) + var(2)
                               + struct.pack(">fff", 0.5, 0.5, 0.5) + b"\0\0" + var(n + 1))
            server.listen(0.4)
            if line.endswith("t:me"):
                server.where("sign", "@e[tag=where,limit=1]")
    finally:
        server.stop()


def advancement(function):
    return json.dumps({"criteria": {"never": {"trigger": "minecraft:impossible"}}, "rewards": {"function": function}})


QUEUES = {
    **{f"t:{name}": "\n".join([f"scoreboard players add {name} o 1"] * 15) for name in ("a", "b", "tick_a", "tick_b")},
    "t:one": say("one"), "t:broken": "$say $(v)",
    "#t:two": ["t:tag_two", "t:void"],
    "#t:asked": ["t:if_tag", "t:void", "t:void"],
    "#t:broken": ["t:a", "t:broken", "t:b"], "#t:pair": ["t:a", "t:b"],
    "#minecraft:tick": ["t:tick_a", "t:broken", "t:tick_b"],
    "t:grants": "advancement grant @s only t:outer\n" + say("after the grant") + "\nadvancement revoke @s only t:outer",
    "t:outer": say("outer") + "\nadvancement grant @s only t:inner\n" + say("outer ends"),
    "t:inner": say("inner") + "\nadvancement revoke @s only t:inner",
    "t:round": "scoreboard players add n o 1\nadvancement revoke @s only t:round\nadvancement grant @s only t:round",
    "t:returns": "return run advancement grant @s only t:inner",
    "data/t/advancement/outer.json": advancement("t:outer"),
    "data/t/advancement/inner.json": advancement("t:inner"),
    "data/t/advancement/round.json": advancement("t:round"),
}


def queues(work, binary, out):
    """Functions no command asked for: what they share and when they run."""
    server = Probe(work / "server", out, binary, {"queues": QUEUES})
    try:
        server.join()
        server.do("scoreboard objectives add o dummy")

        def scores(*names):
            for name in names:
                server.command(f"scoreboard players get {name} o")

        for line in ("function t:grants", "advancement grant @s only t:outer", "advancement revoke @s only t:outer", "function t:returns",
                     "execute as @a run function t:grants"):
            server.command(line)
            server.listen(0.3)
        for limit in (100, 1000):
            server.do("scoreboard players set n o 0")
            server.do(f"gamerule max_command_sequence_length {limit}")
            server.command("function t:round")
            server.command("scoreboard players get n o")
            server.do("advancement revoke @s only t:round")
        # A run of 15 and its call fit in 20. Two only fit if each has its own.
        server.do("gamerule max_command_sequence_length 20")
        server.do("scoreboard players reset * o")
        server.listen(0.5)
        server.do("function t:one")
        server.do("scoreboard players operation tick_a o %= tick_b o")
        scores("tick_a", "tick_b")
        for line in ("schedule function #t:pair 1t", "schedule function #t:broken 1t", "schedule function t:a 1t", "schedule function t:b 1t"):
            server.command(line)
            if not line.endswith("t:a 1t"):
                server.listen(0.3)
                scores("a", "b")
        server.logged(r"t:|ERROR|limit|stopped")
    finally:
        server.stop()


NEXT = "scoreboard players add n o 1\n"
WIDE = "execute as @e[tag=q] as @e[tag=q]"
# Each leaves its siblings waiting while the first goes deeper.
RUNAWAYS = {
    "wide": f"{NEXT}{WIDE} run function t:wide",
    "line": f"{NEXT}{WIDE} run function t:line\nsay never",
    "lines": f"{NEXT}{WIDE} run function t:lines\n" + "say never\n" * 50,
    "tag": f"{NEXT}{WIDE} run function #t:members",
    "if": f"{NEXT}{WIDE} if function t:if run say never",
    "return": f"{NEXT}return run {WIDE} run function t:return",
    "stores": f"{NEXT}{WIDE} store result score x o run function t:stores",
    "macro": f"{NEXT}${WIDE} run function t:macro {{v:$(v)}}",
    "missing": f"{NEXT}{WIDE} run function #t:broken",
    "tag_two": f"{NEXT}{WIDE} run function #t:two",
    "if_tag": f"{NEXT}{WIDE} if function #t:asked run say never",
}
PENDING = {
    "t:loop": f"{NEXT}execute as @e[tag=p] run function t:loop",
    "t:loop_macro": "$scoreboard players add n o $(v)\n$execute as @e[tag=p] run function t:loop_macro {v:$(v)}",
    **{f"t:{name}": body for name, body in RUNAWAYS.items()},
    "t:void": "",
    "t:number": "$return $(v)",
    "#t:members": ["t:tag", "t:void", "t:void"],
    "#t:two": ["t:tag_two", "t:void"],
    "#t:asked": ["t:if_tag", "t:void", "t:void"],
    "#t:broken": ["t:missing", "t:void", "t:number"],
    # Changes what the branches after it would read.
    "t:mutate": "$tellraw @a 'read $(v)'\nexecute store result storage p:m v int 1 run scoreboard players add m o 1",
    "t:mutate_self": "$tellraw @a 'tags $(Tags)'\ntag @e[tag=p] add seen",
    "t:fork_mutate": "execute as @e[tag=p] run function t:mutate with storage p:m\n" + say("after"),
    # Whether a branch's failure is stored before the others run.
    "t:told": "\n".join(f'execute if score got o matches {n} run tellraw @a "got {n}"' for n in (0, 3, 7)) + "\nreturn 3",
    "#t:partly": ["t:told", "t:number"],
}


def pending(work, binary, out):
    """When each branch reads its arguments and stores a failure."""
    server = Probe(work / "server", out, binary, {"pending": PENDING})
    try:
        server.join()
        plots(server)
        server.do("scoreboard players set m o 0")
        server.store("p:m", "{v:0}")
        for line in ("function t:fork_mutate", "execute as @e[tag=p] run function t:mutate with storage p:m",
                     "execute as @e[tag=p] run function t:mutate_self with entity @s"):
            server.command(line)
        for tail in ("t:told", "#t:partly {v:x}", "#t:partly {v:4}", "#t:partly {w:4}"):
            server.do("scoreboard players set got o 7")
            server.command(f"execute as @e[tag=p] store result score got o run function {tail}")
            server.command("scoreboard players get got o")
        server.do("scoreboard players set n o 0")
        for name in ("loop", "loop_macro {v:1}"):
            server.value(f"function t:{name}")
            server.command("scoreboard players get n o")
        server.logged(r"stopped|ERROR")
    finally:
        server.stop()


def overflow(*names):
    """How much can wait in a run. Vanilla stalls for half a minute over each
    of these, which would time a player out, and they are split between
    servers that can run side by side."""
    def record(work, binary, out):
        server = Probe(work / "server", out, binary, {"pending": PENDING})
        try:
            server.ready()
            server.do("scoreboard objectives add o dummy")
            server.do("gamerule max_entity_cramming 0")
            server.do("forceload add 0 0 15 31")
            server.wait(3)
            for n in range(40):
                server.do(f"summon pig {n % 8 * 2} -60 {8 + n // 8 * 2} {{NoAI:1b,Tags:[q]}}")
            for name in names:
                server.do("scoreboard players set n o 0")
                server.do(f"scoreboard players set {name}_result o -1")
                server.do(f"execute store result score {name}_result o run function t:{name}" + (" {v:1}" if name == "macro" else ""))
                server.do(f"scoreboard players operation {name} o = n o")
            # No one can log in before the last has stopped.
            server.console("say overflowed")
            while "overflowed" not in (server.work / "console.log").read_text(errors="replace"):
                time.sleep(0.2)
            server.join()
            for name in names:
                server.command(f"scoreboard players get {name} o")
                server.command(f"scoreboard players get {name}_result o")
            server.logged(r"stopped|ERROR|Memory")
        finally:
            server.stop()
    return record


def long(work, binary, out):
    """Macro lines that fill in to more than a line may hold."""
    start, piece = 'execute if entity @e[tag=no_body] run tellraw @a "', 30_000
    room = 2_000_000 - len(start) - 1
    server = Probe(work / "server", out, binary, {"long": {
        # As long as a line may be, when `v` is a piece long and `w` empty.
        "t:line": f"${start}" + "$(v)" * (room // piece) + "x" * (room % piece) + '$(w)"',
        "t:after": say("before") + "\nfunction t:line with storage p:l\n" + say("after"),
        "t:bad": "$nonsenses " + "$(v)" * (room // piece + 1),
        "t:missing": "$nonsenses " + "$(v)" * (room // piece + 1) + "$(none)",
        "t:list": "$nonsenses " + "$(l)" * 100,
        "t:text": "$nonsenses " + "$(v)" * (room // piece) + "x" * piece + "$(v)" + "x" * piece,
        # These never load.
        "t:continued": "\\\n".join(["x" * piece] * (room // piece + 5)),
        "t:continued_end": "\\\n".join(["x" * piece] * (room // piece + 5)) + "\\",
        "#t:tag": ["t:after", "t:line"],
    }})
    try:
        server.join()
        plots(server)
        for letter in "aé😀":
            for w in ("", "x"):
                v = letter * (piece * 2 // len(letter.encode("utf-16-le")))
                server.store("p:l", f'{{v:"{v}",w:"{w}"}}')
                for line in ("function t:line with storage p:l", "execute as @e[tag=p] run function t:line with storage p:l"):
                    server.both(line)
        for line in ("function t:after", "function #t:tag with storage p:l", "return run function t:line with storage p:l",
                     "function t:bad with storage p:l", "function t:text with storage p:l", "function t:missing with storage p:l"):
            server.both(line)
        server.store("p:l", "{l:[" + ",".join(["{a:1b,b:[1.5d,2.5d],c:'it\\'s'}"] * 900) + "]}")
        server.both("function t:list with storage p:l")
        server.logged(r"ERROR|too long|continuation")
    finally:
        server.stop()


MODES = {"run": run, "macros": macros, "limits": limits, "depth": depth, "forks": forks, "ticks": ticks, "loading": loading, "levels": levels,
         "high_levels": high_levels, "bad_levels": bad_levels, "contexts": contexts, "queues": queues, "pending": pending, "long": long,
         "overflow_calls": overflow("wide", "line", "macro"), "overflow_lines": overflow("lines", "return", "stores"),
         "overflow_tags": overflow("tag", "tag_two", "missing"), "overflow_ifs": overflow("if", "if_tag")}

if __name__ == "__main__":
    work = Path(sys.argv[1]).resolve()
    mode = sys.argv[2]
    work.mkdir(parents=True)
    assert version["pack_version"]["data_major"] == MAJOR, version
    with (work / f"{mode}.tsv").open("w") as out:
        MODES[mode](work, sys.argv[3] if len(sys.argv) > 3 else None, out)
