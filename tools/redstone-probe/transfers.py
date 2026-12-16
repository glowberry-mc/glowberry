"""Print independent dropper lanes for all six faces, plus hopper extraction."""

faces = [
    ("down", 0, 1, 0),
    ("up", 0, -1, 0),
    ("east", -1, 0, 0),
    ("west", 1, 0, 0),
    ("south", 0, 0, -1),
    ("north", 0, 0, 1),
]


def stacks(item, slots, count=64):
    return ",".join(f'{{Slot:{i}b,id:"minecraft:{item}",count:{count}}}' for i in range(slots))


def target(name, x, z, full, y=0):
    if name.endswith("_minecart"):
        slots = 5 if name == "hopper_minecart" else 27
        contents = f',Items:[{stacks("stone", slots)}]' if full else ""
        # Isolate the block transfer from the cart's own collection tick.
        print(f"0 summon {name} {x}.5 {y} {z}.5 {{Enabled:0b{contents}}}")
        return
    state = name
    data = ""
    if name == "crafter":
        data = "disabled_slots:[I;0,2,3,4,5,6,7,8]"
        if full:
            data += ',Items:[{Slot:1b,id:"minecraft:stone",count:64}]'
    elif full:
        if name == "composter":
            state += "[level=8]"
        elif name == "decorated_pot":
            data = 'item:{id:"minecraft:stone",count:64}'
        elif name == "jukebox":
            state += "[has_record=true]"
            data = 'RecordItem:{id:"minecraft:music_disc_13",count:1}'
        elif name == "chiseled_bookshelf":
            state += "[" + ",".join(f"slot_{i}_occupied=true" for i in range(6)) + "]"
            data = f'Items:[{stacks("book", 6, 1)}]'
        elif name == "oak_shelf":
            data = f'Items:[{stacks("stone", 3)}]'
        elif name == "brewing_stand":
            state += "[has_bottle_0=true,has_bottle_1=true,has_bottle_2=true]"
            data = f'Items:[{stacks("glass_bottle", 3, 1)},{{Slot:3b,id:"minecraft:nether_wart",count:64}}]'
    print(f"0 {x} {y} {z} {state}")
    if data:
        kind = "shelf" if name == "oak_shelf" else name
        print(f'0 data {x} {y} {z} {{id:"minecraft:{kind}",{data}}}')


for index, (name, item) in enumerate([
    ("brewing_stand", "glass_bottle"),
    ("composter", "cake"),
    ("crafter", "stone"),
    ("decorated_pot", "stone"),
    ("chiseled_bookshelf", "book"),
    ("jukebox", "music_disc_13"),
    ("oak_shelf", "stone"),
    ("chest_minecart", "stone"),
    ("hopper_minecart", "stone"),
]):
    left = 8640 + index * 32
    print(f"case transfer_{name} 96 10 -2 6 {left} 0 {left + 31} 15")
    print(f"0 {left} -1 0 {left + 31} -1 15 stone")
    for z in (2, 7, 12):
        for i, (direction, dx, dy, dz) in enumerate(faces):
            x = left + 2 + 5 * i
            offer = "dirt" if z == 12 else item
            if name == "brewing_stand" and direction == "down" and z != 12:
                offer = "nether_wart"
            target(name, x, z, z == 7)
            print(f"0 {x + dx} {dy} {z + dz} dropper[facing={direction}]")
            print(f"0 items {x + dx} {dy} {z + dz} 0 {offer} 1")
            print(f"1 {x + 2 * dx} {2 * dy} {z + 2 * dz} redstone_block")
    x = left + 30
    print(f"0 {x} -1 7 hopper")
    target(name, x, 7, True)

    # Repeat the valid and full lanes with every possible hopper orientation.
    # A second transfer tests merging and the single-item slot limits.
    print(f"0 {left} 4 0 {left + 31} 4 15 stone")
    for z in (2, 7):
        for i, (direction, dx, dy, dz) in enumerate(faces):
            if direction == "up":
                continue
            x = left + 2 + 5 * i
            offer = "nether_wart" if name == "brewing_stand" and direction == "down" else item
            target(name, x, z, z == 7, 5)
            print(f"0 {x + dx} {5 + dy} {z + dz} hopper[facing={direction}]")
            for slot in range(2):
                print(f"0 items {x + dx} {5 + dy} {z + dz} {slot} {offer} 1")
