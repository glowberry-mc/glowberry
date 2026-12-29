"""Print multi-client StandProbe plots for boarding and leaving tracked vehicles."""
from itertools import product

print("join Charlie")
for kind, moving, transfer, hand in product(
    "minecart oak_boat oak_chest_boat horse camel back pig strider happy_ghast nautilus".split(),
    (False, True), (False, True), (False, True),
):
    print("plot", kind, "moving" if moving else "still",
          "transfer" if transfer else "ground", "hand" if hand else "command")
    print("cmd gamemode survival @a")
    print("Bob at 12 80 5")
    print("Charlie at 12 80 6")
    if transfer:
        print("cmd summon oak_boat 8.5 80 5.5 {Tags:[source]}")
        print("tick 1")
        print("cmd ride Alice mount @e[tag=source,limit=1]")
        print("tick 1")
    if kind == "minecart":
        print("cmd fill 5 80 8 12 80 8 rail[shape=east_west] strict")
    vehicle = "camel" if kind == "back" else kind
    gear = 'body:{id:"minecraft:white_harness"}' if kind == "happy_ghast" else 'saddle:{id:"minecraft:saddle"}'
    ai = 0 if moving else 1
    motion = "0.16" if moving else "0.0"
    print(f'cmd summon {vehicle} 8.5 80 8.5 {{Tags:[target],Tame:1b,Owner:[I;0,0,0,1],'
          f'Rotation:[45f,0f],NoGravity:1b,NoAI:{ai}b,Motion:[{motion}d,0d,0d],equipment:{{{gear}}},'
          'attributes:[{id:"minecraft:movement_speed",base:0.0}]}')
    print("tick 1")
    mount = "mount @e[tag=target,limit=1]"
    if kind == "back":
        print("cmd ride Charlie", mount)
    print("Alice tap last 0 0.2 0" if hand else "cmd ride Alice " + mount)
    print("tick 2")
    print("Alice input sneak" if hand else "cmd ride Alice dismount")
    print("tick 1")
    if hand:
        print("Alice input release")
    print("cmd ride Alice", mount)
    print("tick 1")
    print("cmd kill @e[tag=target]")
    print("tick 21")

# Change the seat twice before the next tracking pass.
print("plot roundtrip")
print("cmd summon minecart 8.5 80 7.5")
print("tick 1")
print("Alice tap last 0 0.2 0")
print("cmd ride Alice dismount")
print("tick 1")
