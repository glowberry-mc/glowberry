"""Record what data packs do to the registries a client is sent, on offline dedicated servers.

Usage: registries.py <fresh directory> <mode> [server binary]
See MODES at the end for the modes. Set GLOWBERRY_SERVER_JAR to use another
jar. Give a server binary to drive it instead of vanilla.

Rows are those of data_commands.py, reload.py and entity_commands.py, with
these besides: `sent` is a packet of the configuration phase and the file
that holds its body, `case` names a pack and `opened` says whether a server
started with it. Vanilla only reads these registries as it starts, so every
set of packs has a server of its own.
"""
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from data_commands import session  # noqa: E402
from entity_commands import STILL, watched  # noqa: E402
from functions import MAJOR, Probe, pack  # noqa: E402
from locations import FLAT, Server, text  # noqa: E402
from loot import files, item, table  # noqa: E402
from tick_end import Client, version  # noqa: E402

WORD = {"translate": "t.word", "fallback": "Word"}


def linear(base, step):
    return {"type": "minecraft:linear", "base": base, "per_level_above_first": step}


def enchantment(items="#minecraft:enchantable/sharp_weapon", slots=("mainhand",), effects=None, **more):
    entry = {"description": {"text": "Test"}, "supported_items": items, "weight": 10, "max_level": 3,
             "min_cost": {"base": 1, "per_level_above_first": 10}, "max_cost": {"base": 21, "per_level_above_first": 10},
             "anvil_cost": 1, "slots": list(slots)}
    if effects is not None:
        entry["effects"] = effects
    return entry | more


def value(amount, kind="add", requirements=None):
    entry = {"effect": {"type": f"minecraft:{kind}", {"add": "value", "set": "value", "multiply": "factor"}[kind]: amount}}
    if requirements:
        entry["requirements"] = requirements
    return entry


def damage(message, scaling="never", exhaustion=0.1, **more):
    return {"message_id": message, "scaling": scaling, "exhaustion": exhaustion, **more}


def tagged(id, expected=True):
    return {"type": "minecraft:damage_source_properties", "predicate": {"tags": [{"expected": expected, "id": id}]}}


def sounds(kind, *names):
    from tick_end import data
    folder = data / f"data/minecraft/{kind}"
    return json.loads((folder / f"{names[0]}.json").read_text())


def variant(kind, stem, **more):
    """A stock variant with other fields."""
    return sounds(f"{kind}_variant", stem) | more


def where(biomes=None, priority=0):
    entry = {"priority": priority}
    if biomes:
        entry["condition"] = {"type": "minecraft:biome", "biomes": biomes}
    return [entry]


# One new entry or more in every registry a client is sent, but for those that
# are about the world itself.
NEW = files(
    chat_type={"shout": {"chat": {"parameters": ["sender", "content"], "translation_key": "%s shouts %s", "style": {"color": "red"}},
                         "narration": {"parameters": ["sender", "content"], "translation_key": "chat.type.text.narrate"}}},
    trim_pattern={"zigzag": {"asset_id": "t:zigzag", "decal": True, "description": WORD}},
    trim_material={"jade": {"palette_id": "t:trim/jade", "description": WORD | {"color": "#00AA66"},
                            "override_armor_materials": {"minecraft:iron": "t:trim/jade_dark"}}},
    wolf_variant={"zebra": variant("wolf", "ashen", spawn_conditions=where("minecraft:plains", 5))},
    wolf_sound_variant={"loud": sounds("wolf_sound_variant", "big")},
    pig_variant={"zebra": variant("pig", "cold", spawn_conditions=where("#minecraft:is_overworld", 5))},
    pig_sound_variant={"loud": sounds("pig_sound_variant", "big")},
    frog_variant={"zebra": variant("frog", "cold", spawn_conditions=where("minecraft:plains", 5))},
    cat_variant={"zebra": variant("cat", "red", spawn_conditions=[{"priority": 9}])},
    cat_sound_variant={"loud": sounds("cat_sound_variant", "classic")},
    cow_variant={"zebra": variant("cow", "warm", spawn_conditions=[])},
    cow_sound_variant={"loud": sounds("cow_sound_variant", "classic")},
    chicken_variant={"zebra": variant("chicken", "warm", spawn_conditions=where(["minecraft:plains", "minecraft:desert"], 5))},
    chicken_sound_variant={"loud": sounds("chicken_sound_variant", "classic")},
    zombie_nautilus_variant={"zebra": sounds("zombie_nautilus_variant", "temperate") | {"spawn_conditions": where("#minecraft:is_ocean", 5)}},
    painting_variant={"wide": {"asset_id": "t:wide", "width": 5, "height": 1, "title": WORD, "author": WORD},
                      "bare": {"asset_id": "t:bare", "width": 2, "height": 3}},
    damage_type={"zap": damage("t.zap", exhaustion=0.5, effects="freezing"),
                 "always": damage("t.always", "always", 0),
                 "mobs": damage("t.mobs", "when_caused_by_living_non_player", 3),
                 "burn": damage("t.burn", effects="burning"),
                 "pierce": damage("t.pierce", effects="poking"),
                 "drop": damage("t.drop", death_message_type="fall_variants"),
                 "joke": damage("t.joke", death_message_type="intentional_game_design"),
                 "deep/er": damage("arrow", effects="hurt", death_message_type="default")},
    banner_pattern={"spiral": {"asset_id": "t:spiral", "translation_key": "t.spiral"}},
    enchantment={
        "keen": enchantment(effects={"minecraft:damage": [value(linear(3.0, 2.0))]}, exclusive_set="#minecraft:exclusive_set/damage"),
        "shell": enchantment("#minecraft:enchantable/armor", ("armor",), {"minecraft:damage_protection": [
            value(linear(4.0, 4.0), requirements=tagged("#minecraft:is_fire"))]}, max_level=5, weight=1),
        "ward": enchantment("#minecraft:enchantable/armor", ("armor",), {"minecraft:damage_protection": [
            value(20, requirements=tagged("#t:odd"))]}),
        "stout": enchantment("#minecraft:enchantable/chest_armor", ("chest",), {"minecraft:attributes": [
            {"id": "t:stout", "attribute": "minecraft:max_health", "operation": "add_value", "amount": linear(4.0, 4.0)}]}),
        "plain": enchantment(["minecraft:stick", "minecraft:book"], ("any",), max_level=255, anvil_cost=100, weight=1024),
        "hot": enchantment(effects={"minecraft:post_attack": [{"enchanted": "attacker", "affected": "victim", "effect": {
            "type": "minecraft:ignite", "duration": linear(2.0, 2.0)}}]}, primary_items="minecraft:diamond_sword"),
    },
    jukebox_song={"tune": {"sound_event": "minecraft:music_disc.cat", "description": WORD, "length_in_seconds": 2.5, "comparator_output": 7},
                  "own": {"sound_event": {"sound_id": "t:own", "range": 20.0}, "description": WORD, "length_in_seconds": 1, "comparator_output": 0}},
    instrument={"kazoo": {"sound_event": "minecraft:block.note_block.bit", "use_duration": 1.5, "range": 30.0, "description": WORD},
                "own": {"sound_event": {"sound_id": "t:horn"}, "use_duration": 2, "range": 64, "description": WORD}},
    dialog={"hello": {"type": "minecraft:notice", "title": "Hello", "body": {"type": "minecraft:plain_message", "contents": "There"}}},
    decorated_pot_pattern={"swirl": {"asset_id": "t:swirl"}},
    block_sound_set={"squish": sounds("block_sound_set", "amethyst_block")},
    test_environment={"calm": {"type": "minecraft:all_of", "definitions": []}},
    test_instance={"pass": sounds("test_instance", "always_pass")},
    sulfur_cube_archetype={"odd": sounds("sulfur_cube_archetype", "bouncy") | {"items": ["minecraft:beacon"]}},
    dispense_behavior={"toss": sounds("dispense_behavior", "armor_stand")},
    block_transformer={"none": sounds("block_transformer", "shovel")},
    world_clock={"odd": {}},
    timeline={"odd": {"clock": "t:odd", "period_ticks": 100, "time_markers": {"t:tock": {"ticks": 50, "show_in_commands": True}}}},
)

# The same names again, one of them vanilla's own.
CHANGED = files(
    damage_type={"minecraft:cactus": damage("t.prickle", "always", 0.7, effects="thorns"), "minecraft:arrow": damage("t.shot"),
                 "zap": damage("t.zapped"), "second": damage("t.second")},
    enchantment={"minecraft:sharpness": enchantment(effects={"minecraft:damage": [value(10)]}, max_level=2),
                 "keen": enchantment("minecraft:stick", max_level=1), "a_first": enchantment()},
    painting_variant={"minecraft:kebab": {"asset_id": "t:kebab", "width": 3, "height": 2}, "a:first": {"asset_id": "a:x", "width": 1, "height": 1}},
    jukebox_song={"minecraft:cat": {"sound_event": "minecraft:music_disc.blocks", "description": WORD, "length_in_seconds": 1, "comparator_output": 14}},
    instrument={"minecraft:ponder_goat_horn": {"sound_event": "minecraft:block.bell.use", "use_duration": 1, "range": 9, "description": WORD}},
    pig_variant={"minecraft:temperate": variant("pig", "warm", spawn_conditions=[])},
    chat_type={"minecraft:chat": {"chat": {"parameters": ["content", "sender"], "translation_key": "%s says %s"},
                                  "narration": {"parameters": [], "translation_key": "x"}}},
)

TAGS = {f"data/{path}.json": json.dumps({"values": values}) for path, values in {
    "minecraft/tags/damage_type/is_fire": ["t:burn"],
    "minecraft/tags/damage_type/bypasses_armor": ["t:pierce"],
    "minecraft/tags/damage_type/bypasses_cooldown": ["t:pierce"],
    "minecraft/tags/damage_type/is_fall": ["t:drop"],
    "minecraft/tags/damage_type/no_knockback": ["t:zap", {"id": "t:none", "required": False}],
    "t/tags/damage_type/odd": ["t:zap", "minecraft:cactus", "#minecraft:is_drowning"],
    "minecraft/tags/enchantment/in_enchanting_table": ["t:keen", "t:shell", "t:plain", "t:hot"],
    "minecraft/tags/enchantment/on_random_loot": ["t:keen"],
    "minecraft/tags/enchantment/tradeable": ["t:keen"],
    "minecraft/tags/enchantment/exclusive_set/damage": ["t:keen"],
    "minecraft/tags/enchantment/curse": ["t:plain"],
    "minecraft/tags/painting_variant/placeable": ["t:wide", "t:bare"],
    "minecraft/tags/instrument/goat_horns": ["t:kazoo"],
    "minecraft/tags/banner_pattern/no_item_required": ["t:spiral"],
    "t/tags/banner_pattern/item": ["t:spiral"],
    "minecraft/tags/dialog/pause_screen_additions": ["t:hello"],
    "t/tags/jukebox_song/none": ["t:tune"],
}.items()}

ODD = {"data/t/tags/damage_type/odd.json": TAGS["data/t/tags/damage_type/odd.json"]}
FILTER = {"meta": {"pack": {"description": "filter", "min_format": MAJOR, "max_format": MAJOR}, "filter": {"block": [
    {"namespace": "t", "path": "^(damage_type/(zap|always)|enchantment/hot|jukebox_song/own)\\.json$"}]}}}
BARE = {path: body for path, body in NEW.items()
        if not re.search(r"/(timeline|world_clock|test_\w+|sulfur_cube_archetype|dispense_behavior|block_transformer|block_sound_set)/", path)}


def hiding(namespace, path):
    return {"meta": {"pack": {"description": "filter", "min_format": MAJOR, "max_format": MAJOR},
                     "filter": {"block": [{"namespace": namespace, "path": path}]}}}


# ---- What a client is sent ----------------------------------------------

WIRE = {
    "stock": {},
    "one": {"a": NEW | TAGS | {"data/minecraft/tags/timeline/universal.json": '{"values":["t:odd"]}'}},
    "two": {"a": BARE | TAGS, "b": CHANGED},
    "two_reversed": {"b": CHANGED, "c": BARE | TAGS},
    "filtered": {"a": BARE | {"data/t/tags/damage_type/odd.json": '{"values":["t:burn"]}'}, "b": FILTER},
    "filtered_member": {"a": BARE | ODD, "b": FILTER | {"data/t/tags/damage_type/left.json": json.dumps({"values": ["t:burn"]})}},
    "filtered_back": {"a": BARE | ODD, "b": FILTER | files(damage_type={"zap": damage("t.back")})},
    "hides_painting": {"a": hiding("minecraft", "^painting_variant/kebab\\.json$")},
    "hides_enchantment": {"a": hiding("minecraft", "^enchantment/smite\\.json$")},
    "hides_damage": {"a": hiding("minecraft", "^damage_type/cactus\\.json$")},
    "hides_song": {"a": hiding("minecraft", "^jukebox_song/cat\\.json$")},
}


class Joiner(Client):
    """Answers with the packs it is told to and keeps the configuration."""

    def __init__(self, port, keep, core):
        self.keep, self.core, self.offered = keep, core, b"\0"
        super().__init__(port, "Alice")

    def _read_packet(self, auto_accept_tp=True):
        phase = self.phase
        name, body = super()._read_packet(auto_accept_tp)
        if phase == "configuration":
            if name == "select_known_packs":
                self.offered = body
            self.keep(name, body)
        return name, body

    def send(self, name, body=b""):
        super().send(name, self.offered if name == "select_known_packs" and self.core else body)


class Opened(Server):
    """A server with packs, which may not start."""

    def __init__(self, work, out, binary, packs, **properties):
        for name, body in packs.items():
            body = dict(body)
            meta = body.pop("meta", None)
            pack(work / "world/datapacks", name, body, meta)
        super().__init__(work, out, binary, **FLAT, **properties)

    def vanilla(self):
        return super().vanilla() if os.getenv("GLOWBERRY_SERVER_JAR") else Probe.vanilla(self)

    def opened(self):
        try:
            self.ready()
            return True
        except RuntimeError:
            return False

    def said(self):
        """Writes down what the log complains of, without times, thread names,
        stack frames or the trouble a server without a network has."""
        log = (self.work / "console.log").read_bytes()[self.began:].decode(errors="replace")
        for line in log.splitlines():
            line = re.sub(r"^\[[\d:]+\] \[[^\]]*/(\w+)\]: ", r"\1 ", line)
            if not re.match(r"\s*(at |\.\.\.)|INFO|WARNING:|WARN (Can't keep up|Services|Failed to connect|Did not find udev|\*\*\*\*|The server|While|To change)"
                            r"|.*(authlib|UnknownHost)|ERROR No key layers in MapLike\[\{\}\]|Unpacking|$", line):
                self.row("log", line[:4000])


def side_by_side(work, out, cases, attempt):
    """Runs `attempt(name, rows)` for each case, a few servers at once, and
    keeps the rows in the order of the cases."""
    def run(name):
        with (work / f"{name}.rows").open("w") as rows:
            rows.write(f"case\t{name}\n")
            attempt(name, rows)
        print("==", name, flush=True)
    cases = [name for name in cases if re.search(os.getenv("PROBE_ONLY", ""), name)]
    with ThreadPoolExecutor(int(os.getenv("PROBE_SERVERS", "3"))) as pool:
        list(pool.map(run, cases))
    for name in cases:
        out.write((work / f"{name}.rows").read_text())
        (work / f"{name}.rows").unlink()


def keep_packs(folder, packs):
    """The replay opens a world with the same packs."""
    folder.mkdir(parents=True)
    for name, body in packs.items():
        body = dict(body)
        pack(folder, name, body, body.pop("meta", None))


def wire(work, binary, out):
    """The whole configuration, for a client with vanilla's pack and one without."""
    blobs = work / "blobs"
    blobs.mkdir()

    def attempt(case, rows):
        keep_packs(work / "packs" / case, WIRE[case])
        server = Opened(work / case, rows, binary, WIRE[case])
        opened = server.opened()
        server.row("opened", opened)
        for core in (False, True) if opened else ():
            server.row("client", "core" if core else "none")

            def keep(name, body):
                digest = hashlib.sha256(body).hexdigest()[:16]
                (blobs / digest).write_bytes(body)
                server.row("sent", name, digest, len(body))
            client = Joiner(server.port, keep, core)
            client.close()
            time.sleep(0.3)
        server.said()
        server.process.kill() if opened else None
        server.process.wait()
    side_by_side(work, out, WIRE, attempt)


# ---- Files with a mistake ------------------------------------------------

def one(kind, body, **more):
    return files(**{kind: {"x": body}}, **more)


def without(body, *keys):
    return {key: value for key, value in body.items() if key not in keys}


SONG = {"sound_event": "minecraft:music_disc.cat", "description": "x", "length_in_seconds": 2.5, "comparator_output": 7}
HORN = {"sound_event": "minecraft:block.bell.use", "use_duration": 1.5, "range": 30.0, "description": "x"}
ART = {"asset_id": "t:x", "width": 1, "height": 1}
CHAT = {"chat": {"parameters": ["sender"], "translation_key": "x"}, "narration": {"parameters": [], "translation_key": "x"}}
PIG = variant("pig", "cold")
WOLF = variant("wolf", "ashen")
VOICE = sounds("pig_sound_variant", "big")


def effects(**components):
    return one("enchantment", enchantment(effects={f"minecraft:{name}": body for name, body in components.items()}))


def strike(effect, **more):
    return effects(post_attack=[{"enchanted": "attacker", "affected": "victim", "effect": effect, **more}])


BROKEN = {
    "good": one("damage_type", damage("x")),
    "empty_drops_missing": effects(equipment_drops=[{"effect": {"type": "minecraft:all_of", "effects": []}}]),
    "empty_drops_invalid": effects(equipment_drops=[{"enchanted": "invalid", "effect": {"type": "minecraft:all_of", "effects": []}}]),
    "damage_json": one("damage_type", "{"),
    "damage_blank": one("damage_type", ""),
    "damage_list": one("damage_type", []),
    "damage_empty": one("damage_type", {}),
    "damage_comment": one("damage_type", '{/* c */ "message_id":"x","scaling":"never","exhaustion":0}'),
    "damage_trailing": one("damage_type", '{"message_id":"x","scaling":"never","exhaustion":0} x'),
    "damage_extra": one("damage_type", damage("x", more=1)),
    "damage_scaling": one("damage_type", damage("x", "sometimes")),
    "damage_message": one("damage_type", damage(5)),
    "damage_exhaustion": one("damage_type", damage("x", exhaustion="1")),
    "damage_exhaustion_minus": one("damage_type", damage("x", exhaustion=-1)),
    "damage_exhaustion_big": one("damage_type", damage("x", exhaustion=1e300)),
    "damage_effects": one("damage_type", damage("x", effects="itching")),
    "damage_death": one("damage_type", damage("x", death_message_type="odd")),
    "damage_name": {"data/t/damage_type/Bad Name.json": json.dumps(damage("x"))},
    "damage_two": files(damage_type={"x": {}, "y": damage("x", "odd")}),
    "damage_replaced_broken": files(damage_type={"minecraft:cactus": {}}),
    "damage_tag_missing": one("damage_type", damage("x")) | {"data/minecraft/tags/damage_type/is_fire.json": '{"values":["t:none"]}'},
    "two_registries": one("damage_type", {}, painting_variant={"x": {}}),
    "painting_wide": one("painting_variant", ART | {"width": 17}),
    "painting_flat": one("painting_variant", ART | {"height": 0}),
    "painting_fraction": one("painting_variant", ART | {"width": 1.5}),
    "painting_asset": one("painting_variant", ART | {"asset_id": "Bad Id"}),
    "painting_missing": one("painting_variant", without(ART, "asset_id")),
    "painting_title": one("painting_variant", ART | {"title": 5}),
    "painting_title_type": one("painting_variant", ART | {"title": {"nope": 1}}),
    "painting_title_selector": one("painting_variant", ART | {"title": {"selector": "@s"}}),
    "song_signal": one("jukebox_song", SONG | {"comparator_output": 16}),
    "song_signal_minus": one("jukebox_song", SONG | {"comparator_output": -1}),
    "song_length": one("jukebox_song", SONG | {"length_in_seconds": 0}),
    "song_length_minus": one("jukebox_song", SONG | {"length_in_seconds": -1}),
    "song_length_big": one("jukebox_song", SONG | {"length_in_seconds": 1e30}),
    "song_sound": one("jukebox_song", SONG | {"sound_event": "t:none"}),
    "song_sound_inline": one("jukebox_song", SONG | {"sound_event": {"sound_id": "t:none"}}),
    "song_sound_bad": one("jukebox_song", SONG | {"sound_event": {"sound_id": "Bad Id"}}),
    "song_description": one("jukebox_song", without(SONG, "description")),
    "horn_duration": one("instrument", HORN | {"use_duration": 0}),
    "horn_range": one("instrument", HORN | {"range": 0}),
    "horn_range_minus": one("instrument", HORN | {"range": -1}),
    "horn_big": one("instrument", HORN | {"range": 1e30, "use_duration": 1e30}),
    "horn_sound": one("instrument", HORN | {"sound_event": "t:none"}),
    "chat_parameter": one("chat_type", CHAT | {"chat": {"parameters": ["who"], "translation_key": "x"}}),
    "chat_narration": one("chat_type", without(CHAT, "narration")),
    "chat_style": one("chat_type", CHAT | {"chat": {"parameters": [], "translation_key": "x", "style": {"color": "nope"}}}),
    "chat_style_extra": one("chat_type", CHAT | {"chat": {"parameters": [], "translation_key": "x", "style": {"nope": 1}}}),
    "chat_replaced_broken": files(chat_type={"minecraft:chat": {}}),
    "trim_asset": one("trim_pattern", {"asset_id": "Bad Id", "description": "x"}),
    "trim_plain": one("trim_pattern", {"asset_id": "t:x", "description": "x"}),
    "trim_decal": one("trim_pattern", {"asset_id": "t:x", "description": "x", "decal": 1}),
    "material_palette": one("trim_material", {"description": "x"}),
    "material_overrides": one("trim_material", {"palette_id": "t:x", "description": "x", "override_armor_materials": {"Bad Id": "x"}}),
    "pattern_key": one("banner_pattern", {"asset_id": "t:x"}),
    "pot_empty": one("decorated_pot_pattern", {}),
    "dialog_type": one("dialog", {"type": "minecraft:nope", "title": "x"}),
    "dialog_title": one("dialog", {"type": "minecraft:notice"}),
    "dialog_reference": one("dialog", {"type": "minecraft:dialog_list", "title": "x", "dialogs": ["t:none"]}),
    "dialog_tag": one("dialog", {"type": "minecraft:dialog_list", "title": "x", "dialogs": "#t:none"}),
    "dialog_item": one("dialog", {"type": "minecraft:notice", "title": "x", "body": {"type": "minecraft:item", "item": {"id": "minecraft:nope"}}}),
    "pig_model": one("pig_variant", PIG | {"model": "odd"}),
    "pig_conditions": one("pig_variant", without(PIG, "spawn_conditions")),
    "pig_baby": one("pig_variant", without(PIG, "baby_asset_id")),
    "pig_biome": one("pig_variant", PIG | {"spawn_conditions": where("minecraft:nope")}),
    "pig_biome_tag": one("pig_variant", PIG | {"spawn_conditions": where("#minecraft:nope")}),
    "pig_structure": one("pig_variant", PIG | {"spawn_conditions": [{"priority": 1, "condition": {"type": "minecraft:structure", "structures": "minecraft:nope"}}]}),
    "pig_structure_good": one("pig_variant", PIG | {"spawn_conditions": [{"priority": 1, "condition": {"type": "minecraft:structure", "structures": "minecraft:igloo"}}]}),
    "pig_moon": one("pig_variant", PIG | {"spawn_conditions": [{"priority": 1, "condition": {"type": "minecraft:moon_brightness", "range": {"min": 0.5}}}]}),
    "pig_condition": one("pig_variant", PIG | {"spawn_conditions": [{"priority": 1, "condition": {"type": "minecraft:nope"}}]}),
    "pig_priority": one("pig_variant", PIG | {"spawn_conditions": [{}]}),
    "wolf_assets": one("wolf_variant", without(WOLF, "assets")),
    "voice_missing": one("pig_sound_variant", without(VOICE, "baby_sounds")),
    "voice_sound": one("pig_sound_variant", VOICE | {"adult_sounds": VOICE["adult_sounds"] | {"ambient_sound": "t:none"}}),
    "voice_inline": one("pig_sound_variant", VOICE | {"adult_sounds": VOICE["adult_sounds"] | {"ambient_sound": {"sound_id": "t:oink"}}}),
    "sound_set": one("block_sound_set", {}),
    "level_none": one("enchantment", enchantment(max_level=0)),
    "level_big": one("enchantment", enchantment(max_level=256)),
    "level_missing": one("enchantment", without(enchantment(), "max_level")),
    "weight_none": one("enchantment", enchantment(weight=0)),
    "weight_big": one("enchantment", enchantment(weight=1025)),
    "anvil_minus": one("enchantment", enchantment(anvil_cost=-1)),
    "anvil_big": one("enchantment", enchantment(anvil_cost=2000000000)),
    "cost_missing": one("enchantment", without(enchantment(), "min_cost")),
    "cost_minus": one("enchantment", enchantment(min_cost={"base": -5, "per_level_above_first": -2000000000})),
    "slot_unknown": one("enchantment", enchantment(slots=["tail"])),
    "slot_none": one("enchantment", enchantment(slots=[])),
    "slot_missing": one("enchantment", without(enchantment(), "slots")),
    "items_missing": one("enchantment", enchantment("minecraft:nope")),
    "items_tag": one("enchantment", enchantment("#minecraft:nope")),
    "items_none": one("enchantment", enchantment([])),
    "items_absent": one("enchantment", without(enchantment(), "supported_items")),
    "primary_tag": one("enchantment", enchantment(primary_items="#t:none")),
    "exclusive_missing": one("enchantment", enchantment(exclusive_set="t:none")),
    "exclusive_self": one("enchantment", enchantment(exclusive_set="t:x")),
    "exclusive_later": files(enchantment={"x": enchantment(exclusive_set=["t:y"]), "y": enchantment()}),
    "exclusive_tag": one("enchantment", enchantment(exclusive_set="#t:none")),
    "description": one("enchantment", without(enchantment(), "description")),
    "effects_unknown": effects(nope=[]),
    "effects_empty": effects(damage=[]),
    "effects_list": one("enchantment", enchantment(effects=[])),
    "effect_kind": effects(damage=[{"effect": {"type": "minecraft:nope"}}]),
    "effect_value": effects(damage=[{"effect": {"type": "minecraft:add"}}]),
    "effect_level": effects(damage=[value({"type": "minecraft:nope"})]),
    "effect_lookup": effects(damage=[value({"type": "minecraft:lookup", "values": [1, 2], "fallback": 3})]),
    "effect_clamp": effects(damage=[value({"type": "minecraft:clamped", "value": 1, "min": 5, "max": 1})]),
    "effect_exponent": effects(damage=[value({"type": "minecraft:exponent", "base": 2, "power": 2})]),
    "effect_condition": effects(damage=[value(1, requirements={"type": "minecraft:nope"})]),
    "effect_condition_context": effects(damage=[value(1, requirements={"type": "minecraft:match_tool", "predicate": {}})]),
    "effect_condition_name": effects(damage=[value(1, requirements="t:none")]),
    "effect_attribute": effects(attributes=[{"id": "t:x", "attribute": "minecraft:nope", "operation": "add_value", "amount": 1}]),
    "effect_attribute_id": effects(attributes=[{"attribute": "minecraft:armor", "operation": "add_value", "amount": 1}]),
    "effect_damage_type": strike({"type": "minecraft:damage_entity", "damage_type": "t:none", "min_damage": 1, "max_damage": 1}),
    "effect_function": strike({"type": "minecraft:run_function", "function": "t:none"}),
    "effect_mob_effect": strike({"type": "minecraft:apply_mob_effect", "to_apply": "minecraft:nope", "min_duration": 1, "max_duration": 1, "min_amplifier": 0, "max_amplifier": 0}),
    "effect_summon": strike({"type": "minecraft:summon_entity", "entity": "minecraft:pig"}),
    "effect_target": effects(post_attack=[{"enchanted": "nobody", "affected": "victim", "effect": {"type": "minecraft:ignite", "duration": 1}}]),
    "effect_tick": effects(tick=[{"effect": {"type": "minecraft:ignite", "duration": 1}}]),
    "enchantment_replaced_broken": files(enchantment={"minecraft:sharpness": {}}),
    "timeline_clock": one("timeline", {"clock": "t:none"}),
    "table_enchantment": one("enchantment", enchantment(), loot_table={"x": table(item("stick", modifier={
        "type": "minecraft:set_enchantments", "enchantments": {"t:none": 1}}))}),
    "effect_condition_type": effects(damage_protection=[value(1, requirements=tagged("minecraft:cactus"))]),
    "effect_condition_no_type": effects(damage_protection=[value(1, requirements=tagged("t:none"))]),
    "effect_condition_no_tag": effects(damage_protection=[value(1, requirements=tagged("#t:none"))]),
}


def deep(depth):
    leaf = tagged("#minecraft:is_fire")
    for _ in range(depth):
        leaf = {"type": "minecraft:inverted", "term": leaf}
    return effects(damage=[value(1, requirements=leaf)])


def ask(kind="notice", **more):
    return one("dialog", {"type": f"minecraft:{kind}", "title": "x"} | more)


def press(kind="run_command", width=None, **more):
    """A button."""
    return {"label": "Go", "action": {"type": f"minecraft:{kind}", **more}} | ({"width": width} if width is not None else {})


def field(kind, **more):
    return {"type": f"minecraft:{kind}", "key": "name", "label": "Name"} | more


SAY = press(command="say x")
BROKEN |= {
    "dialog_full": ask(external_title={"text": "y"}, can_close_with_escape=False, pause=False, after_action="none", action=SAY | {"tooltip": "t"}, body=[
        {"type": "minecraft:plain_message", "contents": ["a", {"text": "b"}], "width": 10},
        {"type": "minecraft:item", "item": {"id": "minecraft:stick", "count": 3}, "description": "d", "show_decorations": False, "show_tooltip": False, "width": 20, "height": 20}]),
    "dialog_inputs": ask("multi_action", columns=3, exit_action=press("suggest_command", command="x"), actions=[
        press("dynamic/run_command", template="say $(name)"), press("dynamic/custom", id="t:x", additions={"a": 1}), press("custom", id="t:x"),
        press("open_url", url="https://example.com"), press("copy_to_clipboard", value="x"), press("show_dialog", dialog="minecraft:quick_actions")], inputs=[
        field("text", width=50, label_visible=False, initial="a", max_length=5, multiline={"max_lines": 2, "height": 20}),
        field("boolean", initial=True, on_true="1", on_false="0"),
        field("single_option", options=["a", {"id": "b", "display": "B", "initial": True}]),
        field("number_range", start=0, end=5, step=0.5, initial=2, label_format="%s: %s")]),
    "dialog_confirm": ask("confirmation", yes=SAY, no={"label": "No"}),
    "dialog_links": ask("server_links", columns=1, button_width=100),
    "dialog_list": ask("dialog_list", dialogs=["minecraft:quick_actions"]),
    "dialog_pause": ask(after_action="none"),
    "dialog_after": ask(after_action="odd"),
    "dialog_no_actions": ask("multi_action", actions=[]),
    "dialog_one_button": ask("confirmation", yes=SAY),
    "dialog_key": ask(inputs=[field("text", key="bad key")]),
    "dialog_no_key": ask(inputs=[{"type": "minecraft:text", "label": "x"}]),
    "dialog_width": ask(action=SAY | {"width": 0}),
    "dialog_width_big": ask(action=SAY | {"width": 1025}),
    "dialog_columns": ask("server_links", columns=0),
    "dialog_range": ask(inputs=[field("number_range", start=1, end=1)]),
    "dialog_range_step": ask(inputs=[field("number_range", start=0, end=1, step=0)]),
    "dialog_range_initial": ask(inputs=[field("number_range", start=0, end=1, initial=2)]),
    "dialog_template": ask(action=press("dynamic/run_command", template="say $(")),
    "dialog_template_plain": ask(action=press("dynamic/run_command", template="say x")),
    "dialog_action": ask(action=press("nope")),
    "dialog_page": ask(action=press("change_page", page=1)),
    "dialog_url": ask(action=press("open_url", url="file:///x")),
    "dialog_options": ask(inputs=[field("single_option", options=[])]),
    "dialog_options_two": ask(inputs=[field("single_option", options=[{"id": "a", "initial": True}, {"id": "b", "initial": True}])]),
    "dialog_text_long": ask(inputs=[field("text", initial="abc", max_length=2)]),
    "dialog_input": ask(inputs=[field("nope")]),
    "dialog_body": ask(body={"type": "minecraft:nope"}),
    "dialog_item_size": ask(body={"type": "minecraft:item", "item": {"id": "minecraft:stick"}, "width": 257}),
}
BROKEN["nested_deep"] = deep(100)
BROKEN["nested_deeper"] = deep(400)


def broken(work, binary, out):
    """Each mistake in a world of its own, and what the log says of it."""
    def attempt(name, rows):
        keep_packs(work / "packs" / name, {"p": BROKEN[name]})
        server = Opened(work / name, rows, binary, {"p": BROKEN[name]})
        opened = server.opened()
        server.row("opened", opened)
        server.said()
        server.process.kill() if opened else None
        server.process.wait()
    side_by_side(work, out, BROKEN, attempt)


# ---- What the entries do -------------------------------------------------

def under(prefix, *packs):
    """The files of some packs for `Watched`, which has one pack of its own."""
    merged = {}
    for body in packs:
        merged |= {path.removeprefix("data/"): text for path, text in body.items() if re.search(prefix, path)}
    return merged


ZAPS = under("damage_type|enchantment", BARE, TAGS)
TYPES = ("t:zap", "t:always", "t:mobs", "t:burn", "t:pierce", "t:drop", "t:joke", "t:deep/er")


@watched(functions=ZAPS)
def damage_new(p):
    """New types on a pig, a dressed zombie and Bob, how his death reads, and what enchantments make of them."""
    p.do("time set noon")
    dressed = ("diamond_helmet", "diamond_chestplate", "diamond_leggings", "diamond_boots")
    for kind in TYPES:
        p.layout(kind)
        pig = p.add("pig", "pig")
        zombie = p.add("zombie", "zombie", "7.5 -60 4.5", STILL + ',equipment:{head:{id:"minecraft:iron_helmet"},chest:{id:"minecraft:iron_chestplate"}}')
        p.tp(f"damage {pig} 3 {kind}", "pig", keys=("Health", "HurtTime"))
        p.tp(f"damage {zombie} 5 {kind}", "zombie", keys=("Health", "HurtTime"))
        p.batch(*(f"item replace entity Bob armor.{slot} with {piece}" for slot, piece in zip(("head", "chest", "legs", "feet"), dressed)))
        p.server.idle(0.15)
        p.tp(f"damage Bob 5 {kind}", "Bob", keys=("Health", "HurtTime", "foodExhaustionLevel"))
        p.do("clear Bob")
        p.server.idle(0.15)
        for tail in ("", f" by {pig}", f" by {pig} from Alice"):
            p.tp(f"damage Bob 1000 {kind}{tail}", "Bob", keys=("Health",))
            if p.dead():
                p.respawn()
            p.server.idle(0.15)
    # Scaling, with and without a mob behind the blow.
    for difficulty in ("easy", "normal", "hard"):
        for kind in ("t:zap", "t:always", "t:mobs"):
            for tail in ("", " by @e[tag=pig,limit=1]", " by Alice"):
                p.layout(f"{difficulty} {kind}{tail}")
                p.add("pig", "pig")
                p.do(f"difficulty {difficulty}")
                p.server.idle(0.15)
                p.tp(f"damage Bob 6 {kind}{tail}", "Bob", keys=("Health", "foodExhaustionLevel"))
    p.do("difficulty easy")
    # Gear that answers to tags, some with new types in them.
    for gear in ("t:shell", "t:ward", "minecraft:fire_protection", "minecraft:feather_falling", "minecraft:protection"):
        for level in (1, 3):
            for kind in ("t:zap", "t:burn", "t:drop", "minecraft:cactus", "minecraft:drown", "minecraft:in_fire"):
                p.layout(f"{gear} {level} {kind}")
                p.do(f'item replace entity Bob armor.feet with leather_boots[enchantments={{"{gear}":{level}}}]')
                p.server.idle(0.15)
                p.tp(f"damage Bob 10 {kind}", "Bob", keys=("Health",))
    for effect in ("fire_resistance", "resistance"):
        for kind in ("t:burn", "t:zap", "t:pierce"):
            p.layout(f"{effect} {kind}")
            p.do(f"effect give Bob {effect} 100 1 true")
            p.server.idle(0.15)
            p.tp(f"damage Bob 5 {kind}", "Bob", keys=("Health",))
            p.do("effect clear Bob")


@watched(functions=under("damage_type", CHANGED))
def damage_changed(p):
    """Types of vanilla's with a file of the pack's own."""
    for kind in ("cactus", "arrow", "t:zap", "t:second", "generic"):
        for difficulty in ("easy", "hard"):
            p.layout(f"{difficulty} {kind}")
            pig = p.add("pig", "pig")
            p.do(f"difficulty {difficulty}")
            p.server.idle(0.15)
            p.tp(f"damage Bob 6 {kind}", "Bob", keys=("Health", "foodExhaustionLevel"))
            p.server.idle(0.15)
            for tail in ("", f" by {pig}"):
                p.tp(f"damage Bob 1000 {kind}{tail}", "Bob", keys=("Health",))
                if p.dead():
                    p.respawn()
                p.server.idle(0.15)


HELD = ("diamond_sword", "stick", "book", "enchanted_book", "diamond_chestplate", "leather_boots", "bow")


COMBINED = files(enchantment={
    "combined": enchantment("#minecraft:enchantable/armor", ("armor",), {"minecraft:damage_protection": [
        {"effect": {"type": "minecraft:all_of", "effects": [
            value(2, "set")["effect"], {"type": "minecraft:all_of", "effects": [
                value(3)["effect"], value(2, "multiply")["effect"]]}]},
         "requirements": {"type": "minecraft:weather_check"}}]}),
    "steady": enchantment(effects={"minecraft:item_damage": [
        value(0, "set", {"type": "minecraft:random_chance", "chance": {"type": "minecraft:constant", "value": 1}})]}),
})


@session(packs={"a": BARE | TAGS | COMBINED})
def enchant_new(p):
    """Which items take new enchantments, their levels, and who gets on with whom."""
    p.freeze()
    # Isolate protection from when armour attributes first take effect.
    p.do('summon pig 4 -60 4 {Tags:[combined],NoAI:1b,Health:10f,equipment:{feet:{id:"minecraft:leather_boots",components:{"minecraft:attribute_modifiers":[],"minecraft:enchantments":{"t:combined":1}}}}}')
    p.value("damage @e[tag=combined,limit=1] 5 minecraft:cactus")
    p.show("entity @e[tag=combined,limit=1]", "Health")
    p.do("item replace entity Alice weapon.mainhand with diamond_sword")
    p.value("enchant Alice t:steady")
    # The unenchanted helmet shows the same hit really wore armour.
    p.do("gamemode survival Alice")
    p.do("item replace entity Alice armor.head with leather_helmet")
    p.do('item replace entity Alice armor.feet with leather_boots[enchantments={"t:steady":1}]')
    p.value("damage Alice 5 minecraft:cactus")
    p.show("entity Alice", "equipment.head")
    p.show("entity Alice", "equipment.feet")
    p.do("gamemode creative Alice")
    p.do("clear Alice")
    for held in HELD:
        for name in ("keen", "shell", "ward", "stout", "plain", "hot"):
            p.do(f"item replace entity Alice weapon.mainhand with {held}")
            p.value(f"enchant Alice t:{name}")
        p.show("entity Alice", "SelectedItem")
    for line in ("t:keen 3", "t:keen 4", "t:plain 255", "t:nope", "keen", "minecraft:keen"):
        p.do(f"item replace entity Alice weapon.mainhand with {'stick' if 'plain' in line else 'diamond_sword'}")
        p.value(f"enchant Alice {line}")
        p.show("entity Alice", "SelectedItem")
    # They share a tag, or don't.
    for first, second in (("sharpness", "t:keen"), ("t:keen", "sharpness"), ("t:keen", "smite"), ("t:keen", "t:hot"), ("t:hot", "sharpness"), ("t:keen", "t:keen 2")):
        p.do("item replace entity Alice weapon.mainhand with diamond_sword")
        p.value(f"enchant Alice {first}")
        p.value(f"enchant Alice {second}")
        p.show("entity Alice", "SelectedItem")
    # Attributes from gear.
    for level in (1, 2, 7):
        p.do(f'item replace entity Alice armor.chest with diamond_chestplate[enchantments={{"t:stout":{level}}}]')
        p.idle(0.2)
        p.value("attribute Alice max_health get")
    p.do('item replace entity Alice weapon.mainhand with diamond_chestplate[enchantments={"t:stout":1}]')
    p.do("item replace entity Alice armor.chest with air")
    p.idle(0.2)
    p.value("attribute Alice max_health get")
    # Tables, modifiers and predicates.
    for modifier in ('set_enchantments,enchantments:{"t:keen":2}', 'set_enchantments,enchantments:{"t:none":2}', 'enchant_randomly,options:"t:plain"', 'enchant_with_levels,levels:30,options:"t:hot"',
                     'set_enchantments,enchantments:{"t:plain":300}', 'set_enchantments,enchantments:{"t:keen":1},add:true'):
        p.do("item replace entity Alice weapon.mainhand with diamond_sword")
        p.value(f'item modify entity Alice weapon.mainhand {{type:{modifier}}}')
        if "randomly" not in modifier:
            p.show("entity Alice", "SelectedItem")
    p.do('item replace entity Alice weapon.mainhand with diamond_sword[enchantments={"t:keen":3,"minecraft:unbreaking":1}]')
    for test in ("*[enchantments~[{enchantments:\"t:keen\"}]]", '*[enchantments~[{enchantments:"t:keen",levels:{min:4}}]]', '*[enchantments~[{enchantments:"#minecraft:exclusive_set/damage"}]]',
                 '*[enchantments~[{enchantments:"#minecraft:curse"}]]', '*[enchantments~[{enchantments:"t:none"}]]', '*[enchantments={"t:keen":3,"minecraft:unbreaking":1}]'):
        p.value("execute if items entity Alice weapon.mainhand " + test.replace("\\", ""))
    for line in ("enchant Alice t:", "enchant Alice ", "damage Alice 1 t:", "give Alice diamond_sword[enchantments={"):
        p.complete(line)


@session(packs={"a": BARE | TAGS})
def decor(p):
    """New paintings, songs, horns, patterns and trims in items, entities and blocks."""
    p.freeze()
    for nbt in ('variant:"t:wide"', 'variant:"t:bare"', 'variant:"t:none"', 'variant:"wide"', 'variant:"minecraft:kebab"', ""):
        for at in ("2 -60 2",):
            extra = 'facing:2b,block_pos:[I;2,-60,2]'
            p.summon("it", "minecraft:painting", at, f"{nbt},{extra}" if nbt else extra)
            if nbt:
                p.show(f"entity {p.who()}", "variant")
            p.do("kill @e[type=!player]")
    for item in ('goat_horn[instrument="t:kazoo"]', 'goat_horn[instrument="t:own"]', 'goat_horn[instrument="t:none"]', 'goat_horn[instrument="kazoo"]',
                 'stick[jukebox_playable="t:tune"]', 'stick[jukebox_playable="t:none"]', 'white_banner[banner_patterns=[{pattern:"t:spiral",color:"red"}]]',
                 'white_banner[banner_patterns=[{pattern:"t:none",color:"red"}]]', 'iron_chestplate[trim={material:"t:jade",pattern:"t:zigzag"}]',
                 'iron_chestplate[trim={material:"minecraft:gold",pattern:"t:zigzag"}]', 'iron_chestplate[trim={material:"t:none",pattern:"t:zigzag"}]',
                 'pig_spawn_egg[pig/variant="t:zebra"]', 'pig_spawn_egg[pig/variant="t:none"]', 'painting[painting/variant="t:wide"]', 'stick[provides_banner_patterns="#t:item"]',
                 'stick[damage_type="t:zap"]', 'stick[damage_type="t:none"]', 'shield[damage_resistant={types:"#t:odd"}]', 'cat_spawn_egg[cat/variant="t:zebra"]', 'wolf_spawn_egg[wolf/sound_variant="t:loud"]'):
        p.value(f"item replace entity Alice weapon.mainhand with {item}")
        p.show("entity Alice", "SelectedItem")
        p.do("clear Alice")
    p.do("setblock 4 -60 4 jukebox")
    for song in ("t:tune", "t:own"):
        p.do(f'item replace block 4 -60 4 container.0 with stick[jukebox_playable="{song}"]')
        p.show("block 4 -60 4", "RecordItem")
        p.do("setblock 5 -60 4 comparator[facing=west]")
        p.do("tick step 6")
        p.idle(0.3)
        p.show("block 5 -60 4", "OutputSignal")
        p.do("item replace block 4 -60 4 container.0 with air")
    p.do('setblock 6 -60 6 white_banner{patterns:[{pattern:"t:spiral",color:"red"}]}')
    p.show("block 6 -60 6", "patterns")
    for modifier in ('set_instrument,options:"t:kazoo"', 'set_banner_pattern,patterns:[{pattern:"t:spiral",color:"red"}],append:true', 'set_components,components:{"minecraft:jukebox_playable":"t:tune"}'):
        p.do(f"item replace entity Alice weapon.mainhand with {'goat_horn' if 'instrument' in modifier else 'white_banner'}")
        p.value(f"item modify entity Alice weapon.mainhand {{type:{modifier}}}")
        p.show("entity Alice", "SelectedItem")
    for line in ("dialog show Alice t:hello", "dialog show Alice t:none", "dialog show Alice hello"):
        p.value(line)


KINDS = ("pig", "cow", "chicken", "wolf", "cat", "frog")


@session(packs={"a": BARE | TAGS})
def variants(p):
    """New animal variants by name, and by what the biome gives. The packs
    make one of them win at every spot here, wherever it has a condition."""
    p.freeze()
    p.do("tag Alice add alice")
    for kind in KINDS:
        for nbt in ('variant:"t:zebra"', 'variant:"t:none"', 'variant:"zebra"', ""):
            p.summon("it", f"minecraft:{kind}", "2.5 -60 2.5", ",".join(filter(None, (STILL, nbt))))
            p.show(f"entity {p.who()}", "variant")
            p.do("kill @e[type=!player]")
        if kind != "frog":
            p.summon("it", f"minecraft:{kind}", "2.5 -60 2.5", STILL + ',sound_variant:"t:loud"')
            p.show(f"entity {p.who()}", "sound_variant")
            p.do("kill @e[type=!player]")
    for kind in KINDS:
        for _ in range(4):
            p.do(f"summon {kind} 2.5 -60 2.5")
        p.idle(0.1)
        p.do("execute as @e[type=!player] run data merge entity @s {NoAI:1b}")
        p.command(f"execute as @e[type={kind}] run data get entity @s variant")
        p.do("kill @e[type=!player]")
    p.summon("it", "minecraft:zombie_nautilus", "2.5 -60 2.5", STILL + ',variant:"t:zebra"')
    p.show(f"entity {p.who()}", "variant")


# ---- Reloads and restarts ------------------------------------------------

LATE = files(damage_type={"zap": damage("t.late", exhaustion=9), "late": damage("t.late")}, enchantment={"late": enchantment()})
ASKED = ("damage Alice 1 t:zap", "damage Alice 1 t:late", "enchant Alice t:keen", "enchant Alice t:late",
         "item replace entity Alice weapon.mainhand with goat_horn[instrument=\"t:kazoo\"]")
KEPT = {
    "painting": ("painting", 'variant:"t:wide",facing:2b,block_pos:[I;2,-60,2]', "2 -60 2", "variant"),
    "pig": ("pig", STILL + ',variant:"t:zebra",sound_variant:"t:loud"', "4.5 -60 4.5", "variant"),
    "wolf": ("wolf", STILL + ',variant:"t:zebra"', "6.5 -60 4.5", "variant"),
    "item": ("item_frame", 'Facing:1b,block_pos:[I;6,-60,2],Item:{id:"minecraft:diamond_sword",components:{"minecraft:enchantments":{"t:keen":2,"minecraft:smite":1}}}', "6 -60 2", "Item"),
}


class Restarted(Opened):
    """Says what a set of commands answers, over the server's own console."""

    def ask(self, *lines):
        client = self.client = getattr(self, "client", None) or self.join()
        for line in lines:
            got = self.run(line)
            self.row("asked", line, json.dumps([text(body) for body in got]))
        return client


def restarts(work, binary, out):
    """What `/reload`, `/datapack` and a restart make of packs that change
    under a running server."""
    keep_packs(work / "packs/late", {"p": LATE})
    keep_packs(work / "packs/full", {"p": BARE | TAGS})
    world = work / "server/world"
    server = Restarted(work / "server", out, binary, {})
    server.ready()

    def again(label, removed=()):
        nonlocal server
        server.stop()
        for name in removed:
            shutil.rmtree(world / "datapacks" / name)
        server.row("stage", label)
        server = Restarted(work / "server", out, binary, {})
        opened = server.opened()
        server.row("opened", opened)
        server.said()

    server.row("stage", "stock")
    server.ask("item replace entity Alice weapon.mainhand with diamond_sword", *ASKED)
    pack(world / "datapacks", "p", BARE | TAGS)
    server.row("stage", "reload with a new pack")
    server.ask("reload", "datapack list enabled")
    time.sleep(1.5)
    server.ask("datapack list enabled", *ASKED)
    again("restart with it")
    server.ask("item replace entity Alice weapon.mainhand with diamond_sword", *ASKED)
    for name, (kind, nbt, at, key) in KEPT.items():
        server.ask(f"summon {kind} {at} {{Tags:[{name}],{nbt}}}", f"data get entity @e[tag={name},limit=1] {key}")
    server.ask('item replace entity Alice hotbar.3 with goat_horn[instrument="t:kazoo"]', 'item replace entity Alice hotbar.4 with diamond_sword[enchantments={"t:keen":2,"minecraft:smite":1}]',
               'setblock 9 -60 9 chest{Items:[{Slot:0b,id:"minecraft:diamond_sword",count:1,components:{"minecraft:enchantments":{"t:keen":2}}}]}',
               'setblock 10 -60 9 white_banner{patterns:[{pattern:"t:spiral",color:"red"},{pattern:"minecraft:cross",color:"red"}]}', "save-all flush")
    for file in (world / "datapacks/p/data/t").rglob("zap.json"):
        file.write_text(LATE["data/t/damage_type/zap.json"])
    server.row("stage", "reload with a changed file")
    server.ask("reload")
    time.sleep(1.5)
    server.ask("damage Alice 0 t:zap", "datapack disable \"file/p\"")
    time.sleep(1.5)
    server.row("stage", "disabled")
    server.ask("datapack list enabled", *ASKED)
    server.ask("datapack enable \"file/p\"")
    time.sleep(1.5)
    server.ask("datapack disable \"file/p\"")
    time.sleep(1.5)
    again("restart without it")
    server.ask(*ASKED)
    for name, (kind, nbt, at, key) in KEPT.items():
        server.ask(f"data get entity @e[tag={name},limit=1] {key}")
    server.ask("data get entity Alice Inventory", "data get block 9 -60 9 Items", "data get block 10 -60 9 patterns")
    server.ask("datapack enable \"file/p\"")
    time.sleep(1.5)
    again("restart with it back")
    for name, (kind, nbt, at, key) in KEPT.items():
        server.ask(f"data get entity @e[tag={name},limit=1] {key}")
    server.ask("data get entity Alice Inventory", "data get block 9 -60 9 Items", "data get block 10 -60 9 patterns")
    server.stop()


MODES = {"wire": wire, "broken": broken, "damage_new": damage_new, "damage_changed": damage_changed, "enchant_new": enchant_new,
         "decor": decor, "variants": variants, "restarts": restarts}

if __name__ == "__main__":
    work = Path(sys.argv[1]).resolve()
    mode = sys.argv[2]
    work.mkdir(parents=True)
    assert version["pack_version"]["data_major"] == MAJOR, version
    with (work / f"{mode}.tsv").open("w") as out:
        MODES[mode](work, sys.argv[3] if len(sys.argv) > 3 else None, out)
