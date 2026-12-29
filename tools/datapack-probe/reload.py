"""Record tags from data packs, /reload and /datapack on offline dedicated servers.

Usage: reload.py <fresh directory> <support|blocks|tags|reload|broken|packs|menus|joins|found|scan> [server binary]
Set GLOWBERRY_SERVER_JAR to use another jar. Give a server binary to drive it
instead of vanilla, for reading the two side by side.

Rows are those of functions.py, with these besides: `files` names a folder
whose contents replace `datapacks/` before what follows, `packet` is a packet
the client got while a step ran, with the file holding its body, `lists` holds
the pack lists `level.dat` was left with and `took` what a click left behind.
"""
import hashlib
import json
from pathlib import Path
import re
import shutil
import struct
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from functions import MAJOR, Probe, Server, flat, pack, saved, say, string, var, version  # noqa: E402
from tick_end import Client  # noqa: E402

# What a reload can touch, and what it might.
WATCHED = {"update_tags", "update_recipes", "recipe_book_add", "recipe_book_remove", "recipe_book_settings",
           "update_advancements", "select_advancements_tab", "commands", "system_chat", "disguised_chat",
           "container_set_content", "container_set_slot", "container_set_data", "container_close",
           "place_ghost_recipe", "open_screen", "server_data", "update_enabled_features", "set_cursor_item",
           "set_player_inventory", "update_attributes", "entity_event"}


class Watcher(Client):
    """Keeps every packet, including those of the configuration phase."""

    def __init__(self, port, name, probe):
        self.probe = probe
        super().__init__(port, name)

    def _read_packet(self, auto_accept_tp=True):
        phase = self.phase
        name, body = super()._read_packet(auto_accept_tp)
        if self.probe.watching and name in WATCHED:
            self.probe.packet(phase, name, body)
        return name, body


class Reload(Probe):
    def __init__(self, work, out, binary, stages, first, **properties):
        """`stages` holds sets of packs by name. The first is on disk at startup."""
        self.watching = False
        self.marked = False
        self.driven = binary is not None
        self.stages = stages
        self.blobs = work.parent / "blobs"
        self.blobs.mkdir(parents=True, exist_ok=True)
        for stage, packs in stages.items():
            (work.parent / "packs" / stage).mkdir(parents=True)
            for name, files in packs.items():
                files = dict(files)
                meta = files.pop("meta", None)
                if meta == "none":
                    pack(work.parent / "packs" / stage, name, files)
                    (work.parent / "packs" / stage / name / "pack.mcmeta").unlink()
                elif isinstance(meta, str):
                    pack(work.parent / "packs" / stage, name, files)
                    (work.parent / "packs" / stage / name / "pack.mcmeta").write_text(meta)
                else:
                    pack(work.parent / "packs" / stage, name, files, meta)
        self.folder = work / "world/datapacks"
        self.folder.parent.mkdir(parents=True)
        shutil.copytree(work.parent / "packs" / first, self.folder)
        out.write(f"files\t{first}\n")
        super().__init__(work, out, binary, None, **properties)

    def files(self, stage):
        self.row("files", stage)
        self.flush()
        shutil.rmtree(self.folder)
        shutil.copytree(self.work.parent / "packs" / stage, self.folder)

    def packet(self, phase, name, body):
        if name == "system_chat" and b"probe end" in body:
            self.marked = True
            return
        digest = hashlib.sha256(body).hexdigest()[:16]
        (self.blobs / digest).write_bytes(body)
        Server.row(self, "packet", phase, name, digest, len(body))
        shown = flat(body[:-1]) if name == "system_chat" else ""
        print("        ", phase, name, len(body), digest, shown)

    def join(self, name="Alice"):
        self.ready()
        Server.row(self, "joining", name)
        self.watching = True
        self.client = Watcher(self.port, name, self)
        self.client.socket.settimeout(600)
        # What a login is sent settles within a few ticks.
        self.idle(1)
        self.watching = False
        self.row("join", name)
        self.console(f"op {name}")
        self.console("say ready")
        self.client.until("disguised_chat", b"ready")
        return self.client

    def leave(self):
        self.flush()
        super().leave()

    def watch(self, line, seconds=0.5, send=None):
        """One command, or several at once, and every packet up to a little
        after the last is done. Vanilla stops its tick for a reload, so a mark
        sent behind the commands comes back once it is over."""
        lines = [line] if isinstance(line, str) else line
        self.flush()
        Server.row(self, "watch", *lines)
        print("watch", *lines, flush=True)
        self.watching, self.marked = True, False
        for each in lines:
            (send or (lambda each: self.client.send("chat_command", string(each))))(each)
        self.client.send("chat_command", string('tellraw @s "probe end"')) if send is None else send("tellraw @a \"probe end\"")
        while not self.marked:
            self.idle(0.05)
        self.idle(seconds + (1 if self.driven else 0))
        self.watching = False
        Server.row(self, "watched")

    def act(self, label, send, seconds=0.5):
        """Something other than a command, and the packets that follow."""
        self.flush()
        Server.row(self, "act", *label)
        print("act", *label)
        self.watching = True
        send()
        self.idle(seconds)
        self.watching = False
        Server.row(self, "watched")

    def lists(self):
        """What level.dat holds, before and after a save."""
        for when in ("held", "saved"):
            if when == "saved":
                self.run("save-all flush")
                self.idle(0.5)
            data = saved(self.work / "world/level.dat")["Data"].get("DataPacks", {})
            self.row("lists", when, json.dumps([data.get("Enabled"), data.get("Disabled")]))
            print("    lists", when, data)


def tag(values, replace=None):
    body = {"values": values}
    if replace is not None:
        body["replace"] = replace
    return json.dumps(body)


def optional(name, required=False):
    return {"id": name, "required": required}


def items(tags):
    return {f"data/{name.split(':')[0]}/tags/item/{name.split(':')[1]}.json": body if isinstance(body, str) else tag(body)
            for name, body in tags.items()}


def recipe(count, ingredient="#t:fuel", result="diamond"):
    return json.dumps({"type": "minecraft:crafting_shapeless", "category": "misc", "ingredients": [ingredient],
                       "result": {"id": f"minecraft:{result}", "count": count}})


LOW = {
    **items({
        "t:a": ["stone", "minecraft:dirt"],
        "t:nested": ["#t:a", "gold_ingot", "stone"],
        "t:nested_late": ["gold_ingot", "#t:a", "dirt"],
        "t:vanilla_nested": ["#minecraft:planks", "#logs"],
        "t:optional": ["stone", optional("t:nothing"), optional("#t:gone")],
        "t:required_true": [optional("stone", True)],
        "t:missing_entry": ["stone", "t:nothing"],
        "t:missing_tag": ["stone", "#t:gone"],
        "t:needs_missing": ["#t:missing_entry", "dirt"],
        "t:needs_missing_optional": [optional("#t:missing_entry"), "dirt"],
        "t:cycle_a": ["stone", "#t:cycle_b"],
        "t:cycle_b": ["dirt", "#t:cycle_a"],
        "t:cycle_user": ["gold_ingot", "#t:cycle_a"],
        "t:cycle_optional_a": ["stone", optional("#t:cycle_optional_b")],
        "t:cycle_optional_b": ["dirt", optional("#t:cycle_optional_a")],
        "t:cycle_user_optional": ["gold_ingot", optional("#t:cycle_b")],
        "t:self": ["stone", "#t:self"],
        "t:self_optional": ["stone", optional("#t:self_optional")],
        "t:z_three": ["one:x"],
        "t:empty": [],
        "t:dupes": ["stone", "stone", "dirt", "stone"],
        "t:dir/sub/deep": ["stick"],
        "t:replaced": ["stone"],
        "t:replace_low": tag(["stone"], True),
        "t:replace_false": tag(["stone"], False),
        "t:broken_low": "{",
        "t:broken_high": ["stone"],
        "t:capital": ["Stone", "dirt"],
        "t:bad_optional": [optional("Stone")],
        "t:no_values": "{}",
        "t:values_string": json.dumps({"values": "stone"}),
        "t:number": json.dumps({"values": [1]}),
        "t:replace_word": json.dumps({"replace": "yes", "values": ["stone"]}),
        "t:replace_number": json.dumps({"replace": 1, "values": ["stone"]}),
        "t:required_word": json.dumps({"values": [{"id": "stone", "required": "no"}]}),
        "t:no_id": json.dumps({"values": [{"required": False}]}),
        "t:extra": json.dumps({"values": [{"id": "stone", "more": 1}], "more": 2}),
        "t:array": "[]",
        "t:comment": '{"values":["stone"] /* c */}',
        "t:trailing": '{"values":["stone"]} x',
        "t:trailing_comma": '{"values":["stone",]}',
        "t:single_quotes": "{'values':['stone']}",
        "t:blank": "",
        "t:null": '{"values":["stone",null]}',
        "t:bom": "\ufeff" + tag(["stone"]),
        "t:fuel": ["dirt"],
        "t:filtered": ["stone"],
        "t:filtered_added": ["stone"],
        "t:uses_filtered": ["dirt", optional("#t:filtered")],
        "minecraft:planks": ["stick"],
        "minecraft:coals": tag(["charcoal"], True),
        "minecraft:swords": tag([], True),
        "minecraft:arrows": ["t:nothing"],
        "minecraft:beds": tag(["#t:a"], False),
    }),
    "data/t/tags/block/soft.json": tag(["dirt", "grass_block"]),
    "data/minecraft/tags/block/made_up.json": tag(["bedrock"]),
    "data/t/tags/fluid/wet.json": tag(["water", "flowing_water"]),
    "data/t/tags/entity_type/farm.json": tag(["pig", "#minecraft:undead"]),
    "data/minecraft/tags/entity_type/skeletons.json": tag(["pig"]),
    "data/minecraft/tags/entity_type/arthropod.json": tag(["cow"], True),
    "data/t/tags/enchantment/sharp.json": tag(["sharpness", "#minecraft:curse"]),
    "data/minecraft/tags/enchantment/in_enchanting_table.json": tag(["sharpness"], True),
    "data/minecraft/tags/damage_type/is_fall.json": tag([], True),
    "data/t/tags/damage_type/mine.json": tag(["fall"]),
    "data/minecraft/tags/game_event/warden_can_listen.json": tag(["step"], True),
    "data/t/tags/potion/none.json": tag(["water"]),
    "data/t/tags/mob_effect/some.json": tag(["speed"]),
    "data/t/tags/made_up_registry/none.json": tag(["water"]),
    "data/t/recipe/kept.json": recipe(1),
    "data/t/recipe/filtered.json": recipe(2),
}
HIGH = {
    **items({
        "t:a": ["diamond", "stone"],
        "t:replaced": tag(["dirt"], True),
        "t:replace_low": ["dirt"],
        "t:broken_low": ["dirt"],
        "t:broken_high": "{",
        "t:filtered_added": ["dirt"],
        "u:other": ["#t:a"],
    }),
    "meta": {"pack": {"description": "high", "min_format": MAJOR, "max_format": MAJOR},
             "filter": {"block": [{"namespace": "t", "path": "tags/item/filtered"},
                                  {"namespace": "minecraft", "path": "^tags/item/(hoglin|sheep)_food\\.json$"},
                                  {"path": "^recipe/fil{1,2}tered"}]}},
}


def names(probe, *words):
    """A selector, a predicate and an item test for a tag from a pack."""
    for word in words:
        probe.both(word)


def tags(work, binary, out):
    server = Reload(work / "server", out, binary, {"start": {"a_low": LOW, "b_high": HIGH}}, "start")
    try:
        server.join()
        server.logged(r"tag|Tag|pack|ERROR|WARN")
        server.do("gamerule spawn_mobs false")
        server.do("give @s diamond 3")
        server.do("give @s stick 2")
        server.do("tp Alice 0.5 -60 0.5")
        server.do("fill 4 -61 4 7 -61 7 dirt")
        server.do("summon cow 3 -60 3 {NoAI:1b,Tags:[c]}")
        server.do("summon pig 5 -60 3 {NoAI:1b,Tags:[p]}")
        names(server, "clear @s #t:a 0", "clear @s #t:gone 0", "clear @s #t:missing_entry 0", "clear @s #minecraft:planks 0",
              "clear @s #minecraft:swords 0", "clear @s #minecraft:arrows 0", "clear @s #minecraft:hoglin_food 0",
              "execute if entity @e[type=#t:farm]", "execute if entity @e[type=#t:gone]", "execute if entity @e[type=#minecraft:skeletons]",
              "execute if entity @e[type=#minecraft:arthropod]",
              "fill 4 -61 4 5 -61 5 sand replace #t:soft", "execute if block 6 -61 6 #t:soft",
              "execute if block 0 -62 0 #minecraft:made_up", "execute if block 6 -61 6 #t:gone",
              "execute if items entity @s container.* #t:nested", "execute if items entity @s container.* #t:self",
              "recipe give @s t:kept", "recipe give @s t:filtered")
        server.complete("clear @s #t:", "clear @s #minecraft:ho", "execute if block 0 0 0 #t:", "execute if entity @e[type=#t:",
                        "execute if block 0 0 0 #minecraft:made")
    finally:
        server.stop()


def advancement(title, item="stone", **criteria):
    return json.dumps({
        "display": {"icon": {"id": item}, "title": title, "description": "", "background": "minecraft:block/stone"},
        "criteria": {name: {"trigger": f"minecraft:{trigger}"} for name, trigger in (criteria or {"never": "impossible"}).items()},
    })


TICKING = 'execute if score ticks o matches 1.. run tellraw @a "tick"\nscoreboard players remove ticks o 1'


def one(n, **more):
    """A version of the same pack that differs in each kind of file."""
    return {
        "t:load": say(f"load {n}"), "#minecraft:load": ["t:load"],
        "t:tick": TICKING, "#minecraft:tick": ["t:tick"],
        "t:text": say(f"text {n}"),
        "t:later": say(f"later {n}"), "#t:later": ["t:later"],
        "t:middle": "\n".join([say("before"), "reload", say("between"), "function t:text", say("after")]),
        "t:reloads": "reload\n" * 3,
        **items({"t:fuel": ["dirt"] if n == 1 else ["dirt", "stone"], f"t:only_{n}": ["stick"]}),
        "data/t/recipe/made.json": recipe(n),
        f"data/t/recipe/only_{n}.json": recipe(n, "minecraft:bedrock", "stick"),
        "data/t/advancement/kept.json": advancement(f"kept {n}", first="impossible", **{f"extra_{n}": "impossible"}),
        f"data/t/advancement/only_{n}.json": advancement(f"only {n}"),
        **more,
    }


def reload(work, binary, out):
    two = one(2)
    gone = {name: body for name, body in one(2).items() if name not in ("t:later", "#t:later")}
    stages = {"one": {"p": one(1)}, "two": {"p": two}, "gone": {"p": gone}, "none": {}, "both": {"p": two, "q": {"q:x": say("q")}}}
    server = Reload(work / "server", out, binary, stages, "one")
    try:
        server.join()
        server.do("scoreboard objectives add o dummy")
        server.do("scoreboard objectives add t trigger")
        server.do("give @s stone")
        for line in ("recipe give @s t:made", "recipe give @s t:only_1", "advancement grant @s only t:kept first",
                     "advancement grant @s only t:kept extra_1", "advancement grant @s only t:only_1"):
            server.command(line)
        server.idle(1)
        # Nothing on disk has changed.
        server.watch("reload")
        server.logged(r"eload|ecipe|dvancement|ERROR|WARN|pack")
        server.files("two")
        server.watch("reload")
        server.command("clear @s #t:fuel 0")
        server.command("clear @s #t:only_1 0")
        server.command("recipe give @s t:only_1")
        server.command("recipe take @s t:only_1")
        server.command("advancement revoke @s only t:kept extra_1")
        server.files("one")
        server.watch("reload")
        # The progress dropped with its advancement, or came back.
        server.command("recipe take @s t:only_1")
        server.command("advancement revoke @s only t:only_1")
        server.command("advancement revoke @s only t:kept extra_1")
        server.command("advancement revoke @s only t:kept first")
        # In the middle of a function, and against the ticks.
        server.files("two")
        server.do("scoreboard players set ticks o 60")
        server.watch("function t:middle")
        server.do("scoreboard players set ticks o 60")
        server.watch(["reload", "function t:text", "reload"])
        server.watch("function t:reloads")
        server.value("reload")
        server.value("function t:reloads")
        # What is scheduled finds its function by name when the time comes.
        server.command("schedule function t:later 5s")
        server.command("schedule function #t:later 5s")
        server.files("one")
        server.watch("reload", 5)
        server.command("schedule function t:later 5s")
        server.files("gone")
        server.watch("reload", 5)
        server.command("schedule function t:later 5s")
        server.complete("schedule clear ", "function t:")
        # Frozen, stepped and sprinting worlds.
        server.files("two")
        server.do("tick freeze")
        server.watch("reload")
        server.watch("tick step 3")
        server.do("tick unfreeze")
        server.idle(1)
        server.watch(["tick sprint 4s", "reload"], 3)
        # Who is told.
        server.row("console", "reload")
        server.watch("reload", send=server.console)
        server.do('setblock 2 -60 2 command_block{Command:"reload",auto:1b}')
        server.idle(3)
        server.command("data get block 2 -60 2 LastOutput")
        server.command("data get block 2 -60 2 SuccessCount")
        # The player's packs disappear while they are on.
        server.files("none")
        server.watch("reload")
        server.command("datapack list")
        server.lists()
        server.files("both")
        server.watch("reload")
        server.command("datapack list")
        server.lists()
        server.logged(r"eload|ecipe|dvancement|ERROR|WARN|pack|function")
    finally:
        server.stop()


BROKEN = {
    "tag": items({"t:fuel": "{"}),
    "recipe": {"data/t/recipe/made.json": "{"},
    "recipe_type": {"data/t/recipe/made.json": json.dumps({"type": "t:none"})},
    "recipe_item": {"data/t/recipe/made.json": recipe(1, result="nothing")},
    "recipe_tag": {"data/t/recipe/made.json": recipe(1, "#t:gone")},
    "advancement": {"data/t/advancement/kept.json": "{"},
    "advancement_parent": {"data/t/advancement/kept.json": json.dumps(json.loads(advancement("x")) | {"parent": "t:gone"})},
    "advancement_trigger": {"data/t/advancement/kept.json": advancement("x", never="nothing")},
    "function": {"t:text": "nonsense"},
    "function_tag": {"#minecraft:load": ["t:gone"]},
    "loot": {"data/t/loot_table/x.json": "{"},
    "predicate": {"data/t/predicate/x.json": "{"},
    "biome": {"data/t/worldgen/biome/x.json": "{"},
    "dimension": {"data/t/dimension/x.json": "{"},
    "dimension_type": {"data/t/dimension_type/x.json": "{"},
    "enchantment": {"data/t/enchantment/x.json": "{"},
    "damage_type": {"data/minecraft/damage_type/fall.json": "{"},
    "meta": {"meta": "{"},
    "meta_old": {"meta": {"pack": {"description": "old", "pack_format": 4}}},
    "meta_new": {"meta": {"pack": {"description": "new", "min_format": 900, "max_format": 900}}},
    "meta_gone": {"meta": "none"},
    "filter": {"meta": {"pack": {"description": "f", "min_format": MAJOR, "max_format": MAJOR},
                        "filter": {"block": [{"path": "("}]}}},
}


def broken(work, binary, out):
    """Each kind of mistake, reloaded over a pack that works, then mended."""
    stages = {"good": {"p": one(1)}} | {name: {"p": one(2, **more)} for name, more in BROKEN.items()}
    server = Reload(work / "server", out, binary, stages, "good")
    try:
        server.join()
        for name in BROKEN:
            server.row("case", name)
            server.flush()
            print("==", name)
            mark = (server.work / "console.log").stat().st_size
            server.files(name)
            server.watch("reload")
            for line in ("function t:text", "clear @s #t:fuel 0", "recipe give @s t:made", "advancement grant @s only t:kept",
                         "datapack list"):
                server.command(line)
            server.flush()
            log = (server.work / "console.log").read_bytes()[mark:].decode(errors="replace")
            for line in log.splitlines():
                line = re.sub(r"^\[[\d:]+\] \[[^\]]*/(\w+)\]: ", r"\1 ", line)
                if not re.match(r"\s*(at |\.\.\.)|INFO", line):
                    server.row("log", line)
                    print("   log", line)
            server.files("good")
            server.watch("reload")
            server.do("advancement revoke @s everything")
            server.do("recipe take @s *")
        server.lists()
    finally:
        server.stop()


def small(name, feature=None):
    meta = {"pack": {"description": f"about {name}", "min_format": MAJOR, "max_format": MAJOR}}
    if feature:
        meta["features"] = {"enabled": [feature]}
    return {"meta": meta, f"{name}:x": say(name), "p:x": say(f"from {name}")}


def packs(work, binary, out):
    """Every branch of /datapack, its completions and what level.dat keeps."""
    start = {name: small(name) for name in ("a", "b", "c", "d d")}
    more = start | {"e": small("e"), "carts": small("carts", "minecraft:minecart_improvements"),
                    "unknown": small("unknown", "minecraft:nothing"), "old": {"meta": {"pack": {"description": "old", "pack_format": 4}}}}
    server = Reload(work / "server", out, binary, {"start": start, "more": more}, "start")
    try:
        server.join()

        def step(line):
            server.watch(line)
            server.command("function p:x")
            server.command("datapack list")

        server.command("datapack list")
        server.command("datapack list available")
        server.command("datapack list enabled")
        server.lists()
        step('datapack disable "file/b"')
        server.lists()
        server.complete("datapack ", "datapack enable ", 'datapack enable "', 'datapack enable "file/b" ', "datapack disable ",
                        "datapack disable f", 'datapack disable "file/', "datapack enable file", 'datapack enable "file/b" before ',
                        'datapack enable "file/b" after "file', "datapack create ", "datapack l", "datapack list ")
        step('datapack enable "file/b"')
        for tail in ("first", "last", 'before "file/a"', 'after "file/a"', 'before "file/c"', 'after "file/d d"', "after vanilla",
                     "before vanilla", 'after "file/b"', 'before "file/none"', "before", ""):
            server.do('datapack disable "file/b"')
            step(f'datapack enable "file/b" {tail}'.rstrip())
        for line in ('datapack enable "file/a"', 'datapack enable "file/a" first', 'datapack enable "file/none"', 'datapack disable "file/none"',
                     'datapack enable vanilla', "datapack disable minecart_improvements", "datapack enable minecart_improvements",
                     "datapack enable trade_rebalance", "datapack enable file/a", "datapack disable file/a", "datapack enable", "datapack disable",
                     "datapack", "datapack enable \"file/b", "datapack create", "reload x"):
            server.value(line)
        server.do('datapack disable "file/b"')
        server.value('datapack disable "file/b"')
        server.do('datapack disable "file/a"')
        # A new pack is picked up by a command or a completion, not only by a reload.
        server.files("more")
        server.complete("datapack enable ")
        server.command("datapack list")
        for name in ("carts", "unknown", "old"):
            server.value(f'datapack enable "file/{name}"')
        step("reload")
        server.lists()
        # Turned off, a pack stays off over a reload.
        step("reload")
        # Two changes at once, and one with a reload.
        step(['datapack enable "file/b"', 'datapack enable "file/a"'])
        step(["reload", 'datapack disable "file/a"'])
        step(['datapack disable "file/b"', "reload"])
        for line in ('datapack create made "about it"', "datapack create made \"again\"", 'datapack create "with space" {"text":"x","color":"red"}',
                     'datapack create "file/x" "y"', 'datapack create "../x" "y"', 'datapack create "a:b" "y"', 'datapack create "" "y"',
                     'datapack create UPPER "y"', "datapack create plain", 'datapack create "é" "y"', "datapack create a \"exists\"",
                     'datapack create "." "y"', 'datapack create "con" "y"', 'datapack create "x." "y"', 'datapack create "' + "n" * 300 + '" "y"',
                     'datapack create tr {translate:"commands.reload.success"}'):
            server.value(line)
        made = server.work / "world/datapacks"
        for path in sorted(made.rglob("*")):
            relative = path.relative_to(made)
            if relative.parts[0] in more:
                continue
            body = path.read_text() if path.is_file() else "/"
            server.row("made", relative, json.dumps(body))
            print("   made", relative, body)
        server.command("datapack list")
        step('datapack enable "file/made"')
        # Vanilla can go too.
        step("datapack disable vanilla")
        server.lists()
        step("datapack enable vanilla first")
        server.lists()
        server.logged(r"eload|ERROR|WARN|pack")
    finally:
        server.stop()
    # Everything is as it was left.
    server = Probe(work / "server", out, binary, None)
    try:
        server.join()
        server.command("datapack list")
        server.command("function p:x")
    finally:
        server.stop()


def click(server, menu, slot, button=0, mode=0):
    server.client.send("container_click", var(menu) + var(0) + struct.pack(">hb", slot, button) + var(mode) + var(0) + b"\0")


def use(server, x, n):
    position = ((x & 0x3FFFFFF) << 38) | ((2 & 0x3FFFFFF) << 12) | (-60 & 0xFFF)
    server.client.send("use_item_on", var(0) + struct.pack(">Q", position) + var(2)
                       + struct.pack(">fff", 0.5, 0.5, 0.5) + b"\0\0" + var(n + 1))


def menus(work, binary, out):
    """Crafting, stonecutting, smithing, smelting and brewing over a reload."""
    def made(n):
        bases = {1: "dirt", 2: "stone"}
        return one(n, **{
            "data/t/recipe/shape.json": json.dumps({"type": "minecraft:crafting_shaped", "pattern": ["#"], "key": {"#": "#t:shape"},
                                                    "result": {"id": "minecraft:emerald", "count": n}}),
            **items({"t:shape": ["dirt"]}),
            "data/t/recipe/cut.json": json.dumps({"type": "minecraft:stonecutting", "ingredient": "minecraft:dirt",
                                                  "result": {"id": "minecraft:emerald", "count": n}}),
            "data/t/recipe/cut_2.json": json.dumps({"type": "minecraft:stonecutting", "ingredient": f"minecraft:{bases[n]}",
                                                    "result": {"id": "minecraft:gold_ingot", "count": n}}),
            "data/t/recipe/smith.json": json.dumps({"type": "minecraft:smithing_transform", "template": "minecraft:stick", "base": "minecraft:dirt",
                                                    "addition": "minecraft:coal", "result": {"id": "minecraft:emerald", "count": n}}),
            "data/t/recipe/cook.json": json.dumps({"type": "minecraft:smelting", "ingredient": "minecraft:dirt", "cookingtime": 100 * n,
                                                   "experience": 0, "result": {"id": "minecraft:emerald" if n == 1 else "minecraft:diamond"}}),
        })
    server = Reload(work / "server", out, binary, {"one": {"p": made(1)}, "two": {"p": made(2)}, "none": {}}, "one")
    try:
        server.join()
        server.do("tp Alice 0.5 -60 0.5")
        for x, block in enumerate(("crafting_table", "stonecutter", "smithing_table", "furnace", "crafter", "brewing_stand"), -2):
            server.do(f"setblock {x} -60 2 {block}")
        # Containers are numbered from one as they open.
        menu = 0
        for next_stage in ("two", "one", "none"):
            server.do("clear @s")
            server.do("item replace entity @s hotbar.0 with dirt 64")
            server.act(("place", next_stage), lambda: (click(server, 0, 36), click(server, 0, 1, 1)))
            server.act(("wait",), lambda: None, 0.2)
            back = {"two": "one", "one": "two", "none": "one"}[next_stage]
            server.files(next_stage)
            server.watch("reload")
            server.act(("take", next_stage), lambda: click(server, 0, 0, 0, 1))
            server.act(("touch", next_stage), lambda: (click(server, 0, 36), click(server, 0, 1, 1)))
            server.act(("close",), lambda: server.client.send("container_close", var(0)))
            server.files(back)
            server.watch("reload")
            for x, name, slots, inventory in ((-2, "crafting", (1,), 37), (-1, "cutter", (0,), 29), (0, "smithing", (1, 0, 2), 31)):
                server.do("clear @s")
                server.do("item replace entity @s hotbar.0 with dirt 8")
                server.do("item replace entity @s hotbar.1 with stick 8")
                server.do("item replace entity @s hotbar.2 with coal 8")
                server.files(back)
                server.watch("reload")
                menu = menu % 100 + 1

                def fill():
                    use(server, x, menu)
                    server.idle(0.5)
                    for n, slot in enumerate(slots):
                        click(server, menu, inventory + n)
                        click(server, menu, slot, 1)
                        click(server, menu, inventory + n)
                    if name == "cutter":
                        server.client.send("container_button_click", var(menu) + var(0))
                server.act(("open", name, next_stage), fill, 1)
                result = {"crafting": 0, "cutter": 1, "smithing": 3}[name]
                server.files(next_stage)
                server.watch("reload")
                server.act(("take", name), lambda: click(server, menu, result, 0, 1))
                server.act(("again", name), lambda: [click(server, menu, slot) for slot in (inventory, slots[0], inventory)])
                server.act(("close", name), lambda: server.client.send("container_close", var(menu)))
            # A furnace part of the way through.
            server.files(back)
            server.watch("reload")
            server.do("setblock 1 -60 2 air")
            server.do('setblock 1 -60 2 furnace{Items:[{Slot:0b,id:"dirt",count:4},{Slot:1b,id:"coal",count:1}]}')
            server.idle(2)
            server.files(next_stage)
            server.watch("reload")
            server.command("data get block 1 -60 2 cooking_total_time")
            server.idle(10)
            server.command("data get block 1 -60 2 Items")
            server.files(back)
            server.watch("reload")
    finally:
        server.stop()


def joins(work, binary, out):
    """Someone configured before a reload and someone who left during one."""
    server = Reload(work / "server", out, binary, {"one": {"p": one(1)}, "two": {"p": one(2)}}, "one")
    try:
        server.join()
        server.command("recipe give @s t:only_1")
        server.command("advancement grant @s only t:only_1")
        server.leave()
        server.files("two")
        server.console("reload")
        server.idle(3)
        server.join()
        server.command("recipe give @s t:only_1")
        server.files("one")
        server.do("scoreboard objectives add o dummy")
        # A change of dimension and a death on the same tick as the reload.
        server.watch(["reload", "execute in the_nether run tp Alice 0 100 0"], 3)
        server.watch(["execute in overworld run tp Alice 0 -60 0", "reload"], 3)
        server.leave()
        server.join()
        server.logged(r"eload|ERROR|WARN|pack|dvancement|ecipe")
    finally:
        server.stop()


def found(work, binary, out):
    """When a reload turns on a pack nobody has mentioned."""
    a, b, c = small("a"), small("b"), small("c")
    stages = {"a": {"a": a}, "ab": {"a": a, "b": b}, "abc": {"a": a, "b": b, "c": c}, "none": {}}
    server = Reload(work / "server", out, binary, stages, "a")
    try:
        server.join()
        # Seen in the list before the reload, but never turned on or off.
        server.files("ab")
        server.command("datapack list")
        server.watch("reload")
        server.command("datapack list")
        # Turning another pack off is what writes a new one down as off.
        server.files("abc")
        server.do('datapack disable "file/a"')
        server.watch("reload")
        server.command("datapack list")
        server.lists()
        # Gone and back again, once enabled and once disabled.
        server.files("none")
        server.watch("reload")
        server.command("datapack list")
        server.lists()
        server.files("abc")
        server.watch("reload")
        server.command("datapack list")
        server.command("function p:x")
        server.lists()
        # Gone without a reload.
        server.files("ab")
        server.command("datapack list")
        server.value('datapack disable "file/c"')
        server.command("function p:x")
        server.logged(r"eload|ERROR|pack")
    finally:
        server.stop()


def scan(work, binary, out):
    """Which of the commands look at the folder again."""
    a, b, c = small("a"), small("b"), small("c")
    a |= {"a:no_recipe": "recipe give @a t:none", "a:no_advancement": "advancement grant @a only t:none"}
    stages = {"a": {"a": a}, "ab": {"a": a, "b": b}, "bc": {"b": b, "c": c}, "none": {}}
    server = Reload(work / "server", out, binary, stages, "a")
    try:
        server.join()
        server.command("function a:no_recipe")
        server.command("function a:no_advancement")
        server.files("ab")
        server.complete("datapack enable ")
        server.value('datapack enable "file/b"')
        server.lists()
        server.command("datapack list")
        server.value('datapack disable "file/b"')
        # One gone from the disk and one new.
        server.files("bc")
        server.value('datapack disable "file/a"')
        server.lists()
        server.complete("datapack enable ", "datapack disable ")
        server.value('datapack enable "file/c"')
        server.value('datapack enable "file/b"')
        server.lists()
        server.command("datapack list")
        server.command("function p:x")
        server.files("none")
        server.value('datapack enable "file/c"')
        server.value('datapack disable "file/b"')
        server.lists()
        server.logged(r"eload|ERROR|pack")
    finally:
        server.stop()


def blocks(work, binary, out):
    def files(edited):
        member = "dirt" if edited else "stone"
        changes = {
            "block/mineable/pickaxe": tag([member], True),
            "block/needs_diamond_tool": tag([member]),
            "block/climbable": tag([member]),
            "block/fall_damage_resetting": tag([member], True),
            "block/pathfinding/damaging": tag([member]),
            "block/occludes_vibration_signals": tag([member]),
            "block/enables_bubble_column_push_up": tag([member]),
            "fluid/bubble_column_can_occupy": tag(["water"] if edited else [], True),
            "fluid/supports_lily_pad": tag([] if edited else ["water"], True),
            "fluid/supports_frogspawn": tag([] if edited else ["water"], True),
            "fluid/supports_sugar_cane_adjacently": tag([] if edited else ["water"], True),
            "fluid/swimmable": tag(["lava"] if edited else ["water"], edited),
        }
        return {f"data/minecraft/tags/{name}.json": body for name, body in changes.items()}

    server = Reload(work / "server", out, binary, {"first": {"test": files(False)},
                    "edited": {"test": files(True)}}, "first")
    try:
        client = server.join()
        server.do("tp Alice 0.5 -60 0.5")
        server.do("gamemode survival Alice")
        server.do("fill 2 -60 3 5 -60 5 glass")
        server.do("setblock 6 -60 6 stone")
        # Keep drops out of pickup range even if they bounce towards Alice.
        server.do("fill 3 -60 -1 5 -60 1 glass")
        server.do("item replace entity Alice weapon.mainhand with iron_pickaxe")
        server.do("attribute Alice minecraft:block_break_speed base set 1000")
        for seq, change in enumerate([None, "reload", 'datapack disable "file/test"', 'datapack enable "file/test"']):
            if change == "reload":
                server.files("edited")
            if change:
                server.watch(change)
            for name in ["mineable/pickaxe", "incorrect_for_iron_tool", "climbable", "fall_damage_resetting",
                         "pathfinding/damaging", "occludes_vibration_signals"]:
                server.command(f"execute if block 6 -60 6 #minecraft:{name}")
            server.do("setblock 3 -60 4 air")
            server.do("setblock 3 -61 4 soul_sand")
            server.do("setblock 3 -60 4 water")
            server.do("setblock 4 -60 4 air")
            server.do("setblock 4 -61 4 dirt")
            server.do("setblock 4 -60 4 water")
            server.do("fill 7 -61 4 9 -61 4 water")
            for x, plant in enumerate(["lily_pad", "frogspawn", "sugar_cane"], 8):
                server.do(f"setblock {x} -60 4 air")
                server.do(f"setblock {x} -60 4 {plant}")
            server.do("fill 7 -60 5 10 -60 5 glass")
            server.do("fill 7 -60 5 10 -60 5 air")
            server.do("setblock 4 -60 0 stone")
            server.do("kill @e[type=item]")
            server.row("mine")
            server.flush()
            client.send("player_action", b"\0" + struct.pack(">Q", (4 << 38) | (-60 & 4095)) + b"\1" + var(seq + 1))
            server.idle(1.6)
            server.command("execute if block 4 -60 0 air")
            server.command("execute if entity @e[type=item,x=4,y=-60,z=0,distance=..2]")
            for x, plant in enumerate(["lily_pad", "frogspawn", "sugar_cane"], 8):
                server.command(f"execute if block {x} -60 4 {plant}")
            server.command("execute if block 3 -60 4 bubble_column")
            server.command("execute if block 4 -60 4 bubble_column")
            server.command('execute positioned 4 -60 4 if predicate {type:"minecraft:location_check",predicate:{fluid:{fluids:"#minecraft:swimmable"}}}')
    finally:
        server.stop()


def support(work, binary, out):
    """Recheck existing blocks across a tag swap with time stopped."""
    stages = {"first": {"test": {"data/minecraft/tags/block/beds.json": tag(["shulker_box"])}},
              "edited": {"test": {f"data/minecraft/tags/fluid/{name}.json": tag([], True)
                                  for name in ["bubble_column_can_occupy", "supports_lily_pad", "supports_frogspawn"]}}}
    server = Reload(work / "server", out, binary, stages, "first")

    def advance(count):
        server.do(f"tick step {count}")
        server.idle(count / 20 + 0.15)

    def plants():
        for x, level in enumerate([0, 1, 4, 7, 8], 2):
            for z, plant in [(1, "lily_pad"), (4, "frogspawn")]:
                server.do(f"setblock {x} -60 {z} air")
                server.do(f"setblock {x} -61 {z} water[level={level}]")
                server.do(f"setblock {x} -60 {z} {plant}")
                server.do(f"setblock {x} -60 {z+1} glass")
                server.do(f"setblock {x} -60 {z+1} air")
                server.command(f"execute if block {x} -60 {z} {plant}")

    def columns():
        for x in (3, 6):
            for y in range(-60, -55):
                server.command(f"execute if block {x} {y} 9 bubble_column")

    try:
        server.join()
        server.do("tp Alice 0.5 -60 0.5")
        server.do("tick freeze")
        server.do("setblock 2 -61 7 shulker_box")
        server.do("summon pig 2.5 -52 7.5 {Tags:[fall]}")
        server.do("fill 2 -60 8 7 -56 10 glass")
        for x in (3, 6):
            server.do(f"setblock {x} -61 9 soul_sand")
            server.do(f"fill {x} -60 9 {x} -56 9 water")
        advance(35)
        server.command("data get entity @e[tag=fall,limit=1] Health")
        columns()
        plants()
        server.files("edited")
        server.watch("reload")
        plants()
        server.do("setblock 2 -60 9 stone")
        server.do("setblock 6 -61 9 stone")
        columns()
        for _ in range(30):
            advance(1)
            columns()
        server.watch('datapack disable "file/test"')
        server.do("summon pig 2.5 -52 7.5 {Tags:[stock]}")
        advance(35)
        server.command("data get entity @e[tag=stock,limit=1] Health")
        plants()

        # Keep each pig on its own bed after the hit. No steps to jump up
        # and no running off the edge while we measure vertical motion.
        server.do("fill 7 -61 0 15 -61 9 air")
        drops = []
        for x, bed in [(9, "white_bed"), (12, "straw_bed")]:
            for z, part in [(2, "foot"), (6, "head")]:
                for offset, half in enumerate(["foot", "head"]):
                    server.do(f"setblock {x} -61 {z+offset} {bed}[part={half},facing=south] strict")
                label = f"{bed}_{part}"
                drops.append(label)
                at = z + (part == "head")
                server.command(f"execute if block {x} -61 {at} {bed}[part={part}]")
                server.do(f'summon pig {x+0.5} -52 {at+0.5} {{Tags:[{label}],'
                          'attributes:[{id:"minecraft:movement_speed",base:0d}]}')
        advance(14)
        for _ in range(8):
            advance(1)
            for label in drops:
                for field in ["Health", "Motion[1]"]:
                    server.command(f"data get entity @e[tag={label},limit=1] {field}")
    finally:
        server.stop()


MODES = {"support": support, "blocks": blocks, "tags": tags, "reload": reload, "broken": broken, "packs": packs, "menus": menus, "joins": joins, "found": found, "scan": scan}

if __name__ == "__main__":
    work = Path(sys.argv[1]).resolve()
    mode = sys.argv[2]
    work.mkdir(parents=True)
    assert version["pack_version"]["data_major"] == MAJOR, version
    with (work / f"{mode}.tsv").open("w") as out:
        MODES[mode](work, sys.argv[3] if len(sys.argv) > 3 else None, out)
