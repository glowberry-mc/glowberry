"""Record merchant menus before and after changing trade packs on vanilla."""
import io
import json
from pathlib import Path
import sys

from functions import Probe
from reload import Reload, WATCHED, tag, var
from tick_end import data, number

SET = "data/minecraft/trade_set/"
FARM = SET + "farmer/level_1.json"
TAG = "data/minecraft/tags/villager_trade/farmer/level_1.json"
NEW = "data/t/villager_trade/stone.json"
WHEAT = "data/minecraft/villager_trade/farmer/1/wheat_emerald.json"


def trade(item, **fields):
    return json.dumps({"wants": {"id": "stick"}, "gives": {"id": item}, **fields})


def group(trades, amount=2):
    return json.dumps({"trades": trades, "amount": amount, "random_sequence": "t:sequence"})


first = {NEW: trade("diamond", additional_wants={"id": "coal"}, xp=7, max_uses=13, reputation_discount=0.2),
         WHEAT: trade("apple"), FARM: group("#t:all"),
         "data/t/tags/villager_trade/all.json": tag(["#t:one", "farmer/1/wheat_emerald"]),
         "data/t/tags/villager_trade/one.json": tag(["t:stone"])}
extended = {NEW: trade("gold_ingot"), TAG: tag(["t:stone"]), FARM: group("#farmer/level_1", 6)}
wandering = {SET + f"wandering_trader/{part}.json": group(["t:stone"], 1)
             for part in ("buying", "uncommon", "common")}
stages = {
    "first": first,
    "edit": first | {NEW: trade("dirt"), FARM: group(["farmer/1/carrot_emerald"])},
    "retag": first | {"data/t/tags/villager_trade/all.json": tag(["farmer/1/carrot_emerald"], True)},
    "extended": extended,
    "removed": {FARM: group(["farmer/1/carrot_emerald"])},
    "empty": {FARM: group([])},
    "wandering": {NEW: trade("sugar"), **wandering},
    "missing": {FARM: group(["t:gone"])},
    "broken": {NEW: "{"},
    "inline": {NEW: trade("diamond", merchant_predicate={"type": "entity_properties", "entity": "this",
                                                       "predicate": {"entity_type": "villager"}},
                          given_item_modifier={"type": "set_count", "count": {"type": "uniform", "min": 3, "max": 3}},
                          wants={"id": "stick", "count": {"type": "uniform", "min": 2, "max": 2}}),
               FARM: group(["t:stone"])},
    "costs": {
        FARM: group(["t:stone", "t:levels", "t:double"], 3),
        NEW: trade("enchanted_book", wants={"id": "emerald", "count": 0}, additional_wants={"id": "book"},
                   given_item_modifier={"type": "enchant_randomly", "only_compatible": False, "options": ["mending"],
                                        "include_additional_cost_component": True}),
        "data/t/villager_trade/levels.json": trade("iron_sword", given_item_modifier={
            "type": "enchant_with_levels", "options": ["sharpness"], "levels": 8,
            "include_additional_cost_component": True}),
        "data/t/villager_trade/double.json": trade("enchanted_book", double_trade_price_enchantments=["unbreaking"],
            given_item_modifier={"type": "enchant_randomly", "only_compatible": False, "options": ["unbreaking"],
                                 "include_additional_cost_component": True}),
    },
    "overflow": {
        FARM: group(["t:stone", "t:huge", "t:sum"], 3),
        NEW: trade("apple"),
        "data/t/villager_trade/huge.json": trade("enchanted_book",
            gives={"id": "enchanted_book", "components": {"stored_enchantments": {"mending": 1}}},
            double_trade_price_enchantments=["mending"], given_item_modifier={
                "type": "enchant_with_levels", "levels": 1500000000, "include_additional_cost_component": True}),
        "data/t/villager_trade/sum.json": trade("iron_sword", wants={"id": "stick", "count": 2147483647},
            given_item_modifier={"type": "enchant_with_levels", "levels": 8, "include_additional_cost_component": True}),
    },
    "clear_cost": {
        FARM: group(["t:stone"], 1),
        NEW: trade("iron_sword", given_item_modifier=[
            {"type": "enchant_with_levels", "levels": 8, "include_additional_cost_component": True},
            {"type": "set_components", "components": {"!minecraft:additional_trade_cost": {}}}]),
    },
    "modifier": {NEW: trade("diamond", given_item_modifier="t:two"),
                 FARM: group(["t:stone"]),
                 "data/t/item_modifier/two.json": json.dumps({"type": "set_count", "count": "t:n"}),
                 "data/t/context_int_provider/n.json": json.dumps(2)},
}
WATCHED.update(("add_entity", "merchant_offers"))
types = json.loads((data / "reports/registries.json").read_text())["minecraft:entity_type"]["entries"]


class Trades(Reload):
    def packet(self, phase, name, body):
        if name == "add_entity":
            stream = io.BytesIO(body)
            entity = number(stream)
            stream.read(16)
            if number(stream) in [types["minecraft:" + t]["protocol_id"] for t in ("villager", "wandering_trader")]:
                self.entity = entity
        elif name == "merchant_offers":
            self.menu = body
        else:
            super().packet(phase, name, body)

    def offers(self, stage, existing=None):
        self.menu = b""
        if existing is None:
            self.entity = None
            who = "wandering_trader" if stage == "wandering" else "villager"
            self.watch(f'summon {who} 1 -60 0.5 {{NoAI:1b,VillagerData:{{profession:"minecraft:farmer",level:1,type:"minecraft:plains"}}}}')
            assert self.entity is not None
        entity = existing or self.entity
        self.act(("open", stage), lambda: self.client.send("interact", var(entity) + bytes(3)))
        self.row("offers", stage, self.menu.hex())
        print("offers", stage, self.menu.hex(), flush=True)
        if self.menu:
            self.client.send("container_close", self.menu[:1])
        return entity


def record(work, out):
    server = Trades(work / "server", out, None, {k: {"p": v} for k, v in stages.items()}, "first")
    try:
        server.join()
        server.watch("tp @s 0.5 -60 0.5")
        original = server.offers("first")
        server.do("tag @e[type=villager] add original")
        for stage in ("edit", "retag", "removed"):
            server.files(stage)
            server.watch("reload")
            server.offers("reload_" + stage)
        server.offers("existing", original)
        server.watch("kill @e[type=villager,tag=!original]", 1.5)
    finally:
        server.stop()
    for stage in ("removed", "extended", "empty", "wandering", "inline", "costs", "overflow", "clear_cost", "modifier", "missing", "broken"):
        server.files(stage)
        server.row("restart", stage)
        server.entity = None
        Probe.__init__(server, server.work, out, None, None)
        try:
            try:
                server.ready()
            except RuntimeError:
                server.row("refused", stage)
                print("refused", stage)
                continue
            server.join()
            server.watch("tp @s 0.5 -60 0.5")
            if stage == "removed":
                assert server.entity is not None
                server.offers("saved", server.entity)
            server.offers(stage)
        finally:
            server.stop()


if __name__ == "__main__":
    folder = Path(sys.argv[1]).resolve()
    folder.mkdir(parents=True, exist_ok=True)
    with (folder / "trades.tsv").open("w") as output:
        record(folder, output)
