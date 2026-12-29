"""Print rotated layouts for the experimental wire probe."""

from itertools import count

DIRECTIONS = ["east", "south", "west", "north"]


# Layouts share a world. Keep each on a separate floor.
floors = count(8, 5)


def circuit(turn, name, ticks=16):
    print(f"case {name}_{DIRECTIONS[turn]} {next(floors)} {ticks} -2 3")
    print("0 0 -1 0 15 -1 15 stone")

    def put(x, z, state="redstone_wire", *, y=0, tick=0):
        for _ in range(turn):
            x, z = 15 - z, x
        if state == "use":
            print(tick, "use", x, y, z)
        elif state == "redstone_wire":
            print(tick, "place", x, y, z, state)
        else:
            print(tick, x, y, z, state)

    return put


def pulse(put, x, z):
    put(x, z, "redstone_block", tick=2)
    put(x, z, "air", tick=9)


for turn in range(4):
    back = DIRECTIONS[(turn + 2) % 4]
    for load in ["piston[facing=up]", f"repeater[facing={back}]", f"comparator[facing={back}]",
                 f"observer[facing={back}]", "iron_door", "note_block", "redstone_lamp",
                 "powered_rail", "hopper", "dropper[facing=up]"]:
        put = circuit(turn, load.split("[")[0])
        for z in [4, 10]:
            for x in range(7, 12):
                put(x, z)
            put(12, z, load)
            if load == "iron_door":
                put(12, z, "iron_door[half=upper]", y=1)
        for z in range(5, 10):
            put(7, z)
        for x in range(3, 7):
            put(x, 7)
        pulse(put, 2, 7)

    put = circuit(turn, "loop")
    for x in range(4, 12):
        for z in [4, 10]:
            put(x, z)
    for z in range(5, 10):
        for x in [4, 11]:
            put(x, z)
    pulse(put, 3, 7)
    put(12, 7, "redstone_block", tick=4)
    put(7, 4, "air", tick=6)
    put(7, 4, tick=8)
    put(12, 7, "air", tick=12)

    put = circuit(turn, "step")
    for x in range(3, 13):
        raised = 6 <= x <= 8
        if raised:
            put(x, 7, "stone")
        put(x, 7, y=int(raised))
    put(4, 7, "stone", y=1)
    put(12, 7, "redstone_lamp", y=1)
    pulse(put, 2, 7)
    put(5, 7, "stone", y=1, tick=5)
    put(5, 7, "air", y=1, tick=7)

    put = circuit(turn, "dot")
    put(7, 7)
    put(8, 7, "redstone_lamp")
    put(7, 7, "redstone_block", y=1, tick=2)
    put(7, 7, "air", y=1, tick=9)
    put(7, 7, "use", tick=4)
    put(7, 7, "use", tick=7)

    # A vertical input leaves four equally distant outputs.
    put = circuit(turn, "star", 512)
    put(7, 7)
    for dx, dz in [(1, 0), (-1, 0), (0, 1), (0, -1)]:
        put(7 + dx, 7 + dz)
        put(7 + 2 * dx, 7 + 2 * dz, "redstone_lamp")
    put(7, 7, "redstone_block", y=1, tick="1%2")
    put(7, 7, "air", y=1, tick="0%2")

# Repeat the horizontal fork with a lever instead of a placed power source.
put = circuit(0, "lever", 512)
for x in range(4, 9):
    put(x, 7)
for z in [4, 5, 6, 8, 9, 10]:
    put(8, z)
for z in [3, 11]:
    put(8, z, "note_block")
put(3, 7, "lever[face=floor,facing=east]")
put(3, 7, "use", tick="1%2")
put(3, 7, "use", tick="0%2")

put = circuit(0, "bypass")
for x in range(3, 13):
    put(x, 7)
for x in range(6, 10):
    put(x, 6)
for x in [7, 8]:
    put(x, 8, "observer[facing=north]")
put(2, 7, "redstone_block", tick=1)
put(13, 7, "redstone_block", tick=3)
put(7, 7, "air", tick=5)
put(2, 7, "air", tick=7)
put(7, 7, tick=9)
put(13, 7, "air", tick=11)

put = circuit(0, "raised", 12)
put(7, 7, "stone")
put(7, 7, y=1)
for i in [4, 5, 6, 8, 9, 10]:
    put(i, 7)
    put(7, i)
put(7, 7, "redstone_block", y=2, tick=1)
put(6, 7, "stone", y=1, tick=3)
put(7, 7, "air", y=2, tick=5)
put(6, 7, "air", y=1, tick=7)
put(7, 7, "redstone_block", y=2, tick=9)
put(7, 7, "air", tick=11)
