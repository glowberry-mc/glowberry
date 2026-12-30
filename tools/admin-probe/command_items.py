"""Compare bracketed item names, hover data and stored results.

The loot replay covers mined blocks. Here we also exercise a partial function
failure, forks and a late observer of a named weapon. This does not cover
every component combination, private commands, or client rendering.
"""
import io

from command_targets import Client, FLAT, Server, compare, flatten, pack, text
from replies import components


def record(work, binary):
    pack(work / "world/datapacks", "items", {
        "p:give": "return run give Bob nether_star",
        "p:partial": "give Bob stone\nreturn run give Bob mace 101",
    })
    server = Server(work, io.StringIO(), binary, **FLAT)
    rows = []
    try:
        server.join()
        server.do("gamerule show_advancement_messages false")
        bob = Client(server.port, "Bob")
        server.do("tp @a 0 -60 0")
        server.idle(2)

        def check(line):
            server.do("data merge storage p:out {ok:-1,n:-1}")
            replies = server.run("execute store success storage p:out ok int 1 "
                                 "store result storage p:out n int 1 run " + line)
            reply, = server.run("data get storage p:out")
            fields = flatten(text(reply)["with"][-1]).strip("{}")
            rows.append([line, [components(text(b)) for b in replies],
                         dict(pair.split(": ") for pair in fields.split(", "))])

        for item in ("stone", "conduit", "nether_star", "mace", "elytra[!rarity]",
                     'stone[custom_name="Rock"]', 'stone[item_name="Pebble"]',
                     'enchanted_book[stored_enchantments={sharpness:1}]',
                     "stone[stored_enchantments={sharpness:1}]", "diamond_sword[enchantment_glint_override=true]",
                     "diamond_sword[enchantment_glint_override=false,enchantments={sharpness:1}]",
                     "mace[rarity=epic]", "stone[!rarity]"):
            check("give Bob " + item)
        profile = 'profile={name:"Steve",id:[I;1,2,3,4]}'
        for extra in ("", ',custom_name="Mask"', ',item_name="Mask"'):
            check(f"give Bob player_head[{profile}{extra}]")
        for rarity in ("common", "uncommon", "rare", "epic"):
            for enchant in ("", ",enchantments={sharpness:1}"):
                check(f"give Bob diamond_sword[rarity={rarity}{enchant}]")
        for line in ("give @a[tag=none] stone", "give @a stone 3", "give Bob mace 101",
                     "item replace entity Bob weapon.mainhand with nether_star 3",
                     "item replace entity @a armor.head with conduit",
                     "item replace entity Bob container.53 with stone",
                     "loot give Bob loot minecraft:blocks/stone",
                     "loot give Bob loot minecraft:blocks/diamond_block",
                     "function p:give", "function p:partial", "execute as @a run give @s nether_star"):
            check(line)
        check('item replace entity Alice weapon.mainhand with diamond_sword[custom_name="Edge",enchantments={sharpness:1}]')
        late = Client(server.port, "Cal")
        server.idle(1)
        server.do("damage Bob 500 player_attack by Alice")
        rows.append(["late", components(text(late.until("system_chat", b"death.attack")[:-1]))])
        late.close()
        bob.close()
    finally:
        server.stop()
    return rows


if __name__ == "__main__":
    compare(record, "GLOWBERRY_COMMAND_ITEMS", "items.json", 1)
