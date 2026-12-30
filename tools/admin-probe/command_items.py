"""Compare bracketed item names, hover data and stored results.

The loot replay covers mined blocks. Here we also exercise a partial function
failure, forks and a late observer of a named weapon. This does not cover
every component combination, private commands, or client rendering.
"""
import io

from command_targets import Client, FLAT, Server, compare, flatten, pack, text
from locations import string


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

        def save(line, replies):
            reply, = server.run("data get storage p:out")
            fields = flatten(text(reply)["with"][-1]).strip("{}")
            rows.append([line, [text(b) for b in replies],
                         dict(pair.split(": ") for pair in fields.split(", "))])

        def check(line):
            server.do("data merge storage p:out {ok:-1,n:-1}")
            replies = server.run("execute store success storage p:out ok int 1 "
                                 "store result storage p:out n int 1 run " + line)
            save(line, replies)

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
        for item in ("stone[max_stack_size=64]", "stone[enchantments={}]", "stone[!item_name]",
                     "player_head[!profile]", "goat_horn[instrument=ponder_goat_horn]",
                     "compass[lodestone_tracker={}]", "shield[base_color=red]",
                     'written_book[written_book_content={title:{raw:"Story"},author:"Alice"}]'):
            check("give Bob " + item)
        for item in ('stone[custom_name="Rock"]', 'stone[item_name="Pebble"]',
                     'shield[base_color=red,item_name="Mask"]',
                     'compass[lodestone_tracker={},item_name="Mask"]',
                     'written_book[written_book_content={title:{raw:"Story"},author:"Alice"},item_name="Mask"]',
                     f'player_head[{profile},item_name="Mask"]',
                     *(f'{kind}[potion_contents="minecraft:healing",item_name="Mask"]'
                       for kind in ("potion", "lingering_potion", "splash_potion", "tipped_arrow"))):
            check("item replace entity Bob weapon.mainhand with " + item)
            check("enchant Bob sharpness")
        server.do('summon item ~ ~2 ~ {PickupDelay:32767s,Item:{id:"minecraft:player_head",count:1,'
                  'components:{"minecraft:profile":{name:"Steve",id:[I;1,2,3,4]}}}}')
        check("execute if entity @e[type=item,name=\"Steve's Head\"]")
        title = 'written_book_content={title:{raw:"Story"},author:"Alice"}'
        for item in (f'stone[{title},custom_name="Rock"]', f'shield[base_color=red,{title}]',
                     'stone[written_book_content={title:{raw:""},author:"Alice"}]',
                     'stone[!profile,rarity=rare,max_stack_size=64]',
                     'stone[item_name={translate:"block.minecraft.stone"}]',
                     'potion[potion_contents={}]'):
            check("give Bob " + item)
        server.do('summon item ~ ~2 ~ {PickupDelay:32767s,Item:{id:"minecraft:stone",count:1,'
                  'components:{"minecraft:written_book_content":{title:{raw:"Story"},author:"Alice"},'
                  '"minecraft:custom_name":"Rock","minecraft:item_name":"Pebble"}}}')
        for name in ("Story", "Rock", "Pebble"):
            check(f"execute if entity @e[type=item,name={name}]")
        # Send control characters as SNBT escapes so they survive chat validation.
        spaces = (*range(9, 14), *range(28, 33), 0x85, 0xa0, 0x1680, *range(0x2000, 0x200c),
                  0x2028, 0x2029, 0x202f, 0x205f, 0x3000, 0xfeff)
        for code in spaces:
            check(f'item replace entity Bob weapon.mainhand with stone['
                  f'written_book_content={{title:{{raw:"\\u{code:04x}"}},author:"Alice"}}]')
            check("enchant Bob sharpness")
        for title in ("   ", r"\t\n ", " Story "):
            check(f'give Bob written_book[written_book_content={{title:{{raw:"{title}"}},author:"Alice"}}]')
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
        # Restore feedback before the list barrier and the storage read.
        for line in ("give Bob stone", "item replace entity Bob weapon.mainhand with conduit",
                     "loot give Bob loot minecraft:blocks/diamond_block"):
            server.do("data merge storage p:out {ok:-1,n:-1}")
            for command in ("gamerule log_admin_commands false", "gamerule send_command_feedback false",
                            "execute store success storage p:out ok int 1 "
                            "store result storage p:out n int 1 run " + line):
                server.client.send("chat_command", string(command))
            replies = server.run("gamerule send_command_feedback true")
            save("quiet " + line, replies)
            server.do("gamerule log_admin_commands true")
        check('item replace entity Alice weapon.mainhand with diamond_sword[custom_name="Edge",enchantments={sharpness:1}]')
        late = Client(server.port, "Cal")
        server.idle(1)
        server.do("damage Bob 500 player_attack by Alice")
        rows.append(["late", text(late.until("system_chat", b"death.attack")[:-1])])
        late.close()
        bob.close()
    finally:
        server.stop()
    return rows


if __name__ == "__main__":
    compare(record, "GLOWBERRY_COMMAND_ITEMS", "items.json", 1)
