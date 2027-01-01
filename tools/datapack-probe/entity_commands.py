"""Record /attribute, /damage, /ride, /rotate, /enchant, /swing and /compute on
offline dedicated servers.

Usage: entity_commands.py <fresh directory> <mode> [server binary]
See MODES at the end for the modes. Set GLOWBERRY_SERVER_JAR to use another
jar. Give a server binary to drive it instead of vanilla.

The modes that only read replies write the rows of data_commands.py. Those
that watch what two players are sent write the rows of the admin probe's
teleport.py, with `saw` for every packet in SHOWN.
"""
from functools import partial
import json
from pathlib import Path
import struct
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from data_commands import session  # noqa: E402
import teleport  # noqa: E402
from locations import saved, text, waiting  # noqa: E402
from tick_end import Client, data, string, var  # noqa: E402

REGISTRIES = json.loads((data / "reports/registries.json").read_text())


def registry(name):
    return sorted(REGISTRIES[f"minecraft:{name}"]["entries"])


def short(name):
    return name.removeprefix("minecraft:")


ATTRIBUTES = [short(name) for name in registry("attribute")]
KINDS = [short(name) for name in registry("entity_type") if name not in ("minecraft:player", "minecraft:fishing_bobber")]
BIG = "9" * 400


# ---- Two watched players in a still world -------------------------------

SHOWN = {"update_attributes", "damage_event", "set_health", "player_combat_kill", "swing_animation", "set_equipment",
         "update_mob_effect", "remove_mob_effect", "container_set_slot", "set_player_inventory", "system_chat",
         "player_combat_end", "player_combat_enter", "sound", "sound_entity", "level_event", "explode", "animate"}
teleport.ENTITY |= {"update_attributes", "set_equipment", "update_mob_effect", "remove_mob_effect", "damage_event"}
teleport.WATCHED |= SHOWN | teleport.ENTITY


class Viewer(teleport.Viewer):
    """Leaves out Alice's replies, which have their own rows."""

    def take(self, name, body):
        if name == "system_chat":
            shown = body.replace(b"commands.list.players", b"")
            if self.name == "Bob" and shown == body:
                self.rows.append((name, body[:-1].hex(), json.dumps(text(body[:-1]))))
            return
        if name in ("set_health", "player_combat_kill", "player_combat_end", "player_combat_enter", "sound", "sound_entity",
                    "level_event", "explode", "container_set_slot", "set_player_inventory"):
            self.rows.append((name, body.hex()))
            return
        super().take(name, body)


STILL = "NoAI:1b,NoGravity:1b,PersistenceRequired:1b"


class Watched(teleport.Probe):
    """Alice gives the commands and Bob, a survivor, is there to suffer them."""

    watcher = Viewer

    def __init__(self, work, out, binary, functions=None, **properties):
        super().__init__(work, out, binary, functions, **{"allow-flight": "true"} | properties)
        self.bob = None

    def start(self):
        self.join()
        self.bob = self.join("Bob", "2.5 -60 9.5")
        self.freeze()
        # Players tick on in a frozen world, so a fast clock gets hurt and
        # slow trackers over with.
        self.server.run("tick rate 500")
        for line in ("gamemode survival Bob", "gamerule natural_health_regeneration false", "gamerule show_advancement_messages false",
                     "gamerule show_death_messages true", "gamerule keep_inventory true", "gamerule immediate_respawn false",
                     "spawnpoint Bob 2 -60 9", "gamerule respawn_radius 0", "advancement grant @a everything"):
            self.do(line)
        self.server.idle(1)
        self.see()

    def settle(self):
        """Sixty ticks or so, enough for every tracker to have its turn."""
        self.server.idle(0.12)
        for viewer in self.viewers:
            client = viewer.client
            previous = client.last_tp_id
            client.barrier()
            # An orb pickup can dismount Bob during the barrier. His reply
            # must reach the server before Alice reads his position.
            if client.last_tp_id != previous:
                client.barrier()

    def batch(self, *lines):
        """Several commands whose replies don't matter, sent together."""
        client = self.server.client
        for line in lines:
            self.row("do", line)
            client.send("chat_command", string(line))
        client.barrier()

    def layout(self, name):
        self.row("layout", name)
        self.batch("kill @e[type=!player]")
        self.server.run("tick step 25")
        self.server.idle(0.07)
        self.batch("effect clear @a", "clear Bob", "clear Alice", "attribute Bob max_health base reset", "attribute Bob scale base reset", "effect give Bob instant_health 1 5 true",
                   "tp Alice 0.5 -60 0.5 0 0", "tp Bob 2.5 -60 9.5 0 0")
        self.see()

    def add(self, name, kind, place="4.5 -60 4.5", nbt=STILL):
        self.summon(name, kind, place, nbt)
        self.see()
        return self.at(name)

    def at(self, name):
        return f"@e[tag={name},limit=1]"

    def respawn(self):
        """Bob presses the button. Players can't be hurt until their client
        says it has loaded the world."""
        self.bob.send("client_command", var(0))
        self.row("respawn", "Bob")
        self.server.idle(0.1)
        self.bob.barrier()
        self.bob.send("player_loaded")
        self.bob.barrier()
        self.see()

    def rejoin(self):
        self.row("leave", "Bob")
        self.viewers = [viewer for viewer in self.viewers if viewer.name != "Bob"]
        self.bob.close()
        self.server.idle(0.5)
        viewer = Viewer(self, "Bob")
        self.row("join", "Bob")
        self.bob = Client(self.server.port, "Bob")
        teleport.spy(self.bob, viewer)
        self.viewers.append(viewer)
        self.server.idle(0.8)
        self.see()

    def dead(self, name="Bob"):
        reply = text(self.server.run(f"data get entity {name} Health")[0])
        return self.shown(reply) == "0.0f"


def watched(functions=None, **properties):
    def wrap(mode):
        def record(work, binary, out):
            probe = Watched(work, out, binary, functions, **properties)
            try:
                probe.start()
                mode(probe)
            finally:
                probe.stop()
        return record
    return wrap


# ---- /attribute ----------------------------------------------------------

@session()
def attribute_ranges(p):
    """Bounds that no other mode reaches."""
    p.freeze()
    p.summon("z", "minecraft:zombie", "4.5 -60 4.5", STILL)
    p.summon("b", "minecraft:bee", "6.5 -60 4.5", STILL)
    for who, name in (("@e[tag=z,limit=1]", "spawn_reinforcements"), ("@e[tag=b,limit=1]", "flying_speed"), ("Alice", "waypoint_transmit_range"), ("Alice", "waypoint_receive_range")):
        for value in ("1000000000", "-1000000000"):
            p.value(f"attribute {who} {name} base set {value}")
            p.value(f"attribute {who} {name} get")


@watched()
def attribute_sent(p):
    """Which attributes a watcher hears about."""
    p.layout("sent")
    p.add("z", "zombie")
    p.add("b", "bee", "6.5 -60 4.5")
    for who in ("Bob", p.at("z"), p.at("b")):
        for name in ATTRIBUTES:
            p.tp(f"attribute {who} {name} base set 0.5")


def attribute_bases(which):
    @session()
    def record(p):
        """Which attributes each kind of entity has, and what they start at."""
        p.freeze()
        if which == 0:
            for name in ATTRIBUTES:
                p.value(f"attribute Alice {name} get")
                p.value(f"attribute Alice {name} base get")
        for kind in KINDS[which::3]:
            extra = {"item": 'Item:{id:"minecraft:stone"}', "falling_block": 'BlockState:{Name:"minecraft:sand"},Time:1', "firework_rocket": "LifeTime:999",
                     "area_effect_cloud": "Duration:9999", "ominous_item_spawner": 'item:{id:"minecraft:stone"},spawn_item_after_ticks:999L', "evoker_fangs": "Warmup:999",
                     "item_frame": "Facing:1b,block_pos:[I;2,-60,2]", "glow_item_frame": "Facing:1b,block_pos:[I;2,-60,2]", "leash_knot": "block_pos:[I;2,-60,2]",
                     "painting": 'variant:"minecraft:kebab",facing:2b,block_pos:[I;2,-60,2]'}.get(kind, "NoAI:1b")
            p.summon("it", f"minecraft:{kind}", "2 -60 2" if "block_pos" in extra else "2.5 -60 2.5", extra)
            p.value(f"attribute {p.who()} max_health get")
            living = REGISTRIES and kind in LIVING
            if living:
                for name in ATTRIBUTES:
                    p.command(f"attribute {p.who()} {name} get")
                    p.command(f"attribute {p.who()} {name} base get")
                p.command(f"data get entity {p.who()} attributes")
            p.do("kill @e[type=!player]")
    return record


# Everything with health. The rest answer the first question with a refusal.
LIVING = {kind for kind in KINDS if kind not in {
    "acacia_boat", "area_effect_cloud", "arrow", "block_display", "breeze_wind_charge", "chest_minecart", "command_block_minecart", "dragon_fireball", "egg",
    "end_crystal", "ender_pearl", "evoker_fangs", "experience_bottle", "experience_orb", "eye_of_ender", "falling_block", "fireball", "firework_rocket",
    "furnace_minecart", "glow_item_frame", "hopper_minecart", "interaction", "item", "item_display", "item_frame", "leash_knot", "lightning_bolt",
    "lingering_potion", "llama_spit", "marker", "minecart", "ominous_item_spawner", "painting", "shulker_bullet", "small_fireball", "snowball",
    "spawner_minecart", "spectral_arrow", "splash_potion", "text_display", "tnt", "tnt_minecart", "trident", "wind_charge", "wither_skull"}
    and not kind.endswith(("_boat", "_raft"))}


@session()
def gear_edit(p):
    p.freeze()

    def step():
        p.flush()
        p.do("tick step 1")
        p.flush()
        p.idle(0.25)

    modifier = '{id:"minecraft:armor.chestplate",amount:3d,operation:"add_value"}'
    armour = f'{{id:"minecraft:armor",base:0d,modifiers:[{modifier}]}}'
    attributes = f'[{armour},{{id:"minecraft:scale",base:1.5d}},{{id:"minecraft:gravity",base:0.2d}}]'
    for kind in ("pig", "armor_stand"):
        who = f"@e[tag=it,type={kind},limit=1]"
        p.do(f"summon {kind} 2 -40 2 {{NoAI:1b,Tags:[it]}}")
        p.do(f"item replace entity {who} armor.chest with diamond_chestplate")
        step()
        p.value(f"attribute {who} armor modifier remove minecraft:armor.chestplate")
        p.value(f"attribute {who} armor modifier add minecraft:armor.chestplate 3 add_value")
        p.value(f'data merge entity {who} {{equipment:{{chest:{{id:"minecraft:air"}}}},attributes:{attributes}}}')
        for i in range(2):
            p.value(f"attribute {who} armor get")
            p.value(f"data get entity {who} equipment")
            if not i:
                step()
    p.flush()


@session()
def spawn_traits(p):
    """Spawn finalisation only runs when the summon has no tag."""
    p.freeze()
    for kind in sorted(LIVING):
        who = f"@e[type={kind},limit=1]"
        p.do(f"summon {kind} 2 -40 2")
        p.value(f"data get entity {who} attributes")
        p.value(f"data get entity {who} LeftHanded")
    p.flush()


@session()
def attributes(p):
    """Every form of the command, its bounds and its mistakes."""
    p.freeze()
    p.do("gamemode survival Alice")
    p.summon("pig", "minecraft:pig", "2.5 -60 2.5", "NoAI:1b")
    pig = p.who()
    p.summon("zombie", "minecraft:zombie", "4.5 -60 2.5", "NoAI:1b")
    zombie = p.who()
    p.summon("horse", "minecraft:horse", "6.5 -60 2.5", "NoAI:1b,Tame:1b")
    horse = p.who()
    p.summon("stand", "minecraft:armor_stand", "8.5 -60 2.5")
    stand = p.who()
    p.summon("item", "minecraft:item", "2.5 -60 6.5", 'Item:{id:"minecraft:stone"}')
    item = p.who()
    for who in ("Alice", pig, stand):
        for name in ATTRIBUTES:
            for amount in ("5", "-7", "100000", "0.001"):
                p.command(f"attribute {who} {name} base set {amount}")
                p.command(f"attribute {who} {name} get")
                p.command(f"attribute {who} {name} base get")
            p.command(f"attribute {who} {name} base reset")
            p.command(f"attribute {who} {name} base reset")
    for who in ("Alice", pig, zombie, horse, stand):
        health = f"attribute {who} max_health"
        speed = f"attribute {who} movement_speed"
        for line in (
                f"{health} get", f"{health} get 2.5", f"{health} get 0", f"{health} get -1", f"{health} get {BIG}", f"{health} base get 1000", f"{health} get 1e3", f"{health} get NaN",
                f"{health} base set 40", f"{health} base set 40", f"{health} base get", f"{health} get", f"data get entity {who} Health", f"data get entity {who} attributes",
                f"{health} base set 10", f"{health} get", f"data get entity {who} Health", f"{health} base set 0", f"{health} base get", f"{health} get", f"data get entity {who} Health",
                f"{health} base set {BIG}", f"{health} base get", f"{health} get", f"data get entity {who} attributes", f"{health} base set -{BIG}", f"{health} get", f"{health} base set 1e3", f"{health} base set NaN",
                f"{health} base set", f"{health} base", f"{health} base reset", f"{health} get", f"data get entity {who} attributes", f"{health} base set 0.1", f"{health} base set 1024.5", f"{health} get", f"{health} base reset",
                f"{health} modifier add a 5 add_value", f"{health} get", f"{health} base get", f"{health} modifier add a 5 add_value", f"{health} modifier add a 7 add_multiplied_base", f"{health} modifier add minecraft:a 1 add_value",
                f"{health} modifier add p:a 1.5 add_multiplied_base", f"{health} get", f"{health} modifier add p:b/c.d-e 0.5 add_multiplied_total", f"{health} get", f"data get entity {who} attributes",
                f"{health} modifier value get a", f"{health} modifier value get a 2", f"{health} modifier value get p:a 1000", f"{health} modifier value get nope", f"{health} modifier value get p:b/c.d-e -3",
                f"{health} modifier remove p:a", f"{health} modifier remove p:a", f"{health} get", f"{health} modifier add 0 0 add_value", f"{health} modifier remove 0", f"{health} modifier remove a", f"{health} modifier remove p:b/c.d-e", f"{health} get",
                f"data get entity {who} attributes", f"{health} modifier add a 5", f"{health} modifier add a", f"{health} modifier add A 5 add_value", f"{health} modifier add a 5 nope", f"{health} modifier add a:b:c 5 add_value",
                f"{health} modifier add inf {BIG} add_value", f"{health} get", f"{health} modifier add ninf -{BIG} add_value", f"{health} get", f"{health} modifier value get inf", f"data get entity {who} attributes",
                f"{health} modifier remove inf", f"{health} get", f"{health} modifier remove ninf", f"{health} get", f"{health} modifier add z -1 add_multiplied_total", f"{health} modifier add inf {BIG} add_value", f"{health} get",
                f"{health} modifier remove z", f"{health} modifier remove inf", f"data get entity {who} Health", f"{health} base reset",
                f"{speed} base set 0.25", f"{speed} modifier add x 0.1 add_multiplied_base", f"{speed} modifier add y 0.1 add_multiplied_base", f"{speed} get", f"{speed} get 1000", f"{speed} base reset", f"{speed} get", f"data get entity {who} attributes",
                f"{speed} modifier remove x", f"{speed} modifier remove y", f"data get entity {who} attributes",
                f"attribute {who} minecraft:scale base set 2", f"attribute {who} minecraft:scale get", f"attribute {who} scale base set 100", f"attribute {who} scale get", f"attribute {who} scale base reset",
                f"attribute {who} attack_damage get", f"attribute {who} attack_damage base get", f"attribute {who} attack_damage base set 4", f"attribute {who} attack_damage base reset",
                f"attribute {who} attack_damage modifier add a 1 add_value", f"attribute {who} attack_damage modifier value get a", f"attribute {who} attack_damage modifier remove a",
                f"attribute {who} luck base get", f"attribute {who} nope get", f"attribute {who} Max_health get", f"attribute {who} max_health", f"attribute {who}", f"attribute {who} generic.max_health get"):
            p.value(line)
    for who in (item, "@e[type=pig]", "@e[type=!player]", "@a", "@e", "@e[tag=none]", "@e[tag=none,limit=1]", "Nobody", "@s", "@e[limit=1,type=pig]"):
        for tail in ("max_health get", "max_health base get", "max_health base set 9", "max_health base reset", "max_health modifier add q 1 add_value", "max_health modifier value get q", "max_health modifier remove q"):
            p.value(f"attribute {who} {tail}")
    # Items and effects bring modifiers of their own.
    p.do("item replace entity Alice armor.chest with netherite_chestplate")
    p.do("item replace entity Alice weapon.mainhand with diamond_sword")
    p.do("effect give Alice speed 100 1")
    p.do("effect give Alice health_boost 100 1")
    p.do("effect give Alice strength 100 1")
    p.flush()
    p.idle(0.3)
    for name in ("armor", "armor_toughness", "knockback_resistance", "attack_damage", "attack_speed", "movement_speed", "max_health"):
        for tail in ("get", "base get", "base set 3", "get", "base reset", "get"):
            p.value(f"attribute Alice {name} {tail}")
    for line in ("armor modifier value get armor.chestplate", "attack_damage modifier value get base_attack_damage", "movement_speed modifier value get effect.speed", "armor modifier remove armor.chestplate",
                 "armor get", "armor modifier add armor.chestplate 1 add_value", "movement_speed modifier add effect.speed 1 add_value", "movement_speed modifier remove effect.speed", "movement_speed get", "attack_damage modifier remove base_attack_damage", "attack_damage get"):
        p.value(f"attribute Alice {line}")
    p.command("data get entity Alice attributes")
    p.do("effect clear Alice")
    p.do("clear Alice")
    p.flush()
    p.idle(0.3)
    for name in ("armor", "attack_damage", "movement_speed", "max_health"):
        p.value(f"attribute Alice {name} get")
    p.command("data get entity Alice attributes")
    # Data that a file or a command can hold but the command never writes.
    for entry in ('{id:"minecraft:max_health",base:40d}', '{id:"max_health",base:41d}', '{id:"minecraft:max_health"}', '{id:"minecraft:max_health",base:42}', '{id:"minecraft:max_health",base:"x"}',
                  '{id:"minecraft:luck",base:4d}', '{id:"minecraft:nope",base:4d}', '{id:"minecraft:max_health",base:40d,modifiers:[{id:"p:a",amount:5d,operation:"add_value"}]}',
                  '{id:"minecraft:max_health",base:40d,modifiers:[{id:"p:a",amount:5d,operation:"nope"}]}', '{id:"minecraft:max_health",base:40d,modifiers:[{id:"p:a",amount:5d,operation:"add_value"},{id:"p:a",amount:6d,operation:"add_value"}]}',
                  '{id:"minecraft:max_health",base:40d,modifiers:[{id:"a",amount:5,operation:"add_multiplied_base"}]}', '{id:"minecraft:max_health",base:NaNd}', '{id:"minecraft:max_health",base:-5d}', '{id:"minecraft:max_health",base:1e300d}'):
        p.value(f"data merge entity {pig} {{attributes:[{entry}]}}")
        for tail in ("max_health get", "max_health base get", "max_health modifier value get a", "max_health modifier value get p:a", "luck get"):
            p.value(f"attribute {pig} {tail}")
        p.command(f"data get entity {pig} attributes")
        p.command(f"data get entity {pig} Health")
    p.value(f"data merge entity {pig} {{attributes:[]}}")
    p.value(f"attribute {pig} max_health get")
    p.command(f"data get entity {pig} attributes")
    p.value(f"data remove entity {pig} attributes")
    p.value(f"attribute {pig} max_health get")


CLIENT_ATTRIBUTES = ("max_health", "movement_speed", "scale", "attack_damage", "armor", "luck", "gravity", "jump_strength", "follow_range", "step_height", "knockback_resistance", "max_absorption",
                     "attack_speed", "block_interaction_range", "tempt_range", "flying_speed", "safe_fall_distance")


@watched()
def absorption(p):
    """Which attributes a viewer receives when hearts appear and disappear."""
    p.do("forceload add 300 300")
    for who, kind in (("Bob", None), ("stand", "armor_stand"), ("pig", "pig")):
        p.layout(who)
        at = p.add(who, kind) if kind else who
        for command in (f"effect give {at} absorption 100 1 true",
                        f"effect give {at} absorption 100 2 true",
                        f"effect clear {at} absorption",
                        f"attribute {at} max_absorption base set 3",
                        f"effect give {at} absorption 100 0 true",
                        f"effect clear {at} absorption"):
            p.tp(command, who, keys=("AbsorptionAmount",), ticks=1)
        p.do(f"tp {at} 300 -60 300")
        p.server.idle(1)
        p.do(f"attribute {at} max_absorption base reset")
        p.do(f"effect give {at} absorption 100 1 true")
        p.see()
        p.tp(f"tp {at} 4.5 -60 4.5 0 0")
        p.tp(f"effect clear {at} absorption", who, keys=("AbsorptionAmount",), ticks=1)


def track_own_attributes(p):
    """Name the recipient in packets that refer to their own entity id."""
    ids = {name: entity for viewer in p.viewers for entity, name in viewer.ids.items()}
    for viewer in p.viewers:
        viewer.ids[ids[viewer.name]] = viewer.name


@watched()
def attribute_wear(p):
    """Follow both clients, including each player's own attribute packets."""
    p.do("forceload add 300 300")
    p.layout("equipment")
    track_own_attributes(p)
    for line in (
        "item replace entity Bob weapon.mainhand with iron_sword",
        "item replace entity Bob weapon.mainhand with diamond_sword",
        "item replace entity Bob weapon.mainhand with air",
        "item replace entity Bob armor.feet with diamond_boots[enchantments={soul_speed:2}]",
        "fill 1 -61 8 4 -61 10 soul_sand",
        "tp Bob 3.5 -60 9.5",
        "tp Bob 2.5 -60 9.5",
        "attribute Bob movement_speed get 1000",
        "item replace entity Bob weapon.mainhand with iron_sword",
        "effect give Bob speed 100 1 true",
        "tp Bob 300 -60 300", "tp Bob 2.5 -60 9.5",
        "effect clear Bob speed",
        "item replace entity Bob armor.feet with air",
        "item replace entity Bob weapon.mainhand with air",
        "gamemode creative Bob", "gamemode survival Bob",
        "tp Bob 300 -60 300", "tp Bob 2.5 -60 9.5",
    ):
        p.tp(line, ticks=2)


@watched()
def attribute_respawns(p):
    """Replacements within a tick, then both clients' view across death."""
    p.layout("gear")
    track_own_attributes(p)
    remove = "attribute Bob minecraft:attack_speed modifier remove minecraft:base_attack_speed"
    for line in ("item replace entity Bob weapon.mainhand with iron_sword", remove,
                 "item replace entity Bob weapon.mainhand with diamond_sword",
                 "attribute Bob attack_speed get 1000", remove):
        p.tp(line, ticks=2)
    p.batch("clear Bob", "give Bob diamond_sword")
    p.step(2)
    p.tp("attribute Bob attack_speed get 1000")
    p.do("execute in the_nether run forceload add 2 9")
    p.do("execute in the_nether run fill 1 79 8 4 79 10 stone")
    p.do("execute in the_nether run fill 1 80 8 4 83 10 air")
    for nether in (False, True):
        for keep in ("true", "false"):
            p.layout(f"nether={nether},keep={keep}")
            p.do("gamerule keep_inventory " + keep)
            if nether:
                p.tp("execute in the_nether run tp Bob 2.5 80 9.5")
                p.bob.send("player_loaded")
                p.bob.barrier()
            for line in ("item replace entity Bob weapon.mainhand with iron_sword",
                         "item replace entity Bob armor.feet with diamond_boots[enchantments={depth_strider:2}]",
                         "kill Bob"):
                p.tp(line, ticks=2)
            assert p.dead()
            p.respawn()
            p.step(3)
            p.tp("attribute Bob attack_speed get 1000")
            p.tp("attribute Bob armor get 1000")
            p.tp("tp Bob 300 -60 300")
            p.tp("tp Bob 2.5 -60 9.5")


@watched()
def attribute_clients(p):
    """What both players are sent when an attribute changes."""
    keys = ("Health", "attributes", "AbsorptionAmount")
    for who, kind in (("Bob", None), ("Alice", None), ("pig", "pig"), ("zombie", "zombie"), ("horse", "horse"), ("stand", "armor_stand"), ("bee", "bee")):
        p.layout(who)
        at = p.add(who, kind) if kind else who
        for name in CLIENT_ATTRIBUTES:
            for tail in ("base set 3", "base set 3", "modifier add a 0.5 add_multiplied_base", "modifier remove a", "base reset"):
                p.tp(f"attribute {at} {name} {tail}", who, keys=keys, ticks=0)
            p.step(1)
        for tail in ("base set 60", "base set 4", "base reset"):
            p.tp(f"attribute {at} max_health {tail}", who, keys=keys, ticks=1)
        if kind:
            for value in ("40d", "4d"):
                p.tp(f'data merge entity {at} {{attributes:[{{id:"minecraft:max_health",base:{value}}}]}}', who, keys=keys, ticks=1)
            p.tp(f'data merge entity {at} {{attributes:[{{id:"minecraft:movement_speed",base:0.7d,modifiers:[{{id:"p:a",amount:0.5d,operation:"add_value"}}]}}]}}', who, keys=keys, ticks=1)
            p.tp(f"data merge entity {at} {{attributes:[]}}", who, keys=keys, ticks=1)
    # Someone who comes to see it later.
    for who, kind in (("pig", "pig"), ("Bob", None)):
        p.layout(f"{who} seen later")
        at = p.add(who, kind) if kind else who
        p.do("tp Alice 300 -60 300")
        p.server.idle(1)
        for line in ("max_health base set 33", "movement_speed modifier add p:a 0.5 add_value", "scale base set 2", "attack_damage base set 5", "follow_range base set 9"):
            p.do(f"attribute {at} {line}")
        p.see()
        p.tp("tp Alice 0.5 -60 0.5 0 0")
        for line in ("max_health base reset", "movement_speed modifier remove p:a", "scale base reset"):
            p.do(f"attribute {at} {line}")


@watched()
def attribute_lives(p):
    """What a player's attributes and health come to over a relog, a death and
    a way back from the End."""
    names = ("max_health", "movement_speed", "scale", "attack_damage")

    def give():
        for line in ("max_health base set 30", "movement_speed base set 0.2", "movement_speed modifier add p:a 0.5 add_multiplied_base", "scale modifier add p:b 0.5 add_value", "attack_damage base set 3"):
            p.do(f"attribute Bob {line}")
        p.do("effect give Bob instant_health 1 5 true")
        p.see()

    def look(label):
        p.row("layout", label)
        p.state("Bob", keys=("Health", "attributes"))
        for name in names:
            p.tp(f"attribute Bob {name} get")
            p.tp(f"attribute Bob {name} base get")

    p.layout("set")
    give()
    look("set")
    p.rejoin()
    look("rejoined")
    p.do("kill Bob")
    p.see()
    look("dead")
    for tail in ("max_health base set 26", "max_health get", "max_health base get"):
        p.tp(f"attribute Bob {tail}", "Bob", keys=("Health",))
    p.respawn()
    look("respawned")
    give()
    p.do("gamerule show_death_messages false")
    p.do("execute in minecraft:the_end run forceload add 0 0")
    p.do("execute in minecraft:the_end run tp Bob 0.5 90 0.5")
    p.server.idle(2)
    p.bob.send("player_loaded")
    p.bob.barrier()
    look("in the End")
    p.do("execute in minecraft:the_nether run tp Bob 0.5 200 0.5")
    p.server.idle(1)
    p.bob.send("player_loaded")
    p.bob.barrier()
    look("in the Nether")
    p.tp("execute in minecraft:overworld run tp Bob 2.5 -60 9.5")
    p.server.idle(1)
    p.bob.send("player_loaded")
    p.bob.barrier()
    p.see()
    look("back")
    for name in names:
        p.do(f"attribute Bob {name} base reset")
    p.do("attribute Bob scale modifier remove p:b")
    p.do("attribute Bob movement_speed modifier remove p:a")
    look("reset")


# ---- /damage -------------------------------------------------------------

DAMAGE_TYPES = sorted(p.stem for p in (data / "data/minecraft/damage_type").glob("*.json"))
HURT = ("Health", "AbsorptionAmount", "HurtTime", "Motion", "Air", "Fire")


@watched()
def damage(p):
    """Amounts, positions and causes, one entity at a time."""
    def trial(command, kind="pig", nbt="", keys=HURT, also=()):
        p.layout(command)
        p.add("it", kind, nbt=STILL + ("," + nbt if nbt else ""))
        for name, other in also:
            p.add(name, other, "7.5 -60 4.5")
        p.tp(command, "it", keys=keys)

    it = "@e[tag=it,limit=1]"
    for amount in ("0", "0.5", "1", "3.7", "10", "1000", "-1", "-0.1", "0.0001", BIG, "1e3", "NaN", ".5", "3.4028235", "99999999999"):
        trial(f"damage {it} {amount}")
    for tail in ("generic", "minecraft:generic", "nope", "p:nope", "Generic", "", "at", "generic at", "generic at 1 2", "generic by", "generic by @e[tag=none]", "generic by @e", "generic by @s from", "generic at 0 0 0 by @s", "generic from @s",
                 "generic at 9 -60 4.5", "generic at 4.5 -60 4.5", "generic at ~ ~ ~", "generic at ^ ^ ^1", "generic at 0.5 200 0.5", f"generic by {it}", "mob_attack at 9.5 -60 4.5", "explosion at 9.5 -60 4.5",
                 "arrow at 9.5 -60 4.5", "mob_attack by Alice", "player_attack by Alice", "player_attack by Bob"):
        trial(f"damage {it} 2 {tail}".rstrip())
    for tail in ("mob_attack by @e[tag=cow,limit=1]", "mob_attack by @e[tag=cow,limit=1] from Alice", "arrow by @e[tag=cow,limit=1] from Bob", "arrow by Alice from @e[tag=cow,limit=1]",
                 "generic by @e[tag=cow,limit=1]", "thorns by @e[tag=cow,limit=1]", "mob_attack by @e[tag=cow,limit=1] from @e[tag=none,limit=1]"):
        trial(f"damage {it} 2 {tail}", also=(("cow", "cow"),))
        p.tp(f"execute as {it} on attacker run data get entity @s Tags")
    for targets in ("@e", "@a", "@e[tag=none]", "Nobody", "@e[type=pig]", "@s"):
        trial(f"damage {targets} 1")
    p.do("effect give Alice instant_health 1 5 true")
    trial(f"damage {it} 100 mob_attack by Alice")
    p.tp(f"damage {it} 1")
    p.tp(f"data get entity {it} Health")
    # The cooldown, which only runs while the world does.
    p.layout("cooldown")
    p.add("it", "iron_golem")
    for command in ("2", "2", "1", "5", "5", "5.5", "0", "3 out_of_world", "9 generic_kill", "3 bypasses_nothing"):
        p.tp(f"damage {it} {command}", "it", keys=HURT)
    p.step(10)
    p.tp(f"damage {it} 2", "it", keys=HURT)
    p.step(9)
    p.tp(f"damage {it} 2", "it", keys=HURT)
    p.step(1)
    p.tp(f"damage {it} 2", "it", keys=HURT)


def damage_kinds(which):
    @watched()
    def record(p):
        """The same few blows on all sorts of things."""
        it = "@e[tag=it,limit=1]"
        for kind, nbt in VICTIMS[which::3]:
            if kind == "enderman":
                # Match the replay's view so even a 32 block escape stays in sight.
                for viewer in p.viewers:
                    viewer.client.send("client_information", string("en_us") + bytes([5, 0, 1, 0, 1, 0, 1, 0]))
                p.see()
            for tail in ("3 generic", "3 mob_attack by Alice", "3 in_fire", "3 arrow by Alice", "3 out_of_world", "3 magic", "3 explosion at 9 -60 4", "100 generic"):
                p.layout(f"{kind} {nbt} {tail}")
                p.add("it", kind, "4 -60 4" if "block_pos" in nbt else "4.5 -60 4.5", ",".join(filter(None, [STILL if kind in LIVING else "NoGravity:1b", nbt])))
                p.tp(f"damage {it} {tail}", "it", keys=("Health", "AbsorptionAmount", "Item", "equipment", "Motion", "fuse"), ticks=1)
                if kind in ("end_crystal", "tnt_minecart", "tnt"):
                    p.do("fill 0 -61 0 15 -61 15 grass_block")
    return record


VICTIMS = (("pig", "Invulnerable:1b"), ("pig", "Health:1f"), ("zombie", 'equipment:{chest:{id:"minecraft:netherite_chestplate"},head:{id:"minecraft:iron_helmet"}}'), ("pig", "AbsorptionAmount:3f"),
           ("pig", 'attributes:[{id:"minecraft:max_absorption",base:10d}],AbsorptionAmount:3f'), ("pig", 'active_effects:[{id:"minecraft:resistance",amplifier:1b,duration:2000}]'),
           ("pig", 'active_effects:[{id:"minecraft:resistance",amplifier:4b,duration:2000}]'), ("pig", 'active_effects:[{id:"minecraft:fire_resistance",duration:2000}]'),
           ("zombie", 'equipment:{mainhand:{id:"minecraft:totem_of_undying"}}'), ("zombie", 'equipment:{chest:{id:"minecraft:diamond_chestplate",components:{"minecraft:enchantments":{"minecraft:protection":4}}}}'),
           ("wither", "Invul:50"), ("wither", ""), ("wither", "Health:100f"), ("ender_dragon", ""), ("armor_stand", ""), ("armor_stand", "Marker:1b"), ("item", 'Item:{id:"minecraft:stone",count:5}'), ("item", 'Item:{id:"minecraft:netherite_ingot"}'),
           ("experience_orb", "Value:5"), ("oak_boat", ""), ("oak_chest_boat", 'Items:[{Slot:0b,id:"minecraft:dirt",count:3}]'), ("minecart", ""), ("tnt_minecart", ""), ("end_crystal", ""), ("item_frame", 'Facing:1b,block_pos:[I;4,-60,4],Item:{id:"minecraft:stone"}'),
           ("item_frame", "Facing:1b,block_pos:[I;4,-60,4]"), ("painting", 'variant:"minecraft:kebab",facing:2b,block_pos:[I;4,-60,4]'), ("tnt", "fuse:80"), ("arrow", ""), ("fireball", ""), ("snowball", ""), ("falling_block", 'BlockState:"minecraft:sand",Time:1'),
           ("interaction", ""), ("marker", ""), ("block_display", ""), ("area_effect_cloud", "Duration:999"), ("evoker_fangs", "Warmup:99"), ("lightning_bolt", ""), ("shulker_bullet", ""), ("wind_charge", ""), ("shulker", ""), ("enderman", ""),
           ("blaze", ""), ("iron_golem", ""), ("bat", ""), ("bat", "BatFlags:1b"), ("wolf", 'equipment:{body:{id:"minecraft:wolf_armor"}}'), ("breeze", ""), ("creaking", ""), ("eye_of_ender", ""), ("leash_knot", "block_pos:[I;4,-60,4]"))


def damage_types(which):
    @watched()
    def record(p):
        """Every type on a pig, a dressed zombie and Bob, and how Bob's death reads."""
        p.do("time set noon")
        dressed = ("diamond_helmet", "diamond_chestplate", "diamond_leggings", "diamond_boots")
        for kind in DAMAGE_TYPES[which::3]:
            p.layout(kind)
            pig = p.add("pig", "pig")
            zombie = p.add("zombie", "zombie", "7.5 -60 4.5", STILL + ',equipment:{head:{id:"minecraft:iron_helmet"},chest:{id:"minecraft:iron_chestplate"}}')
            p.tp(f"damage {pig} 3 {kind}", "pig", keys=("Health", "HurtTime"))
            p.tp(f"damage {zombie} 5 {kind}", "zombie", keys=("Health", "HurtTime", "equipment"))
            p.batch(*(f"item replace entity Bob armor.{slot} with {piece}" for slot, piece in zip(("head", "chest", "legs", "feet"), dressed)))
            # His armour counts from his next tick.
            p.server.idle(0.15)
            p.tp(f"damage Bob 5 {kind}", "Bob", keys=("Health", "HurtTime", "equipment", "foodExhaustionLevel"))
            p.do("clear Bob")
            p.server.idle(0.15)
            for tail in ("", f" by {pig}", f" by {pig} from Alice"):
                p.tp(f"damage Bob 1000 {kind}{tail}", "Bob", keys=("Health",))
                if p.dead():
                    p.respawn()
                p.server.idle(0.15)
    return record




@watched(functions={"p/function/twice.mcfunction": "damage Bob 4\ndamage Bob 4\ndamage Bob 6\ndamage Bob 6\ndamage Bob 2"})
def damage_players(p):
    """Creative, shields, totems, absorption, teams, weapons in messages, and what the dead can still be told."""
    keys = ("Health", "AbsorptionAmount", "HurtTime", "foodExhaustionLevel", "equipment")

    def heal():
        p.do("effect give Bob instant_health 1 5 true")
        p.server.idle(0.15)
        p.see()

    for tail in ("3", "3 out_of_world", "3 generic_kill", "3 mob_attack by Bob", "1000 out_of_world"):
        p.layout(f"creative {tail}")
        p.do("gamemode creative Bob")
        # Drain the mode change before watching the damage command.
        p.see()
        p.tp(f"damage Bob {tail}", "Bob", keys=keys)
        if p.dead():
            p.respawn()
        p.do("gamemode spectator Bob")
        p.see()
        p.tp(f"damage Bob {tail}", "Bob", keys=keys)
        if p.dead():
            p.respawn()
        p.do("gamemode survival Bob")
    p.layout("in one tick")
    heal()
    p.tp("function p:twice", "Bob", keys=keys)
    p.layout("absorption")
    p.do("effect give Bob absorption 100 1 true")
    heal()
    p.tp("damage Bob 5", "Bob", keys=keys)
    p.server.idle(0.15)
    p.tp("damage Bob 5", "Bob", keys=keys)
    for effect in ("resistance 100 1", "resistance 100 4", "fire_resistance 100 0"):
        p.layout(effect)
        p.do(f"effect give Bob {effect} true")
        heal()
        for kind in ("generic", "in_fire", "out_of_world", "starve"):
            p.tp(f"damage Bob 5 {kind}", "Bob", keys=keys)
            p.server.idle(0.15)
    for hand in ("weapon.mainhand", "weapon.offhand"):
        for kind in ("generic", "out_of_world", "generic_kill"):
            p.layout(f"totem {hand} {kind}")
            heal()
            p.do(f"item replace entity Bob {hand} with totem_of_undying")
            p.see()
            p.tp(f"damage Bob 1000 {kind}", "Bob", keys=(*keys, "active_effects"))
            if p.dead():
                p.respawn()
    # Holding a shield up, once with the blow in front and once behind.
    for tail in ("5 mob_attack at 2.5 -60 14", "5 mob_attack at 2.5 -60 1", "5 mob_attack by @e[tag=front,limit=1]", "5 mob_attack by @e[tag=back,limit=1]", "5 arrow by @e[tag=front,limit=1] from Alice",
                 "5 explosion at 2.5 -60 14", "5 magic at 2.5 -60 14", "5 generic", "5 mob_attack", "400 mob_attack at 2.5 -60 14", "2 mob_attack at 2.5 -60 14", "5 sonic_boom at 2.5 -60 14"):
        p.layout(f"shield {tail}")
        p.add("front", "zombie", "2.5 -60 12.5")
        p.add("back", "zombie", "2.5 -60 6.5")
        heal()
        p.do("item replace entity Bob weapon.offhand with shield")
        p.server.idle(0.3)
        p.bob.send("use_item", var(1) + var(900) + struct.pack(">ff", 0, 0))
        p.row("use", "Bob", 1)
        p.server.idle(0.15)
        p.see()
        p.tp(f"damage Bob {tail}", "Bob", keys=(*keys, "Motion"))
        p.do("clear Bob")
        if p.dead():
            p.respawn()


DEADLY = {"p/function/die_twice.mcfunction": "damage Bob 100\ndamage Bob 100\ntellraw @a {\"nbt\":\"Health\",\"entity\":\"Bob\"}\nride Bob mount @e[tag=pig,limit=1]\nattribute Bob max_health base set 50\nrotate Bob 45 45\nswing Bob",
          "p/function/around.mcfunction": "execute as @e[tag=herd] run damage @e[tag=herd,sort=nearest,limit=1] 100\ntellraw @a \"through\""}


@watched()
def deaths(p):
    """Who gets the credit, what a death reads and what the dead can still be told."""
    # What a killer holds and who gets the credit.
    p.do("scoreboard objectives add kills minecraft.custom:minecraft.player_kills")
    p.do("scoreboard objectives add deaths deathCount")
    for tail, held in (("mob_attack by @e[tag=killer,limit=1]", None), ("mob_attack by @e[tag=killer,limit=1]", 'iron_sword[custom_name="Sting"]'), ("player_attack by Alice", None), ("player_attack by Alice", 'iron_sword[custom_name="Sting"]'),
                       ("player_attack by Alice", "iron_sword"), ("arrow by @e[tag=killer,limit=1] from Alice", None), ("arrow by Alice from @e[tag=killer,limit=1]", None), ("player_attack by Bob", None), ("fall by Alice", None), ("cactus by Alice", None),
                       ("lava at 1 2 3", None), ("bad_respawn_point at 1 2 3", None), ("mob_attack at 1 2 3", None)):
        p.layout(f"death {tail} {held}")
        p.add("killer", "zombie", "4.5 -60 9.5", STILL + ',CustomName:"Zed"' + (',equipment:{mainhand:{id:"minecraft:iron_sword",components:{"minecraft:custom_name":"Sting"}}}' if held else ""))
        p.tp(f"item replace entity Alice weapon.mainhand with {held or 'air'}")
        p.server.idle(0.15)
        p.tp(f"damage Bob 1000 {tail}", "Bob", keys=("Health",))
        p.tp("scoreboard players get Alice kills")
        p.tp("scoreboard players get Bob deaths")
        p.respawn()
        p.server.idle(0.15)
    # Dying a second time of what came before.
    p.layout("credit")
    killer = p.add("killer", "zombie", "4.5 -60 9.5", STILL + ',CustomName:"Zed"')
    p.server.idle(0.15)
    p.tp(f"damage Bob 1 mob_attack by {killer}", "Bob", keys=("Health",))
    p.server.idle(0.15)
    p.tp("damage Bob 1000 fall", "Bob", keys=("Health",))
    p.respawn()
    p.server.idle(0.15)
    p.tp("damage Bob 1 player_attack by Alice", "Bob", keys=("Health",))
    p.server.idle(0.15)
    p.tp("damage Bob 1000 lava", "Bob", keys=("Health",))
    for command in ("damage Bob 5", "damage Bob 5 out_of_world", "ride Bob mount @e[tag=killer,limit=1]", "ride @e[tag=killer,limit=1] mount Bob", "ride Bob dismount", "rotate Bob 50 50", "swing Bob", "attribute Bob max_health get",
                    "attribute Bob max_health base set 12", "attribute Bob max_health base reset", "damage @e[tag=killer,limit=1] 1 player_attack by Bob", "rotate @e[tag=killer,limit=1] facing entity Bob eyes", "enchant Bob mending"):
        p.tp(command, "Bob", keys=("Health", "Rotation"))
    p.respawn()


@watched()
def damage_rules(p):
    """Teams, game rules and difficulty."""
    def heal():
        p.do("effect give Bob instant_health 1 5 true")
        p.server.idle(0.15)
        p.see()

    p.layout("teams")
    p.do("team add t")
    p.do("team modify t friendlyFire false")
    p.do("team join t @a")
    p.server.idle(0.15)
    p.tp("damage Bob 2 player_attack by Alice", "Bob", keys=("Health",))
    p.do("team leave @a")
    p.do("gamerule pvp false")
    p.tp("damage Bob 2 player_attack by Alice", "Bob", keys=("Health",))
    p.do("gamerule pvp true")
    p.server.idle(0.15)
    for rule, kind in (("fall_damage", "fall"), ("fire_damage", "in_fire"), ("drowning_damage", "drown"), ("freeze_damage", "freeze")):
        p.do(f"gamerule {rule} false")
        p.tp(f"damage Bob 2 {kind}", "Bob", keys=("Health",))
        p.do(f"gamerule {rule} true")
        p.server.idle(0.15)
    for level in ("peaceful", "easy", "normal", "hard"):
        p.do(f"difficulty {level}")
        for tail in ("4 mob_attack", "4 mob_attack by @e[tag=z,limit=1]", "4 explosion", "4 generic", "3 thorns", "1.5 mob_attack by @e[tag=z,limit=1]"):
            p.layout(f"{level} {tail}")
            p.add("z", "iron_golem", "4.5 -60 9.5")
            heal()
            p.tp(f"damage Bob {tail}", "Bob", keys=("Health",))
    p.do("difficulty easy")


@watched(functions=DEADLY)
def deadly(p):
    """Functions that kill whoever they are about."""
    p.layout("dead in a function")
    p.add("pig", "pig")
    p.server.idle(0.15)
    p.tp("function p:die_twice", "Bob", "pig", keys=("Health", "Rotation"))
    p.do("attribute Bob max_health base reset")
    p.respawn()
    p.layout("a herd")
    for n in range(4):
        p.add(f"herd,h{n}", "pig", f"{4 + n}.5 -60 4.5")
    p.tp("function p:around")
    p.tp("execute if entity @e[tag=herd]")
    p.tp("kill @e[tag=herd]")


# ---- /ride and /rotate ---------------------------------------------------

RIDING = ("Pos", "Rotation", "Motion", "Passengers[].UUID")


def trio(p, name, kinds=("pig", "cow", "sheep")):
    p.layout(name)
    for n, kind, place in zip("abc", kinds, ("4.5 -60 4.5", "7.5 -60 4.5", "4.5 -60 7.5")):
        p.add(n, kind, place, STILL if kind in LIVING else "")


@watched(functions={"p/function/off_and_on.mcfunction": "ride @e[tag=a,limit=1] dismount\nride @e[tag=a,limit=1] mount @e[tag=c,limit=1]\nride @e[tag=c,limit=1] mount @e[tag=b,limit=1]",
                    "p/function/kill_mount.mcfunction": "ride @e[tag=a,limit=1] mount @e[tag=b,limit=1]\nkill @e[tag=b]\nexecute as @e[tag=a] on vehicle run tellraw @a \"still on\"\nride @e[tag=a,limit=1] mount @e[tag=c,limit=1]",
                    "p/function/kill_rider.mcfunction": "ride @e[tag=a,limit=1] mount @e[tag=b,limit=1]\nkill @e[tag=a]\nexecute as @e[tag=b] on passengers run tellraw @a \"still on\"\nride @e[tag=c,limit=1] mount @e[tag=b,limit=1]",
                    "p/function/move_mount.mcfunction": "ride @e[tag=a,limit=1] mount @e[tag=b,limit=1]\ntp @e[tag=b] 9.5 -60 9.5\ntp @e[tag=a] 2.5 -60 2.5"})
def ride(p):
    """Getting on and off, and every way that fails."""
    ready = teleport.ready_nether
    ready(p)
    a, b, c = (p.at(n) for n in "abc")

    keys = RIDING
    for commands in (
            (f"ride {a} mount {b}", f"ride {a} mount {b}", f"ride {a} mount {c}", f"ride {a} dismount", f"ride {a} dismount", f"ride {a} mount {c}"),
            (f"ride {a} mount {a}",), (f"ride {a} mount {b}", f"ride {b} mount {a}", f"ride {b} mount {c}", f"ride {c} mount {a}", f"ride {c} mount {b}", f"ride {b} dismount"),
            (f"ride {a} mount {b}", f"ride {c} mount {b}", f"ride {a} dismount", f"ride {c} dismount"), (f"ride {a} mount Bob", "ride Alice mount Bob", "ride Bob mount Bob", f"ride {a} mount Alice"),
            ("ride @e mount Bob", f"ride {a} mount @e", f"ride @e[tag=none] mount {a}", f"ride {a} mount @e[tag=none]", f"ride {a} mount Nobody", "ride", f"ride {a}", f"ride {a} mount", f"ride {a} leave", "ride @e[tag=none,limit=1] dismount", "ride @s dismount"),
            (f"ride Bob mount {b}", f"ride Alice mount {b}", "ride Bob dismount", f"ride {a} mount {b}", "ride Alice dismount"),
            (f"execute in minecraft:the_nether run tp {b} 4.5 104 4.5", f"ride {a} mount {b}", f"ride {b} mount {a}", f"ride Bob mount {b}", f"execute in minecraft:overworld run tp {b} 7.5 -60 4.5"),
            (f"tp {b} 60.5 -60 4.5", f"ride {a} mount {b}"), (f"ride {a} mount {b}", f"tp {b} 9.5 -60 9.5", f"tp {a} 5.5 -60 5.5", f"kill {b}"), (f"ride Bob mount {b}", f"kill {b}"), (f"ride {a} mount {b}", f"kill {a}"),
            (f"ride {a} mount {b}", f"damage {b} 100"), (f"ride Bob mount {b}", f"damage {b} 100"), (f"ride Bob mount {b}", "gamemode spectator Bob", f"ride Bob mount {c}", "gamemode survival Bob")):
        trio(p, " then ".join(commands))
        for command in commands:
            if command == "gamemode spectator Bob":
                # Alice reads before Bob acknowledges the exit teleport. Drain
                # her packets again while frozen to see what the reply changed.
                p.tp(command, "a", "b", "c", "Bob", keys=keys)
                p.see()
                p.step(1)
                p.state("a", "b", "c", "Bob", keys=keys)
            else:
                p.tp(command, "a", "b", "c", "Bob", keys=keys, ticks=1)
    for name in ("off_and_on", "kill_mount", "kill_rider", "move_mount"):
        trio(p, name)
        p.tp(f"function p:{name}", "a", "b", "c", keys=keys, ticks=1)
        p.step(20)
        p.state("a", "b", "c", keys=keys)


@watched()
def fireball_entry(p):
    """Let the margin grow, then start inside, just short or well clear."""
    for moving in (False, True):
        for height in (-48.35, -48., -47.95, -47.5):
            p.layout(f"{moving} {height}")
            v = p.add("v", "fireball", "4.5 -48 9.5", "NoGravity:1b")
            p.step(5)
            p.add("a", "pig", f"4.5 {height} 9.5", STILL + ',Health:200f,attributes:[{id:"minecraft:max_health",base:200d}]')
            command = f"data merge entity {v} {{Motion:[0d,1.8d,0d]}}" if moving else "execute if entity @e[tag=v]"
            p.tp(command, "a", "v", keys=("Pos", "Health"), ticks=1)


@watched()
def ride_hits(p):
    """Watch the rider and observer through a collision or a removal."""
    for kind, rider in (("fireball", "item_display"), ("fireball", "pig"), ("wither_skull", "pig"),
                        ("arrow", "pig"), ("fireball", "ender_dragon"), ("item", "pig"), ("end_crystal", "pig")):
        p.layout(f"{kind} {rider}")
        p.do("effect give Bob resistance 100 4 true")
        item = 'Item:{id:"minecraft:stone"},NoGravity:1b,PickupDelay:200'
        v = p.add("v", kind, "4.5 -48 9.5", item if kind == "item" else "NoGravity:1b")
        a = p.add("a", rider, "3.5 -55 3.5", STILL + ',Health:200f,attributes:[{id:"minecraft:max_health",base:200d}]')

        def run(command):
            p.tp(command, "a", "v", "Bob", keys=("Pos", "Motion", "Health"), ticks=1)

        run(f"ride {a} mount {v}")
        if rider != "ender_dragon":
            mount = v if kind in ("item", "end_crystal") else a
            run(f"ride Bob mount {mount}")
        if kind == "end_crystal":
            run(f"damage {v} 1 player_attack by Alice")
        elif kind == "item":
            run(f"kill {v}")
        else:
            run(f"data merge entity {v} {{Motion:[0d,1.8d,0d]}}")


def ride_kinds(which):
    @watched()
    def record(p):
        """What can carry and be carried. Lit TNT and lightning can too, but
        they kill the riders before the end."""
        a, b, c = (p.at(n) for n in "abc")
        for vehicle in VEHICLES[which::2]:
            trio(p, f"onto {vehicle}")
            # A falling block that isn't carried off lands here.
            p.do("setblock 4 -60 9 air")
            nbt = {"item": 'Item:{id:"minecraft:stone"}', "falling_block": 'BlockState:"minecraft:sand",Time:1', "item_frame": "Facing:1b,block_pos:[I;4,-60,9]", "painting": 'variant:"minecraft:kebab",facing:2b,block_pos:[I;4,-60,9]',
                   "area_effect_cloud": "Duration:999", "evoker_fangs": "Warmup:99", "leash_knot": "block_pos:[I;4,-60,9]"}.get(vehicle, STILL if vehicle in LIVING else "NoGravity:1b")
            p.add("v", vehicle, "4 -60 9" if "block_pos" in nbt else "4.5 -60 9.5", nbt)
            v = p.at("v")
            for command in (f"ride {a} mount {v}", f"ride {b} mount {v}", f"ride {c} mount {v}", f"ride Bob mount {v}", "ride Bob dismount", f"ride {a} dismount", f"ride {v} mount {b}", f"ride {v} dismount"):
                p.tp(command, "a", "b", "v", "Bob", keys=("Pos", "Rotation", "Passengers[].UUID"), ticks=1)
    return record


VEHICLES = ("minecart", "oak_boat", "oak_raft", "oak_chest_boat", "chest_minecart", "item", "arrow", "armor_stand", "item_frame", "area_effect_cloud", "experience_orb", "marker", "text_display", "interaction", "falling_block", "end_crystal",
            "horse", "camel", "strider", "spider", "ravager", "happy_ghast", "llama", "zombie", "slime", "bat", "squid", "ghast", "wither", "ender_dragon", "shulker", "painting", "fireball", "snowball", "evoker_fangs", "eye_of_ender", "leash_knot")


@watched()
def ride_turns(p):
    """How a rider that was already facing somewhere looks around on it."""
    keys = RIDING
    a, b, c = (p.at(n) for n in "abc")
    for kinds in (("pig", "horse", "sheep"), ("zombie", "chicken", "sheep"), ("skeleton", "oak_boat", "sheep"), ("pig", "minecart", "sheep")):
        trio(p, f"turned {kinds}", kinds)
        for command in (f"rotate {a} 90 20", f"rotate {b} -45 10", f"ride {a} mount {b}", f"rotate {b} 100 0", f"rotate {a} 10 0", "rotate Bob 70 30", f"ride {a} dismount", f"ride Bob mount {b}", f"rotate {b} -30 0", "rotate Bob 120 5", "ride Bob dismount"):
            p.tp(command, "a", "b", "Bob", keys=keys, ticks=1)


@watched()
def ride_facing(p):
    """Which mounts turn an animal or a monster to face their way."""
    a, b = p.at("a"), p.at("b")
    for rider in ("pig", "zombie"):
        for mount in ("horse", "llama", "camel", "pig", "strider", "ravager", "spider", "nautilus", "chicken", "oak_boat", "minecart", "armor_stand"):
            trio(p, f"{rider} on {mount}", (rider, mount, "sheep"))
            for command in (f"rotate {a} 90 20", f"rotate {b} -45 10", f"ride {a} mount {b}", f"rotate {b} 100 0"):
                p.tp(command, "a", "b", keys=("Rotation",), ticks=1)


@watched()
def rotate(p):
    """Turning everything, by angles and towards things."""
    keys = ("Rotation", "Pos")
    p.layout("forms")
    p.add("a", "pig", "4.5 -60 4.5", STILL + ",Rotation:[30f,10f]")
    p.add("b", "cow", "7.5 -58 2.5", STILL + ",Rotation:[-100f,-20f]")
    a, b = p.at("a"), p.at("b")
    for who in (a, "Bob"):
        names = ("a", "Bob")
        for tail in ("0 0", "90 45", "400 100", "-190 -100", "180 90", "-180 -90", "540 0", "~10 ~-5", "~ ~", "~400 ~400", "~", "5", "", "^ ^", "~5 7", "1e3 0", f"{BIG} 0", f"0 {BIG}", f"~{BIG} ~", "0.12345 0.98765", "-0 -0", "359.99999 0",
                     "facing 0 -60 0", "facing 4.5 -50 4.5", "facing 4.5 -60 4.5", "facing 2.5 -60 9.5", "facing ~ ~ ~", "facing ^ ^ ^5", "facing ~1 ~1 ~1", "facing 0 0", "facing", f"facing entity {b}", f"facing entity {b} eyes", f"facing entity {b} feet", f"facing entity {b} nose",
                     "facing entity Alice", "facing entity Alice eyes", "facing entity Bob eyes", f"facing entity {a} eyes", f"facing entity {a} feet", "facing entity @e eyes", "facing entity @e[tag=none] eyes", "facing entity", f"facing {BIG} 0 0", "facing 30000001 0 0",
                     f"facing entity {b} eyes 5"):
            # Vanilla cuts off a player who is turned to infinity.
            if who == "Bob" and BIG in tail and "facing" not in tail:
                continue
            p.tp(f"rotate {who} {tail}".rstrip(), *names, keys=keys)
        for prefix in ("execute anchored eyes", "execute anchored feet", f"execute as {who} at @s anchored eyes", f"execute at {b}", f"execute at {b} anchored eyes", f"execute rotated as {b}", "execute rotated 33 44", "execute positioned 9 -58 9", f"execute as {who}", "execute in minecraft:the_nether"):
            for tail in ("~10 ~10", f"facing entity {b} eyes", f"facing entity {b}", "facing 0 -60 0", "facing ~ ~ ~", "facing ^ ^ ^1"):
                p.tp(f"{prefix} run rotate {who} {tail}", *names, keys=keys)
        p.do(f"rotate {who} 0 0")
    for command in ("rotate @e 0 0", "rotate @e[tag=none] 0 0", "rotate @a 0 0", "rotate Nobody 0 0", "rotate @s 5 5", "rotate", "rotate Alice 5 5"):
        p.tp(command, "a", "Alice", keys=keys)
    # Every kind, with what a watcher is told.
    for name, (kind, nbt) in list(teleport.KINDS.items()):
        p.layout(f"kind {name}")
        hanging = "block_pos" in nbt
        if hanging:
            p.do("setblock 4 -60 3 stone")
        if kind == "shulker":
            # Without support it may teleport in between turns.
            p.do("setblock 4 -60 4 stone")
        p.add("it", kind, "4.5 -59.5 4.5", ",".join(filter(None, [nbt, "" if hanging else "NoGravity:1b,Rotation:[30f,10f],Motion:[0.1d,0d,0d]"])))
        for tail in ("100 -20", "facing 0 -60 0", "~5 ~5"):
            p.tp(f"rotate {p.at('it')} {tail}", "it", keys=(*keys, "Motion", "Facing", "facing"), ticks=1)
        p.do("setblock 4 -60 3 air")
        if kind == "shulker":
            p.do("setblock 4 -60 4 air")


# ---- /enchant and /swing -------------------------------------------------

ENCHANTMENTS = sorted(p.stem for p in (data / "data/minecraft/enchantment").glob("*.json"))


@session()
def enchant(p):
    """Which items take which enchantments, levels and several targets."""
    p.freeze()
    held = ("diamond_sword", "diamond_pickaxe", "bow", "crossbow", "trident", "mace", "fishing_rod", "shears", "shield", "elytra", "diamond_helmet", "diamond_boots", "diamond_chestplate", "diamond_leggings", "book", "enchanted_book", "stick",
            "carved_pumpkin", "carrot_on_a_stick", "iron_spear", "wolf_armor", "iron_horse_armor", "compass", "brush", "flint_and_steel", "player_head", "diamond_hoe")
    for item in held:
        for name in ENCHANTMENTS:
            p.do(f"item replace entity Alice weapon.mainhand with {item}")
            p.command(f"enchant Alice {name}")
        p.command("data get entity Alice SelectedItem")
    sword = 'diamond_sword'
    for line in ("sharpness", "sharpness 1", "sharpness 5", "sharpness 6", "sharpness 0", "sharpness -1", "sharpness 256", "sharpness x", "sharpness 99999999999", "minecraft:sharpness 3", "nope", "p:nope", "Sharpness", "", "mending 1", "mending 2", "sharpness 2 3", "vanishing_curse"):
        p.do(f"item replace entity Alice weapon.mainhand with {sword}")
        p.value(f"enchant Alice {line}".rstrip())
        p.command("data get entity Alice SelectedItem")
    for first, second in (("sharpness 3", "sharpness 3"), ("sharpness 3", "sharpness 1"), ("sharpness 3", "sharpness 5"), ("sharpness 3", "smite 2"), ("sharpness", "knockback 2"), ("mending", "unbreaking 3"), ("fire_aspect", "looting"), ("vanishing_curse", "vanishing_curse")):
        p.do(f"item replace entity Alice weapon.mainhand with {sword}")
        p.value(f"enchant Alice {first}")
        p.value(f"enchant Alice {second}")
        p.command("data get entity Alice SelectedItem")
    for item in ('diamond_sword[enchantments={"minecraft:smite":5}]', 'diamond_sword[enchantments={"minecraft:sharpness":10}]', 'diamond_sword[stored_enchantments={"minecraft:sharpness":2}]', 'enchanted_book[stored_enchantments={"minecraft:sharpness":2}]', "diamond_sword[enchantable={value:1}]",
                 "diamond_sword[!enchantable]", "diamond_sword[!enchantments]", "stick[enchantable={value:5}]", "diamond_sword[custom_name=\"Sting\"]", "air"):
        p.do(f"item replace entity Alice weapon.mainhand with {item}")
        p.value("enchant Alice sharpness 2")
        p.command("data get entity Alice SelectedItem")
    p.do("item replace entity Alice weapon.mainhand with air")
    p.do("item replace entity Alice weapon.offhand with diamond_sword")
    p.value("enchant Alice sharpness")
    p.do("item replace entity Alice armor.feet with diamond_boots")
    p.value("enchant Alice feather_falling")
    p.do("clear Alice")
    p.do("item replace entity Alice weapon.mainhand with diamond_sword 1")
    names = []
    for kind, nbt in (("zombie", 'NoAI:1b,equipment:{mainhand:{id:"minecraft:iron_sword"}}'), ("skeleton", 'NoAI:1b,equipment:{mainhand:{id:"minecraft:bow"}}'), ("pig", "NoAI:1b"), ("item", 'Item:{id:"minecraft:iron_sword"}'), ("armor_stand", 'equipment:{mainhand:{id:"minecraft:iron_sword"}}'),
                      ("zombie", 'NoAI:1b,equipment:{offhand:{id:"minecraft:iron_sword"}}'), ("item_frame", 'Facing:1b,block_pos:[I;2,-60,2],Item:{id:"minecraft:iron_sword"}')):
        p.summon("it", f"minecraft:{kind}", "2 -60 2" if kind == "item_frame" else "2.5 -60 2.5", nbt)
        names.append(p.who())
        for tail in ("sharpness 2", "sharpness 2", "power", "mending"):
            p.value(f"enchant {p.who()} {tail}")
        p.command(f"data get entity {p.who()} equipment")
    for targets in ("@e", "@e[type=!player]", "@e[type=zombie]", "@e[type=pig]", "@e[type=item]", "@a", "@e[tag=none]", "Nobody", "@s", "@e[type=!item,type=!item_frame]"):
        for tail in ("sharpness 1", "unbreaking 2", "unbreaking 2", "nope"):
            p.value(f"enchant {targets} {tail}")
    for who in ("Alice", *names):
        p.command(f"data get entity {who} equipment")


@watched()
def swing(p):
    """Both hands on everything that has one, and what is sent."""
    p.layout("forms")
    p.do("item replace entity Bob weapon.mainhand with diamond_sword")
    animations = ("whack", "stab", "none", "minecraft:whack", "nope", "WHACK", "swing", "0")
    for command in ("swing", "swing Bob", "swing Alice", "swing Bob mainhand", "swing Bob offhand", "swing @a", "swing @a offhand", "swing @s", "swing Nobody", "swing @e[tag=none]", "swing Bob head", "execute as Bob run swing", "execute as Bob run swing @s offhand",
                    *(f"swing Bob {hand} {name}" for hand in ("mainhand", "offhand") for name in animations),
                    *(f"swing Bob mainhand {name} {ticks}" for name in ("whack", "stab", "none") for ticks in ("1", "20", "0", "-1", "1t", "2s", "1d", "0.4s", "1000000", "x", "5 5")), "swing Bob 5", "swing Bob mainhand 5"):
        p.tp(command, ticks=1)
    for kind, nbt in (("zombie", STILL), ("zombie", STILL + ',equipment:{mainhand:{id:"minecraft:iron_spear"}}'), ("pig", STILL), ("armor_stand", ""), ("item", 'Item:{id:"minecraft:stone"}'), ("minecart", ""), ("marker", ""), ("villager", STILL), ("wither", STILL), ("bat", STILL)):
        p.layout(f"{kind} {nbt}")
        it = p.add("it", kind, nbt=nbt)
        for tail in ("", " offhand", " mainhand stab 12"):
            p.tp(f"swing {it}{tail}", ticks=1)
    p.layout("several")
    p.add("it", "zombie")
    p.add("cart", "minecart", "7.5 -60 4.5", "")
    for command in ("swing @e", "swing @e offhand", "swing @e[type=!player]", "swing @e[type=minecart]"):
        p.tp(command, ticks=1)
    p.do("item replace entity Bob weapon.mainhand with iron_spear")
    p.do("effect give Bob haste 100 1")
    p.see()
    p.tp("swing Bob", ticks=1)
    p.do("effect give Bob mining_fatigue 100 1")
    p.see()
    p.tp("swing Bob", ticks=1)


@watched()
def swing_turns(p):
    """How far along a swing has to be before the next one is sent."""
    for ticks, gaps in ((1, 3), (2, 4), (3, 4), (6, 6), (7, 6)):
        for gap in range(gaps):
            p.layout(f"{ticks} ticks, {gap} later")
            it = p.add("it", "zombie", nbt=STILL)
            p.tp(f"swing {it} mainhand whack {ticks}", ticks=gap)
            p.tp(f"swing {it} offhand", ticks=1)


# ---- /compute ------------------------------------------------------------

COMPUTE_PACK = {
    "data/p/context_int_provider/seven.json": "7",
    "data/p/context_int_provider/sum.json": json.dumps({"type": "minecraft:add", "inputs": [1, "p:seven", {"type": "minecraft:constant", "value": 4}]}),
    "data/p/context_float_provider/half.json": "0.5",
    "data/p/context_float_provider/sum.json": json.dumps({"type": "minecraft:add", "inputs": [1.25, "p:half"]}),
}


@session(packs={"numbers": COMPUTE_PACK})
def compute(p):
    """The command itself, in every context, with scales and providers by name."""
    p.freeze()
    p.reset()
    p.do("scoreboard objectives add obj dummy")
    p.do("scoreboard players set Alice obj 12")
    p.do("setblock 1 -60 1 furnace[lit=true]")
    p.summon("pig", "minecraft:pig", "2.5 -60 2.5", "NoAI:1b")
    p.do("scoreboard players set @e[type=pig] obj 5")
    ints = ("5", "-5", "2147483647", "{type:constant,value:7}", '{type:"add",inputs:[1,2,3]}', '{type:score,target:"this",score:"obj"}', '{type:storage,storage:"p:s",path:"n"}', "{type:div,left:1,right:0}", "p:seven", "p:sum", "p:nope", "minecraft:nope", "nope", '"p:seven"',
            "{type:add,inputs:[\"p:seven\",1]}", "{type:nope}", "{}", "[]", "", "minecraft:brewing/fuel", "cooking/fuel")
    floats = ("5", "-0.5", "0.1", "1e10", "3e38", "{type:constant,value:7.25}", '{type:"add",inputs:[1.5,2,3]}', '{type:storage,storage:"p:s",path:"d"}', "{type:div,left:1,right:0}", "p:half", "p:sum", "p:nope", "p:seven", "{type:add,inputs:[\"p:half\",1]}", "")
    contexts = ("default", "entity @s", "entity Alice", "entity @e[type=pig,limit=1]", "entity @e[type=pig]", "entity @e", "entity @e[tag=no]", "entity Nobody", "block 1 -60 1", "block ~ ~ ~", "block 40000000 0 0", "block 1000 0 1000", "block 0 400 0")
    for context in contexts:
        for provider in ints:
            p.value(f"compute {context} integer {provider}".rstrip())
        for provider in floats:
            p.value(f"compute {context} float {provider}".rstrip())
    for scale in ("1", "10", "0", "-1", "0.5", "1000000", "1e3", BIG, "-" + BIG, "NaN", "x", "0.0001"):
        for provider in ("5", "-0.5", "0.1", "{type:constant,value:7.25}", "p:half", "3e38"):
            p.value(f"compute default float {provider} {scale}")
        p.value(f"compute default integer 5 {scale}")
    for line in ("compute", "compute default", "compute default integer", "compute integer 5", "compute block 1 2 integer 5", "compute entity integer 5", "compute default double 5", "execute as @e[type=pig] run compute default integer {type:score,target:\"this\",score:\"obj\"}",
                 "execute as @e[type=pig] run compute entity Alice integer {type:score,target:\"this\",score:\"obj\"}", "execute as @e[type=pig] run compute block ~ ~ ~ integer {type:score,target:\"this\",score:\"obj\"}"):
        p.value(line)
    folder = data / "data/minecraft"
    for kind, word in (("context_int_provider", "integer"), ("context_float_provider", "float")):
        for file in sorted((folder / kind).rglob("*.json")):
            name = "minecraft:" + str(file.relative_to(folder / kind))[:-5]
            for context in ("default", "block 1 -60 1", "entity @s"):
                p.value(f"compute {context} {word} {name}")
    # Conditions and environments, by context.
    tests = ('{type:"entity_properties",entity:"this",predicate:{}}', '{type:"entity_properties",entity:"this",predicate:{"minecraft:entity_type":"minecraft:pig"}}', '{type:"block_state_property",block:"minecraft:furnace"}',
             '{type:"block_state_property",block:"minecraft:furnace",properties:{lit:"true"}}', '{type:"location_check",predicate:{}}', '{type:"location_check",predicate:{block:{blocks:"minecraft:furnace"}}}', '{type:"weather_check",raining:false}', '{type:"weather_check",raining:true}',
             '{type:"killed_by_player"}', '{type:"random_chance",chance:1.0}', '{type:"inverted",term:{type:"random_chance",chance:1.0}}', '{type:"any_of",terms:[]}', '{type:"all_of",terms:[]}', '{type:"value_check",value:5,range:5}', '{type:"value_check",value:5,range:{min:6}}',
             '{type:"time_check",value:{min:0}}', '{type:"entity_scores",entity:"this",scores:{obj:5}}', '{type:"match_tool",predicate:{}}', '{type:"survives_explosion"}', '{type:"damage_source_properties",predicate:{}}', '{type:"environment_attribute_check",attribute:"minecraft:gameplay/can_start_raid",value:true}',
             '{type:"reference",name:"minecraft:tool/can_shear"}')
    for context in ("default", "entity @e[type=pig,limit=1]", "block 1 -60 1"):
        for test in tests:
            p.value(f"compute {context} integer {{type:conditional,condition:{test},on_true:1,on_false:2}}")
        for provider in ('{type:"enchantment_level",amount:3}', '{type:"environment_attribute",attribute:"minecraft:gameplay/sky_light_level"}', '{type:"environment_attribute",attribute:"minecraft:nope"}', '{type:"sum",summands:[1]}'):
            for word in ("integer", "float"):
                p.value(f"compute {context} {word} {provider}")


@session()
def environment(p):
    """Which environment values are numbers, at known times and in each dimension."""
    p.freeze()
    p.do("gamerule spawn_mobs false")
    p.do("time set noon")

    def number(name, ty="float", where="default"):
        p.value(f'compute {where} {ty} {{type:environment_attribute,attribute:"{name}"}}')

    def check(name, value):
        test = f'{{type:environment_attribute_check,attribute:"{name}",value:{value}}}'
        p.value(f"compute default integer {{type:conditional,condition:{test},on_true:1,on_false:2}}")

    for dimension in ("overworld", "the_nether", "the_end"):
        for name, values in {
            "gameplay/bed_rule": ['{can_set_spawn:never,can_sleep:never,destroy_on_use:true,destroy_on_leave:false}',
                                  '{can_set_spawn:always,can_sleep:when_dark,error_message:{translate:"block.minecraft.bed.no_sleep"}}',
                                  '{can_set_spawn:never,can_sleep:never,destroy_on_use:true}'],
            "gameplay/straw_bed_rule": ['{can_set_spawn:never,can_sleep:when_dark,destroy_on_leave:true,error_message:{translate:"block.minecraft.bed.no_sleep"}}',
                                        '{can_set_spawn:never,can_sleep:never,destroy_on_use:true}'],
            "visual/default_dripstone_particle": ['{type:dripping_dripstone_water}', '{type:dripping_dripstone_lava}'],
            "visual/ambient_particles": ["[]", *[
                f"[{{particle:{{type:{kind}}},probability:{chance}f}}]"
                for kind, chance in [("ash", 0.00625), ("warped_spore", 0.01428),
                                     ("white_ash", 0.118093334), ("crimson_spore", 0.025)]
            ]],
            "audio/ambient_sounds": ["{}"],
            "audio/background_music": ["{}", *[
                f'{{default:{{sound:"music.nether.{biome}",min_delay:12000,max_delay:24000,replace_current_music:false}}}}'
                for biome in ("basalt_deltas", "crimson_forest", "warped_forest", "soul_sand_valley")
            ]],
        }.items():
            for value in values:
                test = f'{{type:environment_attribute_check,attribute:"{name}",value:{value}}}'
                p.value(f'execute in minecraft:{dimension} run compute default integer {{type:conditional,condition:{test},on_true:1,on_false:2}}')

    for name in [*registry("environment_attribute"), "minecraft:nope"]:
        number(name)
        number(name, "integer")
        check(name, "true")
    for name, colors in {
        "ambient_light_color": [0x0a0a0a],
        "block_light_tint": [0xffd88c],
        "cloud_color": [0xccffffff, 0xffffffff],
        "fog_color": [0xc0d8ff],
        "night_vision_color": [0x999999],
        "sky_color": [0x78a7ff],
        "sky_light_color": [0xffffff],
        "sunrise_sunset_color": [0x00ffe533],
        "water_fog_color": [0x050533],
    }.items():
        for color in sorted({*colors, 0, 0xffffff}):
            signed = color if color < 2**31 else color - 2**32
            check("visual/" + name, str(signed))
            check("visual/" + name, f'"#{color:06x}"')
    for time in (200, 748, 1701, 5025, 6001, 7170, 9999, 15937, 19135, 23789):
        p.do(f"time set {time}")
        number("visual/sun_angle")
        number("visual/moon_angle")
    for time in (0, 133, 6000, 11867, 12000, 13670, 18000, 21062, 21905, 22330, 23500, 24000, 96000):
        p.do(f"time set {time}")
        for name in ("sky_light_level", "surface_slime_spawn_chance", "turtle_egg_hatch_chance", "cat_waking_up_gift_chance"):
            number("gameplay/" + name)
        for name in ("sky_light_factor", "sun_angle", "moon_angle", "star_brightness"):
            number("visual/" + name)
        for phase in ("full_moon", "waning_gibbous", "new_moon"):
            check("visual/moon_phase", phase)
        for activity in ("idle", "work", "play", "meet", "rest"):
            check("gameplay/villager_activity", activity)
            check("gameplay/baby_villager_activity", activity)
        for name in ("bees_stay_in_hive", "creaking_active", "eyeblossom_open", "monsters_burn"):
            check("gameplay/" + name, "true")
    for context in ("entity Alice", "block 1 -60 1"):
        number("gameplay/sky_light_level", where=context)
    for value in ("false", "5", "1b"):
        check("gameplay/can_start_raid", value)
    for dimension in ("the_nether", "the_end", "overworld"):
        p.do("time set noon")
        for name in registry("environment_attribute"):
            context = f"execute in minecraft:{dimension} run compute default"
            p.value(f'{context} float {{type:environment_attribute,attribute:"{name}"}}')
            test = f'{{type:environment_attribute_check,attribute:"{name}",value:true}}'
            p.value(f'{context} integer {{type:conditional,condition:{test},on_true:1,on_false:2}}')


@session()
def compute_invalid(p):
    """What the command says about numbers that can't be worked out or don't fit."""
    p.freeze()
    low, high = -(1 << 31), (1 << 31) - 1
    pairs = [("sub", low, 1), ("div", 1, 0), ("div", 0, 0), ("div", low, -1), ("mod", 1, 0), ("floor_div", 1, 0), ("floor_div", low, -1), ("floor_mod", 1, 0)]
    ints = [f"{{type:{how},left:{a},right:{b}}}" for how, a, b in pairs] + [f"{{type:pow,base:{a},exponent:{b}}}" for a, b in ((0, 0), (2, 31), (2, -1), (10, 100), (0, -1))]
    ints += [f"{{type:{how},inputs:[{high},{n}]}}" for how in ("add", "mul", "avg") for n in (1, 2)] + [f"{{type:{how},input:{low}}}" for how in ("abs", "negate")]
    ints += [f"{{type:from_float,input:{{type:{how},left:{a},right:{b}}}}}" for how, a, b in (("div", 1, 0), ("div", 0, 0), ("sub", 3e38, 0), ("sub", -3e9, 0))]
    ints += ["{type:add,inputs:[{type:div,left:1,right:0},{type:pow,base:0,exponent:0}]}", "{type:add,inputs:[]}", "{type:max,inputs:[]}", "{type:uniform,min:5,max:1}"]
    floats = [f"{{type:{how},left:{a},right:{b}}}" for how, a, b in (("div", 1, 0), ("div", -1, 0), ("div", 0, 0), ("mod", 1, 0), ("sub", -3e38, 3e38))]
    floats += [f"{{type:pow,base:{a},exponent:{b}}}" for a, b in ((0, 0), (10, 100), (-1, 0.5), (0, -1))]
    floats += ["{type:mul,inputs:[3e38,10]}", "{type:mul,inputs:[-3e38,10]}", "{type:add,inputs:[{type:div,left:0,right:0},1]}", "{type:max,inputs:[]}", "{type:avg,inputs:[]}", "{type:constant,value:-0.0}"]
    for provider in ints:
        p.value(f"compute default integer {provider}")
    for provider in floats:
        p.value(f"compute default float {provider}")
    for value in ("3e38", "-3e38", "0.1", "2.9999999", "1e-10", "16777217", "0.3"):
        for scale in ("", " 1", " 3", " 1000", " 100000000000", " -1"):
            p.value(f"compute default float {{type:constant,value:{value}}}{scale}")


# ---- Comparators beside a block that is placed over itself ---------------

@session()
def same_block(p):
    """`/setblock` with the block that is there and other data."""
    p.freeze()

    def step(ticks):
        p.flush()
        p.do(f"tick step {ticks}")
        p.flush()
        p.idle(0.15 + ticks * 0.02)
        p.row("step", ticks)

    stone = '{id:"minecraft:stone",count:64}'
    for kind, empty, full in (("chest", "{}", f"{{Items:[{{Slot:0b,id:\"minecraft:stone\",count:64}}]}}"), ("furnace", "{}", f"{{Items:[{{Slot:0b,id:\"minecraft:stone\",count:64}}]}}"), ("hopper", "{}", f"{{Items:[{{Slot:0b,id:\"minecraft:stone\",count:64}}]}}"),
                              ("jukebox", "{}", '{RecordItem:{id:"minecraft:music_disc_cat"}}'), ("decorated_pot", "{}", f"{{item:{stone}}}"), ("command_block", "{}", "{SuccessCount:7}"), ("oak_sign", "{}", '{front_text:{messages:["a","b","c","d"]}}')):
        for first, second in ((empty, full), (full, empty), (full, full), (full, ""), (empty, "")):
            for how in ("", " replace", " strict", " keep", " destroy"):
                p.do("fill 1 -60 1 9 -58 9 air")
                # A hopper can otherwise pick up the previous case's drops.
                p.do("kill @e[type=item]")
                p.do(f"setblock 4 -60 4 {kind}{first if first != '{}' else ''}")
                p.do("setblock 5 -60 4 comparator[facing=west]")
                p.do("setblock 4 -60 5 comparator[facing=north]")
                step(4)
                p.value("data get block 5 -60 4 OutputSignal")
                p.value(f"setblock 4 -60 4 {kind}{second}{how}")
                if how == " destroy":
                    # Which of its own drops a new hopper catches is random.
                    p.do("kill @e[type=item]")
                for ticks in (1, 1, 2):
                    step(ticks)
                    p.value("data get block 5 -60 4 OutputSignal")
                    p.value("data get block 4 -60 5 OutputSignal")
                p.command("data get block 4 -60 4")
    for line in (f"fill 4 -60 4 4 -60 4 chest{{Items:[{{Slot:0b,id:\"minecraft:stone\",count:64}}]}}", "clone 8 -60 8 8 -60 8 4 -60 4"):
        p.do("fill 1 -60 1 9 -58 9 air")
        p.do("setblock 4 -60 4 chest")
        p.do(f"setblock 8 -60 8 chest{{Items:[{{Slot:0b,id:\"minecraft:stone\",count:64}}]}}")
        p.do("setblock 5 -60 4 comparator[facing=west]")
        step(4)
        p.value(line)
        for ticks in (1, 1, 2):
            step(ticks)
            p.value("data get block 5 -60 4 OutputSignal")


@session(packs={"numbers": COMPUTE_PACK})
def completions(p):
    p.freeze()
    p.do("tp Alice 0.5 -60 0.5 0 90")
    for line in ("attribute ", "attribute Alice ", "attribute Alice max", "attribute Alice minecraft:max", "attribute Alice max_health ", "attribute Alice max_health b", "attribute Alice max_health base ", "attribute Alice max_health modifier ", "attribute Alice max_health modifier add ", "attribute Alice max_health modifier add a ",
                 "attribute Alice max_health modifier add a 5 ", "attribute Alice max_health modifier remove ", "attribute Alice max_health modifier value ", "attribute Alice max_health modifier value get ", "attribute Alice max_health base set ", "damage ", "damage Alice ", "damage Alice 5 ", "damage Alice 5 out", "damage Alice 5 generic ",
                 "damage Alice 5 generic at ", "damage Alice 5 generic by ", "damage Alice 5 generic by Alice ", "ride ", "ride Alice ", "ride Alice mount ", "rotate ", "rotate Alice ", "rotate Alice f", "rotate Alice facing ", "rotate Alice facing entity ", "rotate Alice facing entity Alice ", "enchant ", "enchant Alice ", "enchant Alice sha",
                 "enchant Alice sharpness ", "swing ", "swing Alice ", "swing Alice mainhand ", "swing Alice mainhand w", "swing Alice mainhand whack ", "compute ", "compute default ", "compute default integer ", "compute default integer p", "compute default float ", "compute block ", "compute entity ", "compute default float 5 "):
        p.complete(line)
    for line in ("max_health modifier add p:a 5 add_value", "max_health modifier add zed 5 add_value"):
        p.do(f"attribute Alice {line}")
    for line in ("attribute Alice max_health modifier remove ", "attribute Alice max_health modifier remove p", "attribute Alice max_health modifier value get ", "attribute Alice luck modifier remove "):
        p.complete(line)


@watched()
def saves(p):
    """Trees and attributes over a stop and a start, through a portal and a log out."""
    p.layout("before")
    a, b, c = (p.add(n, kind, place) for n, kind, place in (("a", "pig", "4.5 -60 4.5"), ("b", "cow", "7.5 -60 4.5"), ("c", "horse", "9.5 -60 9.5")))
    p.tp(f"ride {a} mount {b}", ticks=1)
    p.tp(f"ride Bob mount {c}", ticks=1)
    p.tp(f"attribute {b} max_health base set 77")
    p.tp(f"attribute {b} movement_speed modifier add p:x 0.5 add_value")
    p.tp("attribute Bob max_health base set 33")
    p.rejoin()
    p.step(1)
    p.state("a", "b", "c", "Bob", keys=("Pos", "attributes", "Passengers[].UUID", "Health"))
    p.tp("ride Bob dismount", ticks=1)
    p.server.run("save-all flush")
    folder = p.server.work / "world"
    for file in sorted(folder.rglob("playerdata/*.dat")) + sorted(folder.rglob("players/data/*.dat")):
        p.row("file", file.relative_to(folder), json.dumps(saved(file).get("attributes"), sort_keys=True))


# Towers built link by link, pairs of towers that meet, riders summoned
# aboard, and how many carry a player.
STACKS = (((31, 32, 33, 34, 64), ((16, 16), (16, 17), (1, 32), (32, 1), (31, 1)), (32, 33, 64), 40),
          ((254, 255), ((100, 100),), (100,), 0), ((256, 300), (), (), 0))


def stacks(which, work, binary, out):
    """How tall a stack of riders may be, and what is left of it after a
    restart. Each stack stands in a chunk of its own."""
    towers, meetings, summons, ridden = STACKS[which]
    from data_commands import Data
    built = {}

    def link(p, name, number):
        return f"@e[tag={name}.{number},limit=1]"

    def people(p, name, numbers, at, kind="minecraft:block_display", nbt=""):
        for n in numbers:
            p.do(f"summon {kind} {at} {{Tags:[stack,{name},{name}.{n}]{nbt}}}")

    def climb(p, name, numbers):
        for lower, upper in zip(numbers, numbers[1:]):
            p.command(f"ride {link(p, name, upper)} mount {link(p, name, lower)}")

    def census(p):
        for name in built:
            p.do(f"scoreboard players set {name} aboard 0")
            p.do(f"execute as @e[tag={name}] on vehicle run scoreboard players add {name} aboard 1")
            p.command(f"execute if entity @e[tag={name}]")
            p.command(f"scoreboard players get {name} aboard")
        p.command(f"execute as Alice on vehicle if entity @s[tag=ridden.{ridden}]")

    settings = {"view-distance": 8, "simulation-distance": 8}
    p = Data(work / "server", out, binary, **settings)
    try:
        p.freeze()
        p.do("gamerule max_entity_cramming 0")
        p.do("scoreboard objectives add aboard dummy")
        p.do("forceload add -80 -64 95 79")
        # Nobody summoned into a chunk that is still loading can be found yet.
        corners = " ".join(f"if loaded {x} 0 {z}" for x in range(-80, 96, 16) for z in range(-64, 80, 16))
        for _ in waiting("the forced chunks"):
            if p.run(f"execute {corners} run tellraw @s \"loaded\""):
                break
        spots = ((f"{16 * x + 8}.5 -60 {16 * z + 8}.5") for x in range(-5, 6) for z in (-4, -2, 2, 4))
        for size in towers:
            name = f"tower{size}"
            built[name] = size
            people(p, name, range(1, size + 1), next(spots))
            climb(p, name, range(1, size + 1))
        for size in (32, 33) if ridden else ():
            name = f"stands{size}"
            built[name] = size
            people(p, name, range(1, size + 1), next(spots), "minecraft:armor_stand", ",NoGravity:1b")
            climb(p, name, range(1, size + 1))
        # Two stacks that meet.
        for low, high in meetings:
            name = f"joined{low}and{high}"
            built[name] = low + high
            people(p, name, range(1, low + high + 1), next(spots))
            climb(p, name, range(1, low + 1))
            climb(p, name, range(low + 1, low + high + 1))
            p.command(f"ride {link(p, name, low + 1)} mount {link(p, name, low)}")
        # Riders that are summoned aboard.
        for size in summons:
            name = f"summoned{size}"
            built[name] = size
            nbt = ""
            for n in range(size, 0, -1):
                nbt = f'{{id:"minecraft:block_display",Tags:[stack,{name},{name}.{n}]{f",Passengers:[{nbt}]" if nbt else ""}}}'
            p.command(f"summon minecraft:block_display {next(spots)} {nbt}")
        # A player on top of one.
        if ridden:
            built["ridden"] = ridden
            people(p, "ridden", range(1, ridden + 1), "0.5 -60 0.5")
            climb(p, "ridden", range(1, ridden + 1))
            p.command(f"ride Alice mount {link(p, 'ridden', ridden)}")
        census(p)
        p.do("save-all flush")
        p.idle(3)
        census(p)
    finally:
        p.stop()
    p = Data(work / "server", out, binary, **settings)
    try:
        p.idle(3)
        census(p)
    finally:
        p.stop()


# What happens in one tick to someone with 40 health and a maximum of 10.
# `#` is whoever it happens to.
LOWERED = {
    "waits": (),
    "hurt": ("damage # 2.75 magic",),
    "hurt below it": ("damage # 32 magic",),
    "nought": ("damage # 0 magic",),
    "burnt": ("damage # 2.75 on_fire",),
    "within a cooldown": ("damage # 5 magic", "attribute # max_health base set 8", "damage # 2 magic", "-", "damage # 6 magic"),
    "healed": ("effect give # instant_health 1 0 true",),
    "harmed by healing": ("effect give # instant_damage 1 0 true",),
    "resisted": ("effect give # resistance 100 4 true", "damage # 2.75 generic"),
    "absorbed": ("effect give # absorption 100 4 true", "damage # 2.75 magic"),
    "absorbed in part": ("effect give # absorption 100 0 true", "damage # 6 magic"),
    "less absorption": ("effect give # absorption 100 4 true", "-", "attribute # max_absorption modifier remove effect.absorption", "-", "damage # 2.75 magic"),
    "a base for absorption": ("attribute # max_absorption base set 9", "effect give # absorption 100 4 true", "effect clear # absorption", "-", "damage # 2.75 magic"),
}


def lowered_pack():
    files = {}
    for case, lines in LOWERED.items():
        body, looks = ["attribute # max_health base set 10"], 0
        for line in (*lines, "-"):
            if line == "-":
                looks += 1
                body += [f"data modify storage p:o {key}{looks} set from entity # {name}" for key, name in (("health", "Health"), ("absorption", "AbsorptionAmount"))]
            else:
                body.append(line)
        for who in ("Bob", "it"):
            at = who if who == "Bob" else "@e[tag=it,limit=1]"
            files[f"p/function/{who.lower()}_{case.replace(' ', '_')}.mcfunction"] = "\n".join(body).replace("#", at)
    return files


def lowered(*kinds):
    @watched(functions=lowered_pack())
    def record(p):
        """Health and absorption over a maximum that has just come down."""
        # The sun would hurt a zombie first.
        p.do("time set midnight")
        for kind in kinds:
            for case in LOWERED:
                p.layout(f"{kind or 'player'} {case}")
                who = "Bob"
                if kind:
                    p.add("it", kind)
                    who = p.at("it")
                p.do(f"attribute {who} max_health base set 40")
                p.do(f"attribute {who} max_absorption base reset")
                p.do(f"data merge entity {who} {{Health:40f}}" if kind else "effect give Bob instant_health 1 5 true")
                p.do("data merge storage p:o {health1:0f,absorption1:0f,health2:0f,absorption2:0f,health3:0f,absorption3:0f}")
                p.see()
                p.tp(f"function p:{'it' if kind else 'bob'}_{case.replace(' ', '_')}")
                p.tp("data get storage p:o")
                p.step(1)
                p.state("it" if kind else "Bob", keys=("Health", "AbsorptionAmount"))
    return record


MODES = {"attribute_respawns": attribute_respawns, "attribute_wear": attribute_wear, "fireball_entry": fireball_entry, "ride_hits": ride_hits, "gear_edit": gear_edit, "spawn_traits": spawn_traits, "environment": environment, "absorption": absorption, **{f"attribute_bases{n}": attribute_bases(n) for n in range(3)}, "attributes": attributes, "attribute_ranges": attribute_ranges, "attribute_sent": attribute_sent, "attribute_clients": attribute_clients, "attribute_lives": attribute_lives,
         "damage": damage, **{f"damage_kinds{n}": damage_kinds(n) for n in range(3)}, **{f"damage_types{n}": damage_types(n) for n in range(3)}, "damage_players": damage_players, "deaths": deaths, "damage_rules": damage_rules, "deadly": deadly, "ride": ride, **{f"ride_kinds{n}": ride_kinds(n) for n in range(2)}, "ride_turns": ride_turns, "ride_facing": ride_facing, "rotate": rotate, "enchant": enchant, "compute_invalid": compute_invalid, "swing_turns": swing_turns, "swing": swing,
         "compute_command": compute, "same_block": same_block, "completions": completions, "saves": saves, **{f"lowered{n}": lowered(*kinds) for n, kinds in enumerate(((None, "pig"), ("zombie", "camel"), ("armor_stand",)))}, **{f"stacks{n}": partial(stacks, n) for n in range(3)}}

if __name__ == "__main__":
    work = Path(sys.argv[1]).resolve()
    mode = sys.argv[2]
    work.mkdir(parents=True)
    with (work / f"{mode}.tsv").open("w") as out:
        MODES[mode](work, sys.argv[3] if len(sys.argv) > 3 else None, out)
