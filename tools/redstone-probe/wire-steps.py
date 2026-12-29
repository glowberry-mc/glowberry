"""Can a signal go up and down the same step?"""

from itertools import count

heights = count(16, 8)
for block in ["stone", "glass", "hopper", "oak_slab[type=top]"]:
    for reverse in [False, True]:
        for first in ["high", "low"]:
            name = block.split("[")[0] + ("_west" if reverse else "_east")
            print("case", f"{name}_{first}", next(heights), 14, -2, 4)
            print("0 0 -1 0 15 -1 15 stone")

            def put(t, x, y, state):
                if reverse:
                    x = 15 - x
                if state == "redstone_wire":
                    print(t, "place", x, y, 7, state)
                else:
                    print(t, x, y, 7, state)

            for x in range(3, 12):
                if x >= 7:
                    put(0, x, 0, block if x == 7 else "stone")
                put(0, x, int(x >= 7), "redstone_wire")
            a, b = (12, 1), (2, 0)
            if first == "low":
                a, b = b, a
            put(1, *a, "redstone_block")
            put(3, *a, "air")
            put(5, *b, "redstone_block")
            put(7, 7, 0, "air")
            put(9, 7, 0, block)
            put(11, 7, 1, "redstone_wire")
            put(13, *b, "air")
