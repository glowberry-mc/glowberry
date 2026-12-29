"""Small independent inputs for the experimental wire replay."""

from itertools import count

heights = count(8, 6)
directions = ["east", "south", "west", "north"]


def plot(name, turn=0):
    print("case", name + "_" + directions[turn], next(heights), 16, -2, 4)
    print("0 0 -1 0 15 -1 15 stone")

    def put(x, z=7, state="redstone_wire", y=0, t=0):
        for _ in range(turn):
            x, z = 15 - z, x
        if state == "redstone_wire":
            print(t, "place", x, y, z, state)
        else:
            print(t, x, y, z, state)

    return put


for turn in [0, 1, 3]:
    back = directions[(turn + 2) % 4]
    forward = directions[turn]
    for load in ["stone", "repeater", "comparator", "observer", "redstone_wall_torch", "piston"]:
        put = plot("through_" + load, turn)
        for i in range(3, 7):
            put(i)
        if load == "redstone_wall_torch":
            put(7, state="stone")
            put(8, state=f"{load}[facing={forward}]")
        elif load == "piston":
            put(7, state=f"sticky_piston[facing={forward}]")
            put(8, state="redstone_block")
        elif load == "stone":
            put(7, state=load)
        else:
            put(7, state=f"{load}[facing={back}]")
        for i in range(10 if load == "piston" else 9 if load == "redstone_wall_torch" else 8, 13):
            put(i)
        put(13, state="redstone_lamp")
        put(2, state="redstone_block", t=2)
        put(2, state="air", t=9)

    for arms in range(1, 5):
        put = plot(f"support_{arms}", turn)
        put(7, state="stone")
        put(7, y=1)
        for dx, dz in [(1, 0), (0, -1), (-1, 0), (0, 1)][:arms]:
            for i in range(1, 4):
                put(7 + i * dx, 7 + i * dz)
        put(7, state="redstone_block", y=2, t=1)
        put(7, state="air", t=3)
        put(7, state="stone", t=5)
        put(7, y=1, t=7)
        put(7, y=1, state="air", t=9)

    for offset in [0, 1]:
        for first in [2, 12]:
            put = plot(f"meet_{offset}_{first}", turn)
            for x in range(3, 12):
                put(x, 5)
                put(x, 9)
            for z in range(6, 9):
                put(3, z)
                put(11, z)
            other = 14 - first
            put(first, 7 + offset, "redstone_block", t=1)
            put(other, 7, "redstone_block", t=3)
            put(first, 7 + offset, "air", t=5)
            put(other, 7, "air", t=7)
            put(first, 7 + offset, "redstone_block", t=7)
            put(other, 7, "redstone_block", t=9)
            put(first, 7 + offset, "air", t=9)

    # A powered trapdoor opens under a second wire during the first change.
    put = plot("nested", turn)
    for i in range(3, 8):
        put(i)
    put(8, state=f"iron_trapdoor[half=top,facing={forward}]")
    put(8, y=1)
    for i in range(9, 12):
        put(i)
    put(12, state="redstone_block")
    put(2, state="redstone_block", t=2)
    put(2, state="air", t=9)
