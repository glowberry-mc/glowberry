# Farm probe

Use Java 25 and the server bundle from `cargo xtask datagen`. Set
`GLOWBERRY_SERVER_JAR` to use another bundled jar. The probe starts an offline
game test world with random ticking disabled. Give it a fresh working
directory and keep the world and trace outside the checkout.

```sh
work="$(mktemp -d)"
tools/farm-probe/run.sh "$work"
GLOWBERRY_FARM_TRACE="$work/farm.txt" cargo test -p glowberry-server matches_vanilla_farm_trace -- --nocapture
```

Each line describes a plot and its observed outcomes. Block numbers are state
ids from the selected version. The replay checks the water search, the drying
sequence, support, the delay from a full composter to a ready one and the
result of emptying it exactly.

Each random case resets the plot between 8,192 independent trials. The
`tick` and `meal` histograms count the lower state, upper state and number
of items used together. They cover individual ages, wet and dry soil, rows,
crossings, diagonals, an obstructed pitcher crop and a room lit at levels
7, 8 and 9. The `loot` lines give totals by item for each age. The `fall`
lines vary entity, distance and mob griefing. The `fill` lines record both
items consumed and level changes for each compost provider and a control.

Glowberry uses its own seeded gameplay random source. The replay requires
identical deterministic outcomes and allows five standard errors for the
difference between two sampled proportions. For multi-item drops it uses
the maximum variance of the three bonus rolls.
The normal server tests also exercise rain, falling players and mobs, and
a hopper line with a blocked output. The [redstone probe](../redstone-probe/README.md)
checks hopper and comparator updates in order during a composting cycle.
