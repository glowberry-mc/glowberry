"""Record map modifiers, command stores and merchant packets on a flat world."""
import json
from pathlib import Path
import sys

from functions import FLAT
from trades import FARM, SET, Trades, group, trade


def modifiers(destination):
    return [{"type": "exploration_map", "destination": destination, "decoration": "village_plains",
             "skip_existing_chunks": False, "search_radius": 10},
            {"type": "filtered", "item_filter": {"predicates": {"minecraft:map_id": {}}},
             "on_fail": {"type": "discard"}}]


def record(folder, out):
    FLAT["generate-structures"] = "true"
    files = {FARM: group(["t:hit"], 1)}
    for part, name in zip(("buying", "uncommon", "common"), ("hit", "miss", "hit")):
        files[SET + f"wandering_trader/{part}.json"] = group(["t:" + name], 1)
    files[SET + "wandering_trader/uncommon.json"] = group(
        ["cartographer/3/emerald_and_compass_ocean_monument_map", "t:miss"], 2)
    for name, target in (("hit", "#minecraft:village"), ("miss", "minecraft:monument")):
        changes = modifiers(target)
        files[f"data/t/villager_trade/{name}.json"] = trade(
            "plains_village_map", given_item_modifier=changes,
            wants={"id": "stick", "count": {"type": "uniform", "min": 1, "max": 30}})
        entry = {"type": "item", "name": "plains_village_map", "modifier": changes}
        files[f"data/t/loot_table/{name}.json"] = json.dumps({
            "random_sequence": "t:sequence", "pools": [
                {"rolls": 1, "entries": [entry, entry]}]})
        files["t:" + name] = (
            "execute store success storage t:out ok int 1 store result storage t:out n int 1 "
            f"run loot insert 2 -60 0 loot t:{name}\n"
            "data modify storage t:out after set from block 2 -60 0 Items\n"
            "data modify storage t:out result set from storage t:out n")
    for table in ("blocks/dirt", "entities/pig"):
        files[f"data/minecraft/loot_table/{table}.json"] = files["data/t/loot_table/hit.json"]
    files["data/t/loot_table/pair.json"] = json.dumps({
        "random_sequence": "t:sequence", "pools": [
            {"rolls": 1, "entries": [{"type": "item", "name": "plains_village_map",
                                      "modifier": modifiers("#minecraft:village")}]},
            {"rolls": 1, "entries": [{"type": "item", "name": "stick",
                                      "modifier": {"type": "set_count", "count": {
                                          "type": "uniform", "min": 1, "max": 60}}}]}]})
    server = Trades(folder / "server", out, None, {"maps": {"p": files}}, "maps")
    try:
        server.join()
        server.watch("tp @s 0.5 -60 0.5")
        server.do("random reset t:sequence 42 false false")
        for name in ("hit", "miss"):
            server.do("setblock 2 -60 0 air")
            server.do("setblock 2 -60 0 barrel")
            server.command("function t:" + name)
            server.command("data get storage t:out")
            server.command("random value 1..1000000 t:sequence")
        for name in ("farmer", "wandering"):
            server.offers(name)
            server.command("random value 1..1000000 t:sequence")
        server.do("setblock 4 -60 4 dirt")
        server.do("summon pig 3 -60 3 {NoAI:1b}")
        for line, source in (
            ("give @s fish t:hit 1 -60 0", "entity @s Inventory[0]"),
            ("replace block 2 -60 0 container.0 mine 4 -60 4", "block 2 -60 0 Items[0]"),
            ("replace entity @s weapon.offhand kill @e[type=pig,limit=1]", "entity @s equipment.offhand"),
            ("spawn 6 -60 6 loot t:hit", "entity @e[type=item,sort=nearest,limit=1] Item"),
        ):
            server.do("data remove storage t:out map")
            server.do("execute store result storage t:out n int 1 run loot " + line)
            server.do(f"data modify storage t:out map set from {source}.components")
            server.command("data get storage t:out")
        for target in ("give @s", "insert 2 -60 0", "spawn 6 -60 6",
                       "replace entity @s weapon", "replace block 2 -60 0 container.0"):
            server.do(f"execute store result storage t:out n int 1 run loot {target} loot t:miss")
            server.command("data get storage t:out")
        server.do("random reset t:sequence 42 false false")
        server.do("setblock 2 -60 0 air")
        server.do("setblock 2 -60 0 barrel")
        for slot in (0, 2):
            server.do(f"loot replace block 2 -60 0 container.{slot} loot t:pair")
        server.do("data modify storage t:out pair set from block 2 -60 0 Items")
        server.command("data get storage t:out")
        server.command("random value 1..1000000 t:sequence")
    finally:
        server.stop()


if __name__ == "__main__":
    root = Path(sys.argv[1]).resolve()
    root.mkdir(parents=True, exist_ok=True)
    with (root / "maps.tsv").open("w") as output:
        record(root, output)
