"""Record loot tables, predicates and item modifiers from data packs on offline dedicated servers.

Usage: loot.py <fresh directory> <mode> [server binary]
See MODES at the end for the modes. Set GLOWBERRY_SERVER_JAR to use another
jar. Give a server binary to drive it instead of vanilla.

Rows are those of data_commands.py and reload.py.
"""
import json
from pathlib import Path
import re
import struct
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from data_commands import DOC, session  # noqa: E402
from reload import MAJOR, Reload  # noqa: E402
from tick_end import var  # noqa: E402


def table(*entries, rolls=1, **more):
    return {"pools": [{"rolls": rolls, "entries": [item(e) if isinstance(e, str) else e for e in entries]}], **more}


def item(name, count=None, **more):
    entry = {"type": "item", "name": name, **more}
    if count is not None:
        entry["modifier"] = {"type": "set_count", "count": count}
    return entry


def files(**kinds):
    """Pack files by kind, with ids in `t` unless they name a namespace."""
    out = {}
    for kind, named in kinds.items():
        for name, body in named.items():
            space, path = name.split(":") if ":" in name else ("t", name)
            out[f"data/{space}/{kind}/{path}.json"] = body if isinstance(body, str) else json.dumps(body)
    return out


def nested(kind, wrap, leaf, depth):
    for _ in range(depth):
        leaf = wrap(leaf)
    return files(**{kind: {"x": leaf}})


CHANCE = {"type": "random_chance", "chance": 1}
COUNT = {"type": "set_count", "count": 3}


def loot(**named):
    return files(loot_table=named)


def ref(name):
    return {"type": "loot_table", "value": name}


# One mistake each, or what might be one.
BROKEN = {
    "table_json": loot(x="{"),
    "table_blank": loot(x=""),
    "table_list": loot(x=[]),
    "table_empty": loot(x={}),
    "table_comment": loot(x='{/* c */}'),
    "table_comma": loot(x='{"pools":[],}'),
    "table_pools": loot(x={"pools": {}}),
    "table_type": loot(x={"type": "t:none", "pools": []}),
    "table_type_word": loot(x={"type": "Bad Id", "pools": []}),
    "table_sequence": loot(x={"random_sequence": "Bad Id"}),
    "table_extra": loot(x={"more": 1}),
    "table_functions": loot(x={"functions": [{"function": "nope"}]}),
    "table_modifier": loot(x={"modifier": {"type": "nope"}}),
    "pool_rolls": loot(x={"pools": [{"entries": []}]}),
    "pool_entries": loot(x={"pools": [{"rolls": 1}]}),
    "entry_type": loot(x=table({"type": "nope"})),
    "entry_item": loot(x=table("nope")),
    "entry_air": loot(x=table("air")),
    "entry_weight": loot(x=table({"type": "item", "name": "stone", "weight": 0})),
    "entry_weight_minus": loot(x=table({"type": "item", "name": "stone", "weight": -1})),
    "entry_tag": loot(x=table({"type": "tag", "items": "#t:none", "expand": True})),
    "entry_dynamic": loot(x=table({"type": "dynamic", "name": "nope"})),
    "children_dead": loot(x=table({"type": "alternatives", "children": [item("stone"), item("dirt")]})),
    "children_none": loot(x=table({"type": "alternatives", "children": []})),
    "table_missing": loot(x=table(ref("t:gone"))),
    "table_forward": loot(x=table(ref("t:y")), y=table("stone")),
    "table_inline": loot(x=table(ref(table("stone")))),
    "table_self": loot(x=table(ref("t:x"))),
    "table_cycle": loot(x=table(ref("t:y")), y=table(ref("t:x"))),
    "table_cycle_set": loot(x=table({"type": "item", "name": "chest", "modifier": {"type": "set_loot_table", "loot_table_id": "t:x"}})),
    "table_cycle_contents": loot(x=table({"type": "item", "name": "chest", "modifier": {
        "type": "set_contents", "component": "container", "entries": [ref("t:x")]}})),
    "table_nested_broken": loot(x=table(ref("t:y")), y="{"),
    "table_two_broken": loot(x="{", y={"pools": {}}),
    "table_context": loot(x={"type": "block", **table(item("stone", condition={"type": "killed_by_player"}))}),
    "table_context_entity": loot(x={"type": "entity", **table(item("stone", condition={"type": "match_block", "predicate": {}}))}),
    "table_context_chest": loot(x={"type": "chest", **table(item("stone", condition={"type": "match_tool", "predicate": {}}))}),
    "table_context_survives": loot(x={"type": "chest", **table(item("stone", condition={"type": "survives_explosion"}))}),
    "table_context_none": loot(x=table(item("stone", condition={"type": "killed_by_player"}))),
    "table_context_empty": loot(x={"type": "empty", **table(item("stone", condition={"type": "location_check", "predicate": {}}))}),
    "table_context_this": loot(x={"type": "chest", **table(item("stone", condition={
        "type": "entity_properties", "entity": "attacker", "predicate": {}}))}),
    "table_context_name": loot(x={"type": "chest", **table(item("stone", modifier={"type": "copy_name", "source": "block_entity"}))}),
    "table_context_ref": files(loot_table={"x": {"type": "chest", **table(item("stone", condition="t:p"))}},
                               predicate={"p": {"type": "killed_by_player"}}),
    "table_context_nested": loot(x={"type": "chest", **table(ref("t:y"))}, y={"type": "entity", **table(item("stone", condition={"type": "killed_by_player"}))}),
    "table_context_nested_none": loot(x={"type": "chest", **table(ref("t:y"))}, y=table(item("stone", condition={"type": "killed_by_player"}))),
    "table_predicate_missing": loot(x=table(item("stone", condition="t:gone"))),
    "table_modifier_missing": loot(x=table(item("stone", modifier="t:gone"))),
    "table_provider_missing": loot(x=table("stone", rolls="t:gone")),
    "table_predicate_broken": files(loot_table={"x": table(item("stone", condition="t:p"))}, predicate={"p": "{"}),
    "predicate_json": files(predicate={"p": "{"}),
    "predicate_empty": files(predicate={"p": {}}),
    "predicate_list": files(predicate={"p": [CHANCE, CHANCE]}),
    "predicate_type": files(predicate={"p": {"type": "nope"}}),
    "predicate_field": files(predicate={"p": {"type": "random_chance"}}),
    "predicate_string": files(predicate={"p": '"t:q"', "q": CHANCE}),
    "predicate_missing": files(predicate={"p": {"type": "inverted", "term": "t:gone"}}),
    "predicate_self": files(predicate={"p": {"type": "inverted", "term": "t:p"}}),
    "predicate_cycle": files(predicate={"p": {"type": "inverted", "term": "t:q"}, "q": {"type": "any_of", "terms": ["t:p"]}}),
    "predicate_string_self": files(predicate={"p": '"t:p"'}),
    "modifier_json": files(item_modifier={"m": "{"}),
    "modifier_empty": files(item_modifier={"m": {}}),
    "modifier_list": files(item_modifier={"m": [COUNT, COUNT]}),
    "modifier_list_empty": files(item_modifier={"m": []}),
    "modifier_type": files(item_modifier={"m": {"type": "nope"}}),
    "modifier_field": files(item_modifier={"m": {"type": "set_count"}}),
    "modifier_string": files(item_modifier={"m": '"t:n"', "n": COUNT}),
    "modifier_missing": files(item_modifier={"m": {"type": "sequence", "functions": ["t:gone"]}}),
    "modifier_self": files(item_modifier={"m": {"type": "sequence", "functions": ["t:m"]}}),
    "modifier_cycle": files(item_modifier={"m": ["t:n"], "n": ["t:m"]}),
    "modifier_condition": files(item_modifier={"m": COUNT | {"condition": "t:gone"}}),
    "modifier_context": files(item_modifier={"m": {"type": "copy_name", "source": "block_entity"}}),
    "modifier_table": files(item_modifier={"m": {"type": "set_loot_table", "loot_table_id": "t:gone"}}),
    "int_json": files(context_int_provider={"i": "{"}),
    "int_type": files(context_int_provider={"i": {"type": "nope"}}),
    "int_plain": files(context_int_provider={"i": 3}),
    "int_self": files(context_int_provider={"i": {"type": "sum", "summands": ["t:i", 1]}}),
    "int_missing": files(context_int_provider={"i": {"type": "sum", "summands": ["t:gone", 1]}}),
    "float_type": files(context_float_provider={"f": {"type": "nope"}}),
    "float_self": files(context_float_provider={"f": {"type": "sum", "summands": ["t:f", 1]}}),
    "advancement_missing": files(advancement={"a": {"criteria": {"c": {"trigger": "tick", "conditions": {"player": "t:gone"}}}}}),
    "advancement_reward": files(advancement={"a": {"criteria": {"c": {"trigger": "tick"}}, "rewards": {"loot": ["t:gone"]}}}),
    "enchantment_item": loot(x=table(item("stone", modifier={"type": "set_enchantments", "enchantments": {"nope": 1}}))),
    "depth_predicate": nested("predicate", lambda x: {"type": "inverted", "term": x}, CHANCE, 200),
    "depth_predicate_deep": nested("predicate", lambda x: {"type": "inverted", "term": x}, CHANCE, 2000),
    "depth_table": nested("loot_table", lambda x: table(ref(x)), {}, 100),
    "stock_block": files(loot_table={"minecraft:blocks/stone": "{"}),
    "stock_block_type": files(loot_table={"minecraft:blocks/stone": {"type": "entity", **table("dirt")}}),
    "stock_block_context": files(loot_table={"minecraft:blocks/stone": table(item("dirt", condition={"type": "killed_by_player"}))}),
    "stock_filter": {"meta": {"pack": {"description": "f", "min_format": MAJOR, "max_format": MAJOR},
                              "filter": {"block": [{"path": "^loot_table/blocks/stone\\.json$"}]}}},
    "stock_filter_used": {"meta": {"pack": {"description": "f", "min_format": MAJOR, "max_format": MAJOR},
                                   "filter": {"block": [{"path": "^loot_table/gameplay/fishing/fish\\.json$"}]}}},
    "stock_filter_predicate": {"meta": {"pack": {"description": "f", "min_format": MAJOR, "max_format": MAJOR},
                                        "filter": {"block": [{"path": "^predicate/tool/can_shear\\.json$"}]}}},
}


def broken(work, binary, out, only=None):
    """Each kind of mistake reloaded, with what the log says of it."""
    cases = {name: more for name, more in BROKEN.items() if not only or re.search(only, name)}
    server = Reload(work / "server", out, binary, {"good": {}} | {name: {"p": more} for name, more in cases.items()}, "good")
    try:
        server.join()
        for name in cases:
            server.row("case", name)
            server.flush()
            print("==", name)
            mark = (server.work / "console.log").stat().st_size
            server.files(name)
            server.watch("reload", 0.1)
            for line in ("loot give @s loot t:x", "execute if predicate t:p", "item modify entity @s hotbar.0 t:m"):
                if f"/{line[-1]}.json" in " ".join(cases[name]):
                    server.do("item replace entity @s hotbar.0 with stone")
                    server.value(line)
            server.flush()
            log = (server.work / "console.log").read_bytes()[mark:].decode(errors="replace")
            for line in log.splitlines():
                line = re.sub(r"^\[[\d:]+\] \[[^\]]*/(\w+)\]: ", r"\1 ", line)
                if not re.match(r"\s*(at |\.\.\.)|INFO|WARN Can't keep up|$", line):
                    server.row("log", line)
                    print("   log", line[:600])
    finally:
        server.stop()



# A stack behind each `=`, and modifiers that are tried on it one after another.
MODIFIERS = r"""
= stone
set_name,name:{nbt:"Tags",entity:"@s",interpret:true},entity:this|set_name,name:{nbt:"Pos",entity:"@s",interpret:true},entity:this
set_name,name:{nbt:"SelectedItem",entity:"@s",interpret:true},entity:this|set_name,name:{nbt:"SelectedItem.components.minecraft:custom_data",entity:"@s",interpret:true},entity:this
set_name,name:{nbt:"Tags[]",source:"entity",entity:"@s"},entity:this|set_name,name:{nbt:"Tags[]",entity:"@s",block:"~ ~ ~"},entity:this
set_name,name:{nbt:"Tags[]",entity:"@s",storage:"p:d"},entity:this|set_name,name:{nbt:"Tags[]",source:"storage",entity:"@s",storage:"p:d"},entity:this
= stone[custom_data={rows:[{text:"ok"},{x:1},{text:"later"}]}]
set_name,name:{nbt:"SelectedItem.components.'minecraft:custom_data'.rows[]",entity:"@s",interpret:true},entity:this
= stone
set_name,name:{nbt:"Tags[]",entity:"@s"},entity:this|set_name,name:{nbt:"Tags[0]",entity:"@s",plain:true},entity:this
set_name,name:{nbt:"SelectedItem.id",entity:"@s"},entity:this|set_name,name:{nbt:"XpLevel",entity:"@s"},entity:this
set_name,name:{nbt:"Missing",entity:"@s"},entity:this|set_name,name:{nbt:"Tags[]",entity:"@s",interpret:true},entity:this
set_name|set_name,name:"X"|set_name,name:{selector:"@s"}|set_name,name:{selector:"@s"},entity:this|set_name,name:"X",target:nope
set_name,name:"X",target:item_name|set_name,name:"X",entity:nope|set_name,name:{text:"r",color:red},target:item_name
= stone
set_lore,lore:["a","b"],mode:nope|set_lore,lore:["a","b"],mode:replace_all|set_lore,lore:["c"],mode:{type:append}|set_lore,lore:["c"],mode:append
set_lore,lore:["d"],mode:insert|set_lore,lore:["d"],mode:insert,offset:1|set_lore,lore:["e"],mode:replace_section
set_lore,lore:["f"],mode:replace_section,offset:1,size:2|set_lore,lore:["f"],mode:insert,offset:99|set_lore,lore:["g"],mode:insert,offset:-1
set_lore,lore:["h"],mode:replace_section,offset:99|set_lore,lore:["h","i","j"],mode:replace_section,offset:0,size:99|set_lore,lore:[],mode:replace_all
set_lore,lore:[{selector:"@s"}],mode:append,entity:this|set_lore,mode:append|set_lore,lore:["a"]
= stone
set_attributes,modifiers:[{}]|set_attributes,modifiers:[{id:"p:a",attribute:armor,operation:add_value,amount:3,slot:mainhand}]
set_attributes,modifiers:[{id:"p:b",attribute:armor,operation:add_value,amount:{type:uniform,min:1,max:1},slot:[head]}],replace:false
set_attributes,modifiers:[{id:"p:b",attribute:armor,operation:nope,amount:1,slot:head}]|set_attributes,modifiers:[{id:"p:c",attribute:nope,operation:add_value,amount:1,slot:head}]
set_attributes,modifiers:[{id:"p:c",attribute:armor,operation:add_multiplied_base,amount:0.5,slot:any}],replace:true
= iron_sword
set_attributes,modifiers:[{id:"p:a",attribute:armor,operation:add_value,amount:3,slot:mainhand}],replace:false
= stone
set_custom_data,tag:{a:1}|set_custom_data,tag:"{b:2}"|set_custom_data,tag:5|set_custom_data,tag:{a:{c:3}}|set_custom_data,tag:{a:{d:4}}|set_custom_data,tag:"{"|set_custom_data
= stone
set_custom_model_data,floats:{}|set_custom_model_data,floats:{values:[1.5,{type:uniform,min:2,max:2}],mode:replace_all},flags:{values:[true],mode:append},strings:{values:["a"],mode:append},colors:{values:[5,[1.0,0.5,0.0]],mode:append}
set_custom_model_data,floats:{values:[9],mode:insert,offset:1}|set_custom_model_data|set_custom_model_data,colors:{values:["x"],mode:append}
= diamond_sword
toggle_tooltips,toggles:{"minecraft:damage":false}|toggle_tooltips,toggles:{"minecraft:nope":false}|toggle_tooltips,toggles:{}|toggle_tooltips,toggles:{"minecraft:damage":true}
toggle_tooltips,toggles:{enchantments:false,lore:false}|toggle_tooltips
= diamond_sword[damage=100,lore=["l"]]
set_components,components:{"!minecraft:lore":{},"minecraft:max_stack_size":3}|set_components,components:{"minecraft:nope":3}|set_components,components:{lore:["k"]}
set_components,components:{"!damage":{}}|set_components,components:{max_damage:"x"}|set_components
= diamond_sword[damage=100]
set_damage,damage:0.5|set_damage,damage:0.25,add:true|set_damage,damage:-0.25,add:true|set_damage,damage:5|set_damage,damage:-5|set_damage,damage:"x"|set_damage
= diamond_sword[unbreakable={}]
set_damage,damage:0.5
= stone
set_damage,damage:0.5
= diamond_sword
set_enchantments,enchantments:{sharpness:3,mending:300}|set_enchantments,enchantments:{sharpness:2},add:true|set_enchantments,enchantments:{sharpness:-2},add:true
set_enchantments,enchantments:{sharpness:0}|set_enchantments,enchantments:{nope:3}|set_enchantments|set_enchantments,enchantments:{fortune:{type:uniform,min:2,max:2}}
= book
set_enchantments,enchantments:{sharpness:3}|set_enchantments,enchantments:{sharpness:1},add:true
= book 5
enchant_randomly,options:sharpness|enchant_randomly,options:"#nope"|enchant_randomly,options:nope
= stone
enchant_randomly,options:mending|enchant_randomly,options:mending,only_compatible:false|enchant_with_levels,levels:30,options:nope|enchant_with_levels
= diamond_sword
enchant_with_levels,levels:30,options:mending|enchant_with_levels,levels:1,options:"sharpness"|enchant_with_levels,levels:30,options:"#nope"
= stone
copy_custom_data,source:this,ops:[{}]|copy_custom_data,source:this,ops:[{source:Health,target:hp,op:nope}]|copy_custom_data,source:this,ops:[{source:Health,target:hp,op:replace}]
copy_custom_data,source:{type:storage,source:"p:d"},ops:[{source:"n",target:"a.b",op:replace},{source:"lc",target:"l",op:append},{source:c,target:m,op:merge}]
copy_custom_data,source:{type:storage,source:"p:d"},ops:[{source:"li",target:"l",op:append},{source:n,target:"l",op:append},{source:n,target:"a",op:append},{source:n,target:m,op:merge}]
copy_custom_data,source:{type:storage,source:"p:d"},ops:[{source:"{}",target:"{}",op:merge}]|copy_custom_data,source:{type:storage,source:"p:none"},ops:[{source:"n",target:"q",op:replace}]
copy_custom_data,source:{type:storage,source:"p:d"},ops:[{source:"li[]",target:"r",op:replace},{source:"li[]",target:"s",op:append},{source:"nope",target:"t",op:replace}]
copy_custom_data,source:nope,ops:[]|copy_custom_data,source:{type:context,target:this},ops:[{source:Tags,target:tags,op:replace}]|copy_custom_data,source:this,ops:[{source:"a[",target:b,op:replace}]
= stone
copy_name,source:nope|copy_name,source:this|copy_name,source:block_entity|copy_name,source:tool|copy_name,source:attacker|copy_name
= stone
copy_components,source:nope|copy_components,source:this|copy_components,source:this,include:[custom_name],exclude:[lore]|copy_components,source:tool|copy_components,source:block_entity|copy_components,source:this,include:[nope]
= stone 7
filtered,item_filter:{items:"diamond_sword"},on_pass:{type:set_count,count:2}|filtered,item_filter:{items:stone},on_pass:{type:set_count,count:2},on_fail:[{type:set_count,count:3}]
filtered,item_filter:{items:nope}|filtered,item_filter:{nope:1},on_pass:{type:discard}|filtered,item_filter:[]|filtered
= stone 7
limit_count,limit:1|limit_count,limit:{min:4}|limit_count,limit:{max:{type:uniform,min:2,max:2}}|limit_count,limit:"x"|limit_count,limit:{max:0}
= stone 7
set_count,count:3|set_count,count:3,add:true|set_count,count:-1,add:true|set_count,count:200|set_count,count:64,add:true|set_count,count:2.5|set_count,count:{type:uniform,min:3,max:3}
set_count,count:2,add:true,condition:{type:inverted,term:{type:random_chance,chance:1}}|set_count,count:2,add:true,condition:{type:random_chance,chance:1}|set_count,count:9,condition:[]
set_count,count:9,condition:"tool/can_shear"|set_count,count:9,condition:"p:nope"|set_count,count:0|set_count,count:5
= stone 7
set_count,count:-3
= diamond_sword
set_count,count:5
= stone 7
apply_bonus,enchantment:fortune,formula:nope|apply_bonus,enchantment:nope,formula:ore_drops|apply_bonus,enchantment:fortune,formula:uniform_bonus_count|apply_bonus,enchantment:fortune,formula:ore_drops
apply_bonus,enchantment:fortune,formula:uniform_bonus_count,parameters:{}|apply_bonus,enchantment:fortune,formula:binomial_with_bonus_count,parameters:{}
apply_bonus,enchantment:fortune,formula:binomial_with_bonus_count,parameters:{extra:3,probability:1.0}|apply_bonus,enchantment:fortune,formula:uniform_bonus_count,parameters:{bonusMultiplier:1}
explosion_decay|enchanted_count_increase,enchantment:looting,count:5|enchanted_count_increase,enchantment:nope,count:5|enchanted_count_increase,enchantment:looting
= stone
copy_state,block:nope,properties:[]|copy_state,block:furnace,properties:[nope]|copy_state,block:furnace,properties:[lit]
= map
exploration_map,destination:nope|exploration_map,destination:"#nope"|exploration_map,destination:"#on_treasure_maps",zoom:900|exploration_map,destination:"#on_treasure_maps",decoration:nope
= chest
set_loot_table,loot_table_id:"chests/igloo_chest"|set_loot_table,loot_table_id:"chests/igloo_chest",seed:7|set_loot_table,loot_table_id:"p:nope",seed:5|set_loot_table,loot_table_id:5
= stone[custom_name="N",lore=["l"]] 5
set_item,item:dirt|set_item,item:nope|set_item,item:air|set_item,item:diamond_sword
= goat_horn
set_instrument,options:"#nope"|set_instrument,options:ponder_goat_horn|set_instrument,options:seek_goat_horn|set_instrument,options:nope|set_instrument,options:[yearn_goat_horn]
= stone
set_instrument,options:seek_goat_horn
= firework_rocket
set_fireworks,flight_duration:3|set_fireworks,flight_duration:300|set_fireworks,flight_duration:{type:uniform,min:1,max:1}|set_fireworks,explosions:[]
set_fireworks,explosions:{values:[{shape:star,colors:[I;5]}],mode:append}|set_fireworks,explosions:{values:[{shape:star}]}|set_fireworks,explosions:{values:[{shape:burst}],mode:insert,offset:0},flight_duration:2
= stone
set_fireworks|set_fireworks,explosions:{values:[{shape:star}],mode:append}
= firework_star
set_firework_explosion,shape:nope|set_firework_explosion,shape:star,colors:[I;5],fade_colors:[I;6],trail:true,twinkle:true|set_firework_explosion,trail:false|set_firework_explosion,colors:[7,8]
= potion
set_potion,id:poison|set_potion,id:nope|set_random_potion,options:poison|set_random_potion,options:"#nope"|set_random_potion,options:nope|set_random_potion,options:[swiftness]
= stone
set_potion,id:poison
= suspicious_stew
set_stew_effect,effects:[]|set_stew_effect,effects:[{}]|set_stew_effect,effects:[{type:poison,duration:5}]|set_stew_effect,effects:[{type:nope,duration:5}]|set_stew_effect
set_stew_effect,effects:[{type:saturation,duration:5.6},{type:saturation,duration:5}]|set_stew_effect,effects:[{type:saturation,duration:5.6}]
= stone
set_stew_effect,effects:[{type:poison,duration:5}]
= ominous_bottle
set_ominous_bottle_amplifier,amplifier:9|set_ominous_bottle_amplifier,amplifier:-3|set_ominous_bottle_amplifier,amplifier:2
= leather_helmet
set_random_dyes,number_of_dyes:0|set_random_dyes
= stone
set_random_dyes,number_of_dyes:1
= beef 3
furnace_smelt|furnace_smelt
= cobblestone 3
furnace_smelt,use_input_count:false
= diamond 3
furnace_smelt
= beef[custom_name="B"] 3
furnace_smelt,use_input_count:true
= written_book[written_book_content={title:"t",author:"a",pages:["x"]}]
set_book_cover,title:"T",author:"A",generation:1|set_book_cover,generation:9|set_book_cover,title:"0123456789012345678901234567890123456789"|set_book_cover,title:{raw:"T",filtered:"F"}|set_book_cover
set_written_book_pages,pages:["a","b"],mode:append|set_written_book_pages,pages:[{selector:"@s"}],mode:replace_all|set_written_book_pages,pages:[{raw:"p",filtered:"q"}],mode:insert,offset:0
= stone
set_book_cover,author:"A"
= stone
set_written_book_pages,pages:["a"],mode:append
= writable_book
set_writable_book_pages,pages:["a","b"],mode:append|set_writable_book_pages,pages:[{raw:"a"}],mode:replace_all|set_writable_book_pages,pages:[5],mode:append|set_writable_book_pages,pages:["c"],mode:insert,offset:0
= shulker_box[container=[{slot:0,item:{id:stone,count:3}},{slot:5,item:{id:diamond_sword}}]]
modify_contents,component:container,modifier:{type:set_count,count:9}|modify_contents,component:nope,modifier:{type:set_count,count:9}|modify_contents,component:bundle_contents,modifier:{type:set_count,count:9}
modify_contents,component:charged_projectiles,modifier:{type:set_count,count:9}|modify_contents,component:container,modifier:{type:filtered,item_filter:{items:stone},on_pass:{type:discard}}
set_contents,component:container,entries:[{type:item,name:dirt},{type:item,name:dirt}]|set_contents,component:bundle_contents,entries:[{type:item,name:dirt},{type:item,name:dirt}]
set_contents,component:charged_projectiles,entries:[{type:item,name:arrow}]|set_contents,component:lore,entries:[]|set_contents,component:container,entries:[]|set_contents,component:container,entries:[{type:loot_table,value:"p:nope"}]
= bundle[bundle_contents=[{id:stone,count:3},{id:dirt,count:2}]]
modify_contents,component:bundle_contents,modifier:{type:set_count,count:9}|modify_contents,component:bundle_contents,modifier:{type:set_count,count:99}
set_contents,component:container,entries:[{type:item,name:stone,modifier:{type:set_count,count:200}}]
= white_banner
set_banner_pattern,patterns:[{pattern:cross,color:red}],append:true|set_banner_pattern,patterns:[{pattern:creeper,color:red}],append:true|set_banner_pattern,patterns:[{pattern:creeper,color:blue}],append:false
set_banner_pattern,patterns:[{pattern:nope,color:red}],append:false|set_banner_pattern,patterns:[],append:false|set_banner_pattern,patterns:[]
= player_head
fill_player_head,entity:this|fill_player_head,entity:attacker|fill_player_head,entity:nope
= stone
fill_player_head,entity:this
= stone 4
sequence|sequence,functions:[]|sequence,functions:[{type:set_count,count:2},{type:set_name,name:"S"}]|sequence,functions:[{type:set_count,count:2},{type:discard}]|discard|set_name,name:"gone"
= stone 4
nope|discard,condition:{type:random_chance,chance:0}
= stone 4
reference,name:"p:x"
"""


@session()
def modifiers(p):
    """Every item modifier written out in place, and the stack it leaves."""
    p.freeze()
    p.do("tag Alice add who")
    p.do("tag Alice add second")
    p.do(f"data merge storage p:d {DOC}")
    for line in MODIFIERS.strip().splitlines():
        if line.startswith("= "):
            held = line[2:]
            p.do(f"item replace entity Alice hotbar.0 with {held}")
            continue
        for each in line.split("|"):
            p.value(f"item modify entity Alice hotbar.0 {{type:{each}}}")
            p.show("entity Alice", "Inventory[{Slot:0b}]")


PREDICATES = r"""
nope|all_of|any_of|damage_source_properties|enchantment_active_check|entity_properties|entity_scores|environment_attribute_check|float_value_check
int_value_check|inverted|killed_by_player|location_check|match_block|match_tool|random_chance|random_chance_with_enchanted_bonus|survives_explosion
table_bonus|time_check|weather_check
entity_properties,entity:this|entity_properties,entity:nope,predicate:{}|entity_properties,entity:this,predicate:5|entity_properties,entity:this,predicate:[]|entity_properties,entity:this,predicate:"x"
entity_properties,entity:attacker,predicate:{}|entity_properties,entity:target_entity,predicate:{}|entity_properties,entity:interacting_entity,predicate:{}
entity_properties,entity:direct_attacker,predicate:{}|entity_properties,entity:attacking_player,predicate:{}|entity_properties,entity:attacker,predicate:{entity_type:player}
entity_scores,entity:this,scores:{obj:12}|entity_scores,entity:this,scores:{obj:{min:1,max:{type:constant,value:12}}}|entity_scores,entity:this,scores:{nope:12}|entity_scores,entity:this,scores:{}
entity_scores,entity:this,scores:{obj:x}|entity_scores,entity:this,scores:{obj:{min:13}}|entity_scores,entity:attacker,scores:{}|entity_scores,entity:this,scores:{none:0}
location_check,offsetY:-1,predicate:{block:{blocks:grass_block}}|location_check,offsetY:-1.5,predicate:{block:{blocks:grass_block}}|location_check,predicate:{block:{blocks:nope}}|location_check,predicate:{}
location_check,offsetX:3,offsetZ:3,predicate:{block:{blocks:furnace,state:{lit:"true"}}}|location_check,offsetX:3,offsetZ:3,predicate:{block:{blocks:furnace,nbt:"{Items:[{Slot:0b}]}"}}
location_check,offsetX:3,offsetZ:3,predicate:{block:{nbt:{Items:[{count:4}]}}}|location_check,offsetX:3,offsetZ:3,predicate:{block:{components:{custom_name:"F"}}}|location_check,offsetX:3,offsetZ:3,predicate:{block:{predicates:{custom_data:{a:1}}}}
location_check,offsetX:3,offsetZ:3,predicate:{block:{predicates:{container:{items:{size:1}}}}}
weather_check,raining:false|weather_check,raining:true|weather_check,thundering:false,raining:x|weather_check,thundering:false
time_check,clock:nope,value:5|time_check,clock:overworld,value:{min:0}|time_check,clock:overworld,value:{min:0},period:24000|time_check,clock:overworld,value:{max:5},period:0|time_check,clock:overworld,value:6000
time_check,clock:overworld,value:{min:5999,max:6001},period:24000|time_check,clock:overworld,value:0,period:6000|time_check,clock:the_end,value:{min:0}|time_check,clock:overworld,value:{min:0},period:-3
int_value_check,value:5,test:5|int_value_check,value:5,test:{min:6}|int_value_check,value:{type:div,left:1,right:0},test:0|float_value_check,value:5.5,test:{min:5}|float_value_check,value:5.5,test:5.5
int_value_check,value:5,test:{min:{type:add,inputs:[2,2]},max:{type:score,target:this,score:obj}}|float_value_check,value:{type:div,left:1,right:0},test:0
environment_attribute_check,attribute:nope,value:1|environment_attribute_check,attribute:"gameplay/can_start_raid",value:true|environment_attribute_check,attribute:"gameplay/can_start_raid"
environment_attribute_check,attribute:"gameplay/can_start_raid",value:false|environment_attribute_check,attribute:"gameplay/can_start_raid",value:5
enchantment_active_check,active:true|enchantment_active_check,active:false|killed_by_player|survives_explosion|survives_explosion,predicate:5
damage_source_properties,predicate:{nope:1}|damage_source_properties,predicate:{tags:[{id:is_fire,expected:true}]}|damage_source_properties,predicate:{is_direct:true}|damage_source_properties,predicate:{tags:[{id:nope,expected:true}]}
match_tool,predicate:{items:nope}|match_tool,predicate:{}|match_tool,predicate:{items:dirt}|match_block,blocks:nope|match_block,blocks:furnace,state:{lit:"true"}|match_block,blocks:furnace,state:{nope:"true"}
match_block,state:{nope:"true"}
table_bonus,enchantment:nope,chances:[1.0]|table_bonus,enchantment:fortune,chances:[1.0]|table_bonus,enchantment:fortune,chances:[]|table_bonus,enchantment:fortune,chances:[0.0,1.0]
random_chance_with_enchanted_bonus,enchantment:looting,unenchanted_chance:1.0,enchanted_chance:0.5|random_chance_with_enchanted_bonus,enchantment:looting,unenchanted_chance:1.0,enchanted_chance:{type:nope}
random_chance_with_enchanted_bonus,enchantment:looting,unenchanted_chance:0.0,enchanted_chance:{type:linear,base:1,per_level_above_first:1}
any_of,terms:["tool/can_shear"]|all_of,terms:[]|any_of,terms:[]|inverted,term:"tool/can_shear"|inverted,term:"p:nope"|inverted,term:{type:nope}|inverted,term:[]
random_chance,chance:{type:uniform,min:1,max:1}|random_chance,chance:"x"|random_chance,chance:0|random_chance,chance:-1|random_chance,chance:2|random_chance,chance:{type:div,left:1,right:0}
all_of,terms:{type:random_chance,chance:1}|all_of,terms:"tool/can_shear"|all_of,terms:[{type:random_chance,chance:1},{type:random_chance,chance:0}]|any_of,terms:[{type:random_chance,chance:1},{type:random_chance,chance:0}]
"""

# What can be asked about an entity. The second list is asked about others.
PROPERTIES = r"""
nope:1|"minecraft:nope":1|entity_type:player|"minecraft:entity_type":player|entity_type:"#minecraft:nope"|entity_type:nope|entity_type:[player,pig]|entity_type:[]|entity_type:pig|type_specific:{type:player}
distance:{}|distance:{absolute:{max:1}}|distance:{nope:1}|distance:5|distance:{x:{min:1}}|distance:{horizontal:0,y:0,z:0}
movement:{}|movement:{speed:{max:1}}|movement:{nope:1}|movement:{x:0}|movement:{fall_distance:0}|movement:{horizontal_speed:{min:1}}|movement:{vertical_speed:0,y:0,z:0}
location:{}|location:{nope:1}|location:{dimension:overworld}|location:{dimension:nope}|location:{dimension:the_nether}|location:{position:{y:-60}}|location:{position:{y:{min:-60.5,max:-59}}}|location:{position:{x:0.5,z:{min:1}}}
location:{biomes:plains}|location:{biomes:nope}|location:{biomes:"#is_overworld"}|location:{biomes:"#nope"}|location:{biomes:[desert,plains]}|location:{structures:"#village"}|location:{structures:nope}|location:{structures:village_plains}
location:{light:{light:{min:3}}}|location:{light:{light:{max:3}}}|location:{light:{sky:15}}|location:{light:{light:15}}|location:{block:{blocks:air}}|location:{block:{blocks:"#air"}}|location:{block:{blocks:stone}}
location:{fluid:{fluids:water}}|location:{fluid:{}}|location:{fluid:{fluids:empty}}|location:{fluid:{fluids:nope}}|location:{smokey:false}|location:{smokey:true}|location:{can_see_sky:true}|location:{can_see_sky:false}
stepping_on:{block:{blocks:grass_block}}|stepping_on:{block:{blocks:air}}|movement_affected_by:{block:{blocks:grass_block}}|movement_affected_by:{block:{blocks:dirt}}
effects:{}|effects:{speed:{}}|effects:{speed:{amplifier:2}}|effects:{speed:{amplifier:{max:1}}}|effects:{speed:{ambient:false,visible:false}}|effects:{speed:{duration:{min:100}}}|effects:{nope:{}}|effects:{speed:{nope:1}}|effects:{slowness:{}}
nbt:"{OnGround:1b}"|nbt:{OnGround:1b}|nbt:5|nbt:"{Tags:[a]}"|nbt:{Tags:[a]}|nbt:"{SelectedItem:{id:\"minecraft:dirt\"}}"|nbt:"{"|nbt:{Pos:[0.5d,-60.0d,0.5d]}
flags:{}|flags:{nope:true}|flags:{is_on_ground:true}|flags:{is_on_fire:false,is_sneaking:false,is_sprinting:false,is_swimming:false,is_baby:false,is_in_water:false,is_fall_flying:false,is_flying:false}|flags:{is_on_fire:true}
flags:{is_baby:true}|flags:{is_in_water:true}|flags:{is_flying:true}
equipment:{}|equipment:{mainhand:{items:dirt}}|equipment:{mainhand:{items:dirt,count:3}}|equipment:{nope:{items:dirt}}|equipment:{body:{}}|equipment:{mainhand:{count:{min:4}}}|equipment:{head:{items:iron_helmet}}|equipment:{mainhand:{items:iron_sword}}
equipment:{mainhand:{components:{damage:3}}}|equipment:{head:{predicates:{enchantments:[{enchantments:protection,levels:{min:2}}]}}}|equipment:{mainhand:{predicates:{nope:{}}}}|equipment:{mainhand:{components:{nope:{}}}}|equipment:{offhand:{}}|equipment:{mainhand:{nope:1}}
periodic_tick:1|periodic_tick:0|vehicle:{}|vehicle:{entity_type:boat}|passenger:{}|passenger:{entity_type:zombie}|targeted_entity:{}|targeted_entity:{entity_type:player}|team:red|team:""|team:blue
slots:{}|slots:{"weapon.mainhand":{items:dirt}}|slots:{"hotbar.*":{items:dirt}}|slots:{nope:{items:dirt}}|slots:{"hotbar.1":{}}|slots:{"container.*":{items:stone}}|slots:{"armor.head":{items:iron_helmet}}
components:{}|components:{custom_name:"Pig"}|components:{nope:1}|components:{"pig/variant":cold}|components:{"pig/variant":temperate}|components:{custom_data:{a:1}}|predicates:{}|predicates:{custom_data:{a:1}}|predicates:{custom_data:{}}
entity_tags:{}|entity_tags:a|entity_tags:[a]|entity_tags:{all_of:[a]}|entity_tags:{any_of:[]}|entity_tags:{none_of:[a]}|entity_tags:{any_of:[z,a]}|entity_tags:{all_of:[a,z]}|entity_tags:{all_of:[a,b],none_of:[c]}
"type_specific/player":{}|"type_specific/player":{gamemode:creative}|"type_specific/player":{gamemode:[creative]}|"type_specific/player":{gamemode:[survival]}|"type_specific/player":{gamemode:[]}|"type_specific/player":{level:0}|"type_specific/player":{level:{min:3}}
"type_specific/player":{food:{}}|"type_specific/player":{food:{level:20}}|"type_specific/player":{food:{level:{max:3}}}|"type_specific/player":{food:{saturation:5}}|"type_specific/player":{nope:20}
"type_specific/player":{recipes:{}}|"type_specific/player":{recipes:{"minecraft:stick":false}}|"type_specific/player":{recipes:{"minecraft:stick":true}}|"type_specific/player":{recipes:{"minecraft:bread":true}}|"type_specific/player":{recipes:{"p:nope":false}}
"type_specific/player":{advancements:{"minecraft:story/root":false}}|"type_specific/player":{advancements:{"p:nope":false}}|"type_specific/player":{advancements:{"p:nope":true}}|"type_specific/player":{advancements:{"minecraft:story/mine_stone":true}}
"type_specific/player":{advancements:{"minecraft:adventure/adventuring_time":{"minecraft:plains":true}}}|"type_specific/player":{advancements:{"minecraft:adventure/adventuring_time":{"minecraft:plains":false,nope:false}}}
"type_specific/player":{stats:[]}|"type_specific/player":{stats:[{}]}|"type_specific/player":{stats:[{type:custom,stat:jump,value:0}]}|"type_specific/player":{stats:[{type:custom,stat:jump,value:{min:1}}]}|"type_specific/player":{stats:[{type:used,stat:stone,value:0}]}
"type_specific/player":{stats:[{type:used,stat:nope,value:0}]}|"type_specific/player":{stats:[{type:nope,stat:stone,value:0}]}|"type_specific/player":{stats:[{type:custom,stat:jump}]}
"type_specific/player":{input:{}}|"type_specific/player":{input:{forward:false}}|"type_specific/player":{input:{forward:true}}|"type_specific/player":{input:{nope:true}}|"type_specific/player":{looking_at:{}}|"type_specific/player":{looking_at:{entity_type:cow}}
"type_specific/cube_mob":{}|"type_specific/cube_mob":{size:2}|"type_specific/cube_mob":{size:3}|"type_specific/fishing_hook":{}|"type_specific/fishing_hook":{in_open_water:false}|"type_specific/fishing_hook":{in_open_water:true}|"type_specific/lightning":{}
"type_specific/raider":{}|"type_specific/raider":{has_raid:false}|"type_specific/raider":{is_captain:true}|"type_specific/raider":{is_captain:false}|"type_specific/sheep":{}|"type_specific/sheep":{sheared:"x"}|"type_specific/sheep":{sheared:true}|"type_specific/sheep":{sheared:false}
"""
OTHERS = """pig|zombie|slime|sheep|pillager|cow|item|boat|armor_stand|text_display"""


def scene(p):
    p.do("scoreboard objectives add obj dummy")
    p.do("scoreboard objectives add none dummy")
    p.do("team add red")
    p.do("scoreboard players set Alice obj 12")
    p.do("time set 6000")
    p.do('setblock 3 -60 3 furnace[lit=true]{Items:[{Slot:0b,id:"minecraft:dirt",count:4}],CustomName:"F",components:{"minecraft:custom_data":{a:1}}}')
    p.do("item replace entity Alice weapon.mainhand with dirt 3")
    p.do("item replace entity Alice hotbar.2 with stone 3")
    p.do("effect give Alice speed 1000 2 true")
    p.do("tag Alice add a")
    p.do("tag Alice add b")
    p.do('summon pig 2.5 -60 2.5 {NoAI:1b,Tags:[a,pig],CustomName:"Pig",variant:"minecraft:cold",Age:-1000,data:{a:1}}')
    p.do('summon zombie 6.5 -60 2.5 {NoAI:1b,Tags:[z,zombie],equipment:{mainhand:{id:"minecraft:iron_sword",components:{"minecraft:damage":3}},'
         'head:{id:"minecraft:iron_helmet",components:{"minecraft:enchantments":{"minecraft:protection":2}}}},Team:"red",Fire:200s}')
    p.do("summon slime 9.5 -60 2.5 {NoAI:1b,Tags:[slime],Size:2}")
    p.do("summon sheep 12.5 -60 2.5 {NoAI:1b,Tags:[sheep],Sheared:1b}")
    p.do("summon pillager 15.5 -60 2.5 {NoAI:1b,Tags:[pillager],PatrolLeader:1b}")
    p.do("summon cow 0.5 -60 4.5 {NoAI:1b,Tags:[cow]}")
    p.do('summon item 18.5 -60 2.5 {Tags:[item],PickupDelay:32767,Item:{id:"minecraft:dirt",count:3}}')
    p.do("summon oak_boat 21.5 -60 2.5 {Tags:[boat],Passengers:[{id:pig,NoAI:1b,Tags:[rider]}]}")
    p.do("summon armor_stand 24.5 -60 2.5 {Tags:[armor_stand]}")
    p.do("summon text_display 27.5 -60 2.5 {Tags:[text_display]}")


@session()
def predicates(p):
    """Every condition written out in place, asked with `/execute`."""
    p.freeze()
    scene(p)
    for block in ("air", "water", "water[level=3]", "water[level=8]", "lava[level=7]", "oak_slab[waterlogged=true]"):
        p.do(f"setblock 4 -59 4 {block}")
        for state in ("{}", "{source:true}", "{source:'false'}", "{source:'true'}", "{source:{max:'false'}}",
                      "{level:5}", "{level:'5'}", "{level:'8'}", "{level:'0'}", "{level:'1'}",
                      "{level:{min:'4',max:'7'}}", "{level:{min:'0'}}", "{level:{max:'9'}}",
                      "{level:'05'}", "{unknown:{}}", "{source:{min:'true'}}", "{level:'8',source:'false'}"):
            p.value("execute positioned 4 -59 4 if predicate {type:location_check,predicate:{fluid:{state:" + state + "}}}")
    for each in PREDICATES.strip().replace("\n", "|").split("|"):
        p.value(f"execute if predicate {{type:{each}}}")
    p.value("execute if predicate []")
    p.value('execute if predicate 5')
    p.value('execute if predicate "tool/can_shear"')
    p.value("execute if predicate tool/can_shear")
    p.value("execute unless predicate tool/can_shear")
    p.value("execute if predicate p:nope")
    p.value("execute as @e[tag=pig] at @s if predicate {type:location_check,predicate:{position:{x:2.5}}}")
    p.value("execute as @e[tag=pig] if predicate {type:location_check,predicate:{position:{x:2.5}}}")
    p.value("execute positioned 2.2 -60 2.7 if predicate {type:location_check,predicate:{position:{x:2.2}}}")
    p.value("execute positioned 2.2 -60 2.7 if predicate {type:location_check,offsetX:1,predicate:{position:{x:3.2}}}")
    p.value("execute positioned 2.2 -60 2.7 if predicate {type:entity_properties,entity:this,predicate:{distance:{absolute:{max:2}}}}")
    p.value("execute positioned 1000 -60 1000 if predicate {type:location_check,predicate:{block:{blocks:air}}}")
    p.value("execute positioned 1000 -60 1000 if predicate {type:location_check,predicate:{light:{light:{min:0}}}}")
    p.value("execute positioned 1000 -60 1000 if predicate {type:location_check,predicate:{biomes:plains}}")
    p.value("execute positioned 0.5 900 0.5 if predicate {type:location_check,predicate:{block:{blocks:void_air}}}")
    p.value("execute positioned 0.5 900 0.5 if predicate {type:location_check,predicate:{light:{light:{min:0}}}}")
    p.value("execute in the_nether if predicate {type:location_check,predicate:{dimension:the_nether}}")
    p.value("execute in the_nether positioned 0 64 0 if predicate {type:location_check,predicate:{block:{}}}")


def asked(p, half):
    p.freeze()
    scene(p)
    p.do("recipe give Alice minecraft:stick")
    p.do("advancement grant Alice only minecraft:story/mine_stone")
    p.do("advancement grant Alice only minecraft:adventure/adventuring_time minecraft:plains")
    p.do("tp Alice 0.5 -60 0.5 0 20")
    p.idle(0.2)
    every = PROPERTIES.strip().replace("\n", "|").split("|")
    for each in every:
        line = f"if predicate {{type:entity_properties,entity:this,predicate:{{{each}}}}}"
        if half == 0:
            p.value(f"execute {line}")
            continue
        for who in OTHERS.split("|"):
            p.value(f"execute as @e[tag={who}] at @s {line}")


@session()
def players(p):
    """What can be asked about a player."""
    asked(p, 0)
    for mob, data, components in (
        ("sheep", "Color:14b", {"color": "red"}),
        ("cat", "CollarColor:11b", {"collar": "blue"}),
        ("wolf", "CollarColor:11b", {"collar": "blue"}),
        ("shulker", "Color:14b", {"color": "red"}),
        ("salmon", 'type:"large"', {"size": "large"}),
        ("tropical_fish", "Variant:235601920", {"pattern": "kob", "base_color": "blue", "pattern_color": "red"}),
    ):
        p.do(f"summon {mob} 4 -60 3 {{Tags:[test_{mob}],NoAI:1b,{data}}}")
        for field, expected in components.items():
            for value in (expected, {"size": "small", "pattern": "sunstreak"}.get(field, "white")):
                test = f'components:{{"{mob}/{field}":{value}}}'
                p.value(f"execute as @e[tag=test_{mob}] if predicate {{type:entity_properties,entity:this,predicate:{{{test}}}}}")



@session()
def entities(p):
    """The same questions about everything else."""
    asked(p, 1)


NUMBERS = r"""
ceil,input:1.5|ceil,input:-1.5|floor,input:-1.5|round,input:-1.5|round,input:1.5|round,input:2.5|truncate,input:-1.5|truncate,input:2.7|sin,input:1|sin,input:90|sin,input:-1|cos,input:1|cos,input:-7.5
sin,input:100000|sqrt,input:2|sqrt,input:-2|length,inputs:[3,4]|length,inputs:[]|length,inputs:5|length,inputs:[1,2,3.5]|from_int,input:3|from_int,input:{type:score,target:this,score:obj}
enchantment_level,amount:3|environment_attribute,attribute:nope|environment_attribute,attribute:"gameplay/can_start_raid"|environment_attribute,attribute:"gameplay/surface_slime_spawn_chance"
number_dispatcher,cases:[]|number_dispatcher,cases:[{}]|number_dispatcher,cases:[],default:4|number_dispatcher,cases:[{condition:{type:random_chance,chance:1},value:5}],default:4
number_dispatcher,cases:[{condition:{type:random_chance,chance:0},value:5},{condition:{type:all_of,terms:[]},value:6},{condition:{type:all_of,terms:[]},value:7}]
conditional,condition:"t:yes",on_true:1|conditional,condition:"t:no",on_true:1,on_false:2|conditional,condition:"t:pig",on_true:1,on_false:2|conditional,condition:{type:entity_properties,entity:this,predicate:{entity_type:player}},on_true:1,on_false:2
conditional,condition:"t:gone",on_true:1|conditional,condition:{type:location_check,predicate:{block:{blocks:furnace}}},on_true:1,on_false:2|conditional,condition:{type:match_block,blocks:furnace},on_true:1,on_false:2
add,inputs:["t:three","t:sum"]|add,inputs:["t:gone"]
"""


YES = {"type": "random_chance", "chance": 1}
NO = {"type": "random_chance", "chance": 0}


def is_type(kind, who="this"):
    return {"type": "entity_properties", "entity": who, "predicate": {"entity_type": kind}}


PREDICATE_PACK = files(predicate={
    "yes": YES, "no": NO, "pig": is_type("pig"), "deep/er/path_x.y-z": YES, "other:yes": YES,
    "not_pig": {"type": "inverted", "term": "t:pig"},
    "far": {"type": "location_check", "predicate": {"position": {"x": {"min": 5}}}},
    "tool": {"type": "match_tool", "predicate": {}},
    "context": is_type("pig", "attacker"),
    "scored": {"type": "entity_scores", "entity": "this", "scores": {"obj": {"min": 3}}},
}, context_int_provider={"three": 3, "sum": {"type": "add", "inputs": ["t:three", 4]}, "zero": {"type": "div", "left": 1, "right": 0},
                         "block": {"type": "conditional", "condition": {"type": "match_block", "blocks": "furnace"}, "on_true": 8, "on_false": 9}},
   context_float_provider={"half": 0.5, "three": 3, "sum": {"type": "add", "inputs": ["t:three", 4]}})


@session(packs={"p": PREDICATE_PACK})
def numbers(p):
    """The number providers `/compute` gained with packs."""
    p.freeze()
    scene(p)
    for each in NUMBERS.strip().replace("\n", "|").split("|"):
        for kind in ("float", "integer"):
            p.value(f"compute default {kind} {{type:{each}}}")
    for where in ("default", "block 3 -60 3", "entity @e[tag=pig,limit=1]"):
        for each in ("conditional,condition:{type:location_check,predicate:{block:{blocks:furnace}}},on_true:1,on_false:2",
                     "conditional,condition:{type:match_block,blocks:furnace},on_true:1,on_false:2",
                     'conditional,condition:"t:pig",on_true:1,on_false:2', "score,target:this,score:obj"):
            p.value(f"compute {where} integer {{type:{each}}}")
        for name in ("t:three", "t:sum", "t:zero", "t:gone", "t:block", "compostable/low", "minecraft:brewing/fuel", "cooking/smelting/nope"):
            p.value(f"compute {where} integer {name}")
        for name in ("t:three", "t:half", "t:sum", "t:gone"):
            p.value(f"compute {where} float {name}")
    p.value("compute default float t:half 10")
    p.complete("compute default integer t:")


@session(packs={"p": PREDICATE_PACK})
def selectors(p):
    """The `predicate` option, and predicates by name."""
    p.freeze()
    scene(p)
    p.do("scoreboard players set @e[tag=pig] obj 4")
    for name in ("t:yes", "t:no", "t:pig", "t:not_pig", "t:far", "t:gone", "yes", "other:yes", "t:deep/er/path_x.y-z", "t:tool", "t:context", "t:scored",
                 "tool/can_shear", "#t:yes", "t:", "T:yes", '"t:yes"', "{type:random_chance,chance:1}", ""):
        p.value(f"execute if predicate {name}".rstrip())
        for form in (f"@e[predicate={name}]", f"@e[predicate=!{name}]", f"@s[predicate={name}]", f"@e[type=pig,predicate={name}]"):
            p.value(f"execute if entity {form}")
    for form in ("@e[predicate=t:pig,predicate=t:scored]", "@e[predicate=t:pig,predicate=!t:scored]", "@e[predicate=t:pig,predicate=t:pig]",
                 "@e[predicate = t:pig , limit=1]", "@e[predicate= !t:pig]", "@e[predicate=! t:pig]", "@e[limit=1,predicate=t:far,sort=nearest]", "@a[predicate=t:pig]",
                 "@p[predicate=t:yes]", "@r[predicate=t:yes]", "@n[predicate=t:pig]", "@e[predicate]", "@e[predicate=t:yes"):
        p.value(f"execute if entity {form}")
    p.value("execute unless predicate t:gone")
    p.value("execute unless predicate t:no")
    p.value("execute as @e[type=pig] if predicate t:pig")
    p.value("execute as @e if predicate t:pig run tellraw Alice \"one\"")
    for line in ("execute if predicate ", "execute if predicate t:", "execute if entity @e[predicate=", "execute if entity @e[predicate=!", "execute if entity @e[predicate=t:",
               "execute if entity @e[pre", "execute if entity @e[predicate=t:yes", "execute if entity @e[predicate=t:yes,pr",):
        p.complete(line)


MODIFIER_PACK = files(item_modifier={
    "name": {"type": "set_name", "name": "Named"}, "three": {"type": "set_count", "count": 3}, "none": {"type": "discard"},
    "both": {"type": "sequence", "functions": ["t:name", "t:three"]},
    "if": {"type": "set_count", "count": 5, "condition": "t:yes"}, "if_not": {"type": "set_count", "count": 5, "condition": "t:no"},
    "who": {"type": "set_name", "name": {"selector": "@s"}, "entity": "this"},
    "copy": {"type": "copy_name", "source": "this"}, "wrong": {"type": "copy_name", "source": "attacker"},
    "health": {"type": "copy_custom_data", "source": "this", "ops": [{"source": "Health", "target": "hp", "op": "replace"}]},
    "place": {"type": "set_name", "name": "Placed", "condition": {"type": "location_check", "predicate": {"position": {"x": {"min": 2, "max": 4}}}}},
    "nested": {"type": "filtered", "item_filter": {"items": "stone"}, "on_pass": "t:name", "on_fail": "t:none"},
    "same": {"type": "set_count", "count": 1}, "deep/one": {"type": "set_count", "count": 1},
}, predicate={"yes": YES, "no": NO})


@session(packs={"p": MODIFIER_PACK})
def modify(p):
    """`/item modify` and the modifier after `from`."""
    p.freeze()

    def fill():
        p.do('setblock 3 -60 3 chest{CustomName:"Box",Items:[{Slot:0b,id:"minecraft:dirt",count:9},{Slot:4b,id:"minecraft:stone",count:2}]}')
        p.do('setblock 5 -60 3 chest{Items:[{Slot:1b,id:"minecraft:gold_ingot",count:9}]}')
        p.do("clear Alice")
        p.do("item replace entity Alice hotbar.0 with stone 2")
        p.do("item replace entity Alice hotbar.1 with diamond_sword")
        p.do("kill @e[type=!player]")
        p.do('summon zombie 6.5 -60 2.5 {NoAI:1b,CustomName:"Zed",Tags:[zombie],equipment:{mainhand:{id:"minecraft:iron_sword"},offhand:{id:"minecraft:stone",count:4}}}')
        p.do('summon item 18.5 -60 2.5 {Tags:[item],PickupDelay:32767,Item:{id:"minecraft:dirt",count:3}}')
        p.do("summon cow 0.5 -60 4.5 {NoAI:1b,Tags:[cow]}")

    def look():
        p.show("entity Alice", "Inventory")
        p.show("block 3 -60 3", "Items")
        p.show("entity @e[tag=zombie,limit=1]", "equipment")
        p.show("entity @e[tag=item,limit=1]", "Item")

    p.do("setblock 4 -60 3 air")
    names = "name|three|none|both|if|if_not|who|copy|wrong|health|place|nested|same|gone".split("|")
    for name in names:
        for where in ("entity Alice hotbar.0", "entity Alice hotbar.*", "entity Alice hotbar.5", "block 3 -60 3 container.0", "block 3 -60 3 container.*",
                      "entity @e[tag=zombie] weapon.mainhand", "entity @e[tag=zombie] weapon.offhand", "entity @e[tag=item] contents", "entity @e weapon.mainhand"):
            fill()
            p.value(f"item modify {where} t:{name}")
            look()
    for line in ("item modify entity Alice hotbar.0", "item modify entity Alice nope t:name", "item modify entity Alice horse.0 t:name", "item modify entity @e[tag=nobody] hotbar.0 t:name",
                 "item modify block 4 -60 3 container.0 t:name", "item modify block 3 -60 3 container.40 t:name", "item modify block 3 -60 3 hotbar.0 t:name",
                 "item modify block 9000 -60 3 container.0 t:name", "item modify entity @e[tag=cow] container.0 t:name", "item modify entity Alice hotbar.0 name",
                 'item modify entity Alice hotbar.0 "t:name"', "item modify entity Alice hotbar.0 []", 'item modify entity Alice hotbar.0 ["t:name",{type:set_count,count:7}]',
                 'item modify entity Alice hotbar.0 ["t:name","t:gone"]', 'item modify entity Alice hotbar.0 [["t:name"],{type:set_count,count:7}]',
                 "execute as @e[tag=zombie] run item modify entity Alice hotbar.0 t:who", "execute as @e[tag=zombie] run item modify block 3 -60 3 container.0 t:who",
                 "execute as @e[tag=zombie] at @s run item modify entity Alice hotbar.0 t:place", "execute positioned 3 -60 3 run item modify entity Alice hotbar.0 t:place",
                 "item modify entity @e[type=!item] weapon.mainhand t:who"):
        fill()
        p.value(line)
        look()
    ends = ("", " t:name", " t:three", " t:none", " t:who", " t:place", " t:if_not", " t:wrong", " t:gone", ' {type:set_name,name:"In"}', ' ["t:name",{type:set_count,count:7}]')
    for verb in ("replace", "fill", "override"):
        for end in ends:
            for rest in ("entity Alice hotbar.2 from block 3 -60 3 container.0", "block 5 -60 3 container.1 from entity Alice hotbar.0",
                         "entity Alice hotbar.* from block 3 -60 3 container.*", "entity Alice hotbar.2 from entity @e[tag=zombie] weapon.offhand", "entity Alice hotbar.2 from entity Alice hotbar.8"):
                fill()
                p.value(f"item {verb} {rest}{end}")
                p.show("entity Alice", "Inventory")
                p.show("block 5 -60 3", "Items")
    for line in ("item modify entity Alice hotbar.0 ", "item modify entity Alice hotbar.0 t:", "item modify entity Alice hotbar.0 d", "item replace entity Alice hotbar.2 from block 3 -60 3 container.0 ",
               "item replace entity Alice hotbar.2 from block 3 -60 3 container.0 t:i", "item modify ", "item modify entity Alice ", "item modify block 3 -60 3 ",):
        p.complete(line)


def fn(kind, **more):
    return {"type": kind, **more}


def coin(low, high):
    return fn("uniform", min=low, max=high)


def pool(*entries, rolls=1, **more):
    return {"rolls": rolls, "entries": [item(e) if isinstance(e, str) else e for e in entries], **more}


def one_with(name, *functions, **more):
    return pool(item(name, modifier=list(functions)), **more)


ALL_ITEMS = ["stone", "dirt", "gold_ingot", "iron_ingot", "diamond"]
TABLES = {
    "none": {}, "pools": {"pools": []},
    "rolls": {"pools": [pool(*ALL_ITEMS, rolls=coin(2, 6))]},
    "rolls_float": {"pools": [pool("stone", rolls=2.5)]},
    "rolls_binomial": {"pools": [pool(*ALL_ITEMS, rolls=fn("binomial", n=10, p=0.5))]},
    "rolls_weighted": {"pools": [pool(*ALL_ITEMS, rolls=fn("weighted_list", distribution=[{"data": 2, "weight": 1}, {"data": 5, "weight": 3}]))]},
    "rolls_minus": {"pools": [pool("stone", rolls=-1), pool("dirt")]},
    "bonus": {"pools": [pool(*ALL_ITEMS, rolls=1, bonus_rolls=3)]},
    "weights": {"pools": [pool(item("stone", weight=10), item("dirt", weight=3, quality=5), item("diamond", weight=1), item("stick", weight=0), rolls=12)]},
    "weight_minus": {"pools": [pool(item("stone", weight=-5), item("dirt", weight=3), rolls=3)]},
    "empties": {"pools": [pool(fn("empty", weight=3), "stone", rolls=9)]},
    "group": {"pools": [pool(fn("group", children=[item("stone"), item("dirt", condition=NO), item("diamond", weight=2)]), rolls=5)]},
    "sequence": {"pools": [pool(fn("sequence", children=[item("stone"), item("gold_ingot"), item("dirt", condition=NO), item("diamond", weight=2)]), rolls=5)]},
    "alternatives": {"pools": [pool(fn("alternatives", children=[item("stone", condition=NO), item("dirt", condition=fn("random_chance", chance=0.5)), item("diamond")]), rolls=5)]},
    "children_condition": {"pools": [pool(fn("group", condition=NO, children=[item("stone")]), fn("alternatives", condition=YES, children=[fn("group", children=[item("dirt")]), item("diamond")]), rolls=2)]},
    "nested_group": {"pools": [pool(fn("group", children=[fn("sequence", children=[item("stone"), item("dirt")]), fn("alternatives", children=[item("gold_ingot"), item("diamond")])]), rolls=6)]},
    "tag": {"pools": [pool(fn("tag", items="#minecraft:swords", expand=False)), pool("stone")]},
    "tag_expand": {"pools": [pool(fn("tag", items="#minecraft:swords", expand=True, weight=2), item("stone", weight=5), rolls=6)]},
    "tag_default": {"pools": [pool(fn("tag", items="#minecraft:coals"))]},
    "tag_list": {"pools": [pool(fn("tag", items=["stone", "dirt"], expand=True), rolls=4)]},
    "tag_one": {"pools": [pool(fn("tag", items="stone", modifier=fn("set_count", count=2)))]},
    "dynamic": {"pools": [pool(fn("dynamic", name="sherds")), pool("stone")]},
    "inline": {"pools": [pool(ref(table("dirt", rolls=2) | {"random_sequence": "t:ignored"}), rolls=2)]},
    "by_id": {"pools": [pool(ref("t:rolls"), rolls=2)]},
    "by_id_modified": {"pools": [pool(ref("t:group") | {"modifier": fn("set_count", count=2)}, modifier=fn("set_name", name="Pool"))], "modifier": fn("set_lore", lore=["Table"], mode="append")},
    "stock": {"pools": [pool(ref("chests/igloo_chest"))]},
    "stock_modified": {"pools": [pool(ref("chests/simple_dungeon") | {"modifier": fn("set_name", name="From")})]},
    "stock_fishing": {"pools": [pool(ref("gameplay/fishing"), rolls=6)]},
    "stock_barter": {"pools": [pool(ref("gameplay/piglin_bartering"), rolls=8)]},
    "order": {"pools": [pool(item("stone", modifier=[fn("set_count", count=2), fn("set_count", count=3, add=True)]), modifier=fn("set_count", count=1, add=True))], "modifier": fn("set_count", count=2, add=True)},
    "pool_condition": {"pools": [pool("stone", condition=NO), pool("dirt", condition=YES), pool("diamond", condition=fn("random_chance", chance=0.5)), pool("diamond", condition=fn("random_chance", chance=0.5))]},
    "counts": {"pools": [one_with("stone", fn("set_count", count=200)), one_with("diamond_sword", fn("set_count", count=3)), one_with("dirt", fn("set_count", count=0)), one_with("dirt", fn("set_count", count=-4)),
                         one_with("dirt", fn("set_count", count=-4), fn("set_count", count=6, add=True)), one_with("ender_pearl", fn("set_count", count=20))]},
    "size": {"pools": [one_with("stone", fn("set_components", components={"max_stack_size": 5}), fn("set_count", count=12))]},
    "discard": {"pools": [one_with("stone", fn("discard")), one_with("stone", fn("discard", condition=NO)), pool("dirt")]},
    "enchant_randomly": {"pools": [one_with("diamond_sword", fn("enchant_randomly"), rolls=4), one_with("book", fn("enchant_randomly"), rolls=4), one_with("stone", fn("enchant_randomly"), rolls=2),
                                   one_with("stone", fn("enchant_randomly", only_compatible=False), rolls=2), one_with("diamond_sword", fn("enchant_randomly", options="#minecraft:curse"), rolls=2),
                                   one_with("diamond_sword", fn("enchant_randomly", options=["sharpness", "mending", "fortune"]), rolls=4)]},
    "enchant_with_levels": {"pools": [one_with("diamond_sword", fn("enchant_with_levels", levels=30), rolls=4), one_with("book", fn("enchant_with_levels", levels=coin(20, 39)), rolls=4),
                                      one_with("diamond_pickaxe", fn("enchant_with_levels", levels=30, options="#minecraft:on_random_loot"), rolls=4),
                                      one_with("diamond_pickaxe", fn("enchant_with_levels", levels=10, options=["efficiency", "fortune", "sharpness"]), rolls=4)]},
    "enchantments": {"pools": [one_with("diamond_sword", fn("set_enchantments", enchantments={"sharpness": coin(1, 5)}), rolls=5), one_with("book", fn("set_enchantments", enchantments={"mending": 1, "unbreaking": 3}))]},
    "damage": {"pools": [one_with("diamond_sword", fn("set_damage", damage=coin(0.2, 0.8)), rolls=5)]},
    "attributes": {"pools": [one_with("stone", fn("set_attributes", modifiers=[{"id": "p:a", "attribute": "armor", "operation": "add_value", "amount": coin(1, 5), "slot": ["head", "mainhand", "feet"]}]), rolls=6)]},
    "instrument": {"pools": [one_with("goat_horn", fn("set_instrument", options="#minecraft:goat_horns"), rolls=6), one_with("goat_horn", fn("set_instrument", options=["ponder_goat_horn", "sing_goat_horn"]), rolls=4)]},
    "potion": {"pools": [one_with("potion", fn("set_random_potion"), rolls=6), one_with("potion", fn("set_random_potion", options=["poison", "swiftness", "water"]), rolls=5)]},
    "stew": {"pools": [one_with("suspicious_stew", fn("set_stew_effect", effects=[{"type": "poison", "duration": coin(3, 9)}, {"type": "saturation", "duration": 4}, {"type": "speed", "duration": 2}]), rolls=8)]},
    "dyes": {"pools": [one_with("leather_helmet", fn("set_random_dyes", number_of_dyes=coin(1, 4)), rolls=8), one_with("stone", fn("set_random_dyes", number_of_dyes=3))]},
    "contents": {"pools": [one_with("shulker_box", fn("set_contents", component="container", entries=[item("stone", modifier=fn("set_count", count=coin(1, 9))), fn("group", children=[item("dirt"), item("diamond")])]), rolls=3),
                           one_with("bundle", fn("set_contents", component="bundle_contents", entries=[item("stone", modifier=fn("set_count", count=coin(1, 9))), ref("t:rolls")]), rolls=3)]},
    "smelt": {"pools": [one_with("beef", fn("set_count", count=3), fn("furnace_smelt")), one_with("raw_iron", fn("furnace_smelt", condition=YES)), one_with("oak_log", fn("set_count", count=70), fn("furnace_smelt"))]},
    "bonus_count": {"pools": [one_with("stone", fn("apply_bonus", enchantment="fortune", formula="ore_drops")), one_with("dirt", fn("explosion_decay")), one_with("dirt", fn("enchanted_count_increase", enchantment="looting", count=5))]},
    "copies": {"pools": [one_with("stone", fn("copy_name", source="this"), fn("copy_custom_data", source="this", ops=[{"source": "Health", "target": "h", "op": "replace"}])),
                         one_with("stone", fn("copy_name", source="block_entity")), one_with("stone", fn("copy_state", block="furnace", properties=["lit"])), one_with("stone", fn("copy_components", source="tool"))]},
    "slots_this": {"pools": [pool(fn("slots", slot_source=fn("slot_range", source="this", slots="hotbar.*")))]},
    "slots_one": {"pools": [pool(fn("slots", slot_source=fn("slot_range", source="this", slots="hotbar.0"), modifier=fn("set_count", count=1)))]},
    "slots_filtered": {"pools": [pool(fn("slots", slot_source=fn("filtered", item_filter={"items": "dirt"}, slot_source=fn("slot_range", source="this", slots="hotbar.*"))))]},
    "slots_limit": {"pools": [pool(fn("slots", slot_source=fn("limit_slots", limit=2, slot_source=fn("slot_range", source="this", slots="hotbar.*"))))]},
    "slots_contents": {"pools": [pool(fn("slots", slot_source=fn("contents", component="container", slot_source=fn("slot_range", source="this", slots="hotbar.*"))))]},
    "slots_group": {"pools": [pool(fn("slots", slot_source=fn("group", terms=[fn("slot_range", source="this", slots="hotbar.1"), fn("empty"), fn("slot_range", source="this", slots="hotbar.0")])))]},
    "slots_list": {"pools": [pool(fn("slots", slot_source=[fn("slot_range", source="this", slots="hotbar.1"), fn("slot_range", source="this", slots="hotbar.0")]))]},
    "slots_mixed": {"pools": [pool(fn("slots", slot_source=fn("slot_range", source="this", slots="hotbar.*"), weight=3), "diamond", rolls=6)]},
    "map": {"pools": [one_with("map", fn("exploration_map", destination="#minecraft:on_treasure_maps"))]},
    "chance": {"pools": [one_with("stone", fn("set_count", count=1, condition=fn("random_chance", chance=0.3)), rolls=3), pool(item("dirt", condition=fn("table_bonus", enchantment="fortune", chances=[0.5, 1])), rolls=6),
                         pool(item("diamond", condition=fn("random_chance_with_enchanted_bonus", enchantment="looting", unenchanted_chance=0.5, enchanted_chance=1)), rolls=6)]},
    "providers": {"pools": [one_with("stone", fn("set_count", count="t:some"), rolls=6), pool("dirt", rolls="t:some")]},
    "sum": {"pools": [one_with("stone", fn("set_count", count=fn("add", inputs=[coin(1, 3), coin(1, 3), fn("from_float", input=coin(1.0, 4.0))])), rolls=6)]},
    "shared_a": {"pools": [pool(*ALL_ITEMS, rolls=3)], "random_sequence": "t:shared"},
    "shared_b": {"pools": [pool(*ALL_ITEMS, rolls=3)], "random_sequence": "t:shared"},
}
for name, body in TABLES.items():
    body.setdefault("random_sequence", f"t:{name}")
TABLE_PACK = files(loot_table=TABLES, context_int_provider={"some": coin(1, 5)})


@session(packs={"p": TABLE_PACK})
def tables(p):
    """What tables from a pack give. Each has a sequence, so rolls are alike."""
    p.freeze()
    p.do("gamemode survival Alice")
    p.do("item replace entity Alice hotbar.0 with stone 5")
    p.do("item replace entity Alice hotbar.1 with dirt 7")
    p.do('item replace entity Alice hotbar.2 with shulker_box[container=[{slot:0,item:{id:stone,count:3}},{slot:5,item:{id:diamond_sword}}]]')
    p.do('item replace entity Alice hotbar.3 with dirt[custom_name="D"] 2')
    p.do("setblock 3 -60 3 chest")
    for name in TABLES:
        for _ in range(2):
            p.do("data modify block 3 -60 3 Items set value []")
            p.value(f"loot replace block 3 -60 3 container.0 27 loot t:{name}")
            p.show("block 3 -60 3", "Items")
    p.do("random reset t:rolls")
    p.do("data modify block 3 -60 3 Items set value []")
    p.value("loot replace block 3 -60 3 container.0 27 loot t:rolls")
    p.show("block 3 -60 3", "Items")
    # Written out in place, with a sequence and without.
    for body in ("{pools:[{rolls:{type:uniform,min:2,max:6},entries:[{type:item,name:stone},{type:item,name:dirt}]}],random_sequence:\"t:inline\"}", "{pools:[{rolls:2,entries:[{type:loot_table,value:\"t:none\"},{type:item,name:dirt}]}]}",
                 "{pools:[{rolls:2,entries:[{type:item,name:stone}]}]}", "{type:block}", "{pools:[{rolls:1,entries:[{type:loot_table,value:\"t:gone\"}]}]}", "t:gone", "minecraft:empty", "empty", "blocks/stone",
                 "{type:chest,pools:[{rolls:1,entries:[{type:item,name:stone,modifier:{type:copy_name,source:block_entity}}]}]}", "{pools:[{rolls:1,entries:[{type:item,name:stone,modifier:{type:copy_name,source:block_entity}}]}]}"):
        for _ in range(2):
            p.do("data modify block 3 -60 3 Items set value []")
            p.value(f"loot replace block 3 -60 3 container.0 27 loot {body}")
            p.show("block 3 -60 3", "Items")
    # Filling a container shuffles and splits.
    for name in ("rolls", "counts", "stock", "enchant_randomly", "order", "none", "gone", "contents"):
        for seed in (0, 5, -3):
            p.do("setblock 5 -60 3 air")
            p.do(f'setblock 5 -60 3 chest{{LootTable:"t:{name}",LootTableSeed:{seed}L}}')
            p.show("block 5 -60 3")
            p.value("item replace block 5 -60 3 container.26 with stick")
            p.show("block 5 -60 3")
    p.do('setblock 5 -60 3 air')
    p.do('setblock 5 -60 3 chest{LootTable:"t:gone",Items:[{Slot:0b,id:"minecraft:dirt"}]}')
    p.value("item replace block 5 -60 3 container.3 with stone")
    p.show("block 5 -60 3")
    for line in ("loot give Alice fish t:rolls 3 -60 3", "loot give Alice fish t:gone 3 -60 3", "loot give Alice fish {pools:[]} 3 -60 3 mainhand", "loot give Alice loot t:rolls", "loot give Alice loot t:none",
                 "loot give Alice loot t:tag_one", "loot give Alice loot {}"):
        p.value(line)
    for line in ("loot give Alice loot ", "loot give Alice loot t:o", "loot give Alice loot minecraft:chests/i", "loot give Alice fish t:s",):
        p.complete(line)


def marks(plain=False):
    """A table that shows what can be told where it is rolled. A `plain` one asks for nothing a typed table naming it may lack."""
    asks = {
        "always": YES,
        **{f"{who}_{kind}": is_type(kind, who) for who in ("this", "attacker", "direct_attacker", "attacking_player", "target_entity", "interacting_entity") for kind in ("player", "pig", "arrow", "zombie")},
        **{f"{who}_any": {"type": "entity_properties", "entity": who, "predicate": {}} for who in ("this", "attacker", "direct_attacker", "attacking_player", "target_entity", "interacting_entity")},
        "killed_by_player": {"type": "killed_by_player"},
        "source": {"type": "damage_source_properties", "predicate": {}},
        "source_direct": {"type": "damage_source_properties", "predicate": {"is_direct": True}},
        "source_indirect": {"type": "damage_source_properties", "predicate": {"is_direct": False}},
        "source_projectile": {"type": "damage_source_properties", "predicate": {"tags": [{"id": "#minecraft:is_projectile", "expected": True}]}},
        "source_not_fire": {"type": "damage_source_properties", "predicate": {"tags": [{"id": "#minecraft:is_fire", "expected": False}]}},
        "source_by_player": {"type": "damage_source_properties", "predicate": {"source_entity": {"entity_type": "player"}}},
        "source_through_arrow": {"type": "damage_source_properties", "predicate": {"direct_entity": {"entity_type": "arrow"}}},
        "tool": {"type": "match_tool", "predicate": {}},
        "tool_sword": {"type": "match_tool", "predicate": {"items": "iron_sword"}},
        "tool_empty": {"type": "match_tool", "predicate": {"count": 0}},
        "state": {"type": "match_block"},
        "state_furnace": {"type": "match_block", "blocks": "furnace"},
        "location": {"type": "location_check", "predicate": {}},
        "corner": {"type": "location_check", "predicate": {"position": {"x": 4, "y": -60, "z": 4}}},
        "centre": {"type": "location_check", "predicate": {"position": {"x": 4.5, "y": -59.5, "z": 4.5}}},
        "bottom": {"type": "location_check", "predicate": {"position": {"x": 4.5, "y": -60, "z": 4.5}}},
        "block_furnace": {"type": "location_check", "predicate": {"block": {"blocks": "furnace"}}},
        "block_air": {"type": "location_check", "predicate": {"block": {"blocks": "#air"}}},
        "survives": {"type": "survives_explosion"},
        "looting": {"type": "random_chance_with_enchanted_bonus", "enchantment": "looting", "unenchanted_chance": 0, "enchanted_chance": 1},
        "fortune": {"type": "table_bonus", "enchantment": "fortune", "chances": [0, 1]},
        "active": {"type": "enchantment_active_check", "active": True},
    }
    pools = [pool(item("paper", condition=test, modifier=fn("set_name", name=name))) for name, test in asks.items()]
    lucky = [pool(item("gold_nugget", weight=0, quality=1, modifier=fn("set_name", name="luck")))]
    extra = [one_with("gold_ingot", fn("set_name", name="increase"), fn("enchanted_count_increase", enchantment="looting", count=1)),
             one_with("gold_ingot", fn("set_name", name="bonus"), fn("apply_bonus", enchantment="fortune", formula="uniform_bonus_count", parameters={"bonusMultiplier": 0}))]
    copied = [one_with("stick", fn("set_name", name=f"no {who}", target="item_name"), fn("copy_name", source=who)) for who in ("block_entity", "this", "attacker", "direct_attacker", "attacking_player")]
    copied.append(one_with("stick", fn("set_name", name="no tool", target="item_name"), fn("copy_components", source="tool", include=["enchantments"])))
    copied.append(one_with("stick", fn("set_name", name="no nbt", target="item_name"), fn("copy_custom_data", source="block_entity", ops=[{"source": "x", "target": "x", "op": "replace"}])))
    copied.append(one_with("stick", fn("set_name", name="no state", target="item_name"), fn("copy_state", block="furnace", properties=["lit", "facing"])))
    return {"pools": pools + lucky + ([] if plain else extra + copied), "random_sequence": "t:marks"}


STOCK = ("blocks/furnace", "blocks/oak_planks", "blocks/decorated_pot", "entities/pig", "entities/zombie", "entities/chicken", "entities/player", "gameplay/fishing", "gameplay/piglin_bartering", "gameplay/chicken_lay", "shearing/sheep",
         "archaeology/desert_well", "gameplay/sniffer_digging", "harvest/sweet_berry_bush", "chests/igloo_chest", "pots/trial_chambers/corridor", "gameplay/cat_morning_gift", "spawners/trial_chamber/key", "chests/trial_chambers/reward",
         "gameplay/hero_of_the_village/unemployed_gift", "carve/pumpkin", "equipment/trial_chamber")
CONTEXT_PACK = files(loot_table={f"minecraft:{name}": marks(name.endswith("trial_chamber") or name.startswith("chests/trial")) for name in STOCK} | {"marks": marks(True)},
                     advancement={"reward": {"criteria": {"c": {"trigger": "impossible"}}, "rewards": {"loot": ["t:marks"]}}})


@session(packs={"p": CONTEXT_PACK})
def contexts(p):
    """What each way of rolling a table tells it."""
    p.freeze()
    p.do("tick unfreeze")
    p.do("gamerule mob_drops true")
    p.do("gamerule spawn_mobs false")
    p.do("gamemode survival Alice")
    p.do("setblock 8 -60 8 chest")
    p.do("setblock 9 -60 8 air")
    p.do("give Alice iron_sword[enchantments={looting:3,fortune:2}]")
    read = r'execute as @e[type=item,distance=..40] run data get entity @s Item'

    def dropped(line, wait=0.6, also=()):
        p.do("kill @e[type=item]")
        p.value(line)
        p.idle(wait)
        for each in also:
            p.command(each)
        p.command(read)
        p.do("kill @e[type=item]")

    def placed(line):
        p.do("data modify block 8 -60 8 Items set value []")
        p.value(line)
        p.show("block 8 -60 8", "Items")

    furnace = 'setblock 4 -60 4 furnace[lit=true,facing=east]{CustomName:"F",x:1}'
    for sword in (True, False):
        p.do("clear Alice")
        if sword:
            p.do("give Alice iron_sword[enchantments={looting:3,fortune:2}]")
        p.do(furnace)
        for tail in ("", " mainhand", " offhand", " iron_sword", " iron_sword[enchantments={fortune:1}]"):
            p.do("kill @e[type=item]")
            p.do("setblock 4 -60 4 air")
            p.do(furnace)
            p.value(f"loot spawn 8 -58 8 mine 4 -60 4{tail}")
            p.idle(0.1)
            p.command(read)
        p.do('summon pig 4.5 -60 4.5 {NoAI:1b,Tags:[pig],CustomName:"P"}')
        p.do("kill @e[type=item]")
        p.value("loot spawn 8 -58 8 kill @e[tag=pig,limit=1]")
        p.idle(0.1)
        p.command(read)
        p.value("execute as @e[tag=pig] run loot spawn 8 -58 8 kill @s")
        p.idle(0.1)
        p.command(read)
        p.do("kill @e[tag=pig]")
        for line in ("loot spawn 8 -58 8 fish t:marks 4 -60 4", "loot spawn 8 -58 8 fish t:marks 4 -60 4 mainhand", "loot spawn 8 -58 8 loot t:marks", "execute positioned 4 -60 4 run loot spawn 8 -58 8 loot t:marks"):
            p.do("kill @e[type=item]")
            p.value(line)
            p.idle(0.1)
            p.command(read)
    p.do(furnace)
    dropped("setblock 4 -60 4 air destroy")
    p.do("setblock 4 -60 4 oak_planks")
    # A floor that stays, so only the planks fall.
    p.do("fill -4 -61 -4 12 -61 12 obsidian")
    p.do("setblock 8 -60 8 air")
    p.do("summon tnt 5.5 -60 4.5 {fuse:25}")
    dropped("time query gametime", 1)
    for how in ("generic", "player_attack by Alice", "mob_attack by @e[tag=zombie,limit=1]", "arrow by @e[tag=arrow,limit=1] from Alice", "arrow by @e[tag=arrow,limit=1]", "in_fire"):
        p.do("summon zombie 12.5 -60 4.5 {NoAI:1b,Silent:1b,Tags:[zombie],PersistenceRequired:1b,CustomName:\"Z\"}")
        p.do("summon arrow 14.5 -40 4.5 {NoGravity:1b,Tags:[arrow]}")
        p.do('summon pig 4.5 -60 4.5 {NoAI:1b,Tags:[pig],CustomName:"P"}')
        dropped(f"damage @e[tag=pig,limit=1] 100 {how}", 1.5)
        p.do("kill @e[tag=arrow]")
        p.do("tp @e[tag=zombie] 12.5 -200 4.5")
        p.idle(1)
    p.do('summon pig 4.5 -60 4.5 {NoAI:1b,Tags:[pig],CustomName:"P"}')
    p.do("damage @e[tag=pig,limit=1] 1 player_attack by Alice")
    dropped("kill @e[tag=pig]", 1.5)
    p.do("summon chicken 4.5 -60 4.5 {NoAI:1b,Tags:[hen],EggLayTime:2}")
    dropped("time query gametime", 0.8)
    p.do("kill @e[tag=hen]")
    p.do("clear Alice")
    dropped("advancement grant Alice only t:reward", 0.5, ["data get entity Alice Inventory"])
    p.do("clear Alice")
    # Opened by a hopper, a player and an axe.
    p.do('setblock 4 -60 4 chest{LootTable:"minecraft:chests/igloo_chest",CustomName:"C"}')
    p.value("loot insert 4 -60 4 loot minecraft:gameplay/sniffer_nothing")
    p.do('setblock 4 -60 4 air')
    p.do('setblock 4 -60 4 chest{LootTable:"minecraft:chests/igloo_chest",CustomName:"C"}')
    p.value("item replace block 4 -60 4 container.26 with stone")
    p.show("block 4 -60 4", "Items")
    p.do('setblock 4 -60 4 air')
    p.do('setblock 4 -60 4 chest{LootTable:"minecraft:chests/igloo_chest",CustomName:"C"}')
    dropped("setblock 4 -60 4 air destroy")
    p.do('setblock 4 -60 4 chest{LootTable:"minecraft:chests/igloo_chest",CustomName:"C"}')
    p.do("tp Alice 2.5 -60 4.5 -90 20")
    use(p, 4, -60, 4)
    p.show("block 4 -60 4", "Items")
    p.do('setblock 4 -60 4 air')
    # Too far off to pick up what falls.
    p.do("tp Alice 0.5 -60 4.5 -90 20")
    p.do('setblock 4 -60 4 minecraft:sweet_berry_bush[age=3]')
    p.do("kill @e[type=item]")
    use(p, 4, -60, 4)
    p.idle(0.2)
    p.command(read)
    p.show("entity Alice", "Inventory")
    p.do("clear Alice")
    p.do('setblock 4 -60 4 decorated_pot{LootTable:"minecraft:pots/trial_chambers/corridor"}')
    dropped("setblock 4 -60 4 air destroy")


@session(packs={"p": files(loot_table={"box": table("stone"), "gone": table("gold_ingot"), "minecraft:chests/igloo_chest": table("diamond")})})
def chests(p):
    """Unopened chests that name a pack's table, over reloads that change it or take it away."""
    p.freeze()
    pack = p.work / "world/datapacks/p/data"

    def write(name, body):
        path = pack / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(body)) if body is not None else path.unlink()
        p.row("write", name, "" if body is None else json.dumps(body))

    def swap(line="reload"):
        p.value(line)
        p.idle(3)
        p.row("swapped")

    def put():
        for x, name in ((3, "t:box"), (5, "t:gone"), (7, "minecraft:chests/igloo_chest"), (9, "t:new")):
            p.do(f"setblock {x} -60 3 air")
            p.do(f'setblock {x} -60 3 chest{{LootTable:"{name}",LootTableSeed:3L}}')

    def look():
        for x in (3, 5, 7, 9):
            p.value(f"item replace block {x} -60 3 container.26 with stick")
            p.show(f"block {x} -60 3")

    put()
    look()
    put()
    write("t/loot_table/box.json", table("dirt", rolls=2))
    write("t/loot_table/gone.json", None)
    write("minecraft/loot_table/chests/igloo_chest.json", None)
    write("t/loot_table/new.json", table("emerald"))
    swap()
    look()
    put()
    write("t/loot_table/box.json", {"pools": 5})
    swap()
    look()
    put()
    swap('datapack disable "file/p"')
    look()


def use(p, x, y, z):
    """Alice clicks a block with whatever she holds."""
    p.flush()
    p.row("use", x, y, z)
    p.flush()
    spot = ((x & 0x3FFFFFF) << 38 | (z & 0x3FFFFFF) << 12 | (y & 0xFFF)).to_bytes(8, "big")
    p.client.send("use_item_on", var(0) + spot + var(1) + struct.pack(">fff??", .5, .5, .5, False, False) + var(900 + x))
    p.idle(0.3)


MODES = {"broken": broken, "modifiers": modifiers, "predicates": predicates, "players": players, "entities": entities,
         "numbers": numbers, "selectors": selectors, "modify": modify, "tables": tables, "contexts": contexts, "chests": chests}

if __name__ == "__main__":
    if not 3 <= len(sys.argv) <= 4 or sys.argv[2] not in MODES:
        raise SystemExit(__doc__ + "\nModes: " + " ".join(MODES))
    work = Path(sys.argv[1])
    work.mkdir(parents=True, exist_ok=True)
    with (work / f"{sys.argv[2]}.tsv").open("w") as out:
        MODES[sys.argv[2]](work, Path(sys.argv[3]).resolve() if len(sys.argv) == 4 else None, out)
