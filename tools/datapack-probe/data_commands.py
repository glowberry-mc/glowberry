"""Record /data, /clear and /item on offline dedicated servers.

Usage: data_commands.py <fresh directory> <mode> [server binary]
See MODES at the end for the modes. Set GLOWBERRY_SERVER_JAR to use another
jar. Give a server binary to drive it instead of vanilla.

Rows are those of functions.py: `value` is a command run under two stores,
followed by its replies, success and result, and `do` sets something up.
`saw` is a packet Alice was sent, with entity ids replaced by names.
"""
import io
import json
from pathlib import Path
import re
import struct
import sys
import time
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parent))
from functions import Probe  # noqa: E402
from locations import Server, flatten, payload, saved, text  # noqa: E402
from tick_end import number, string, var  # noqa: E402

DOC = """{n:5,b:3b,sh:7s,l:9L,f:1.5f,d:-2.5d,s:"text",e:{},c:{x:1,y:{z:2}},li:[1,2,3],
lc:[{a:1,b:1},{a:2,b:1},{a:1,b:2,c:{d:5}}],ln:[[1,2],[3],[]],ba:[B;1b,2b],ia:[I;4,5,6],la:[L;7L],"q k":1,
"a.b":{c:3},mix:[1,"two",{three:3}],em:[],"0":8,"it's":6}""".replace("\n", "")

PATHS = """n|b|sh|l|f|d|s|e|c|c.x|c.y.z|c.q|c.x.q|c{x:1}|c{x:2}|c{x:1}.y|c{x:2}.y|{n:5}|{n:6}|{}|{n:5}.c|{n:6}.c|li|li[0]
li[2]|li[-1]|li[-3]|li[3]|li[-4]|li[]|li[{a:1}]|li[{}]|lc|lc[0]|lc[{a:1}]|lc[{a:1}].b|lc[{b:1}].a|lc[].a|lc[].c|lc[].c.d
lc[0].a|lc[-1].c.d|lc[{a:9}]|lc[{a:1,b:2}].c{d:5}.d|lc[{c:{}}].a|lc[{}]|lc[{}].a|ln[0]|ln[][]|ln[0][1]|ln[][0]|ln[-1][]
ln[][-1]|ia|ia[0]|ia[-1]|ia[]|ia[3]|ia[{}]|ia[0][0]|ia[0].x|ba[0]|ba[]|la[0]|"q k"|'q k'|"a.b".c|a.b|""|c."x"|c."y".z|c."y"."z"
c"x"|li[0].x|s[0]|n.x|n[0]|c[0]|c[]|mix[0]|mix[1]|mix[2].three|mix[{}]|mix[{three:3}].three|mix[]|mix[2]|em[]|em[0]|em|0|"0"
.n|n.|n..x|c..x|c.[0]|li[|li[0|li[a]|li[0 ]|li[ 0]|li[+1]|li[1.0]|li[2147483647]|li[2147483648]|li[-2147483648]|li[-0]|li[00]
li[0]x|li{}|lc{a:1}|c{x:1}{y:{}}|{n:5}{b:3b}|[0]|[]|[{a:1}]|[0].n|{n:5}c|{n:5}[0]|{}.{}|c.{x:1}|c.{x:1}.y|"n|'n'c|'n'|n$|n#|n/|n:|n-|n+|n@
minecraft:x|c.y{z:2}.z|c.y{z:3}.z|"c"{x:1}.x|{li:[1]}|{li:[]}|{li:[4]}|{li:[3,1]}|{li:[1,1]}|{lc:[{a:2}]}|{lc:[{}]}|{ia:[I;4]}|{ia:[I;4,5,6]}
{n:5L}|{n:5b}|{s:"text"}|{s:text}|{d:-2.5}|{f:1.5f}|{c:{x:1}}|{c:{}}|{ln:[[2]]}|{em:[]}|{li:{}}|{|{n}|{n:5|c{x:1|c{x}|lc[{a:1}|lc[{a}]|"it's"
it's|"q\\ k"|"q\\"k"|c.x{}|n{}|li[0]{}|lc[0]{a:1}|lc[0]{a:1}.b|lc{}|c {x:1}|n\u00e9|c.x.|{n:5}.|"c".|c.\u00a0""".replace("\n", "|").split("|")


class Data(Probe):
    def __init__(self, work, out, binary, packs=None, **properties):
        self.alias, self.fresh = {}, 0
        super().__init__(work, out, binary, packs, **properties)
        self.names = {}
        self.ids = {}
        self.watch = False
        self.join()
        read = self.client._read_packet

        def reading(*args, **kwargs):
            name, body = read(*args, **kwargs)
            if self.watch:
                self.seen(name, body)
            return name, body
        self.client._read_packet = reading
        self.do("tp Alice 0.5 -60 0.5 0 0")
        self.do("gamemode creative Alice")
        self.do("gamerule max_command_forks 65536")

    def reset(self, name="p:s", doc=DOC):
        """Sets a storage to exactly this. No command can empty one, so each
        case gets its own and `name` stands for the latest."""
        self.fresh += 1
        self.alias[name] = f"{name}/{self.fresh}"

        def done(replies):
            if doc != "{}" and b"merge.success" not in replies[0] and b"storage.modified" not in replies[0]:
                raise RuntimeError(f"{doc}: {text(replies[0])}")
        self.later(f"data merge storage {self.alias[name]} {doc}", done)
        self.row("storage", self.alias[name], doc)

    def value(self, line):
        super().value(self.named(line))

    def command(self, line):
        super().command(self.named(line))

    def named(self, line):
        for name, now in self.alias.items():
            line = re.sub(rf"{name}(?![\w/])", now, line)
        return line

    def show(self, target, path=""):
        self.command(f"data get {target} {path}".rstrip())

    def freeze(self):
        for line in ("tick freeze", "tick rate 100", "gamerule mob_drops false", "gamerule spawn_mobs false",
                     "gamerule random_tick_speed 0", "difficulty easy"):
            self.later(line, lambda _: None)
        self.row("frozen")

    # What a client is told.
    PACKETS = {"set_entity_data", "set_equipment", "update_attributes", "update_mob_effect", "remove_mob_effect",
               "add_entity", "remove_entities", "teleport_entity", "entity_position_sync", "set_entity_motion",
               "move_entity_pos", "move_entity_rot", "move_entity_pos_rot", "rotate_head", "set_passengers",
               "set_entity_link", "block_entity_data", "block_update", "container_set_slot", "container_set_content",
               "container_set_data", "set_cursor_item", "set_player_inventory", "light_update", "map_item_data",
               "set_health", "set_held_slot", "container_close", "open_screen", "sound", "sound_entity"}

    def seen(self, name, body):
        if name not in self.PACKETS:
            return
        s = io.BytesIO(body)
        if name == "add_entity":
            entity = number(s)
            found = uuid.UUID(bytes=s.read(16))
            self.ids[entity] = self.names.get(found, "?")
            row = [self.ids[entity], s.read().hex()]
        elif name == "remove_entities":
            row = [self.ids.get(number(s), "?") for _ in range(number(s))]
        elif name == "set_passengers":
            row = [self.ids.get(number(s), "?"), "<", *(self.ids.get(number(s), "?") for _ in range(number(s)))]
        elif name == "set_entity_link":
            row = [self.ids.get(n, "?") if n else "-" for n in struct.unpack(">2i", s.read(8))]
        elif name.startswith("sound"):
            row = [body.hex()]
        elif name in ("block_entity_data", "block_update", "light_update", "map_item_data", "set_cursor_item",
                      "set_player_inventory", "set_health", "set_held_slot", "container_close", "open_screen") \
                or name.startswith("container_"):
            row = [body.hex()]
        else:
            row = [self.ids.get(number(s), "?"), s.read().hex()]
        if row and row[0] == "?":
            return
        self.packets.append((name, *row))

    def tell(self, line):
        """A command with everything Alice is sent for it."""
        self.flush()
        self.packets = []
        self.watch = True
        self.value(line)
        self.flush()
        # Long enough for every tracker to have its turn.
        self.idle(0.25)
        self.client.barrier()
        self.watch = False
        for row in self.packets:
            Server.row(self, "saw", *row)

    def summon(self, name, kind, at, nbt=""):
        self.count = getattr(self, "count", 0) + 1
        self.names[uuid.UUID(bytes=struct.pack(">4i", 0, 0, 7, self.count))] = name
        self.row("name", name, self.count)
        parts = [f"UUID:[I;0,0,7,{self.count}],Tags:[{name}]", *([nbt] if nbt else [])]
        self.flush()
        self.watch, self.packets = True, []
        self.do(f"summon {kind} {at} {{{','.join(parts)}}}")
        self.flush()
        self.idle(0.15)
        self.client.barrier()
        self.watch = False

    def who(self):
        """The summoned entity, however its tags and name have changed."""
        return f"00000000-0000-0000-0000-0007{self.count:08x}"

    def complete(self, line):
        """What tab completion offers after `line`."""
        self.flush()
        self.asked = getattr(self, "asked", 0) + 1
        line = self.named(line)
        self.client.send("command_suggestion", var(self.asked) + string("/" + line))
        s = io.BytesIO(self.client.until("command_suggestions"))
        number(s)
        start = number(s) - 1
        number(s)
        found = []
        for _ in range(number(s)):
            found.append(s.read(number(s)).decode())
            if s.read(1) == b"\1":
                kind = s.read(1)[0]
                payload(s, kind)
        self.row("complete", line, start, json.dumps(found))
        print("complete", line, found)

    def click(self, menu, slot, button=0, mode=0):
        """A click whose outcome the client leaves to the server."""
        self.flush()
        self.client.send("container_click", var(menu) + var(0) + struct.pack(">hb", slot, button) + var(mode) + var(0) + b"\0")
        # A command can overtake the click. Letting go of a block waits behind
        # it, and is answered.
        self.clicks = getattr(self, "clicks", 0) + 1
        self.client.send("player_action", var(1) + bytes(9) + var(self.clicks))
        self.client.until("block_changed_ack", var(self.clicks))
        self.row("click", menu, slot, button, mode)


def session(**properties):
    def wrap(mode):
        def record(work, binary, out):
            server = Data(work / "server", out, binary, **properties)
            try:
                mode(server)
            finally:
                server.stop()
        return record
    return wrap


@session()
def paths(p):
    """What each path finds, sets and removes in one document."""
    p.reset()
    for path in PATHS:
        p.value(f"data get storage p:s {path}")
        p.value(f"data get storage p:s {path} 2")
        p.value(f"execute if data storage p:s {path}")
    p.value("data get storage p:s")
    p.value("data get storage p:s n 1.005")
    for scale in ("0", "-1", "0.5", "1e3", "x", "99999999999", "NaN", "-0.001", "1234567.891"):
        for path in ("n", "d", "l"):
            p.value(f"data get storage p:s {path} {scale}")
    for path in PATHS:
        p.reset()
        p.value(f"data modify storage p:s {path} set value 99")
        p.show("storage p:s")
        p.reset()
        p.value(f"data remove storage p:s {path}")
        p.show("storage p:s")


TARGETS = """n|s|c|e|li|lc|ln|em|ia|ba|la|new|new.x|new[0]|new[]|new[{a:1}]|new[{a:1}].b|li[0]|li[]|li[-1]|li[9]|lc[].a|lc[].new|lc[{a:1}]
lc[{a:9}]|lc[{a:9}].z|lc[{a:9}].z[]|c{x:1}|c{x:1}.k|c{x:2}|c{x:2}.k|nw{x:1}|nw{x:1}.k|mix|mix[1]|ln[]|ln[0]|ln[][0]|ia[0]|ia[]|ba[0]|la[0]|{}|{n:5}|{n:6}
{n:6}.k|{n:5}.k|{new:1}|{new:1}.k|em[]|em[{a:1}]|em[0]|n.x|s[]|c.y.z|c.y.q.r""".replace("\n", "|").split("|")
OPS = ("set", "append", "prepend", "insert 0", "insert 2", "insert -1", "insert 99", "insert -99", "merge")
VALUES = ("7", '"word"', "{a:1,x:9}", "[1,2]", "[I;1,2]", "3b", "[]", "{}")


@session()
def edits(p):
    """Every operation on every kind of target and value."""
    for target in TARGETS:
        for op in OPS:
            for value in VALUES:
                p.reset()
                p.value(f"data modify storage p:s {target} {op} value {value}")
                p.show("storage p:s")


@session()
def sources(p):
    """`from` and `string`, one and many, and `merge`."""
    for source in ("n", "s", "c", "li", "lc[]", "lc[].a", "lc[{a:1}]", "ln[]", "ia[]", "ia", "la[]", "mix[]", "nope", "", "{}", "li[]"):
        for op in OPS:
            for target in ("li", "c", "n", "lc", "new", "ia", "lc[]", "em", "{}", "lc[].new", "ba"):
                p.reset()
                p.value(f"data modify storage p:s {target} {op} from storage p:s {source}".rstrip())
                p.show("storage p:s")
    p.reset()
    for tail in ("from storage p:s s 1", "from storage p:none n", "from storage p:none", "from", "from storage", "value", "string",
                 "from storage p:s", "from block 1 -60 1 a", "from block 3 -60 3 a", "from entity Alice Pos", "from entity @e[tag=no] Pos",
                 "from entity Alice Pos[0]", "from entity Alice", "from entity @a Pos", "from block 1 -60 1", "value 1 2", "string entity Alice Dimension",
                 "string entity Alice", "string block 1 -60 1 a", "from entity Alice UUID", "from entity Alice nope"):
        p.value(f"data modify storage p:s new set {tail}")
        p.show("storage p:s", "new")
    for name in ("s", "ab", "sur", "empty", "n", "b", "sh", "l", "f", "d", "li", "c", "ia", "deep", "big", "whole", "quote", "many[]", "tiny", "inf"):
        doc = ('{s:"0123456789",ab:"ab",sur:"a\U0001f600b\u00e9",empty:"",n:12345,b:-7b,sh:300s,l:99999999999L,f:1.5f,d:-2.25d,li:[1,2],c:{x:1},'
               'ia:[I;1,2],deep:"x y",big:1.0E10d,whole:3.0d,quote:"it\'s \\"q\\"",many:["abc","def"],tiny:1.0E-5f,inf:123456789.0f}')
        for bounds in ("", "0", "1", "-1", "2 4", "0 0", "3 1", "0 99", "99", "-99", "-3 -1", "0 -1", "5 5", "10", "10 10", "11", "-10",
                       "-11", "2 -9", "1 2", "0 2", "x", "1 x", "1.5", "2147483648", "-2147483648 2147483647"):
            p.reset("p:t", doc)
            p.value(f"data modify storage p:t new set string storage p:t {name} {bounds}".rstrip())
            p.show("storage p:t", "new")
    for op in OPS:
        p.reset()
        p.value(f"data modify storage p:s li {op} string storage p:s s 1 3")
        p.value(f"data modify storage p:s lc {op} string storage p:s n")
        p.show("storage p:s")
    # Merges of a whole storage.
    for merge in ("{}", "{n:5}", "{n:6}", "{c:{x:1}}", "{c:{x:2}}", "{c:{w:1}}", "{c:1}", "{li:[1,2,3]}", "{li:[4]}", "{new:{a:{}}}", "{n:5L}",
                  "{e:{}}", "{n:{a:1}}", "{lc:[]}", "{d:-2.5d}", "{f:1.5}", "[1]", "1", "{", "{a}", "{a:}", "{:1}", "{a:1", "{a:1}}", "{a:1} x"):
        p.reset()
        p.value(f"data merge storage p:s {merge}")
        p.show("storage p:s")
    # Names, and storages nobody has written.
    for name in ("p:fresh", "fresh", "minecraft:fresh2", "P:s", "p:a/b.c-d", "p:", ":x", "a:b:c", "p.q-r:x"):
        p.value(f"data get storage {name}")
        p.value(f"data get storage {name} x")
        p.value(f"data remove storage {name} x")
        p.value(f"data merge storage {name} {{}}")
        p.value(f"data merge storage {name} {{x:1}}")
        p.value(f"data get storage {name}")
        p.value(f"data remove storage {name} x")
        p.value(f"data get storage {name}")
        p.value(f"data remove storage {name} {{}}")
    # Elsewhere that reads storage.
    p.reset()
    for line in ('tellraw @s {storage:"p:s",nbt:"lc[].a"}', 'tellraw @s {storage:"p:s",nbt:"c"}', 'tellraw @s {storage:"p:s",nbt:"li[]",separator:"/"}',
                 'tellraw @s {storage:"p:s",nbt:"\\"q k\\""}', 'tellraw @s {storage:"p:s",nbt:"s"}', 'tellraw @s {storage:"p:s",nbt:"nope"}',
                 "execute store result storage p:s \"a.b\".c int 2 run data get storage p:s n",
                 "execute store result storage p:s lc[{a:1}].b byte 1 run data get storage p:s n",
                 "execute store result storage p:s lc[{a:7}].b byte 1 run data get storage p:s n",
                 "execute store result storage p:s ia[1] int 1 run data get storage p:s n",
                 "execute store result storage p:s ln[0][1] int 1 run data get storage p:s n",
                 "execute store result storage p:s n.x int 1 run data get storage p:s n",
                 "execute store result storage p:s ba[] double 1.5 run data get storage p:s n",
                 "execute store result storage p:s n long 1e10 run data get storage p:s n",
                 "execute store result storage p:s n int 1e10 run data get storage p:s n",
                 "execute store result storage p:s n short 1e5 run data get storage p:s sh",
                 "execute store result storage p:s n byte 100 run data get storage p:s sh",
                 "execute store success storage p:s {} int 1 run data get storage p:s sh"):
        p.value(line)
        p.show("storage p:s")


LITERALS = """0|1|-1|+1|007|0x10|0X1F|0b101|0b2|0xg|1_000|_1|1_|1__0|1b|1B|128b|-128b|255ub|256ub|0xffb|0xffub|0xFFsb|1s|1S|32768s|65535us|1i|1I|1si|4294967295ui
2147483647|2147483648|-2147483648|-2147483649|1L|1l|9223372036854775807L|9223372036854775808L|18446744073709551615uL|1ul|1.0|1.|.5|-.5|1.5f|1.5F|1.5d|1.5D|1e3|1E3
1e3f|1e-3|1.5e+2|1f|1d|1e|1e400|1e40f|1.0b|1.0L|0f|-0.0|-0.0f|1_0.5_0|1._0|Infinity|NaN|true|false|True|TRUE|bool(1)|bool(0)|bool(true)|bool("a")|bool(1.5)|bool()|bool(1,2)
uuid("f81d4fae-7dec-11d0-a765-00a0c91e6bf6")|uuid("x")|uuid(f81d4fae-7dec-11d0-a765-00a0c91e6bf6)|nope(1)|abc|a-b|a.b|a+b|a_b|-abc|+abc|1abc|a:b|a b|"a b"|'a b'|"a\\"b"|'a\\'b'|"a'b"|"\\n"|"\\t\\s\\b\\f\\r"|"\\x41"|"\\u0041"|"\\U00000041"
"\\N{Snowman}"|"\\N{nope}"|"\\q"|"\\x4"|"\\uD83D\\uDE00"|"\\U0010FFFF"|"\\U00110000"|"a|'a|""|''|{}|{ }|{a:1}|{a:1,}|{,}|{a:1,,}|{"":1}|{'a b':1}|{a : 1 , b : 2}|{1:2}|{a:1,a:2}|{true:1}|{a.b:1}|{a-b:1}|{+a:1}|{-:1}|{a/b:1}|{A:1}
[]|[ ]|[1]|[1,]|[,]|[1,2,3]|[1,2L]|[1,"a"]|[{},[]]|[1b,2]|[[1],[2]]|[[],{}]|["",1]|[B;]|[B;1,2]|[B;1b,2b]|[B;true,false]|[B;300]|[B;1s]|[B;200ub]|[B;-1]|[I;]|[I;1,2,]|[I;1b,2s]|[I;1L]|[I; 1 , 2 ]|[I;1.0]|[I;"a"]|[L;1]|[L;1b,2]|[L;1L]
[X;1]|[b;1]|[ I;1]|[I ;1]|[I;,]|[1;2]|[I;true]|[I;0x10]|[|[1|[1 2]|{a:[}|[L;|\u00e9|"\u00e9"|\U0001f600|"\U0001f600"|#a|@a|~|1/2|(1)|a(|a()|"a"b|1 2|{}x|0.0.1|1.5.2|--1|+-1|0b1b|0b1L|0x1L|0x1f|0x1d|0b|0x|00|00.5|01.5|0_1|0e1|-0|+0b1|-0x1|- 1|1 b""".replace("\n", "|").split("|")


@session()
def literals(p):
    """What each way of writing a value reads as."""
    for literal in LITERALS:
        p.reset("p:v", "{}")
        p.value(f"data modify storage p:v v set value {literal}")
        p.show("storage p:v", "v")
    for literal in ("{n:1_000}", "{b:0xffub}", "{u:uuid(\"f81d4fae-7dec-11d0-a765-00a0c91e6bf6\")}", "{f:.5}", "{x:+a}"):
        p.value(f"data merge storage p:v {literal}")
        p.show("storage p:v")
    # How values are shown.
    for literal in ("1.0E7d", "9999999.0d", "0.001d", "9.999E-4d", "1.0E7f", "1234567.0f", "1.0E-3f", "1.0E-4f", "0.1f", "0.1d", "1e300", "1e-300", "3.4e38f",
                    "123456789012L", '"q\\"d"', "'q\\'s'", '"q\\"d\\\'s"', '"back\\\\slash"', '"new\\nline"', '"\\u0001"', '{"a b":1,"it\'s":2,"q\\"":3,"":4,"0":5,a:6,B:7,"+":8,"a.b":9,"a-b":10,"a:b":11,true:12,"\u00e9":13}',
                    "[B;1b,-1b]", "[I;]", "[L;5L]", "{z:1,a:2,m:3,b:4,Z:5}", "[[],[[]],{},[{}]]", '["a",\'b\']', "100000000000000000000.0d", "0.1e1f"):
        p.reset("p:v", "{}")
        p.value(f"data modify storage p:v v set value {literal}")
        p.show("storage p:v", "v")
        p.value("data modify storage p:v t set string storage p:v v")
        p.show("storage p:v", "t")
        p.command('tellraw @s {storage:"p:v",nbt:"v"}')


@session()
def deep_values(p):
    """How deep a value may be written. Vanilla's own stack overflows a
    little above this."""
    for depth in (60, 63, 64, 65, 127, 128, 200, 300, 400):
        for opened, closed, inner in (("[", "]", ""), ("{a:", "}", "1")):
            p.reset("p:v", "{}")
            p.value(f"data modify storage p:v v set value {opened * depth}{inner}{closed * depth}")
            p.value("execute if data storage p:v v")
            p.show("storage p:v", "v")


@session()
def deep_joins(p):
    """How deep one value may be put inside another."""
    for opened, closed, path in (("{a:", "}", "a"), ("[", "]", "[0]")):
        half = f"{opened * 250}{'1' if path == 'a' else ''}{closed * 250}"
        for first in (250, 255, 256, 257, 258, 259, 260, 261, 262, 263):
            deep = "v" + (".a" if path == "a" else "[0]") * 249
            for op in ("set", "merge", "append"):
                p.reset("p:a", f"{{v:{half}}}")
                p.reset("p:b", f"{{v:{opened * first}{'1' if path == 'a' else ''}{closed * first}}}")
                p.value(f"data modify storage p:a {deep} {op} from storage p:b v")
                p.value(f"execute if data storage p:a {deep}{'.a' if path == 'a' else '[0]'}")


@session()
def deep_paths(p):
    """How deep a path may reach into nothing."""
    for depth in (62, 63, 64, 65, 127, 128, 255, 256, 257, 300, 400):
        for step in (".a", "[]", "[{a:1}]"):
            p.reset("p:v", "{}")
            path = "a" + step * (depth - 1)
            p.value(f"data modify storage p:v {path} set value 1")
            p.value(f"execute if data storage p:v {path}")
            p.value(f"data remove storage p:v {path}")


@session()
def sizes(p):
    """How large a storage may grow, by doubling lists of small things."""
    for seed, times in (("1", 20), ('"0123456789abcdef"', 18), ("{a:1b}", 16), ("[I;1,2,3,4]", 18), ('"\u00e9\u00e9\u00e9\u00e9"', 18), ("[]", 18), ("{}", 16)):
        p.reset("p:v", f"{{l:[{','.join([seed] * 64)}]}}")
        for _ in range(times):
            p.value("data modify storage p:v l append from storage p:v l[]")
            p.value("execute if data storage p:v l[]")
        p.value(f"data modify storage p:v l append value {seed}")
        p.value("data modify storage p:v copy set from storage p:v l")
        p.value("data merge storage p:v {x:1}")
        p.value(f"data modify storage p:v l set value [{seed}]")
        p.value("data modify storage p:v x set value 2")
    p.reset("p:v", "{}")
    for length in (1000, 20000, 30000):
        p.value(f'data modify storage p:v s set value "{"x" * length}"')
        p.value("data get storage p:v")
    for count in (100, 1000, 3000):
        p.value(f"data modify storage p:v s set value [{','.join(['1'] * count)}]")
        p.show("storage p:v")


# Blocks: how each is placed, what is merged into it, and which paths to read
# back. Every one also gets BLOCK_EDITS.
BLOCKS = {
    "chest": ["{Items:[{Slot:0b,id:\"minecraft:stone\",count:3},{Slot:26b,id:\"minecraft:dirt\",count:64}]}", "{Items:[{Slot:27b,id:\"minecraft:stone\"}]}",
              "{Items:[{Slot:1b,id:\"stone\"}]}", "{Items:[{Slot:1b,id:\"minecraft:nope\"},{Slot:2b,id:\"minecraft:dirt\"}]}", "{Items:[{Slot:3b,id:\"minecraft:stone\",count:0}]}",
              "{Items:[{Slot:3b,id:\"minecraft:stone\",count:100}]}", "{Items:[{Slot:3b,id:\"minecraft:diamond_sword\",count:5}]}", "{Items:[{id:\"minecraft:stone\"}]}",
              "{Items:[{Slot:4b,id:\"minecraft:stone\"},{Slot:4b,id:\"minecraft:dirt\"}]}", "{Items:\"x\"}", "{Items:[]}", "{Items:[{Slot:0,id:\"minecraft:stone\",count:2b}]}",
              "{Lock:{items:\"minecraft:stick\"}}", "{Lock:\"x\"}", "{CustomName:\"Box\"}", "{CustomName:{nope:1}}", "{LootTable:\"minecraft:chests/igloo_chest\",LootTableSeed:5L}"],
    "furnace": ["{Items:[{Slot:0b,id:\"minecraft:beef\"},{Slot:1b,id:\"minecraft:coal\",count:2}]}", "{lit_time_remaining:100s}", "{cooking_time_spent:50s,cooking_total_time:200s}", "{lit_time_remaining:\"x\"}",
                "{lit_time_remaining:70000}", "{RecipesUsed:{\"minecraft:cooked_beef\":3}}", "{RecipesUsed:{\"minecraft:nope\":3}}"],
    "hopper": ["{Items:[{Slot:4b,id:\"minecraft:stone\"}]}", "{TransferCooldown:5}", "{TransferCooldown:-3}", "{Items:[{Slot:5b,id:\"minecraft:stone\"}]}"],
    "dispenser": ["{Items:[{Slot:8b,id:\"minecraft:arrow\",count:7}]}"],
    "barrel": ["{Items:[{Slot:8b,id:\"minecraft:arrow\",count:7}]}"],
    "shulker_box": ["{Items:[{Slot:8b,id:\"minecraft:arrow\",count:7}]}"],
    "brewing_stand": ["{Items:[{Slot:3b,id:\"minecraft:nether_wart\"}],Fuel:7b,BrewTime:40s}", "{Fuel:300}"],
    "spawner": ["{SpawnData:{entity:{id:\"minecraft:pig\"}},Delay:20s}", "{SpawnData:\"x\"}", "{SpawnData:{entity:{id:\"minecraft:nope\"}}}", "{Delay:-1s,MaxNearbyEntities:1s}", "{SpawnPotentials:[{weight:1,data:{entity:{id:\"minecraft:cow\"}}}]}", "{MinSpawnDelay:0s,MaxSpawnDelay:0s}"],
    "trial_spawner": ["{spawn_data:{entity:{id:\"minecraft:pig\"}}}", "{total_mobs_spawned:3}"],
    "vault": ["{config:{loot_table:\"minecraft:chests/igloo_chest\"}}"],
    "command_block": ["{Command:\"say hi\"}", "{auto:1b}", "{Command:5}", "{SuccessCount:4,TrackOutput:0b,LastOutput:\"x\"}", "{powered:1b}", "{CustomName:\"Bob\"}"],
    "oak_sign": ["{front_text:{messages:[\"a\",\"b\",{text:\"c\",color:\"red\"},\"\"]}}", "{front_text:{messages:[\"a\"]}}", "{front_text:{color:\"red\",has_glowing_text:1b,messages:[\"\",\"\",\"\",\"\"]}}", "{front_text:{color:\"nope\",messages:[\"\",\"\",\"\",\"\"]}}", "{is_waxed:1b}", "{back_text:\"x\"}",
                 "{front_text:{messages:[{storage:\"p:s\",nbt:\"n\"},{selector:\"Alice\"},\"\",\"\"]}}"],
    "lectern": ["{Book:{id:\"minecraft:written_book\",components:{\"minecraft:written_book_content\":{title:\"t\",author:\"a\",pages:[\"x\",\"y\"]}}},Page:1}", "{Page:9}", "{Book:{id:\"minecraft:stone\"}}", "{Book:{}}"],
    "jukebox": ["{RecordItem:{id:\"minecraft:music_disc_cat\"},ticks_since_song_started:20L}", "{RecordItem:{id:\"minecraft:stone\"}}", "{RecordItem:{}}"],
    "decorated_pot": ["{sherds:[\"minecraft:angler_pottery_sherd\",\"minecraft:brick\"],item:{id:\"minecraft:dirt\",count:4}}", "{sherds:[\"minecraft:nope\"]}", "{LootTable:\"minecraft:pots/trial_chambers/corridor\"}", "{sherds:{front:{id:\"minecraft:angler_pottery_sherd\"}}}", "{sherds:{back:{id:\"minecraft:brick\"},left:{id:\"minecraft:brick\"},right:{id:\"minecraft:brick\"},front:{id:\"minecraft:angler_pottery_sherd\"}}}", "{sherds:{front:{id:\"minecraft:angler_pottery_sherd\"},back:{id:\"minecraft:nope\"}}}", "{sherds:{front:{id:\"minecraft:angler_pottery_sherd\"},back:{id:\"minecraft:stone\",count:3}}}", "{sherds:{front:{id:\"minecraft:angler_pottery_sherd\"},back:\"minecraft:brick\"}}", "{sherds:{front:{id:\"minecraft:angler_pottery_sherd\"},top:{id:\"minecraft:angler_pottery_sherd\"}}}", "{sherds:{front:{id:\"minecraft:brick\",components:{\"minecraft:damage\":3}}}}", "{sherds:{front:{id:\"minecraft:angler_pottery_sherd\"},back:{id:\"minecraft:air\"}}}", "{sherds:{}}", "{sherds:\"x\"}", "{sherds:[{id:\"minecraft:angler_pottery_sherd\"},{id:\"minecraft:angler_pottery_sherd\"},{id:\"minecraft:angler_pottery_sherd\"},{id:\"minecraft:angler_pottery_sherd\"}]}", "{sherds:[\"minecraft:brick\",\"minecraft:brick\",\"minecraft:brick\",\"minecraft:brick\"]}"],
    "chiseled_bookshelf": ["{Items:[{Slot:1b,id:\"minecraft:book\"}],last_interacted_slot:2}", "{Items:[{Slot:2b,id:\"minecraft:stone\"}]}"],
    "oak_shelf": ["{Items:[{Slot:1b,id:\"minecraft:book\",count:9}]}"],
    "campfire": ["{Items:[{Slot:1b,id:\"minecraft:beef\"}],CookingTimes:[I;1,2,3,4],CookingTotalTimes:[I;600,600,600,600]}", "{CookingTimes:[I;1]}"],
    "crafter": ["{Items:[{Slot:1b,id:\"minecraft:oak_log\"}],disabled_slots:[I;0,3],triggered:1,crafting_ticks_remaining:4}", "{disabled_slots:[I;77]}"],
    "beacon": ["{primary_effect:\"minecraft:speed\",secondary_effect:\"minecraft:regeneration\"}", "{primary_effect:\"minecraft:poison\"}", "{Levels:4}", "{CustomName:\"Bea\"}"],
    "bee_nest": ["{bees:[{entity_data:{id:\"minecraft:bee\"},min_ticks_in_hive:10,ticks_in_hive:5}],flower_pos:[I;1,2,3]}", "{bees:[{entity_data:{}}]}"],
    "player_head": ["{profile:\"Bob\"}", "{profile:{name:\"Bob\",id:[I;1,2,3,4]}}", "{note_block_sound:\"minecraft:entity.pig.ambient\"}", "{custom_name:\"Hat\"}"],
    "white_banner": ["{patterns:[{pattern:\"minecraft:cross\",color:\"red\"}]}", "{patterns:[{pattern:\"minecraft:nope\",color:\"red\"}]}", "{CustomName:\"Flag\"}"],
    "comparator": ["{OutputSignal:9}"], "daylight_detector": ["{x:9}"], "enchanting_table": ["{CustomName:\"Tome\"}"], "ender_chest": ["{CustomName:\"x\"}"], "bell": ["{a:1}"], "white_bed": ["{a:1}"], "conduit": ["{Target:[I;1,2,3,4]}"],
    "sculk_sensor": ["{last_vibration_frequency:7}", "{listener:{event_delay:5}}", "{listener:\"x\"}"], "sculk_shrieker": ["{warning_level:3}"], "sculk_catalyst": ["{cursors:[]}"], "suspicious_sand": ["{item:{id:\"minecraft:diamond\"}}", "{LootTable:\"minecraft:archaeology/desert_well\",LootTableSeed:1L}"],
    "end_gateway": ["{Age:5L,exit_portal:[I;1,2,3]}"], "structure_block": ["{name:\"p:x\",posX:5}", "{sizeX:99}"], "jigsaw": ["{pool:\"minecraft:empty\",joint:\"aligned\"}"], "creaking_heart": ["{a:1}"], "copper_golem_statue": ["{CustomName:\"x\"}"],
}
BLOCK_EDITS = ("merge {id:\"minecraft:furnace\"}", "merge {x:5,y:6,z:7}", "merge {Nonsense:1}", "merge {components:{\"minecraft:damage\":3}}", "merge {components:{nope:1}}", "merge {keepPacked:1b}")


def at_block(p, pos, line):
    kind, rest = line.split(" ", 1)
    if kind == "merge":
        p.value(f"data merge block {pos} {rest}")
    elif kind == "remove":
        p.value(f"data remove block {pos} {rest}")
    else:
        p.value(f"data modify block {pos} {rest}")
    p.show(f"block {pos}")


@session()
def blocks(p):
    """What each block keeps of what is written to it."""
    p.freeze()
    p.reset()
    pos = "2 -60 2"
    for kind, merges in BLOCKS.items():
        for merge in merges:
            p.do(f"setblock {pos} minecraft:air strict")
            p.do(f"setblock {pos} minecraft:{kind} strict")
            p.show(f"block {pos}")
            at_block(p, pos, f"merge {merge}")
            p.value(f"data merge block {pos} {merge}")
            key = re.match(r"\{([a-zA-Z_]+)", merge)[1]
            p.value(f"data get block {pos} {key}")
            at_block(p, pos, f"remove {key}")
        for line in BLOCK_EDITS:
            at_block(p, pos, line)
        for key in ("id", "x", "nope", "{}"):
            at_block(p, pos, f"remove {key}")
        at_block(p, pos, "modify x set value 77")
    # The rest of the operations on a box.
    p.do(f"setblock {pos} minecraft:air strict")
    p.do(f"setblock {pos} minecraft:chest strict")
    stone = '{Slot:0b,id:"minecraft:stone",count:3}'
    for line in (f"modify Items append value {stone}", f"modify Items set value [{stone}]", "modify Items[0].count set value 9", "modify Items[0].id set value \"minecraft:dirt\"",
                 "modify Items[0].id set string storage p:s s", "modify Items append from block 2 -60 2 Items[0]", "modify Items[{Slot:5b}].id set value \"minecraft:dirt\"", "modify Items[0].components set value {\"minecraft:damage\":3}",
                 "modify Items[0].components.\"minecraft:custom_name\" set value \"Hi\"", "modify Items prepend value {Slot:9b,id:\"minecraft:gold_ingot\"}", "modify Items insert 1 value {Slot:7b,id:\"minecraft:iron_ingot\"}",
                 "modify Items[0] merge value {count:12}", "modify {} merge value {CustomName:\"Hey\"}", "modify {} set value {CustomName:\"Hey\"}", "remove Items[0]", "remove Items[]", "remove Items[0]", "remove Items",
                 "modify Items set from entity Alice Inventory", "modify CustomName set value \"a\"", "modify CustomName set value \"a\""):
        at_block(p, pos, line)
    p.value(f"data get block {pos} Items[0].count 2.5")
    p.value(f"execute if data block {pos} CustomName")
    p.value(f"execute store result block {pos} Items[0].count byte 1 run data get storage p:s n")
    p.value(f"execute store result block {pos} new int 1 run data get storage p:s n")
    for where in ("0 -61 0", "0 -64 0", "0 -65 0", "0 400 0", "1000 -60 1000", "40000000 0 0", "~ ~ ~", "^ ^ ^1"):
        for line in ("get block {}", "get block {} x", "merge block {} {{a:1}}", "remove block {} a", "modify block {} a set value 1", "modify storage p:s x set from block {}"):
            p.value("data " + line.format(where))


# How each entity is summoned, and the merges only it gets.
STONE = '{id:"minecraft:stone",count:3}'
ENTITIES = {
    "item": (f"Item:{STONE}", ['{Item:{id:"minecraft:dirt",count:1}}', '{Item:{id:"minecraft:nope"}}', '{Item:{id:"minecraft:stone",count:99}}', "{Age:5s,PickupDelay:9s}", "{Health:2s}", "{Owner:[I;1,2,3,4],Thrower:[I;1,2,3,4]}", '{Item:{}}']),
    "experience_orb": ("Value:5s", ["{Value:7s}", "{Count:3}", "{Age:5s,Health:2s}", "{Value:-4s}"]),
    "arrow": ("", ["{damage:7.5d}", "{pickup:1b,crit:1b,PierceLevel:3b}", "{life:20s,inGround:1b,shake:2b}", '{item:{id:"minecraft:tipped_arrow",components:{"minecraft:potion_contents":{potion:"minecraft:poison"}}}}', "{Owner:[I;1,2,3,4]}"]),
    "spectral_arrow": ("", ["{Duration:50}"]), "trident": ("", ["{DealtDamage:1b}", '{item:{id:"minecraft:trident",components:{"minecraft:damage":3}}}']),
    "falling_block": ('BlockState:{Name:"minecraft:sand"},Time:1', ['{BlockState:{Name:"minecraft:gravel"}}', '{BlockState:"minecraft:gravel"}', '{BlockState:{id:"minecraft:oak_log",properties:{axis:"x"}}}', "{Time:50}", "{HurtEntities:1b,FallHurtMax:9,FallHurtAmount:2f}", "{DropItem:0b,CancelDrop:1b}", '{BlockState:{Name:"minecraft:nope"}}', '{BlockState:{Name:"minecraft:chest"},TileEntityData:{a:1}}']),
    "tnt": ("", ["{fuse:20s}", "{explosion_power:9f}", '{block_state:{Name:"minecraft:stone"}}', '{block_state:"minecraft:stone"}', "{owner:[I;1,2,3,4]}"]),
    "minecart": ("", ['{DisplayState:{Name:"minecraft:dirt"},DisplayOffset:3}', "{FlippedRotation:1b}"]),
    "chest_minecart": ("", [f"{{Items:[{{Slot:2b,id:\"minecraft:stone\",count:3}}]}}", '{LootTable:"minecraft:chests/igloo_chest"}']),
    "hopper_minecart": ("", ["{Enabled:0b}", '{Items:[{Slot:4b,id:"minecraft:stone"}]}']), "furnace_minecart": ("", ["{Fuel:50s,PushX:1d}"]), "tnt_minecart": ("", ["{fuse:50}"]),
    "spawner_minecart": ("", ['{SpawnData:{entity:{id:"minecraft:pig"}}}']), "command_block_minecart": ("", ['{Command:"say hi"}', '{LastOutput:"x",SuccessCount:3}']),
    "oak_boat": ("", ["{a:1}"]), "oak_chest_boat": ("", ['{Items:[{Slot:2b,id:"minecraft:stone",count:3}]}']),
    "fireball": ("", ["{ExplosionPower:4b}", "{acceleration_power:0.5d}"]), "small_fireball": ("", ["{acceleration_power:0.5d}"]), "dragon_fireball": ("", ["{acceleration_power:0.5d}"]), "wither_skull": ("", ["{dangerous:1b}"]),
    "wind_charge": ("", ["{acceleration_power:0.5d}"]), "snowball": ("", ['{Item:{id:"minecraft:egg"}}', "{Item:{}}"]), "egg": ("", ['{Item:{id:"minecraft:stone"}}']), "ender_pearl": ("", ["{Owner:[I;1,2,3,4]}"]),
    "experience_bottle": ("", ["{HasBeenShot:1b}"]), "splash_potion": ("", ['{Item:{id:"minecraft:splash_potion",components:{"minecraft:potion_contents":{potion:"minecraft:poison"}}}}']),
    "firework_rocket": ("LifeTime:100", ["{Life:5,LifeTime:50,ShotAtAngle:1b}", '{FireworksItem:{id:"minecraft:firework_rocket",components:{"minecraft:fireworks":{flight_duration:3}}}}']),
    "shulker_bullet": ("", ["{Steps:5}"]), "llama_spit": ("", ["{a:1}"]),
    "area_effect_cloud": ("Duration:1000", ["{Radius:5f}", "{Duration:99,WaitTime:3}", '{potion_contents:{potion:"minecraft:poison"}}', '{custom_particle:{type:"minecraft:flame"}}', '{Particle:{type:"minecraft:flame"}}']),
    "end_crystal": ("", ["{ShowBottom:0b}", "{beam_target:[I;1,2,3]}"]), "eye_of_ender": ("", ['{Item:{id:"minecraft:stone"}}']), "evoker_fangs": ("", ["{Warmup:5}"]), "ominous_item_spawner": (f"item:{STONE}", ["{spawn_item_after_ticks:99L}"]),
    "painting": ('variant:"minecraft:kebab",facing:2b,block_pos:[I;2,-58,2]', ['{variant:"minecraft:alban"}', "{facing:3b}", "{block_pos:[I;3,-58,2]}", '{variant:"minecraft:nope"}']),
    "item_frame": ("Facing:1b,block_pos:[I;2,-60,2]", [f"{{Item:{STONE}}}", "{ItemRotation:3b}", "{Fixed:1b}", "{Invisible:1b}", "{Facing:2b}", "{ItemDropChance:0.5f}"]),
    "leash_knot": ("block_pos:[I;2,-60,2]", ["{a:1}"]),
    "armor_stand": ("", ["{Small:1b}", "{ShowArms:1b,NoBasePlate:1b,Marker:1b,Invisible:1b}", "{Pose:{Head:[10f,0f,0f]}}", "{DisabledSlots:5}", '{equipment:{head:{id:"minecraft:stone"}}}', "{Health:5f}", '{Pose:"x"}', '{equipment:{head:{id:"minecraft:nope"},feet:{id:"minecraft:iron_boots"}}}']),
    "text_display": ('text:"hi"', ['{text:"yo"}', "{line_width:50}", "{background:5}", '{text:{nope:1}}', '{billboard:"center"}', "{transformation:{scale:[2f,2f,2f]}}", "{view_range:3f}"]), "block_display": ("", ['{block_state:{Name:"minecraft:dirt"}}', '{block_state:"minecraft:dirt"}']),
    "item_display": ("", [f"{{item:{STONE}}}", '{item_display:"head"}']), "interaction": ("", ["{width:3f,height:2f}", "{response:1b}"]), "marker": ("", ["{data:{a:1}}"]),
    "pig": ("NoAI:1b", ["{Health:3f}", "{Health:-5f}", "{Health:900f}", '{equipment:{saddle:{id:"minecraft:saddle"}}}', "{Age:-500}", "{InLove:50}", '{variant:"minecraft:cold"}', '{variant:"minecraft:nope"}', "{NoAI:0b}", "{PersistenceRequired:1b,CanPickUpLoot:1b,LeftHanded:1b}",
                        '{attributes:[{id:"minecraft:max_health",base:40d}]}', '{attributes:[{id:"minecraft:scale",base:2d}]}', '{attributes:[{id:"minecraft:nope",base:2d}]}', '{active_effects:[{id:"minecraft:speed",amplifier:1b,duration:200}]}', '{active_effects:[]}', '{active_effects:[{id:"minecraft:nope"}]}', "{AbsorptionAmount:4f}",
                        "{HurtTime:5s,DeathTime:3s}", '{drop_chances:{head:1f}}', '{leash:{UUID:[I;1,2,3,4]}}', '{leash:[I;3,-60,3]}', '{DeathLootTable:"minecraft:entities/cow"}', '{Team:"nope"}', '{sleeping_pos:[I;1,2,3]}', '{Brain:{memories:{}}}', "{last_hurt_by_mob:[I;1,2,3,4]}", "{home_pos:[I;1,2,3],home_radius:5}"]),
    "zombie": ("NoAI:1b", ["{IsBaby:1b}", "{IsBaby:0b}", '{equipment:{mainhand:{id:"minecraft:iron_sword"},head:{id:"minecraft:iron_helmet"}}}', '{equipment:{mainhand:{id:"minecraft:stone",count:99}}}', '{equipment:{body:{id:"minecraft:stone"}}}', "{CanBreakDoors:1b}", "{DrownedConversionTime:20}", '{equipment:"x"}']),
    "creeper": ("NoAI:1b", ["{powered:1b}", "{ignited:1b,Fuse:5s,ExplosionRadius:9b}"]), "slime": ("NoAI:1b,Size:1", ["{Size:3}", "{Size:200}"]), "sheep": ("NoAI:1b", ["{Color:5b}", "{Sheared:1b}", "{Color:99b}"]),
    "villager": ("NoAI:1b", ['{VillagerData:{profession:"minecraft:farmer",level:2,type:"minecraft:desert"}}', '{Offers:{Recipes:[{buy:{id:"minecraft:dirt"},sell:{id:"minecraft:stone"}}]}}', '{Inventory:[{id:"minecraft:bread",count:3}]}', "{FoodLevel:5b,Xp:9}", '{VillagerData:{profession:"minecraft:nope"}}']),
    "horse": ("NoAI:1b", ["{Tame:1b,Variant:3}", '{equipment:{saddle:{id:"minecraft:saddle"},body:{id:"minecraft:iron_horse_armor"}}}', "{Temper:50,Owner:[I;1,2,3,4]}"]), "donkey": ("NoAI:1b", ['{ChestedHorse:1b,Items:[{Slot:1b,id:"minecraft:stone"}]}', "{ChestedHorse:0b}"]), "llama": ("NoAI:1b", ["{Strength:5,ChestedHorse:1b}", "{Strength:99}"]),
    "wolf": ("NoAI:1b", ["{Owner:[I;1,2,3,4]}", "{CollarColor:3b,Sitting:1b}", '{variant:"minecraft:ashen"}']), "cat": ("NoAI:1b", ['{variant:"minecraft:red"}']), "bee": ("NoAI:1b", ["{HasNectar:1b,HasStung:1b}", "{hive_pos:[I;1,2,3]}"]), "enderman": ("NoAI:1b", ['{carriedBlockState:{Name:"minecraft:sand"}}', '{carriedBlockState:"minecraft:sand"}']),
    "warden": ("NoAI:1b", ["{anger:{suspects:[]}}"]), "wither": ("NoAI:1b", ["{Invul:50}", "{Health:90f}"]), "iron_golem": ("NoAI:1b", ["{PlayerCreated:1b}"]), "bat": ("NoAI:1b", ["{BatFlags:1b}"]), "shulker": ("NoAI:1b", ["{Peek:50b,AttachFace:2b,Color:3b}"]), "piglin": ("NoAI:1b", ['{Inventory:[{id:"minecraft:gold_ingot"}]}', "{TimeInOverworld:20,IsImmuneToZombification:1b}"]),
    "axolotl": ("NoAI:1b", ["{Variant:3,FromBucket:1b}"]), "phantom": ("NoAI:1b", ["{size:3}"]), "vex": ("NoAI:1b", ["{life_ticks:50,bound_pos:[I;1,2,3]}"]), "zombie_villager": ("NoAI:1b", ["{ConversionTime:50}"]), "copper_golem": ("NoAI:1b", ['{weather_state:"oxidized"}', "{next_weather_age:-2L}"]), "allay": ("NoAI:1b", ['{Inventory:[{id:"minecraft:stone"}]}']),
}
SHARED = ('{CustomName:"Bob"}', "{CustomNameVisible:1b}", '{CustomName:{nope:1}}', '{Tags:["a","b"]}', '{Tags:"x"}', '{Tags:["c","c",5]}', "{Pos:[2.5d,-58d,3.5d]}", "{Pos:[1d]}", '{Pos:"x"}', "{Pos:[2,3,4]}", "{Pos:[2.5d,-58d,2.5d]}",
          "{Motion:[0.1d,0.2d,0.3d]}", "{Motion:[20d,0d,0d]}", "{Motion:[5]}", "{Rotation:[45f,10f]}", "{Rotation:[500f,200f]}", "{Rotation:[1d,2d]}", "{UUID:[I;1,2,3,4]}", '{UUID:"x"}', '{id:"minecraft:cow"}', "{Fire:100s}", "{Fire:-9s}", "{Air:5s}", "{NoGravity:1b}", "{Silent:1b}", "{Glowing:1b}", "{Invulnerable:1b}",
          "{TicksFrozen:20}", "{HasVisualFire:1b}", "{OnGround:1b}", "{fall_distance:5d}", "{PortalCooldown:9}", "{data:{k:1}}", "{data:5}", "{Nonsense:1}", '{Passengers:[{id:"minecraft:pig"}]}', "{NoGravity:\"x\"}", "{Air:70000}")


def key_of(merge):
    return re.match(r"\{([a-zA-Z_]+)", merge)[1]


def entity_mode(which):
    @session()
    def record(p):
        p.freeze()
        p.reset()
        for kind, (extra, merges) in list(ENTITIES.items())[which::4]:
            hung = "2 -58 2" if kind == "painting" else "2 -60 2" if kind in ("item_frame", "leash_knot") else "2.5 -58 2.5"
            spawn = f"minecraft:{kind}"
            p.summon("it", spawn, hung, extra)
            it = p.who()
            p.command(f"data get entity {it}")
            for merge in SHARED:
                key = key_of(merge)
                p.value(f"data merge entity {it} {merge}")
                p.command(f"data get entity {it} {key}")
            for path in ("CustomName", "CustomNameVisible", "Tags[0]", "Tags", "Pos", "Pos[0]", "Motion", "Rotation[0]", "UUID", "id", "Air", "Fire", "data", "nope", "{}", "NoGravity"):
                p.value(f"data remove entity {it} {path}")
                p.command(f"data get entity {it} {re.split('[[]', path)[0]}".replace(" {}", ""))
            for line in ("Pos[1] set value -57.5d", "Pos[0] set value 5", 'Tags append value "z"', 'Tags set value ["it"]', 'CustomName set string storage p:s s', "Motion[1] set value 1", "Rotation set value [10f,20f]", "UUID[0] set value 5",
                         "data set from storage p:s c", "Rotation set from storage p:s ia", 'Tags append from storage p:s s'):
                p.value(f"data modify entity {it} {line}")
                p.command(f"data get entity {it} {re.split('[[ ]', line)[0]}")
            p.value(f"execute store result entity {it} Air short 1 run data get storage p:s n")
            p.value(f"execute store result entity {it} Pos[0] double 0.5 run data get storage p:s n")
            p.command(f"data get entity {it} Pos")
            p.value(f"execute if entity {it}")
            p.value(f"data merge entity {it} {{Pos:[1e9d,0d,0d]}}")
            p.value(f"execute if entity {it}")
            p.do(f"kill {it}")
            for merge in merges:
                p.summon("it", spawn, hung, extra)
                it = p.who()
                key = key_of(merge)
                p.command(f"data get entity {it} {key}")
                p.value(f"data merge entity {it} {merge}")
                p.command(f"data get entity {it} {key}")
                p.value(f"data remove entity {it} {key}")
                p.command(f"data get entity {it} {key}")
                p.command(f"data get entity {it}")
                p.value(f"execute if entity {it}")
                p.do(f"kill {it}")
                p.do("kill @e[type=!player]")
    record.__doc__ = "What entities keep of what is written to them."
    return record


@session()
def targets(p):
    """Whom a write may reach, passengers and vehicles, and players."""
    p.freeze()
    p.reset()
    for line in ("data merge entity Alice {Health:5f}", "data modify entity Alice Health set value 5f", "data remove entity Alice Tags", "data get entity Alice", "data get entity Alice Health", "data get entity Alice Health 2",
                 "data get entity Alice Inventory", "data get entity Alice nope", "data merge entity @e[tag=no] {a:1}", "data merge entity @e {a:1}", "data get entity @e", "data merge entity Nobody {a:1}", "data merge entity Alice {}",
                 "data modify entity Alice Pos[0] set value 5d", "execute store result entity Alice Health float 1 run data get storage p:s n", "data modify storage p:s x set from entity Alice Health", "data modify storage p:s x set from entity Alice"):
        if line in ("data get entity Alice", "data modify storage p:s x set from entity Alice"):
            p.value(line.replace("data get", "execute if data") if "get" in line else line)
        else:
            p.value(line)
    rider = '{id:"minecraft:pig",Tags:["rider"],NoAI:1b,Passengers:[{id:"minecraft:chicken",Tags:["top"],NoAI:1b}]}'
    p.do(f'summon minecraft:minecart 2.5 -60 2.5 {{Tags:["cart"],Passengers:[{rider}]}}')
    for who in ("cart", "rider", "top"):
        at = f"@e[tag={who},limit=1]"
        for line in (f"data get entity {at} Passengers[0].id", f'data merge entity {at} {{CustomName:"n"}}', f"data merge entity {at} {{Pos:[8.5d,-60d,8.5d]}}", f"data get entity {at} Pos", f"data remove entity {at} Passengers", f"data get entity {at} Passengers[0].id",
                     f"data modify entity {at} Passengers[0].CustomName set value \"p\"", f"data merge entity {at} {{Passengers:[]}}", f"data modify entity {at} Passengers append value {{id:\"minecraft:cow\"}}", f"data merge entity {at} {{Rotation:[30f,0f]}}"):
            p.value(line)
        for other in ("cart", "rider", "top"):
            p.value(f"data get entity @e[tag={other},limit=1] Pos")
        p.value("execute if entity @e[type=!player]")
    p.do("kill @e[type=!player]")
    # Straight across chunks and out of the world.
    p.do('summon minecraft:pig 2.5 -60 2.5 {Tags:["far"],NoAI:1b}')
    for pos in ("[40.5d,-60d,2.5d]", "[2.5d,-60d,2.5d]", "[2.5d,-500d,2.5d]", "[2.5d,5000d,2.5d]", "[2000.5d,-60d,2.5d]", "[2.5d,-60d,2.5d]"):
        p.value(f"data merge entity @e[tag=far,limit=1] {{Pos:{pos}}}")
        p.value("data get entity @e[tag=far,limit=1] Pos")


@session()
def clients(p):
    """What Alice's client is told after a write."""
    p.freeze()
    p.reset()
    for kind, merges in {
        "pig": ('{CustomName:"Bob"}', "{CustomNameVisible:1b}", "{NoGravity:1b}", "{Glowing:1b}", "{Fire:100s}", "{Air:5s}", "{Silent:1b}", "{HasVisualFire:1b}", "{Pos:[3.5d,-60d,3.5d]}", "{Pos:[30.5d,-60d,3.5d]}", "{Rotation:[90f,20f]}", "{Motion:[0.1d,0.2d,0d]}", "{Health:3f}", "{Age:-500}",
                '{equipment:{saddle:{id:"minecraft:saddle"}}}', '{attributes:[{id:"minecraft:max_health",base:40d}]}', '{attributes:[{id:"minecraft:movement_speed",base:0.7d}]}', '{active_effects:[{id:"minecraft:speed",amplifier:1b,duration:200}]}', "{active_effects:[]}", '{variant:"minecraft:cold"}', "{TicksFrozen:20}", "{Nonsense:1}"),
        "zombie": ("{IsBaby:1b}", '{equipment:{mainhand:{id:"minecraft:iron_sword"}}}', "{NoAI:0b}"), "armor_stand": ("{Small:1b}", "{ShowArms:1b}", "{Pose:{Head:[10f,0f,0f]}}", '{equipment:{head:{id:"minecraft:stone"}}}', "{Invisible:1b}"),
        "item": ('{Item:{id:"minecraft:dirt",count:2}}',), "item_frame": ('{Item:{id:"minecraft:dirt"}}', "{ItemRotation:2b}", "{Facing:2b}"), "painting": ('{variant:"minecraft:alban"}',), "tnt": ("{fuse:50s}", '{block_state:"minecraft:stone"}'),
        "falling_block": ('{BlockState:"minecraft:gravel"}',), "arrow": ("{crit:1b}", "{Motion:[0d,1d,0d]}"), "minecart": ('{DisplayState:"minecraft:dirt"}', "{Rotation:[50f,0f]}"), "oak_boat": ("{Rotation:[50f,0f]}", '{CustomName:"b"}'), "command_block_minecart": ('{Command:"say x"}', '{LastOutput:"out"}'),
        "text_display": ('{text:"yo"}',), "area_effect_cloud": ("{Radius:5f}",), "slime": ("{Size:3}",), "sheep": ("{Color:3b}",), "villager": ('{VillagerData:{profession:"minecraft:farmer",level:2,type:"minecraft:desert"}}',), "horse": ("{Variant:3}",), "experience_orb": ("{Value:900s}",),
        "end_crystal": ("{ShowBottom:0b}",), "firework_rocket": ("{LifeTime:90}",),
    }.items():
        extra = ENTITIES.get(kind, ("", 0))[0]
        p.summon("it", f"minecraft:{kind}", {"painting": "2 -58 2", "item_frame": "2 -60 2"}.get(kind, "2.5 -60 2.5"), extra)
        for merge in merges:
            p.tell(f"data merge entity {p.who()} {merge}")
        p.do("kill @e[type=!player]")
    p.do("setblock 2 -60 2 minecraft:chest")
    p.tell('data merge block 2 -60 2 {CustomName:"x"}')
    p.tell('data merge block 2 -60 2 {Items:[{Slot:0b,id:"minecraft:stone"}]}')
    for kind, merge in {"oak_sign": '{front_text:{messages:["a","b","c","d"]}}', "command_block": '{Command:"say x"}', "spawner": '{SpawnData:{entity:{id:"minecraft:pig"}}}', "campfire": '{Items:[{Slot:0b,id:"minecraft:beef"}]}', "white_banner": '{patterns:[{pattern:"minecraft:cross",color:"red"}]}',
                        "lectern": '{Page:1}', "decorated_pot": '{sherds:["minecraft:angler_pottery_sherd"]}', "furnace": "{lit_time_remaining:50s}", "beacon": '{primary_effect:"minecraft:speed"}', "player_head": '{profile:"Bob"}', "oak_shelf": '{Items:[{Slot:1b,id:"minecraft:book"}]}'}.items():
        p.tell(f"setblock 2 -60 2 minecraft:{kind}")
        p.tell(f"data merge block 2 -60 2 {merge}")
        p.tell(f"data merge block 2 -60 2 {merge}")


@session()
def compute(p):
    """`compute` as a source: what is computed and where from."""
    p.freeze()
    p.reset()
    p.do("scoreboard objectives add obj dummy")
    p.do("scoreboard players set Alice obj 12")
    p.do("scoreboard players set #fake obj 34")
    one = "minecraft:constant"
    ints = ("5", f'{{type:"{one}",value:7}}', '{type:"add",inputs:[1,2,3]}', '{type:"add",a:1,b:2}', '{type:"minecraft:add",values:[1,2]}', '{type:"minecraft:mul",inputs:[3,4]}', '{type:"minecraft:uniform",min:4,max:4}', '{type:"minecraft:uniform",min_inclusive:4,max_inclusive:4}',
            '{min:4,max:4}', '{type:"minecraft:binomial",n:5,p:1.0}', '{type:"minecraft:score",target:"this",score:"obj"}', '{type:"minecraft:score",target:{type:"minecraft:fixed",name:"#fake"},score:"obj"}', '{type:"minecraft:score",target:{type:"minecraft:fixed",name:"#fake"},score:"obj",scale:2.0}',
            '{type:"minecraft:storage",storage:"p:s",path:"n"}', '{type:"minecraft:storage",storage:"p:s",path:"d"}', '{type:"minecraft:storage",storage:"p:s",path:"nope"}', '{type:"minecraft:storage",storage:"p:s",path:"s"}', '{type:"minecraft:from_float",value:2.7}', '{type:"minecraft:from_float",input:2.7}',
            '{type:"minecraft:abs",input:-4}', '{type:"minecraft:abs",value:-4}', '{type:"minecraft:negate",input:4}', '{type:"minecraft:sub",left:9,right:4}', '{type:"minecraft:sub",a:9,b:4}', '{type:"minecraft:div",a:9,b:4}', '{type:"minecraft:div",left:9,right:0}', '{type:"minecraft:floor_div",left:-9,right:4}',
            '{type:"minecraft:floor_mod",left:-9,right:4}', '{type:"minecraft:mod",left:-9,right:4}', '{type:"minecraft:pow",base:2,exponent:5}', '{type:"minecraft:pow",left:2,right:5}', '{type:"minecraft:max",inputs:[1,9]}', '{type:"minecraft:min",inputs:[1,9]}', '{type:"minecraft:avg",inputs:[1,9]}',
            '{type:"minecraft:weighted_list",distribution:[{weight:1,data:5}]}', '{type:"minecraft:conditional",condition:{condition:"minecraft:random_chance",chance:1.0},on_true:1,on_false:2}', '{type:"minecraft:nope"}', "nope", "minecraft:nope", '"x"', "1.5", "{}", "[1]")
    for number_type in ("integer", "float"):
        for provider in ints:
            p.value(f"data modify storage p:s n set compute default {number_type} {provider}")
            p.show("storage p:s", "n")
        for context in ("default", "entity Alice", "entity @e[tag=no]", "block 1 -60 1", "block 40000000 0 0"):
            for provider in ("3", '{type:"minecraft:score",target:"this",score:"obj"}', '{type:"minecraft:environment_attribute",attribute:"minecraft:gameplay/sky_light_level"}', '{type:"minecraft:enchantment_level",amount:3}'):
                p.value(f"data modify storage p:s n set compute {context} {number_type} {provider}")
                p.show("storage p:s", "n")
        for op in ("append", "prepend", "insert 1", "merge", "set"):
            for target in ("li", "n", "new", "c"):
                p.reset()
                p.value(f"data modify storage p:s {target} {op} compute default {number_type} 8")
                p.show("storage p:s", target)


@session()
def compute_edges(p):
    """Rounding, overflow, division by zero and odd shapes of what `compute` takes."""
    p.freeze()
    p.do("scoreboard objectives add obj dummy")
    top, low = 2147483647, -2147483648
    cases = []
    for kind in ("add", "mul", "max", "min", "avg"):
        cases += [f'{{type:"{kind}",inputs:{inputs}}}' for inputs in (
            "[]", "[1,2]", "[-1,-2]", "[-1,2]", f"[{top},1]", f"[{low},-1]", f"[{top},{top}]", f"[{top},2,{top}]", "[1.5,2]", "[1.6,2.6]", "3", "[x]", '["x"]', "[0.1f,0.2f,0.3f]", "[1b,2L]",
            "[16777217,1]", "[1e30,1e30]", "[{type:add,inputs:[1,2]},4]")]
    for kind in ("sub", "div", "floor_div", "floor_mod", "mod"):
        cases += [f'{{type:"{kind}",left:{left},right:{right}}}' for left, right in (
            (9, 4), (9, -4), (-9, -4), (-9, 4), (8, 4), (9, 0), (0, 0), (low, -1), (low, 1), (top, -1), (1.5, 0.4), (-1.5, 0.4), (1e30, 1e-30), (16777217, 1))]
    cases += [f'{{type:"pow",base:{base},exponent:{exponent}}}' for base, exponent in (
        (2, 0), (0, 0), (2, -1), (1, -5), (-1, -5), (0, -1), (-2, 3), (2, 31), (2, 32), (3, 40), (2, 0.5), (-2, 0.5), (1.5, 2), (10, 9), (10, 10))]
    for kind in ("abs", "negate", "from_float"):
        cases += [f'{{type:"{kind}",input:{value}}}' for value in (low, top, 0, -2.7, 2.5, -2.5, 3e9, -3e9, "1e30", '"x"', "{}", 5000000000)]
    cases += ['{type:"uniform",min:5,max:4}', '{type:"uniform",min:4,max:5}', '{type:"uniform",min:2.5,max:2.5}', '{type:"binomial",n:5,p:0.0}', '{type:"binomial",n:-5,p:1.0}', '{type:"binomial",n:5,p:2.0}',
              '{type:"binomial",n:5}', '{type:"binomial",p:1}', '{type:"binomial",n:2.5,p:1}', '{type:"constant"}', '{type:"constant",value:"x"}', '{type:"constant",value:2.9}', '{type:"constant",value:-2.9}', '{type:"constant",value:1b}',
              '{type:"constant",value:true}', '{type:"constant",value:3000000000L}', '{type:3}', '{type:"Bad Name"}', "{type:{}}", '{type:"constant",value:7,extra:1}', '7b', '"5"', '-1', 'minecraft:', 'a:b/c', 'A',
              '{type:"weighted_list",distribution:[]}', '{type:"weighted_list",distribution:[{weight:0,data:5}]}', '{type:"weighted_list",distribution:[{weight:1,data:9}]}', '{type:"weighted_list",distribution:{weight:1,data:9}}',
              '{type:"weighted_list",distribution:[{weight:-1,data:9}]}', '{type:"weighted_list",distribution:[{data:9}]}', '{type:"weighted_list",distribution:[{weight:1}]}', '{type:"weighted_list"}',
              '{type:"weighted_list",distribution:[{weight:0,data:5},{weight:3,data:6}]}', '{type:"weighted_list",distribution:[{weight:1,data:{type:add,inputs:[4,5]}}]}',
              '{type:"conditional",condition:{type:"random_chance",chance:1.0},on_true:1,on_false:2}', '{type:"conditional",condition:{type:"random_chance",chance:0.0},on_true:1,on_false:2}',
              '{type:"conditional",condition:{type:"random_chance",chance:0.0},on_true:8}', '{type:"conditional",condition:{type:"random_chance",chance:1.0},on_false:8}', '{type:"conditional",on_true:8,on_false:7}',
              '{type:"conditional",condition:{type:"weather_check",raining:false},on_true:1,on_false:2}', '{type:"conditional",condition:{type:"nope"},on_true:1,on_false:2}', '{type:"conditional",condition:"a:b",on_true:1,on_false:2}',
              '{type:"conditional",condition:[],on_true:1,on_false:2}', '{type:"conditional",condition:{type:"entity_properties",entity:"this",predicate:{}},on_true:1,on_false:2}',
              '{type:"score",target:"this",score:"none"}', '{type:"score",target:{type:"fixed",name:"#none"},score:"obj"}', '{type:"score",target:{type:"fixed",name:"Alice"},score:"nope"}', '{type:"score",target:"attacker",score:"obj"}',
              '{type:"score",target:{type:"context",target:"this"},score:"obj"}', '{type:"score",target:"nope",score:"obj"}', '{type:"score",score:"obj"}', '{type:"score",target:"this"}', '{type:"score",target:{type:"fixed"},score:"obj"}',
              '{type:"score",target:{type:"fixed",name:"#x"},score:3}', '{type:"storage",storage:"p:s",path:"l"}', '{type:"storage",storage:"p:s",path:"li"}', '{type:"storage",storage:"p:s",path:"li[]"}', '{type:"storage",storage:"p:s",path:"li[1]"}',
              '{type:"storage",storage:"p:s",path:"c"}', '{type:"storage",storage:"p:s",path:"b"}', '{type:"storage",storage:"p:s",path:"big"}', '{type:"storage",storage:"p:s",path:"huge"}', '{type:"storage",storage:"no:thing",path:"b"}',
              '{type:"storage",storage:"p:s",path:"a["}', '{type:"storage",storage:"p:s",path:""}', '{type:"storage",storage:"P S",path:"b"}', '{type:"storage",storage:"p:s"}', '{type:"storage",path:"b"}', '{type:"storage",storage:3,path:"b"}',
              "x" * 3, "{type:", '{type:"constant",value:1} 2', '{type:add,inputs:[{type:"constant",value:7,note:"x"},"nope"]}', '{type:add,inputs:[{type:"nope"}]}', '{type:sub,left:{type:"nope"},right:"a:b"}']
    cases += ['{type:add,inputs:[{type:add,inputs:[2147483647,1]},5]}', '{type:add,inputs:[{type:div,left:1,right:0},5]}', '{type:abs,input:{type:from_float,input:3e9}}', '{type:max,inputs:[{type:pow,base:2,exponent:40},-3]}',
              '{type:avg,inputs:[3e38,3e38]}', '{type:avg,inputs:[3e38,3e38,-3e38]}', '{type:add,inputs:[3e38,3e38,-3e38]}', '{type:add,inputs:[2147483647,1,-1]}', '{type:mul,inputs:[65536,65536,0]}', '{type:constant,value:1e300}']
    for path in ("long", "big", "huge", "low", "text", "flag", "tiny"):
        cases.append(f'{{type:storage,storage:"p:odd",path:"{path}"}}')
    p.do('data merge storage p:odd {long:9000000000L,big:3e9d,huge:1e300d,low:-3e9d,text:"5",flag:true,tiny:-2.9d}')
    for number_type in ("integer", "float"):
        for provider in cases:
            p.reset()
            p.value(f"data modify storage p:s n set compute default {number_type} {provider}")
            p.show("storage p:s", "n")
        for context in ("default", "entity Alice", "entity @e[type=pig]", "entity @a", "block ~ ~ ~", "block ^ ^ ^1", "block 1 2", "nope", "entity", "default nope", "default"):
            p.value(f"data modify storage p:s n set compute {context} {number_type} {{type:constant,value:3}}")
            p.show("storage p:s", "n")
        for op in ("append", "prepend", "insert 1", "merge", "set"):
            for target in ("li", "n", "new", "c", "ba", "la"):
                p.reset()
                p.value(f"data modify storage p:s {target} {op} compute default {number_type} {{type:constant,value:8}}")
                p.show("storage p:s", target)
        for context in ("entity Alice", "entity @s", "block 1 -60 1"):
            for check in ('{type:"entity_properties",entity:"this",predicate:{type:"player"}}', '{type:"entity_properties",entity:"this",predicate:{type:"pig"}}', '{type:"location_check",predicate:{position:{y:{min:-60}}}}'):
                p.value(f"execute as Alice at @s run data modify storage p:s n set compute {context} {number_type} {{type:conditional,condition:{check},on_true:1,on_false:2}}")
                p.show("storage p:s", "n")


def inventory(p, *paths):
    for path in paths or ("Inventory", "equipment"):
        p.show("entity Alice", path)


@session()
def clear(p):
    """What /clear counts and takes, and from where."""
    p.freeze()
    p.do("gamemode survival Alice")

    def fill():
        p.do("clear Alice")
        for slot, item in {"hotbar.0": "stone 10", "hotbar.8": "dirt 5", "inventory.0": "stone 64", "inventory.26": "diamond_sword[damage=5] 1", "weapon.offhand": "stone 7", "armor.head": "iron_helmet 1", "armor.feet": "stone 2",
                           "enderchest.0": "stone 9", "hotbar.3": "stone[custom_name=\"x\"] 4", "inventory.5": "bundle[bundle_contents=[{id:\"minecraft:stone\",count:4}]] 1"}.items():
            p.do(f"item replace entity Alice {slot} with minecraft:{item}")
    lines = ("clear", "clear Alice", "clear @a", "clear @a[tag=no]", "clear @e", "clear Nobody", "clear @s", "clear Alice stone", "clear Alice minecraft:stone 0", "clear Alice stone 1", "clear Alice stone 12", "clear Alice stone 9999", "clear Alice * 0", "clear Alice *",
             "clear Alice * 3", "clear Alice #minecraft:swords", "clear Alice #minecraft:nope", "clear Alice nope", "clear Alice stone[custom_name=\"x\"]", "clear Alice stone[custom_name]", "clear Alice stone[!custom_name]", "clear Alice stone[count=10]", "clear Alice stone[count~{min:8}]",
             "clear Alice *[damage~{durability:{min:1}}]", "clear Alice *[damage=5]", "clear Alice *[damage=5|count=7]", "clear Alice *[nope=1]", "clear Alice stone[", "clear Alice stone -1", "clear Alice stone 1.5", "clear Alice diamond 0", "clear Alice diamond", "clear Alice iron_helmet", "clear Alice bundle", "clear Alice stone 0 x",
             "clear Alice stone[!custom_name,count=7]", "clear Alice stone[custom_data~{a:1}]", "clear Alice *[bundle_contents~{items:{contains:[{items:\"minecraft:stone\"}]}}]", "clear Alice *[max_stack_size=64] 0")
    for line in lines:
        fill()
        p.value(line)
        inventory(p, "Inventory", "equipment", "EnderItems")
        p.value(line)
    # The cursor and the crafting grid.
    for line in ("clear Alice stone 0", "clear Alice stone 3", "clear Alice stone 12", "clear Alice stone 25", "clear Alice stone", "clear Alice"):
        p.do("clear Alice")
        p.do("item replace entity Alice hotbar.0 with minecraft:stone 10")
        p.do("item replace entity Alice hotbar.1 with minecraft:stone 6")
        p.click(0, 36)
        p.click(0, 1)
        p.click(0, 37)
        p.do("item replace entity Alice hotbar.4 with minecraft:stone 5")
        p.tell(line)
        inventory(p)
        p.value("execute if items entity Alice player.cursor *")
        p.value("execute if items entity Alice player.crafting.* *")
        p.click(0, 41)
        inventory(p)
        p.click(0, 1)
        p.click(0, 42)
        inventory(p)


ITEM_TARGETS = {
    "Alice": None, "pig": "", "zombie": "", "horse": "Tame:1b", "donkey": "Tame:1b,ChestedHorse:1b", "llama": "Tame:1b,ChestedHorse:1b,Strength:2", "villager": "", "piglin": "", "allay": "", "wolf": "", "armor_stand": "", "item_frame": "Facing:1b", "item": f"Item:{STONE}", "chest_minecart": "", "hopper_minecart": "",
    "minecart": "", "oak_chest_boat": "", "oak_boat": "", "item_display": "", "text_display": "", "tnt": "", "fox": "", "copper_golem": "", "snowball": "", "trident": "",
}
SLOTS = ("contents", "container.0", "container.1", "container.26", "container.27", "container.40", "container.41", "container.53", "container.54", "container.*", "hotbar.0", "hotbar.8", "hotbar.9", "hotbar.*", "inventory.0", "inventory.26", "inventory.27", "inventory.*", "enderchest.0", "enderchest.26", "enderchest.*",
         "mob.inventory.0", "mob.inventory.7", "mob.inventory.8", "mob.inventory.*", "horse.0", "horse.14", "horse.15", "horse.*", "weapon", "weapon.mainhand", "weapon.offhand", "weapon.*", "armor.head", "armor.chest", "armor.legs", "armor.feet", "armor.body", "armor.*", "saddle", "player.cursor", "player.crafting.0", "player.crafting.3",
         "player.crafting.4", "player.crafting.*", "nope", "0", "container", "*", "Hotbar.0", "minecraft:hotbar.0")


def slots_mode(which):
    @session()
    def record(p):
        p.freeze()
        p.do("gamemode survival Alice")
        for name, extra in list(ITEM_TARGETS.items())[which::3]:
            who = name
            if extra is not None:
                p.summon("it", f"minecraft:{name}", "2.5 -60 2.5" if name != "item_frame" else "2 -60 2", ",".join(filter(None, [extra, "NoAI:1b" if name not in ("item",) else ""])))
                who = p.who()
            for slot in SLOTS:
                for item in ("stone 3", "iron_helmet"):
                    p.value(f"item replace entity {who} {slot} with minecraft:{item}")
                    p.value(f"execute if items entity {who} {slot} *")
                    p.command(f"data get entity {who} equipment")
                    for path in {"Alice": ("Inventory", "EnderItems")}.get(name, ("Items", "Inventory", "Item", "item")):
                        p.command(f"data get entity {who} {path}")
                    p.value(f"item replace entity {who} {slot} with minecraft:air")
            p.do("kill @e[type=!player]")
    record.__doc__ = "Every slot name on every kind of entity."
    return record


@session()
def block_slots(p):
    """Slots of blocks."""
    p.freeze()
    for kind in ("stone", "chest", "furnace", "hopper", "brewing_stand", "lectern", "jukebox", "chiseled_bookshelf", "oak_shelf", "decorated_pot", "crafter", "campfire", "beacon", "ender_chest", "shulker_box", "dispenser", "composter", "enchanting_table", "crafting_table", "double"):
        p.do("setblock 2 -60 2 minecraft:air strict")
        p.do("setblock 3 -60 2 minecraft:air strict")
        if kind == "double":
            p.do("setblock 2 -60 2 minecraft:chest[type=left,facing=north] strict")
            p.do("setblock 3 -60 2 minecraft:chest[type=right,facing=north] strict")
        else:
            p.do(f"setblock 2 -60 2 minecraft:{kind} strict")
        p.value("execute if items block 2 -60 2 container.* *")
        p.value("execute if items block 2 -60 2 container.0 *")
        for slot in ("container.0", "container.1", "container.2", "container.4", "container.5", "container.8", "container.9", "container.26", "container.27", "container.53", "container.*", "contents", "hotbar.0", "weapon", "nope", "armor.head"):
            for item in ("stone 3", "coal", "music_disc_cat", "book"):
                p.value(f"item replace block 2 -60 2 {slot} with minecraft:{item}")
                p.value(f"execute if items block 2 -60 2 {slot} *")
                p.show("block 2 -60 2")
        p.value("item replace block 2 -60 2 container.0 with air")
        p.show("block 2 -60 2")


@session()
def items(p):
    """`with`, `from` and the three ways to write, in every shape."""
    p.freeze()
    p.do("gamemode survival Alice")
    p.do("setblock 2 -60 2 minecraft:chest")

    def base():
        p.do("clear Alice")
        p.do('data modify block 2 -60 2 Items set value [{Slot:0b,id:"minecraft:dirt",count:4},{Slot:2b,id:"minecraft:stone",count:60},{Slot:3b,id:"minecraft:diamond_sword"},{Slot:9b,id:"minecraft:gold_ingot",count:9}]')
        for slot, item in {"hotbar.0": "stone 10", "hotbar.2": "dirt 5", "hotbar.3": "diamond_sword", "enderchest.1": "emerald 6"}.items():
            p.do(f"item replace entity Alice {slot} with minecraft:{item}")

    def look():
        inventory(p, "Inventory", "equipment")
        p.show("block 2 -60 2", "Items")
    for op in ("replace", "fill", "override"):
        for target in ("entity Alice hotbar.0", "entity Alice hotbar.1", "entity Alice hotbar.*", "entity Alice hotbar.3", "block 2 -60 2 container.0", "block 2 -60 2 container.*", "entity Alice armor.*", "entity Alice armor.head", "entity Alice weapon.*", "entity Alice player.cursor", "entity Alice enderchest.*"):
            for source in ("with stone", "with stone 5", "with stone 64", "with stone 99", "with stone 100", "with stone 0", "with diamond_sword 3", "with air", "with nope", "with stone[custom_name=\"x\",max_stack_size=80] 70", "with stone[damage=3]", "with ender_pearl 20",
                           "from entity Alice hotbar.0", "from entity Alice hotbar.*", "from entity Alice hotbar.5", "from block 2 -60 2 container.0", "from block 2 -60 2 container.*", "from block 2 -60 2 hotbar.0", "from block 5 -60 5 container.0", "from entity Alice nope", "from entity @e[tag=no] weapon", "from entity Alice enderchest.*", "from entity Alice horse.0"):
                base()
                p.value(f"item {op} {target} {source}")
                look()
    p.do('summon minecraft:zombie 2.5 -60 4.5 {Tags:["z"],NoAI:1b}')
    p.do('summon minecraft:zombie 3.5 -60 4.5 {Tags:["z"],NoAI:1b}')
    for op in ("replace", "fill", "override"):
        for line in ("entity @e[tag=z] weapon with stone 2", "entity @e[tag=z] weapon with stone 2", "entity @e[tag=z] weapon.* with stone 2", "entity @e[tag=z] armor.* from entity Alice hotbar.*", "entity @e weapon with dirt", "entity @e[tag=z] hotbar.0 with stone", "entity @e[tag=z,limit=1] hotbar.0 with stone", "entity Alice hotbar.* from entity @e[tag=z] weapon",
                     "entity @e[tag=no] weapon with stone", "entity Alice weapon with stone 1 extra", "block 9 -60 9 container.0 with stone", "block 2 -60 2 container.30 with stone", "block 40000000 0 0 container.0 with stone", "block 1000 -60 1000 container.0 with stone", "entity @e[tag=z] weapon with air", "entity @e[tag=z] nope with air",
                     "entity Alice hotbar.0 from entity Alice hotbar.0", "entity Alice hotbar.0 from entity Alice hotbar.0 nope", "entity Alice hotbar.0 from entity Alice hotbar.0 {function:\"minecraft:set_count\",count:3}", 'entity Alice hotbar.0 from entity Alice hotbar.0 {type:"minecraft:set_count",count:3}'):
            p.value(f"item {op} {line}")
            look()
    # What the clients are told, and menus already open.
    p.do("clear Alice")
    for line in ("item replace entity Alice hotbar.0 with stone 2", "item replace entity Alice hotbar.0 with stone 2", "item replace entity Alice armor.head with iron_helmet", "item replace entity Alice armor.head with stone", "item replace entity Alice weapon.offhand with shield", "item replace entity Alice player.cursor with dirt 3", "item replace entity Alice player.crafting.0 with oak_log 3",
                 "item replace entity Alice player.crafting.* with oak_log", "item replace entity Alice hotbar.* with dirt", "item replace entity Alice enderchest.0 with dirt", "item replace block 2 -60 2 container.0 with dirt"):
        p.tell(line)


@session()
def dressed(p):
    """What a stack put in a slot leaves behind on its wearer."""
    p.freeze()
    p.do("gamemode survival Alice")
    p.value("item replace entity Alice armor.chest with iron_chestplate")
    for name, extra in {"zombie": "", "horse": "Tame:1b", "donkey": "Tame:1b,ChestedHorse:1b", "villager": "", "piglin": "equipment:{}", "wolf": "", "armor_stand": "", "item_frame": "Facing:1b", "item": f"Item:{STONE}", "chest_minecart": "", "item_display": "", "trident": "", "arrow": "", "spectral_arrow": "", "pillager": "", "wandering_trader": "", "nautilus": "", "ender_dragon": "", "mannequin": "", "fireball": "", "egg": "", "end_crystal": "", "painting": ""}.items():
        p.summon("it", f"minecraft:{name}", "2.5 -60 2.5" if name != "item_frame" else "2 -60 2", ",".join(filter(None, [extra, "NoAI:1b" if name != "item" else ""])))
        who = p.who()
        p.idle(0.2)
        for slot, item in (("weapon", "diamond"), ("armor.head", "iron_helmet"), ("armor.chest", "iron_chestplate"), ("armor.body", "iron_horse_armor"), ("armor.body", "wolf_armor"), ("saddle", "saddle"), ("horse.1", "stone 3"), ("mob.inventory.3", "bread 3"), ("mob.inventory.5", "bread 3"), ("container.0", "stick 3"), ("weapon", "air"), ("armor.head", "air"), ("container.0", "air"), ("player.cursor", "air"), ("player.cursor", "chest")):
            p.tell(f"item replace entity {who} {slot} with {item}")
        p.show(f"entity {who}")
        p.do("kill @e[type=!player]")


@session()
def saddled(p):
    """Who has a slot for a saddle or body armour."""
    p.freeze()
    for slot, item in (("saddle", "saddle"), ("armor.body", "iron_horse_armor"), ("armor.body", "wolf_armor"), ("armor.chest", "elytra"), ("armor.*", "iron_boots")):
        p.value(f"item fill entity Alice {slot} with {item}")
        p.value(f"execute if items entity Alice {slot} *")
        p.show("entity Alice", "equipment")
    for name in ("horse", "donkey", "mule", "llama", "camel", "zombie_horse", "skeleton_horse", "nautilus", "zombie_nautilus", "pig", "strider", "wolf", "cat", "zombie", "cow", "camel_husk", "trader_llama", "hoglin"):
        for extra in ("", "Tame:1b", "Owner:[I;1,2,3,4]", "Age:-1000", "Tame:1b,Age:-1000", "IsBaby:1b"):
            p.summon("it", f"minecraft:{name}", "2.5 -60 2.5", ",".join(filter(None, [extra, "NoAI:1b"])))
            who = p.who()
            for slot, item in (("saddle", "saddle"), ("armor.body", "iron_horse_armor"), ("armor.feet", "iron_boots"), ("saddle", "air"), ("armor.body", "white_carpet"), ("armor.head", "stone"), ("weapon.offhand", "stone"), ("horse.0", "stone")):
                p.value(f"item replace entity {who} {slot} with {item}")
            p.do("kill @e[type=!player]")


@session()
def heard(p):
    """What clients hear and see once the game runs."""
    for line in ("gamerule mob_drops false", "gamerule spawn_mobs false", "gamerule random_tick_speed 0", "gamemode survival Alice", "setblock 2 -60 6 minecraft:chest"):
        p.do(line)
    for name in ("Alice", "zombie", "horse", "armor_stand", "villager", "item_frame", "wolf"):
        who = name
        if name != "Alice":
            p.summon("it", f"minecraft:{name}", "2.5 -60 2.5" if name != "item_frame" else "2 -60 2", "Facing:1b" if name == "item_frame" else "NoAI:1b,Tame:1b")
            who = p.who()
        p.idle(1)
        for slot, item in (("weapon", "diamond_sword"), ("weapon", "diamond_sword"), ("weapon", "stone 3"), ("weapon.offhand", "shield"), ("weapon", "iron_helmet"), ("armor.head", "iron_helmet"), ("armor.head", "stone"), ("armor.chest", "iron_chestplate"), ("armor.chest", "air"), ("armor.feet", "iron_boots"), ("armor.body", "iron_horse_armor"), ("armor.body", "air"), ("armor.body", "wolf_armor"), ("saddle", "saddle"), ("container.0", "stick"), ("container.0", "air")):
            p.tell(f"item replace entity {who} {slot} with {item}")
        p.do("kill @e[type=!player]")


@session()
def air(p):
    """Where air counts as an item."""
    p.freeze()
    p.do("gamemode survival Alice")
    p.do("setblock 2 -60 2 minecraft:chest")
    for line in ("give Alice air", "give Alice air 3", "clear Alice air", "clear Alice air 0", "clear Alice *", "execute if items entity Alice weapon air", "execute if items entity Alice weapon *", "execute if items entity Alice weapon *[count=0]", "execute if items entity Alice weapon *[!count=1]",
                 "loot give Alice mine 0 -61 0 air", "item replace entity Alice weapon with air 5", "item replace entity Alice weapon with air[custom_name=x]", "item replace entity Alice weapon with stone[damage=1,!lore]", "item replace entity Alice weapon with iron_sword[!max_stack_size] 2", "execute if items entity Alice weapon *[max_stack_size]", "execute if items entity Alice weapon *[max_stack_size|damage]", "execute if items entity Alice weapon * [count=1]",
                 "execute if items entity Alice weapon *[ count = 1 , damage ~ {} ]", "execute if items entity Alice weapon *[]", "execute if items entity Alice weapon *[count=1,]", "execute if items entity Alice weapon *[count~5..6]", "execute if items entity Alice weapon *[count=x]", "execute if items entity Alice weapon *[lore~{}]", "execute if items entity Alice weapon *[damage~5]", "execute if items entity Alice weapon *[enchantments~[{enchantments:\"minecraft:nope\"}]]", "execute if items entity Alice weapon *[enchantments={nope:1}]", "execute if items entity Alice weapon *[count=1", "execute if items entity Alice weapon *[count=1}", "execute if items entity Alice weapon *[!!count=1]"):
        p.value(line)
        p.show("entity Alice", "Inventory")


@session()
def carried(p):
    """Which of the smaller entities have a slot, and what an empty one leaves."""
    p.freeze()
    for name in ("eye_of_ender", "firework_rocket", "small_fireball", "fireball", "dragon_fireball", "wither_skull", "ominous_item_spawner", "falling_block", "experience_orb", "ender_pearl", "splash_potion", "wind_charge", "arrow", "trident", "item", "item_display", "item_frame", "glow_item_frame", "leash_knot", "area_effect_cloud", "command_block_minecart", "interaction", "evoker_fangs"):
        p.summon("it", f"minecraft:{name}", "2.5 -60 2.5" if "frame" not in name else "2 -60 2", "Facing:1b" if "frame" in name else "")
        who = p.who()
        for item in ("stick 3", "air", "filled_map[map_id=0]"):
            p.value(f"item replace entity {who} container.0 with {item}")
            p.value(f"execute if items entity {who} container.0 *")
            for path in ("Item", "item"):
                p.show(f"entity {who}", path)
        p.do("kill @e[type=!player]")


@session()
def completions(p):
    """What tab completion offers for the three commands."""
    p.reset()
    p.do("setblock 2 -60 2 minecraft:chest")
    p.do('summon minecraft:pig 2.5 -60 4.5 {Tags:["z"],NoAI:1b}')
    for line in ("data ", "data get ", "data get storage ", "data get storage p:", "data get storage p:s ", "data get storage p:s n ", "data modify storage p:s ", "data modify storage p:s n ", "data modify storage p:s n set ", "data modify storage p:s n set from ", "data modify storage p:s n set value ", "data modify storage p:s n insert ",
                 "data modify storage p:s n insert 0 ", "data modify storage p:s n set from storage ", "data modify storage p:s n set from storage p:s ", "data modify storage p:s n set compute ", "data modify storage p:s n set compute default ", "data modify storage p:s n set compute default integer ", "data modify storage p:s n set string storage p:s n ", "data merge storage p:s ", "data remove storage p:s ",
                 "data get block ", "data get entity ", "data merge entity Alice ", "clear ", "clear Alice ", "clear Alice stone ", "clear Alice stone[", "clear Alice stone[count", "clear Alice #minecraft:s", "clear Alice *", "clear Alice *[", "clear Alice *[!", "clear Alice stone[damage~", "clear Alice diamond_sw", "item ", "item replace ", "item replace entity ", "item replace entity Alice ", "item replace entity Alice hot",
                 "item replace entity Alice hotbar.0 ", "item replace entity Alice hotbar.0 with ", "item replace entity Alice hotbar.0 with stone ", "item replace entity Alice hotbar.0 from ", "item replace entity Alice hotbar.0 from entity Alice ", "item replace entity Alice hotbar.0 from entity Alice hotbar.0 ", "item replace block 2 -60 2 ", "item fill entity Alice c", "item modify entity Alice hotbar.0 ",
                 "execute if items entity Alice ", "execute if items entity Alice hotbar.0 ", "execute if data storage p:s "):
        p.complete(line)


# What a comparator reads: a full and an emptier way to say what is inside, a
# path to change one value of it, and an item that fits in the first slot.
def _boxed(slots, item="stone", count=64):
    return "{Items:[" + ",".join(f'{{Slot:{slot}b,id:"minecraft:{item}",count:{count}}}' for slot in slots) + "]}"


BOX = (_boxed([0, 1, 2]), _boxed([0], count=1), "Items[0].count set value 1", "Items", "stone 64")
READABLE = {
    **{kind: BOX for kind in ("chest", "trapped_chest", "barrel", "shulker_box", "furnace", "hopper", "dispenser", "dropper", "crafter", "double")},
    "brewing_stand": (*BOX[:4], "potion"),
    "jukebox": ('{RecordItem:{id:"minecraft:music_disc_cat"}}', '{RecordItem:{id:"minecraft:music_disc_13"}}', 'RecordItem.id set value "minecraft:music_disc_wait"', "RecordItem", "music_disc_cat"),
    "oak_shelf[facing=west]": (_boxed([0, 2], "book", 1), _boxed([1], "book", 1), "Items[0].Slot set value 1b", "Items", "book"),
    "chiseled_bookshelf": ('{Items:[{Slot:1b,id:"minecraft:book"}],last_interacted_slot:4}', "{last_interacted_slot:1}", "last_interacted_slot set value 2", "last_interacted_slot", "book"),
    "lectern[has_book=true]": ('{Book:{id:"minecraft:written_book",components:{"minecraft:written_book_content":{title:{raw:"t"},author:"a",pages:[{raw:"x"},{raw:"y"},{raw:"z"}]}}},Page:2}', "{Page:0}", "Page set value 1", "Book", "written_book"),
    "decorated_pot": ('{item:{id:"minecraft:dirt",count:64}}', '{item:{id:"minecraft:dirt",count:1}}', "item.count set value 32", "item", "dirt 40"),
    "beehive[honey_level=3]": ('{bees:[{entity_data:{id:"minecraft:bee"},min_ticks_in_hive:9000,ticks_in_hive:5}]}', "{bees:[]}", "bees[0].ticks_in_hive set value 9", "bees", "honeycomb"),
    "command_block": ("{SuccessCount:9}", "{SuccessCount:2}", "SuccessCount set value 5", "SuccessCount", "stone"),
    "sculk_sensor[sculk_sensor_phase=active,power=5]": ("{last_vibration_frequency:9}", "{last_vibration_frequency:2}", "last_vibration_frequency set value 5", "last_vibration_frequency", "stone"),
    "item_frame": ('{Item:{id:"minecraft:stone"},ItemRotation:4b}', '{ItemRotation:1b}', "ItemRotation set value 6b", "Item", "stone"),
}


def comparators_mode(which):
    @session()
    def record(p):
        read_through(p, list(READABLE.items())[which::4])
    record.__doc__ = "What comparators make of each write to a block."
    return record


def read_through(p, kinds, shelf_only=False):
    """Reads comparators beside a block, or behind one, on the three ticks
    after a write, then again once an update beside them makes them look."""
    for line in ("tick freeze", "tick rate 100", "gamerule random_tick_speed 0", "gamerule spawn_mobs false"):
        p.do(line)
    # Two read the block itself, or a chest's other half, and one through stone.
    readers = {"5 -60 4": "5 -60 3", "5 -60 5": "5 -60 6", "2 -60 4": "2 -60 3"}

    def now():
        return flatten(text(p.run("time query gametime")[0])["with"][0])

    def step(ticks):
        end = int(now()) + ticks
        p.row("step", ticks)
        p.run(f"tick step {ticks}")
        while int(now()) < end:
            time.sleep(0.005)

    def read():
        for at in readers:
            p.command(f"data get block {at} OutputSignal")

    def nudge():
        for beside in readers.values():
            p.do(f"setblock {beside} minecraft:glass")
            p.do(f"setblock {beside} minecraft:air")
        step(3)

    for kind, (full, less, change, path, item) in kinds:
        frame = kind == "item_frame"
        held = "entity @e[type=item_frame,limit=1]" if frame else "block 4 -60 4"
        both = [held, "block 4 -60 5"] if kind == "double" else [held]
        # Dirt, or for a bookshelf something it takes.
        loot = "loot minecraft:gameplay/hero_of_the_village/librarian_gift" if kind == "chiseled_bookshelf" else "mine 0 -61 0 stick"
        # A lectern in this state has a book.
        for base in (full,) if kind.startswith("lectern") else ("{}", full):
            for target in both:
                for line in (f"data merge {target} {full}", f"data merge {target} {less}", f"data modify {target} {change}", f"data remove {target} {path}",
                             f"item replace {target} container.0 with {item}", f"item replace {target} container.0 with air", f"item fill {target} container.* with {item}",
                             f"loot replace {target} container.0 {loot}", *([] if frame else [f"loot insert {target[6:]} {loot}"])):
                    if shelf_only and not line.startswith("item replace block 4 -60 4 container.0 with book"):
                        continue
                    p.do("kill @e[type=item_frame]")
                    for at in ("4 -60 4", "4 -60 5", "3 -60 4", *readers):
                        p.do(f"setblock {at} minecraft:air")
                    if frame:
                        p.do("setblock 4 -60 4 minecraft:stone")
                        p.do(f"summon minecraft:item_frame 3 -60 4 {{Facing:4b,{base[1:]}")
                    elif kind == "double":
                        p.do(f"setblock 4 -60 4 minecraft:chest[facing=west,type=right]{base}")
                        p.do("setblock 4 -60 5 minecraft:chest[facing=west,type=left]")
                    else:
                        p.do(f"setblock 4 -60 4 minecraft:{kind}{base}")
                    if not frame:
                        p.do("setblock 3 -60 4 minecraft:stone")
                        p.do("setblock 2 -60 4 minecraft:comparator[facing=east]")
                    p.do("setblock 5 -60 4 minecraft:comparator[facing=west]")
                    p.do("setblock 5 -60 5 minecraft:comparator[facing=west]")
                    step(3)
                    nudge()
                    read()
                    p.value(line)
                    for _ in range(3):
                        step(1)
                        read()
                    if kind == "jukebox":
                        p.value("execute if block 4 -60 4 minecraft:jukebox[has_record=true]")
                    nudge()
                    read()


@session()
def restart(p):
    """What the storage files hold, and what is left once a storage empties."""
    p.reset("p:s")
    p.do("data merge storage p:a/b {deep:{x:[1,2,3]}}")
    p.do("data merge storage q:s {n:1}")
    p.do("data merge storage q:empty {}")
    p.do("data merge storage q:gone {n:1}")
    p.complete("data get storage q:")
    p.do("data remove storage q:gone n")
    p.complete("data get storage q:")
    p.do("data merge storage r:only {n:1}")

    def files():
        p.do("save-all flush")
        p.idle(1)
        for file in sorted((p.work / "world/data").rglob("command_storage.dat")):
            p.row("file", file.relative_to(p.work / "world"), json.dumps(saved(file)["data"], sort_keys=True))
    files()
    # Whether taking the last field reaches a file that is already there.
    for line in ("data remove storage r:only n", "data remove storage q:s n"):
        p.do(line)
    p.complete("data get storage q:")
    p.complete("data get storage r:")
    files()


@session()
def offers(p):
    """Server answers to command completion requests from a player."""
    p.freeze()
    for line in ("particle dus", "particle block_", "particle minecraft:gey",
                 "playsound test:bell ", "stopsound @a ", "title @a ", "effect ",
                 "tellraw Al", "give Al", "kill Al", "tp Al", "summon minecraft:pig"):
        p.complete(line)


@session()
def literal(p):
    """Uncommitted storage paths, explicit summon data and appearance edits."""
    p.freeze()
    for key, path in (("zero", "a[1].n"), ("bad", "a.b[3]"), ("other", "a.b.c[0].d")):
        p.value(f"data modify storage p:{key} {path} set value 1")
        p.show(f"storage p:{key}")
    p.do("data merge storage p:exists {initial:1}")
    p.value("data modify storage p:exists a[1].n set value 1")
    p.show("storage p:exists")
    for kind, field in (("piglin", "equipment"), ("vex", "equipment"), ("zombie", "equipment"),
                        ("axolotl", "Variant"), ("bat", "BatFlags"), ("slime", "Size")):
        p.summon("it", f"minecraft:{kind}", "2.5 -60 2.5", "NoAI:1b")
        p.show(f"entity {p.who()}", field)
    for kind, field, value in (("tnt", "block_state", '"minecraft:stone"'),
                               ("minecart", "DisplayState", '"minecraft:dirt"'),
                               ("firework_rocket", "FireworksItem", '{id:"minecraft:firework_rocket",count:2}')):
        p.summon("it", f"minecraft:{kind}", "2.5 -60 2.5", ENTITIES.get(kind, ("", 0))[0])
        p.tell(f"data merge entity {p.who()} {{{field}:{value}}}")
        p.show(f"entity {p.who()}", field)
        if kind == "firework_rocket":
            p.tell(f"data merge entity {p.who()} {{LifeTime:90}}")
            p.tell(f"data merge entity {p.who()} {{Silent:1b}}")
        else:
            p.tell(f"data remove entity {p.who()} {field}")


@session()
def motion(p):
    """Velocities and rotations read back before a tick, and what a split copies."""
    p.freeze()
    p.do("gamerule spawn_mobs false")
    for kind, nbt in (("evoker_fangs", "Warmup:99"), ("area_effect_cloud", "Duration:999"),
                      ("item_frame", "Facing:2b,Fixed:1b,block_pos:[I;2,-60,2]"),
                      ("painting", ENTITIES["painting"][0]),
                      ("ominous_item_spawner", 'item:{id:"minecraft:stone"},spawn_item_after_ticks:120')):
        p.summon("it", f"minecraft:{kind}", "2 -60 2", nbt)
        if kind != "ominous_item_spawner":
            p.value(f"data merge entity {p.who()} {{Motion:[0.5d,-0.125d,2d]}}")
            p.show(f"entity {p.who()}", "Motion")
        if kind not in ("evoker_fangs", "area_effect_cloud"):
            p.value(f"rotate {p.who()} 37 23")
            p.show(f"entity {p.who()}", "Rotation")
    p.summon("parent", "minecraft:slime", "8 -60 8", "Size:3,NoAI:1b")
    p.do(f"kill {p.who()}")
    p.row("step", 25)
    p.run("tick step 25")
    p.idle(1)
    p.show("entity @e[type=slime,limit=1]", "Tags")
    p.value("execute if entity @e[type=slime,tag=!parent,limit=1]")


@session()
def fittings(p):
    """Which sides read a shelf, and which slots accept loot by command."""
    read_through(p, [(f"oak_shelf[facing={face}]", READABLE["oak_shelf[facing=west]"])
                     for face in ("east", "north", "south")], shelf_only=True)

    for kind, path, cases in (
        ("decorated_pot", "item", ["{}", *['{item:{id:"minecraft:dirt",count:' + str(n) + '}}' for n in (1, 63, 64)], '{item:{id:"minecraft:stone"}}']),
        ("crafter", "Items", ["{}", "{disabled_slots:[I;0]}", _boxed([0], "stone", 1), _boxed([0], "dirt", 1), _boxed(range(9), "dirt", 1), _boxed([0], "dirt")]),
        ("furnace", "Items", ["{}", _boxed([0], "stone")]),
        ("hopper", "Items", [_boxed(range(5), "dirt")]),
        ("brewing_stand", "Items", ["{}"]),
        ("jukebox", "RecordItem", ["{}"]),
    ):
        for base in cases:
            slots = range(3 if kind == "furnace" else 1)
            for action in [*(f"replace block 4 -60 4 container.{i}" for i in slots), "insert 4 -60 4"]:
                p.do("setblock 4 -60 4 minecraft:air")
                p.do(f"setblock 4 -60 4 minecraft:{kind}{base}")
                p.value(f"loot {action} mine 0 -61 0 stick")
                p.command(f"data get block 4 -60 4 {path}")


@session()
def cast(p):
    """Live entities which are never saved with the chunk."""
    p.freeze()
    p.do("gamerule spawn_mobs false")
    for i, (item, kind) in enumerate((("ender_pearl", "ender_pearl"), ("fishing_rod", "fishing_bobber"))):
        p.do(f"item replace entity Alice weapon.mainhand with {item}")
        p.flush()
        p.row("cast", i + 1)
        p.client.send("use_item", var(0) + var(i + 1) + struct.pack(">ff", 0, 0))
        p.idle(.25)
        who = f"@e[type={kind},limit=1]"
        p.value(f"execute if entity {who}")
        for path in ("Pos", "Motion", "Rotation", "UUID", "Owner", "Item", "Tags", "Fire", "Air", "OnGround", "fall_distance", "PortalCooldown"):
            p.value(f"execute if data entity {who} {path}")
        p.value(f"execute store result entity {who} PortalCooldown int 7 run execute if entity Alice")
        p.value(f"execute store success entity {who} PortalCooldown int 42 run execute if entity Alice")
        p.show(f"entity {who}", "PortalCooldown")
        p.value(f'data merge entity {who} {{Tags:["cast"],Motion:[0.5d,-0.125d,2d],Rotation:[37f,23f],Pos:[2d,-55d,2d],NoGravity:1b,Fire:33s}}')
        for path in ("Tags", "Pos", "Motion", "Rotation", "NoGravity", "Fire"):
            p.show(f"entity {who}", path)
        p.value(f"execute if entity @e[type={kind},tag=cast]")


@session()
def temporary(p):
    """What can be removed, and which changes bring a modifier back."""
    p.freeze()
    p.do("gamerule spawn_mobs false")
    for actor in ("Alice", "pig", "armor_stand"):
        if actor == "Alice":
            who = actor
        else:
            p.summon(actor, f"minecraft:{actor}", "4 -60 4", "NoAI:1b")
            who = p.who()
        for effect, name in (("speed", "movement_speed"), ("absorption", "max_absorption")):
            attr = f"attribute {who} {name}"
            for line in (f"effect give {who} {effect} 100 1", f"{attr} get", f"{attr} modifier remove effect.{effect}",
                         f"{attr} modifier remove effect.{effect}", f"{attr} get", f"effect give {who} {effect} 10 1",
                         f"{attr} get", f"effect give {who} {effect} 101 1", f"{attr} get",
                         f"effect give {who} {effect} 20 2", f"{attr} get", f"effect clear {who}", f"{attr} get"):
                p.value(line)
        for slot, item, name, modifier in (("armor.chest", "netherite_chestplate", "armor", "armor.chestplate"),
                                           ("weapon.mainhand", "diamond_sword", "attack_damage", "base_attack_damage")):
            attr = f"attribute {who} {name}"
            equip = f"item replace entity {who} {slot} with"
            for change in (item, item, "air", item):
                p.do(f"{equip} {change}")
                p.row("step", 1)
                p.run("tick step 1")
                p.idle(.1)
                p.value(f"{attr} get")
                p.value(f"{attr} modifier remove {modifier}")
                p.value(f"{attr} get")

    # Let the protection after joining expire before measuring the hit.
    p.row("step", 60)
    p.run("tick step 60")
    p.idle(1)
    p.do("gamemode survival Alice")
    for actor in ("Alice", "pig"):
        if actor == "Alice":
            who = actor
        else:
            p.summon("unprotected", "minecraft:pig", "7 -60 3", "NoAI:1b")
            who = p.who()
        p.do(f"item replace entity {who} armor.chest with iron_chestplate")
        p.row("step", 1)
        p.run("tick step 1")
        p.idle(.15)
        p.value(f"attribute {who} armor modifier remove armor.chestplate")
        p.value(f"damage {who} 3 generic")
        p.show(f"entity {who}", "Health")


MODES = {"temporary": temporary, "cast": cast, "fittings": fittings, "motion": motion, "literal": literal, "offers": offers, "paths": paths, "edits": edits, "sources": sources, "literals": literals,
         "deep_values": deep_values, "deep_joins": deep_joins, "deep_paths": deep_paths, "sizes": sizes,
         "blocks": blocks, **{f"entities{n}": entity_mode(n) for n in range(4)}, "targets": targets, "clients": clients,
         "compute": compute, "compute_edges": compute_edges, "clear": clear, **{f"slots{n}": slots_mode(n) for n in range(3)}, "block_slots": block_slots,
         "items": items, "dressed": dressed, "saddled": saddled, "carried": carried, "air": air, "heard": heard, "completions": completions, **{f"comparators{n}": comparators_mode(n) for n in range(4)}, "restart": restart}

if __name__ == "__main__":
    work = Path(sys.argv[1]).resolve()
    mode = sys.argv[2]
    work.mkdir(parents=True)
    with (work / f"{mode}.tsv").open("w") as out:
        MODES[mode](work, sys.argv[3] if len(sys.argv) > 3 else None, out)
