"""Rotated, delayed and vertically shifted checks for wire callbacks."""

from itertools import count

heights = count(10, 7)
for turn, forward in enumerate(["east", "south", "west", "north"]):
    def plot(name):
        print("case", f"{name}_{forward}", next(heights), 16, -2, 4)
        print("0 0 -1 0 15 -1 15 stone")

    def put(t, x, block="redstone_wire", y=0, z=6):
        for _ in range(turn):
            x, z = 15 - z, x
        print(t, "place" if block == "redstone_wire" else "", x, y, z, block)

    for rail in ["powered_rail", "activator_rail"]:
        plot("join_" + rail)
        put(1, 7, rail)
        put(3, 6, "redstone_block")
        put(5, 6, "air")
        put(7, 7, "air")

    plot("open")
    for x in range(3, 8):
        put(0, x)
    put(0, 8, f"iron_trapdoor[half=top,facing={forward}]")
    put(1, 8, y=1)
    put(2, 2, "redstone_block")
    put(5, 2, "air")

    plot("lift")
    put(0, 5, "sticky_piston[facing=up]")
    put(0, 5, "redstone_block", 1)
    for x in range(6, 12):
        put(0, x, "stone", 0)
        put(0, x, "stone", 1)
        put(0, x, y=2)
    put(2, 4, "redstone_block")
    put(8, 4, "air")

    plot("swap")
    for x in range(3, 12):
        for z in [4, 8]:
            put(0, x, z=z)
    for z in range(5, 8):
        for x in [3, 7, 11]:
            put(0, x, z=z)
    put(1, 2, "redstone_block")
    put(3, 12, "redstone_block")
    put(3, 2, "air")
    put(5, 7, "air")
    put(7, 7)
    put(9, 12, "air")
    put(9, 2, "redstone_block")
