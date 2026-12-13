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

The probe waits for daylight to return after removing the composter. Both
the probe and the replay reject outdoor plots below light 15. The `room`
plots use light levels 7, 8 and 9.

Most random cases run 8,192 independent trials. Dry plots use 524,288
random ticks to distinguish growth chances as close as 1 in 13 and 1 in 14.
The `tick` and `meal` histograms count the lower state, upper state and
number of items used together. They cover individual ages, wet and dry soil,
rows, crossings, diagonal crops and an obstructed pitcher crop. In
`soil_pair` only the centre and one diagonal neighbour have farmland.

Each `loot` line counts how often each item and harvest size occurred at
that age. The `fall` lines vary entity, distance and mob griefing. The
`lift` line gives the starting height, the pig and player's heights after
trampling, and the resulting block state. The `fill` lines record both items
consumed and level changes for each compost provider and a control.

Glowberry uses its own seeded gameplay random source. The replay requires
identical deterministic outcomes and allows five standard errors for the
difference between two sampled proportions. The normal server tests also
exercise rain in different biomes, falling players and mobs, and
a hopper line with a blocked output. The [redstone probe](../redstone-probe/README.md)
checks hopper and comparator updates in order during a composting cycle.

## Stems, berries and columns

Use a fresh directory for the second set of plots.

```sh
work="$(mktemp -d)"
tools/farm-probe/run.sh "$work" growth
GLOWBERRY_GROWTH_TRACE="$work/growth.txt" cargo test -p glowberry-server matches_vanilla_growth_trace
```

Each `tick`, `meal` or `pick` line starts with the trial count, light at the
plant and above it, and the plant's own light emission. The next fields give
the initial cells as `x,y,z,state` relative to the clicked plant. After
`|` each outcome gives the bone meal cost, any changed cells as
`index:state` in fixture order (starting at zero), then each dropped stack
and its size. The count after `=` is the number of trials with that outcome.
The clicks use a survival player, so a ripe bush or a vine with berries can
take a bone meal click as a harvest. The `loot` lines measure breaking each
plant with an empty hand separately.

The plots include jungle logs and soul sand, wet, crowded and obstructed
stem plots, every cane and cactus age, bamboo crowns and the height limit,
kelp in flowing and still water, and cave vines with and without berries.
The shaded plots distinguish light at the stem from light above a bush or
bamboo. New stems have 65,536 loot rolls to cover the rare three-seed drop.
Nether wart, flowering cacti, kelp and cave vine tips get at least 262,144
random ticks per plot. This separates a 1 in 10 chance from 1 in 9 and
1 in 11. New cave vines get 2,097,152 ticks because only a growing tip
rolls for berries. The mixed and crowded stem plots, bamboo at heights
11 to 15 and ripe bush harvests also use 262,144 trials each.

Each `landing` line gives the subject, initial soil and cover states,
starting vertical speed, final height, damage source, health lost and
final soil state. A survival player sends movement packets and a pig
falls under gravity from y 90 towards a bush at y 80 or an air control.
Both lose 7 health on bare ground and none in the bush. From rest they
enter the bush before landing and leave the farmland intact. Starting
at 1.6 blocks per tick downwards, the last move crosses the bush and
is long enough on its own to trample farmland.

The `contact` lines give the block state, requested and actual horizontal
movement of a pig, health lost and the three components of its next move.
The replay checks damage and the change in speed against an air control.
The [support probe](../block-support-probe/README.md) checks what happens
when the fruit or support goes. The ordinary Rust tests also run a planted
chunk with random tick speed zero and then positive, and check the light
around a vine before and after picking its berries.
