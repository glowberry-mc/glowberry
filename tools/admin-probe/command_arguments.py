"""Exercise each argument type from the generated command report on the wire."""
import io
import json

from command_values import compare
from locations import Client, FLAT, Server, data, field, string, text, var
from replies import components

# One route to each parser, with earlier arguments already supplied.
ROUTES = dict(line.split("|") for line in """
block_pos|clone
block_predicate|clone ~ ~ ~ ~ ~ ~ ~ ~ ~ filtered
block_state|fill ~ ~ ~ ~ ~ ~
bool|bossbar set a visible
column_pos|forceload add
component|bossbar add a
context_float_provider|compute block ~ ~ ~ float
context_int_provider|compute block ~ ~ ~ integer
dialog|dialog show Bob
dimension|clone ~ ~ ~ ~ ~ ~ to
double|attribute Bob minecraft:max_health base get
entity|advancement grant
entity_anchor|execute anchored
feature|place feature
float|compute block ~ ~ ~ float 1
float_range|execute if stopwatch a
function|debug function
game_profile|ban
gamemode|defaultgamemode
greedy_string|advancement grant Bob only story/root
heightmap|execute positioned over
hex_color|waypoint modify Bob color hex
int_range|execute if score Bob o matches
integer|bossbar set a max
item_predicate|clear Bob
item_slot|loot replace block ~ ~ ~
item_stack|give Bob
loot_modifier|item modify entity Bob weapon
loot_predicate|execute if predicate
loot_table|loot give Bob loot
message|say
nbt_compound_tag|data merge block ~ ~ ~
nbt_path|data get block ~ ~ ~
nbt_tag|data modify block ~ ~ ~ x append value
objective|execute if score Bob
objective_criteria|scoreboard objectives add a
operation|scoreboard players operation Bob o
particle|particle
quoted_string|datapack create
resource|advancement grant Bob from
resource_location|attribute Bob minecraft:max_health modifier add
resource_or_tag|effect clear Bob
resource_selector|test locate
rotation|execute rotated
score_holder|execute if score
scoreboard_slot|scoreboard objectives setdisplay
slot_source|execute if items block ~ ~ ~
style|scoreboard objectives modify o numberformat styled
swing_animation|swing Bob mainhand
swizzle|execute align
team|team empty
team_color|team modify a color
template_mirror|place template a ~ ~ ~ none
template_rotation|place template a ~ ~ ~
time|schedule function a
uuid|fetchprofile id
vec2|spreadplayers
vec3|damage Bob 1 generic at
word|ban-ip
""".strip().splitlines())


def parser_names(node):
    if "argument" in node:
        yield node["argument"]["type"].split(":")[-1]
    for child in node.get("children", {}).values():
        yield from parser_names(child)


def record(work, binary):
    report = json.loads((data / "reports/commands.json").read_text())
    missing = set(parser_names(report)) - ROUTES.keys()
    if missing:
        raise ValueError(f"Missing argument routes: {sorted(missing)}")
    server = Server(work / "server", io.StringIO(), binary, **FLAT)
    rows = []
    try:
        alice = server.join()
        bob = Client(server.port, "Bob")
        try:
            server.do("tp @a 0 -60 0")
            server.do("scoreboard objectives add o dummy")
            server.idle(2)
            for role, client in [("operator", alice), ("player", bob)]:
                for kind, head in ROUTES.items():
                    for suffix in ("", "m", "minecraft:s"):
                        line = f"{head} {suffix}"
                        server.idle(0.12)
                        client.send("command_suggestion", var(1) + string("/" + line))
                        rows.append([role, kind, line, client.until("command_suggestions").hex()])
            for kind, head in ROUTES.items():
                for suffix in ("@z", "@z bad"):
                    line = f"{head} {suffix}"
                    server.do("data merge storage probe:out {ok:-999,n:-999}")
                    messages = server.run("execute store success storage probe:out ok int 1 "
                                          f"store result storage probe:out n int 1 run {line}")
                    pair = [field(server, "storage probe:out", k) for k in ("ok", "n")]
                    rows.append(["parse", kind, line, pair, [components(text(x)) for x in messages]])
        finally:
            bob.close()
    finally:
        server.stop()
    return rows


if __name__ == "__main__":
    compare(record, "GLOWBERRY_COMMAND_ARGUMENTS", "arguments.json", 3)
