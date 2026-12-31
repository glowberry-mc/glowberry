"""Record /tick, /stopwatch, /random and the diagnostics on offline dedicated servers.

Usage: tick.py <fresh directory> <mode> [server binary]
See MODES at the end for the modes. Set GLOWBERRY_SERVER_JAR to use another
jar. Give a server binary to drive it instead of vanilla.

Rows are those of functions.py and locations.py, and `sent` is a packet a
client got, `wait` is time that went by, `scene` starts a layout and `sample` is what `probe:s v` held.
A sample is taken by one function, so all of it is from one tick. Every sample
has `play`, which counts the ticks Alice has had since the scene began. That
is how a replay knows how long the server ran while the world stood still.
"""
import json
from pathlib import Path
import select
import struct
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "datapack-probe"))
from functions import Probe as Functions  # noqa: E402
from locations import Server, flatten, saved, text  # noqa: E402
from tick_end import Client, Disconnected, string, var  # noqa: E402

WATCHED = {"ticking_state", "ticking_step"}
OURS = (b"commands.tick.", b"commands.stopwatch.", b"commands.random.", b"commands.version.")


class Probe(Functions):
    def __init__(self, work, out, binary, packs, watched=WATCHED, **properties):
        self.watched = watched
        self.seen = []
        self.reports = None
        self.clients = {}
        super().__init__(work, out, binary, packs, **({"view-distance": 5, "simulation-distance": 5,
                                                       "function-permission-level": 4} | properties))

    def spy(self, name, client):
        read = client._read_packet

        def reading(*args, **kwargs):
            packet, body = read(*args, **kwargs)
            # A profile finishes on a tick boundary, even between a command
            # and the marker for its reply or one of its stored results.
            while (name == "Alice" and self.reports is not None and packet == "system_chat"
                   and any(key in body for key in (b"commands.perf.stopped", b"commands.perf.reportSaved",
                                                  b"commands.perf.reportFailed"))):
                self.reports.append(body[:-1])
                packet, body = read(*args, **kwargs)
            other = name != "Alice" and packet == "system_chat" and any(key in body for key in OURS)
            if packet in self.watched or other:
                self.seen.append((name, packet, body.hex()))
            return packet, body
        client._read_packet = reading
        client.socket.settimeout(600)
        self.clients[name] = client

    def join(self, name="Alice"):
        if name == "Alice":
            client = super().join()
            self.spy(name, client)
            return client
        self.row("join", name)
        client = Client(self.port, name)
        self.spy(name, client)
        return client

    def console(self, line):
        self.flush()
        self.row("console", line)
        super().console(line)

    def part(self, name):
        self.row("leave", name)
        self.clients.pop(name).close()
        time.sleep(0.5)

    def sent(self):
        """Writes the packets everyone got since the last time."""
        self.flush()
        for client in self.clients.values():
            # Unlike a command, this never counts as spam.
            client.send("command_suggestion", var(0) + string("/"))
            client.until("command_suggestions")
        for row in self.seen:
            Server.row(self, "sent", *row)
            print("   sent", *row)
        self.seen = []

    def idle(self, seconds):
        self.flush()
        if seconds >= 0.5:
            Server.row(self, "wait", seconds)
        end = time.time() + seconds
        while (left := end - time.time()) > 0:
            sockets = {client.socket: client for client in self.clients.values()}
            for ready in select.select(list(sockets), [], [], left)[0]:
                sockets[ready]._read_packet()

    def ask(self, line):
        self.reports = []
        self.value(line)
        self.sent()
        self.heard("heard", self.reports)
        self.reports = None

    def number(self, line):
        """A command's result, which the recording doesn't mention."""
        got = []
        # Only the first of these makes one.
        self.later("scoreboard objectives add number dummy", lambda _: None)
        self.later("execute store result score number number run " + line, lambda _: None)
        self.later("scoreboard players get number number", lambda r: got.append(int(flatten(text(r[0])["with"][1]))))
        self.flush()
        return got[0]

    def clock(self):
        return self.number("time query gametime")


def session(packs=None, **properties):
    def wrap(mode):
        def run(work, binary, out):
            probe = Probe(work / "server", out, binary, packs, **properties)
            try:
                mode(probe)
            finally:
                probe.stop()
        return run
    return wrap


def heard(p, seconds, wanted=None):
    """Chat Alice gets on its own, which ends the wait if it is wanted."""
    p.flush()
    end = time.time() + seconds
    while time.time() < end:
        if not select.select([p.client.socket], [], [], 0.05)[0]:
            continue
        name, body = p.client._read_packet()
        if name == "system_chat":
            p.heard("heard", [body[:-1]])
            if wanted and wanted in body:
                return
    assert not wanted, wanted


@session()
def replies(p):
    """Every form of /tick, what it says and what everyone is sent."""
    p.join()
    p.join("Bob")
    p.console("op Bob")
    p.idle(1)
    p.sent()
    p.ask("tick query")
    for rate in ("1", "0.99", "1.5", "10000", "10000.1", "19.99", "33.333", "100", "5", "nan", "20"):
        p.ask(f"tick rate {rate}")
        p.ask("tick query")
    for line in ("tick step", "tick step 5", "tick step stop", "tick unfreeze", "tick freeze", "tick freeze", "tick query",
                 "tick rate 21.5", "tick rate 20", "tick step stop", "tick step 0", "tick step -1", "tick step 1d", "tick query",
                 "tick step 5d", "tick freeze", "tick query", "tick step 1d", "tick step stop", "tick step stop",
                 "tick step 1d", "tick rate 30", "tick rate 20", "tick unfreeze", "tick query", "tick step stop"):
        p.ask(line)
    # One that ends on its own.
    p.ask("tick freeze")
    p.ask("tick step")
    p.idle(1)
    p.sent()
    p.ask("tick step 3")
    p.idle(1)
    p.sent()
    p.ask("tick step stop")
    # Joining.
    p.part("Bob")
    p.join("Bob")
    p.sent()
    p.part("Bob")
    p.ask("tick step 1d")
    p.join("Bob")
    p.sent()
    p.ask("tick unfreeze")
    p.ask("tick rate 40")
    p.part("Bob")
    p.join("Bob")
    p.sent()
    p.ask("tick rate 20")
    # Sprints.
    for line in ("tick sprint stop", "tick sprint 0", "tick sprint 1000d", "tick query", "tick rate 50", "tick query", "tick rate 20",
                 "tick sprint 1000d", "tick freeze", "tick query", "tick step 5", "tick step stop", "tick sprint stop", "tick query"):
        p.ask(line)
    for line in ("tick unfreeze", "tick sprint 1000d"):
        p.ask(line)
    p.part("Bob")
    p.join("Bob")
    p.sent()
    p.ask("tick unfreeze")
    p.ask("tick sprint stop")
    p.ask("tick sprint stop")
    for before in ("tick unfreeze", "tick freeze"):
        p.ask(before)
        start = p.clock()
        p.row("command", "tick sprint 200")
        p.later("tick sprint 200", lambda replies: p.heard("reply", replies))
        heard(p, 60, b"commands.tick.sprint.report")
        p.sent()
        p.ask("tick query")
        print("   ticks", p.clock() - start)
    p.ask("tick step 1d")
    p.ask("tick sprint 1000d")
    p.ask("tick query")
    p.ask("tick sprint stop")
    p.ask("tick query")
    p.ask("tick step stop")
    p.ask("tick unfreeze")
    p.command("execute as Bob run tick freeze")
    p.sent()
    p.ask("tick unfreeze")
    p.console("tick rate 25")
    p.idle(1)
    p.sent()
    p.complete("tick ", "tick rate ", "tick rate 2", "tick step ", "tick step 1", "tick sprint ", "tick sprint 6", "tick s")
    # What survives.
    p.ask("tick rate 30")
    p.ask("tick freeze")
    p.stop()
    names = sorted(str(f.relative_to(p.work / "world")) for f in (p.work / "world").rglob("*.dat"))
    Server.row(p, "files", json.dumps(names))
    again = Probe(p.work, p.out, None if "java" in p.process.args else p.process.args[-1], None)
    p.process = again.process
    try:
        again.join()
        again.idle(1)
        again.sent()
        again.ask("tick query")
    finally:
        again.stop()


SAMPLED = {"game": "= time query gametime", "day": "= time query day", "play": "= scoreboard players get Alice play"}


def sampler(samples):
    """A function that keeps each of the samples: `=` keeps a result, `?` a
    success, and `entity`, `block` or `storage` a value."""
    lines = ["data modify storage probe:s v set value {}"]
    for key, source in (SAMPLED | samples).items():
        kind, _, rest = source.partition(" ")
        if kind == "=":
            lines.append(f"execute store result storage probe:s v.{key} int 1 run {rest}")
        elif kind == "?":
            lines.append(f"execute store success storage probe:s v.{key} int 1 run execute {rest}")
        else:
            lines.append(f"data modify storage probe:s v.{key} set from {source}")
    return "\n".join(lines)


def one(tag):
    return f"entity @e[tag={tag},limit=1]"


ITEM = 'Item:{id:"minecraft:stick",count:1}'

# Each scene's commands, what is sampled and what happens after.
SCENES = {
    "entities": ([
        f"summon item 5.5 -50 5.5 {{{ITEM},Tags:[item]}}",
        "summon experience_orb 5.5 -50 8.5 {Value:3,Tags:[orb]}",
        "summon tnt 8.5 -50 5.5 {fuse:200s,Tags:[tnt],Motion:[0d,0d,0d]}",
        'summon falling_block 8.5 -40 8.5 {BlockState:{id:"minecraft:stone"},Time:1,Tags:[sand]}',
        "summon arrow 11.5 -40 5.5 {Tags:[arrow],Motion:[0.1d,0d,0d]}",
        "summon snowball 11.5 -40 8.5 {Tags:[ball],Motion:[0.1d,0d,0d]}",
        "summon oak_boat 14.5 -50 5.5 {Tags:[boat]}",
        "summon minecart 17.5 -50 8.5 {Tags:[cart]}",
        "summon armor_stand 14.5 -50 8.5 {Tags:[stand]}",
        # Keep the walking pig clear of the cart and boat during the 40 tick step.
        "summon pig 5.5 -50 -10.5 {Age:-1000,Tags:[pig]}",
        'summon cow 20.5 -60 5.5 {NoAI:1b,Tags:[cow],Fire:200s,active_effects:[{id:"minecraft:speed",duration:500,amplifier:0b}]}',
        "summon area_effect_cloud 20.5 -60 11.5 {Duration:600,Radius:1f,Tags:[cloud]}",
        "summon firework_rocket 23.5 -60 5.5 {LifeTime:300,Tags:[rocket]}",
    ], {
        "item_age": one("item") + " Age", "item_y": one("item") + " Pos[1]", "item_delay": one("item") + " PickupDelay",
        "orb_age": one("orb") + " Age", "orb_y": one("orb") + " Pos[1]",
        "tnt_fuse": one("tnt") + " fuse", "tnt_y": one("tnt") + " Pos[1]",
        "sand_time": one("sand") + " Time", "sand_y": one("sand") + " Pos[1]",
        "arrow_x": one("arrow") + " Pos[0]", "arrow_y": one("arrow") + " Pos[1]",
        "ball_x": one("ball") + " Pos[0]", "boat_y": one("boat") + " Pos[1]", "cart_y": one("cart") + " Pos[1]",
        "stand_y": one("stand") + " Pos[1]", "pig_age": one("pig") + " Age", "pig_y": one("pig") + " Pos[1]",
        "cow_fire": one("cow") + " Fire", "cow_speed": one("cow") + " active_effects[0].duration",
        "cloud_age": one("cloud") + " Age", "rocket_life": one("rocket") + " Life",
    }),
    # Mount before resetting the play clock so every ridden tick is counted.
    "ridden": ([
        "summon minecart 5.5 -50 5.5 {Tags:[cart]}",
        "summon pig 5.5 -50 9.5 {Age:-1000,Tags:[free]}",
        'summon pig 9.5 -60 5.5 {Age:-1000,NoAI:1b,Tags:[pig]}',
        "ride Alice mount @e[tag=cart,limit=1]",
    ], {
        "cart_y": one("cart") + " Pos[1]", "free_age": one("free") + " Age", "pig_age": one("pig") + " Age",
        "alice_y": "entity Alice Pos[1]",
    }),
    "shared": ([
        'summon camel 5.5 -50 5.5 {Tags:[camel],Age:-100,InLove:300,Passengers:[{id:"minecraft:pig",Age:-1000,Tags:[pig]}]}',
        'summon minecart 9.5 -50 5.5 {Tags:[cart],Passengers:[{id:"minecraft:pig",Age:-1000,Tags:[other]}]}',
        "ride Alice mount @e[tag=camel,limit=1]",
    ], {
        "camel_y": one("camel") + " Pos[1]", "camel_age": one("camel") + " Age", "pig_age": one("pig") + " Age",
        "pig_y": one("pig") + " Pos[1]", "cart_y": one("cart") + " Pos[1]", "other_age": one("other") + " Age",
    }),
    "stacked": ([
        'summon minecart 5.5 -50 5.5 {Tags:[cart],Passengers:[{id:"minecraft:pig",Age:-1000,Tags:[pig]}]}',
        "ride Alice mount @e[tag=pig,limit=1]",
    ], {
        "cart_y": one("cart") + " Pos[1]", "pig_age": one("pig") + " Age", "pig_y": one("pig") + " Pos[1]",
    }),
    "player": ([
        "gamemode survival Alice",
        "effect give Alice speed 100 0", "effect give Alice hunger 100 50", "effect give Alice regeneration 100 0",
        "fill 0 -60 0 0 -57 0 water", "summon item 3.5 -60 3.5 {" + ITEM + ",PickupDelay:10s,Tags:[item]}",
    ], {
        "air": "entity Alice Air", "effect": "entity Alice active_effects[0].duration",
        "exhaustion": "entity Alice foodExhaustionLevel", "food": "entity Alice foodLevel",
        "item": one("item") + " PickupDelay",
    }),
    "contact": ([
        "gamemode survival Alice", "effect give Alice resistance 100 4",
        "setblock 0 -60 0 light_weighted_pressure_plate",
        "summon item 0.5 -60 0.5 {" + ITEM + ",Tags:[near]}", 'summon item 0.5 -60 0.5 {' + ITEM + ",PickupDelay:5s,Tags:[later]}",
        "summon experience_orb 0.5 -60 0.5 {Value:3,Tags:[orb]}",
        "summon arrow 0.5 -60 1.0 {inGround:1b,pickup:1b,Tags:[arrow]}",
    ], {
        "plate": "= execute if block 0 -60 0 light_weighted_pressure_plate[power=0]", "near": "= execute if entity @e[tag=near]",
        "later": "= execute if entity @e[tag=later]", "orb": "= execute if entity @e[tag=orb]", "arrow": "= execute if entity @e[tag=arrow]",
        "delay": one("later") + " PickupDelay",
    }),
    "blocks": ([
        "setblock 3 -60 3 repeater[facing=west,delay=4]", "setblock 2 -60 3 redstone_block",
        "setblock 3 -60 6 redstone_wire", "setblock 4 -60 6 redstone_lamp", "setblock 2 -60 6 redstone_block",
        "setblock 8 -60 8 water", "setblock 14 -60 14 lava", "setblock 3 -55 9 sand",
        "setblock 3 -60 12 piston[facing=up]", "setblock 2 -60 12 redstone_block",
        'setblock 6 -60 -6 hopper{Items:[{Slot:0b,id:"minecraft:stick",count:9}]}', "setblock 6 -61 -6 chest",
        'setblock 9 -60 -6 furnace{lit_time_remaining:200s,lit_total_time:200s,cooking_total_time:200s,'
        'Items:[{Slot:0b,id:"minecraft:raw_iron",count:9}]}',
        'setblock 12 -60 -6 brewing_stand{BrewTime:400s,Fuel:20b,Items:[{Slot:0b,id:"minecraft:potion",count:1,'
        'components:{"minecraft:potion_contents":{potion:"minecraft:water"}}},{Slot:3b,id:"minecraft:nether_wart",count:1}]}',
        'setblock 15 -60 -6 campfire{Items:[{Slot:0b,id:"minecraft:beef",count:1}],CookingTotalTimes:[I;600,600,600,600]}',
        "setblock 6 -60 -12 oak_leaves[distance=7,persistent=false]", "gamerule random_tick_speed 4096",
    ], {
        "repeater": "= execute if block 3 -60 3 repeater[powered=true]", "lamp": "= execute if block 4 -60 6 redstone_lamp[lit=true]",
        "water": "= execute if block 9 -60 8 water", "lava": "= execute if block 15 -60 14 lava",
        "sand": "= execute if block 3 -55 9 sand", "piston": "= execute if block 3 -60 12 piston[extended=true]",
        "head": "= execute if block 3 -59 12 piston_head", "moving": "= execute if block 3 -59 12 moving_piston",
        "hopper": "block 6 -60 -6 Items[0].count", "furnace": "block 9 -60 -6 cooking_time_spent",
        "stand": "block 12 -60 -6 BrewTime", "campfire": "block 15 -60 -6 CookingTimes[0]",
        "leaves": "= execute if block 6 -60 -12 oak_leaves",
    }),
    "level": ([
        "weather rain 5000", "worldborder set 59999968", "worldborder set 10000000 100s", "schedule function probe:later 3t",
        "scoreboard players set t n 0", "scoreboard players set later n 0",
    ], {
        "tag": "= scoreboard players get t n", "scheduled": "= scoreboard players get later n",
        "border": "= worldborder get", "end": "= time of minecraft:the_end query time",
        "nether": "= execute in minecraft:the_nether run worldborder get",
    }),
    "deaths": ([
        "summon pig 3.5 -60 5.5 {NoAI:1b,Tags:[killed]}", "summon pig 6.5 -60 5.5 {NoAI:1b,Tags:[dying],Health:0f,DeathTime:5s}",
        "summon item 9.5 -60 5.5 {" + ITEM + ",Tags:[item]}", "kill @e[tag=killed]", "kill @e[tag=item]",
        "summon pig 12.5 -400 5.5 {Tags:[deep]}", "summon item 15.5 -60 5.5 {" + ITEM + ",Age:5990s,Tags:[old]}",
    ], {
        "killed": "= execute if entity @e[tag=killed]", "killed_time": one("killed") + " DeathTime", "health": one("killed") + " Health",
        "dying": "= execute if entity @e[tag=dying]", "dying_time": one("dying") + " DeathTime",
        "item": "= execute if entity @e[tag=item]", "deep": "= execute if entity @e[tag=deep]",
        "old": "= execute if entity @e[tag=old]", "loot": '= execute if entity @e[type=item,nbt={Item:{id:"minecraft:porkchop"}}]',
    }),
    "portal": ([
        "gamemode survival Alice", "fill -1 -61 0 2 -57 0 obsidian", "fill 0 -60 0 1 -58 0 nether_portal[axis=x]",
        "fill 9 -61 0 12 -57 0 obsidian", "fill 10 -60 0 11 -58 0 nether_portal[axis=x]",
        "summon pig 11 -60 0.5 {NoAI:1b,Tags:[pig]}",
    ], {
        "alice": '? if entity @a[nbt={Dimension:"minecraft:the_nether"}]', "pig": "? in minecraft:overworld positioned 11 -60 0 if entity @e[tag=pig,distance=..9]",
    }),
}


def frozen_pack():
    files = {
        "probe:later": "scoreboard players add later n 1",
        "probe:tick": "scoreboard players add t n 1",
        "#minecraft:tick": ["probe:tick"],
        "probe:step": "function probe:sample_clock\ntick step 5",
        "probe:sample_clock": sampler({}),
        "probe:clear": "\n".join([
            "scoreboard players set Alice play 0", "gamerule random_tick_speed 0", "kill @e[type=!player]", "effect clear Alice", "gamemode creative Alice",
            "fill -10 -60 -14 25 -40 -1 air", "fill -10 -60 0 25 -40 16 air", "fill -10 -61 -14 25 -61 16 grass_block",
            "kill @e[type=!player]", "weather clear 100000", "worldborder set 59999968", "tp Alice 0.5 -60 0.5 0 0"]),
    }
    for name, (setup, samples) in SCENES.items():
        files[f"probe:{name}"] = "\n".join(setup) + "\nfunction probe:clock"
        files[f"probe:sample_{name}"] = sampler(samples)
    files["probe:clock"] = "scoreboard players set Alice play 0"
    return {"tick": files}


def sample(p, name, during="nothing"):
    p.later(f"function probe:sample_{name}", lambda _: None)
    p.later("data get storage probe:s v", lambda r: (
        Server.row(p, "sample", name, flatten(text(r[0])["with"][-1])), print("  ", name, flatten(text(r[0])["with"][-1]))))
    p.flush()


def step(p, ticks):
    """Steps the frozen world and waits for it to stand still again."""
    until = p.clock() + ticks
    p.do(f"tick step {ticks}")
    while p.clock() < until:
        p.idle(0.02)


@session(frozen_pack(), difficulty="easy")
def frozen(p):
    """What stands still and what doesn't, and what a step runs."""
    p.join()
    for line in ("gamerule spawn_mobs false", "gamerule natural_health_regeneration false",
                 "scoreboard objectives add play minecraft.custom:minecraft.play_time", "scoreboard objectives add n dummy"):
        p.do(line)
    p.idle(1)
    p.do("tick freeze")
    p.idle(0.5)
    for name in SCENES:
        p.row("scene", name)
        print(name)
        p.do("function probe:clear")
        p.idle(1)
        p.do(f"function probe:{name}")
        sample(p, name)
        p.idle(1.5)
        sample(p, name)
        step(p, 1)
        sample(p, name)
        step(p, 4)
        sample(p, name)
        p.idle(1)
        sample(p, name)
        if name == "ridden":
            for line in ("ride Alice dismount", "ride Alice mount @e[tag=pig,limit=1]"):
                p.do(line)
            sample(p, name)
            p.idle(1)
            sample(p, name)
        if name == "portal":
            p.idle(4)
            sample(p, name)
            step(p, 20)
            p.idle(3)
            sample(p, name)
            step(p, 1)
            p.idle(1)
            sample(p, name)
            p.do("execute in minecraft:overworld run tp Alice 0.5 -60 5.5")
        if name != "portal":
            step(p, 40)
            sample(p, name)
        p.do("ride Alice dismount")


@session()
def more(p):
    """Who hears about each command, and what a step left over does once the
    world runs again."""
    p.join()
    p.join("Bob")
    p.console("op Bob")
    p.idle(1)
    p.sent()
    for line in ("random value 1..5", "random value 1..5 a:b", "random roll 1..5 a:b", "random reset a:b", "random reset a:b 5", "random reset *",
                 "random reset *", "stopwatch create a:b", "stopwatch query a:b", "stopwatch restart a:b", "stopwatch remove a:b", "tick query",
                 "tick rate 20", "version"):
        p.ask(line)

    # How long a sprint of a set length runs the world for.
    for setup, line in (("tick unfreeze", "tick sprint 50"), ("tick freeze", "tick sprint 50"), ("tick freeze", "tick step 7")):
        p.do(setup)
        p.idle(0.3)
        p.do("scoreboard objectives add play minecraft.custom:minecraft.play_time")
        before = p.clock()
        p.do(line)
        if "sprint" in line:
            p.do("say hi")
            heard(p, 30, b"commands.tick.sprint.report")
            p.do("tick freeze")
        else:
            p.idle(2)
        p.row("ran", setup, line, p.clock() - before)
        print("ran", setup, line, p.clock() - before)
    # Everyone leaves while it steps, and while it sprints.
    p.do("tick step 30")
    before = p.clock()
    p.idle(3)
    p.row("ran", "tick freeze", "tick step 30", p.clock() - before)


SPAWNED = {"mobs": "= execute if entity @e[type=!player,type=!item]"}


@session({"tick": {
    "probe:sample_spawns": sampler(SPAWNED), "probe:clock": "scoreboard players set Alice play 0",
    "probe:sample_sleep": sampler({"timer": "entity Alice SleepTimer", "bed": "entity Alice sleeping_pos"}),
    "probe:sample_actions": sampler({
        "dug": "= execute if block 1 -61 1 grass_block", "pearl": "entity @e[type=ender_pearl,limit=1] Pos[1]",
        "pearls": "= execute if entity @e[type=ender_pearl]", "food": "entity Alice foodLevel", "held": "entity Alice SelectedItem.count",
    }),
    "probe:sample_far": sampler({
        "loaded": "= execute if loaded 1000 -60 0", "forced": "= execute if loaded 2000 -60 0", "back": "= execute if loaded 0 -60 0",
        "pig": "= execute if entity @e[tag=pig]"}),
}}, difficulty="normal")
def living(p):
    """What players still do while the world is frozen, and what it still
    does for them."""
    p.join()
    for line in ("scoreboard objectives add play minecraft.custom:minecraft.play_time", "gamerule spawn_mobs false", "tick freeze"):
        p.do(line)
    p.row("scene", "sleep")
    for line in ("tp Alice 0.5 -60 0.5 0 0", "gamemode survival Alice", "setblock 2 -60 1 red_bed[part=head,facing=south]", "setblock 2 -60 0 red_bed[part=foot,facing=south]",
                 "time set midnight", "function probe:clock"):
        p.do(line)
    sample(p, "sleep")
    p.idle(0.5)
    p.row("use", 2, -60, 1)
    p.client.send("use_item_on", var(0) + struct.pack(">q", (2 & 0x3FFFFFF) << 38 | (1 & 0x3FFFFFF) << 12 | (-60 & 0xFFF))
                  + var(1) + struct.pack(">fff", 0.5, 0.5, 0.5) + b"\0\0" + var(1))
    p.idle(0.5)
    sample(p, "sleep")
    p.idle(7)
    sample(p, "sleep")
    p.do("tick step 1")
    p.idle(1)
    sample(p, "sleep")
    p.do("tick step 5")
    p.idle(1)
    sample(p, "sleep")
    p.row("scene", "actions")
    for line in ("tp Alice 0.5 -60 0.5 0 80", "setblock 2 -60 0 air", "setblock 2 -60 1 air", "kill @e[type=item]",
                 "effect give Alice resistance 100 4", "give Alice ender_pearl 16", "effect give Alice hunger 5 100"):
        p.do(line)
    p.idle(6)
    p.do("function probe:clock")
    sample(p, "actions")
    at = struct.pack(">q", (1 & 0x3FFFFFF) << 38 | (1 & 0x3FFFFFF) << 12 | (-61 & 0xFFF))
    # Whoever isn't standing digs far more slowly.
    p.client.send_status(1)
    p.row("dig", "start", 1, -61, 1)
    p.client.send("player_action", var(0) + at + b"\1" + var(2))
    p.idle(1.5)
    p.row("dig", "stop", 1, -61, 1)
    p.client.send("player_action", var(2) + at + b"\1" + var(3))
    sample(p, "actions")
    for n in range(2):
        p.row("throw", n)
        p.client.send("use_item", var(0) + var(4 + n) + struct.pack(">ff", 0, -80))
        p.idle(0.2)
        sample(p, "actions")
    p.idle(1.5)
    p.row("throw", 2)
    p.client.send("use_item", var(0) + var(6) + struct.pack(">ff", 0, -80))
    sample(p, "actions")
    p.do("tick step 5")
    p.idle(1)
    sample(p, "actions")
    p.do("item replace entity Alice weapon.mainhand with cooked_beef 5")
    p.idle(0.2)
    sample(p, "actions")
    p.row("throw", 3)
    p.client.send("use_item", var(0) + var(7) + struct.pack(">ff", 0, -80))
    p.idle(2.5)
    sample(p, "actions")
    p.row("scene", "far")
    p.do("gamemode creative Alice")
    p.do("kill @e[type=!player]")
    p.do("summon pig 5 -60 5 {Tags:[pig],PersistenceRequired:1b}")
    p.do("function probe:clock")
    sample(p, "far")
    p.do("tp Alice 1000 -60 0")
    p.idle(3)
    sample(p, "far")
    p.do("forceload add 2000 0")
    p.idle(2)
    sample(p, "far")
    p.idle(20)
    sample(p, "far")
    p.do("tick step 5")
    p.idle(2)
    sample(p, "far")
    p.do("forceload remove all")
    p.do("tp Alice 0.5 -60 0.5")
    p.idle(3)
    sample(p, "far")
    p.row("scene", "spawns")
    p.do("kill @e[type=!player]")
    for line in ("time set midnight", "gamerule spawn_mobs true", "tick rate 100", "function probe:clock"):
        p.do(line)
    sample(p, "spawns")
    p.idle(5)
    sample(p, "spawns")
    p.do("tick step 300")
    p.idle(5)
    sample(p, "spawns")


@session({"tick": {"probe:many": "\n".join(f"stopwatch create z:{n}\nrandom value 1..2 z:{n}" for n in range(5000))}})
def edges(p):
    """How rates round, what someone who joins is sent, where a sprint
    leaves a freeze, and whether anything limits what is kept."""
    p.join()
    for rate in ("1.25", "1.35", "10.95", "20.05", "0.95", "1.05", "2.45", "1234.55", "20.249", "9999.95", "20"):
        p.ask(f"tick rate {rate}")

    def left(label):
        """How many steps someone who joins is told are left, next to the clock."""
        carol = p.join("Carol")
        carol.send("command_suggestion", var(0) + string("/"))
        carol.until("command_suggestions")
        steps = [body for name, kind, body in p.seen if name == "Carol" and kind == "ticking_step"]
        p.seen = []
        p.row("left", label, p.clock(), *steps)
        print("left", label, p.clock(), steps)
        p.part("Carol")
    p.do("tick freeze")
    left("frozen")
    p.do("tick step 1d")
    left("stepping")
    p.idle(1)
    left("stepping")
    p.do("tick unfreeze")
    left("running")
    p.idle(2)
    left("running")
    p.do("tick freeze")
    left("frozen again")
    p.do("tick step 1d")
    p.do("tick sprint 1000d")
    left("sprinting")
    p.idle(2)
    left("sprinting")
    p.do("tick sprint stop")
    left("sprinted")
    p.idle(1)
    left("sprinted")
    p.do("tick step stop")
    # What unfreezing does to a sprint that began frozen.
    for line in ("tick freeze", "tick sprint 1000d", "tick unfreeze", "tick query", "tick sprint stop", "tick query",
                 "tick unfreeze", "tick sprint 1000d", "tick freeze", "tick query", "tick unfreeze",
                 "tick freeze", "tick sprint 1000d", "tick sprint 1000d", "tick sprint stop", "tick query", "tick unfreeze"):
        p.ask(line)
    # Which packets come before and after the two on joining.
    p.watched = WATCHED | {"set_time", "login", "level_chunks_load_start", "game_event", "player_abilities", "player_position",
                           "initialize_border", "set_default_spawn_position", "container_set_content", "commands", "player_info_update",
                           "recipe_book_add", "update_mob_effect", "server_data", "change_difficulty", "set_held_slot", "level_chunk_with_light"}
    carol = p.join("Carol")
    carol.send("command_suggestion", var(0) + string("/"))
    carol.until("command_suggestions")
    p.row("order", *dict.fromkeys(kind for name, kind, _ in p.seen if name == "Carol"))
    print("order", [kind for name, kind, _ in p.seen if name == "Carol"])
    p.watched = WATCHED
    p.seen = []
    p.part("Carol")
    p.ask("random reset * 7 false false")
    p.ask("random value 1..100 a:b")
    p.ask("random reset a:c 7 false true")
    p.ask("random reset a:d 7")
    p.do("function probe:many")
    p.complete("stopwatch query z:1")
    p.ask("stopwatch create z:one")
    p.ask("random value 1..100 z:one")
    p.do("save-all flush")
    p.flush()
    for name in ("random_sequences", "stopwatches"):
        found = saved(p.work / f"world/data/minecraft/{name}.dat")
        kept = found["data"].get("sequences") or found["data"].get("stopwatches")
        p.row("kept", name, len(kept), json.dumps({k: v for k, v in kept.items() if not k.startswith("z:")}),
              json.dumps({k: v for k, v in found["data"].items() if not isinstance(v, dict)}))
        print("kept", name, len(kept))


@session()
def travel(p):
    """What a change of dimension and a respawn say about the ticks."""
    p.join()
    p.watched = WATCHED | {"set_time", "initialize_border", "set_default_spawn_position", "game_event", "respawn", "player_position",
                           "container_set_content", "level_chunk_with_light"}
    p.do("tick freeze")
    p.do("tick step 1d")
    for line in ("execute in minecraft:the_nether run tp Alice 0.5 100 0.5", "execute in minecraft:overworld run tp Alice 0.5 -60 0.5", "kill Alice"):
        p.flush()
        p.seen = []
        p.do(line)
        p.idle(1.5)
        if line.startswith("kill"):
            p.client.send("client_command", var(0))
            p.idle(1.5)
        p.row("order", line, *dict.fromkeys(kind for _, kind, _ in p.seen))
        print("order", line, [kind for _, kind, _ in p.seen if kind != "level_chunk_with_light"])


@session()
def floating(p):
    """How long a survival player can hover at each rate."""
    p.join()
    for setup in ("tick rate 20", "tick rate 100", "tick rate 5", "tick freeze", "tick sprint 80000d"):
        p.do("tick sprint stop")
        p.do("tick unfreeze")
        bob = p.join("Bob")
        p.do("gamemode survival Bob")
        p.do("tp Bob 0.5 -30 0.5")
        p.do(setup)
        p.do("scoreboard objectives remove play")
        p.do("scoreboard objectives add play minecraft.custom:minecraft.play_time")
        p.flush()
        began, result = time.time(), "stayed"
        try:
            while time.time() < began + 25:
                p.idle(0.05)
                bob.send_pos(0.5, -30, 0.5, 0)
                bob.send_tick_end()
        except (ConnectionError, EOFError, Disconnected) as error:
            result = getattr(error, "raw_hex", None) or str(error)
        p.clients.pop("Bob").close()
        play = p.number("scoreboard players get Alice play")
        p.row("floating", setup, result, round(time.time() - began, 1), play)
        print("floating", setup, result, round(time.time() - began, 1), play)


@session(watched={"set_time", "keep_alive"}, difficulty="easy")
def pace(p):
    """How many ticks go by at each rate, and when the server says so."""
    p.join()
    for setup in ("tick rate 1", "tick rate 5", "tick rate 20", "tick rate 100", "tick rate 1000", "tick rate 10000",
                  "tick rate 20|tick freeze", "tick rate 200", "tick unfreeze|tick sprint 80000d", "tick sprint stop|tick rate 20"):
        for line in setup.split("|"):
            p.do(line)
        p.flush()
        p.seen = []
        began, start = time.time(), p.clock()
        seen = {}
        while time.time() < began + 8:
            p.idle(0.1)
            for _, kind, _ in p.seen:
                seen.setdefault(kind, []).append(round(time.time() - began, 1))
            p.seen = []
        ticks = p.clock() - start
        p.row("pace", setup, round(time.time() - began, 2), ticks, len(seen.get("set_time", [])))
        print(setup, round(time.time() - began, 2), ticks, len(seen.get("set_time", [])))
        p.command("tick query")
        p.seen = []
    for setup in ("tick rate 1", "tick rate 1000", "tick rate 20|tick freeze", "tick unfreeze|tick sprint 80000d"):
        for line in setup.split("|"):
            p.do(line)
        p.flush()
        p.seen = []
        began, last, gaps = time.time(), None, []
        while time.time() < began + 50:
            p.idle(0.1)
            if any(kind == "keep_alive" for _, kind, _ in p.seen):
                now = time.time()
                gaps.append(round(now - last, 1) if last else "-")
                last = now
            p.seen = []
        p.row("alive", setup, json.dumps(gaps))
        print("alive", setup, gaps)


def autosave(setup, seconds, times):
    """How many of Alice's ticks lie between saves nobody asked for."""
    @session()
    def run(p):
        p.join()
        p.do("scoreboard objectives add play minecraft.custom:minecraft.play_time")
        p.do("function probe:none")
        for line in setup:
            p.do(line)
        level = p.work / "world/level.dat"
        last = level.stat().st_mtime_ns
        before = p.number("scoreboard players get Alice play") if p.number("scoreboard players add Alice play 0") >= 0 else 0
        began, found = time.time(), 0
        while time.time() < began + seconds and found < times:
            p.idle(0.05)
            now = level.stat().st_mtime_ns
            if now == last:
                continue
            last = now
            play = p.number("scoreboard players get Alice play")
            p.row("autosave", "|".join(setup), round(time.time() - began, 1), play - before)
            print("autosave", setup, round(time.time() - began, 1), play - before)
            before = play
            found += 1
        p.row("autosaves", "|".join(setup), found)
        p.do("tick sprint stop")
        p.do("tick rate 20")
    return run


@session()
def stopwatches(p):
    """Every form of /stopwatch, what a freeze does and what is saved."""
    p.join()
    p.join("Bob")
    for line in ("stopwatch query a:b", "stopwatch restart a:b", "stopwatch remove a:b", "stopwatch create a:b", "stopwatch create a:b",
                 "stopwatch create plain", "stopwatch create minecraft:plain", "stopwatch create A:b", "stopwatch create x:y/z.w-v_u"):
        p.ask(line)
    p.complete("stopwatch ", "stopwatch query ", "stopwatch restart ", "stopwatch remove ", "stopwatch remove pl", "stopwatch query a",
               "stopwatch create ", "execute if stopwatch ", "execute if stopwatch a", "execute unless stopwatch ")
    began = time.time()
    p.ask("stopwatch restart a:b")
    p.idle(1.25)
    for scale in ("", " 1", " 10", " 1000", " 0", " -1", " 0.001", " 0.5", " 1e9", " 1e10", " 1e300"):
        p.row("elapsed", round(time.time() - began, 3))
        p.ask("stopwatch query a:b" + scale)
    for line in ("execute if stopwatch a:b 0..", "execute if stopwatch a:b ..0.5", "execute if stopwatch a:b 1..1000", "execute unless stopwatch a:b 1..1000",
                 "execute if stopwatch no:no 1..", "execute unless stopwatch no:no 1..", "execute if stopwatch a:b 5..1", "execute if stopwatch a:b 0.. run list"):
        p.ask(line)
    for setup in ("tick freeze", "tick unfreeze|tick rate 1", "tick rate 20|tick sprint 80000d", "tick sprint stop"):
        for line in setup.split("|"):
            p.do(line)
        began = time.time()
        p.ask("stopwatch restart a:b")
        p.idle(3)
        p.row("elapsed", round(time.time() - began, 3))
        p.ask("stopwatch query a:b")
    p.ask("stopwatch remove minecraft:plain")
    p.ask("stopwatch query plain")
    p.console("save-all flush")
    p.idle(2)
    for file in sorted((p.work / "world").rglob("*stopwatch*")):
        p.row("file", file.relative_to(p.work / "world"), json.dumps(saved(file)))
        print(file, saved(file))
    p.row("elapsed", round(time.time() - began, 3))
    p.ask("stopwatch query a:b")
    p.stop()
    file = next((p.work / "world").rglob("*stopwatch*"), None)
    if file:
        Server.row(p, "file", file.relative_to(p.work / "world"), json.dumps(saved(file)))
        print(saved(file))
    time.sleep(3)
    again = Probe(p.work, p.out, None if "java" in p.process.args else p.process.args[-1], None)
    p.process = again.process
    try:
        again.join()
        again.ask("stopwatch query a:b")
        again.ask("stopwatch query x:y/z.w-v_u")
        for n in range(3):
            again.ask(f"stopwatch create many:{n}")
        again.complete("stopwatch query ")
    finally:
        again.stop()


def draws(p, sequence, *ranges):
    for spread in ranges:
        p.ask(f"random value {spread} {sequence}")


RANGES = ("1..100", "1..100", "1..100", "0..1", "1..2", "1..64", "0..65535", "1..3", "-5..5", "1..2147483647", "0..2147483646",
          "-1073741824..1073741822", "0..1073741823", "0..1500000000", "0..1610612735")


@session()
def random(p):
    """Every form of /random, and what named sequences give."""
    p.join()
    p.join("Bob")
    for line in ("random value 1..1", "random value 5", "random value 5..", "random value ..5", "random value 5..1", "random value -5..-5",
                 "random value 0..2147483647", "random value -2147483648..2147483647", "random value -1..2147483646", "random roll 5..5",
                 "random roll 7..8 my:roll", "random roll 1..1 my:roll", "random value 1..1 my:roll", "random roll 0..2147483647 my:roll"):
        p.ask(line)
    p.console("random roll 3..4")
    p.console("random value 3..4")
    p.idle(1)
    p.sent()
    for line in ("random value 1..5", "random roll 7..8", "random value 1..5 my:seq", "random roll 1..5 my:seq", "random reset my:seq", "random reset *"):
        p.row("bob", line)
        p.clients["Bob"].send("chat_command", string(line))
        p.idle(0.3)
        p.sent()
        heard(p, 0.2)
    p.complete("random ", "random reset ", "random value 1..5 ", "random roll 1..5 m", "random reset my", "random reset my:roll ", "random reset * 1 ", "random reset * 1 true ")
    draws(p, "my:seq", *RANGES)
    draws(p, "plain", *RANGES[:4])
    p.ask("random roll 1..100 my:seq")
    p.ask("random reset my:seq")
    draws(p, "my:seq", *RANGES[:4])
    for tail in ("5", "0", "-1", "5 true", "5 false", "5 true true", "5 true false", "5 false true", "5 false false", "0 true false"):
        p.ask(f"random reset my:seq {tail}")
        draws(p, "my:seq", *RANGES[:4])
    p.ask("random reset never:seen")
    p.ask("random reset never:seen_seeded 9")
    draws(p, "never:seen_seeded", *RANGES[:2])
    p.complete("random reset ")
    for tail in ("", " 7", " 7 true", " 7 false", " 7 true false", " 7 false false", " 7 false true", " -3", " 0"):
        p.ask(f"random reset *{tail}")
        draws(p, "my:seq", *RANGES[:3])
        draws(p, "fresh:after", *RANGES[:2])
        p.ask("random reset my:seq")
        draws(p, "my:seq", *RANGES[:2])
        p.complete("random reset ")
    # What the same names give after a restart.
    p.ask("random reset * 11 true true")
    draws(p, "my:seq", *RANGES[:4])
    draws(p, "minecraft:entities/pig", *RANGES[:4])
    p.complete("random reset ")
    p.console("save-all flush")
    p.idle(2)
    p.stop()
    for file in sorted((p.work / "world").rglob("*random_seq*")):
        Server.row(p, "file", file.relative_to(p.work / "world"), json.dumps(saved(file)))
        print(file, saved(file))
    again = Probe(p.work, p.out, None if "java" in p.process.args else p.process.args[-1], None)
    p.process = again.process
    try:
        again.join()
        draws(again, "my:seq", *RANGES[:4])
        draws(again, "minecraft:entities/pig", *RANGES[:4])
        draws(again, "after:restart", *RANGES[:4])
        again.ask("random reset *")
    finally:
        again.stop()


@session({"debug": {"t:one": "say one\nfunction t:two\ndata get storage a:b c", "t:two": "say two\nreturn 5", "#t:tag": ["t:one", "t:two"]}},
         watched={"debug_sample", "debug/block_value", "debug/chunk_value", "debug/entity_value", "debug/event"})
def diagnostics(p):
    """The commands and subscriptions meant for finding out what is wrong."""
    p.join()
    p.join("Bob")
    p.console("op Bob")
    p.idle(1)
    for line in ("version", "debug stop", "debug start", "debug start"):
        p.ask(line)
    p.idle(2)
    for line in ("debug stop", "debug function t:one", "debug function t:missing", "debug function #t:tag",
                 "execute as @a run debug function t:one", "perf stop", "perf start", "perf start"):
        p.ask(line)
    p.idle(2)
    p.ask("perf stop")
    heard(p, 5)
    p.ask("perf start")
    heard(p, 13)
    for line in ("jfr stop", "jfr start", "jfr start"):
        p.ask(line)
    p.idle(1)
    p.ask("jfr stop")
    p.complete("debug ", "debug function ", "perf ", "jfr ", "version")
    p.console("version")
    p.idle(1)
    p.sent()
    for file in sorted((p.work / "debug").rglob("*")) if (p.work / "debug").exists() else []:
        p.row("debugged", file.relative_to(p.work), file.stat().st_size)
        print(file, file.stat().st_size)
        if file.suffix == ".txt" and file.stat().st_size < 5000:
            print(file.read_text())
    for op in (True, False):
        if not op:
            p.console("deop Alice")
            p.idle(1)
        for kinds in ([0], [1], list(range(16)), []):
            p.row("subscribe", op, json.dumps(kinds))
            p.client.send("debug_subscription_request", var(len(kinds)) + b"".join(map(var, kinds)))
            # Samples already on their way belong to the subscription before.
            p.client.send("command_suggestion", var(0) + string("/"))
            p.client.until("command_suggestions")
            p.seen = [row for row in p.seen if row[1] != "debug_sample"]
            began = time.time()
            p.idle(3)
            counts = {}
            for _, name, body in p.seen:
                counts.setdefault(name, []).append(body[:80])
            p.seen = []
            for name, bodies in counts.items():
                p.row("subscribed", name, len(bodies), bodies[0])
                print(op, kinds, name, len(bodies), bodies[0], round(time.time() - began, 1))
    p.logged(r".")


@session({"limits": {
    "t:macro": "$say $(word)",
    "t:loop": "function t:loop",
    "t:plain": "say hello",
    "t:wait": "locate poi minecraft:lodestone\nspreadplayers 200 300 0 3 false @s",
    "t:skip": "execute if block 90000 0 0 air run return 2",
    "t:twice": "\n".join(f"execute store success storage probe:stops {key} int 1 run perf stop"
                         for key in ("first", "second")),
}})
def diagnostic_limits(p):
    p.join()
    p.do("gamerule max_command_sequence_length 12")
    for name in ("macro", "loop", "plain", "skip", "wait"):
        p.ask("debug function t:" + name)
        p.idle(1.1)
        for path in sorted((p.work / "debug").glob("debug-trace-*.txt")):
            p.row("trace", name, path.name, path.stat().st_size)
    p.ask("perf start")
    p.idle(1)
    p.ask("function t:twice")
    heard(p, 2)
    p.ask("data get storage probe:stops first")
    p.ask("data get storage probe:stops second")
    p.ask("perf start")
    p.console("deop Alice")
    heard(p, 12)


MODES = {"diagnostic_limits": diagnostic_limits, "replies": replies, "frozen": frozen, "living": living, "more": more, "pace": pace, "stopwatch": stopwatches, "random": random,
         "edges": edges, "travel": travel, "floating": floating, "diagnostics": diagnostics,
         "autosave_20": autosave((), 700, 2), "autosave_100": autosave(("tick rate 100",), 700, 2),
         "autosave_1000": autosave(("tick rate 1000",), 700, 2), "autosave_1": autosave(("tick rate 1",), 700, 2),
         "autosave_sprint": autosave(("tick sprint 80000d",), 700, 3), "autosave_frozen": autosave(("tick freeze",), 700, 2)}

if __name__ == "__main__":
    work = Path(sys.argv[1]).resolve()
    mode = sys.argv[2]
    work.mkdir(parents=True)
    with (work / f"{mode}.tsv").open("w") as out:
        MODES[mode](work, sys.argv[3] if len(sys.argv) > 3 else None, out)
