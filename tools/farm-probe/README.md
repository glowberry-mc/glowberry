# Farm probe

Use Java 25 and the server bundle from `cargo xtask datagen`. Set
`GLOWBERRY_SERVER_JAR` to use another bundled jar. The probe starts an offline
game test world with random ticking disabled. Give it a fresh working
directory and keep the world and trace outside the checkout.

```sh
work="$(mktemp -d)"
tools/farm-probe/run.sh "$work"
GLOWBERRY_FARM_TRACE="$work/farm.txt" cargo test -p glowberry-server --lib matches_vanilla_farm_trace -- --nocapture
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
GLOWBERRY_GROWTH_TRACE="$work/growth.txt" cargo test -p glowberry-server --lib matches_vanilla_growth_trace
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

## Trees, mushrooms and fungi

Record the plots in a fresh directory. The replay skips them when
`GLOWBERRY_TREE_TRACE` is unset.

```sh
work="$(mktemp -d)"
tools/farm-probe/run.sh "$work" trees
GLOWBERRY_TREE_TRACE="$work/trees.txt" cargo test -p glowberry-server --lib matches_vanilla_tree_trace
```

Each `roll` line gives the plant, soil and overhead state ids, light at the
plant and above it, support, and whether the plant accepts bone meal. The
remaining fields give the trial count, successful bone meal rolls, random
ticks that changed the plant and the resulting state. Each plot samples
65,536 trials. The replay allows five standard errors for the difference
between the two proportions. A successful roll can still fail to place a
tree. The probe checks placement separately.

A `sky` line sets the time, weather and measured sky darkening for the
plots that follow. The probe lets the weather settle before setting the
clock. Open sky gives light 4 at midnight, 10 in a thunderstorm at noon
and 8 in a thunderstorm at time 12500. Ordinary saplings still grow at
10. The `control` lines give the plant and soil state ids, trial count and
number of ticks that changed wheat, a sweet berry bush or a bamboo shoot.
All three continue growing in full skylight at midnight.

For `grow`, the probe gives vanilla a seeded worldgen random source on
the successful bone meal path. Each line gives the seed, soil, layout and
initial cells. The plot starts with a 25 by 25 layer of soil one block
below the plant, with air elsewhere. Each cell is `x,y,z,state` relative
to the clicked plant. After `|` come all changed cells, including roots,
soil, leaves with their distances, vines and any water left behind. The
replay compares every block state. The square layouts vary the clicked
corner and mix stages. The crowded and forked layouts give several
possible squares. The blocked layouts check the whole plot after a failed
attempt, or the stem and hat where a fungus grows around an obstruction.

The `detector` and `powered` layouts add a second `|` followed by cells
with a pending block tick. An observer faces the plant, a fence can join
the new trunk or stem and a lit, unpowered lamp can schedule its switch
off. Advancing the sapling's stage triggers only the observer. In the
powered layout a repeater lights a lamp through the new oak log. A second
observer and lamp watch the canopy. The replay checks the scheduled
positions and block types, including which leaves get a tick.

Small mushrooms get separate `spread` lines. Each gives the plant and soil
state ids, the number of extra mushrooms to the east, the light and the
trial count. Each seed from zero gets one random tick on a fresh plot.
Only ticks that spread are listed, as `seed,x,z`. The replay requires the
same new mushroom on the same tick, including the cut-off between light
12 and 13 and the limit of five mushrooms in the neighbourhood.

The mangrove detector plot also checks the case where no trunk replaces
the propagule. Clearing its cell alone must leave the lamp undisturbed.

## Spreading and surface plants

Use a fresh directory. The replay skips this trace when
`GLOWBERRY_SPREAD_TRACE` is unset.

```sh
work="$(mktemp -d)"
tools/farm-probe/run.sh "$work" spread
GLOWBERRY_SPREAD_TRACE="$work/spread.txt" cargo test -p glowberry-server --lib matches_vanilla_spread_trace
```

Each `trial` line gives the number of seeds, light above the source, sky
darkening, the `spread_vines` rule and the starting cells. After `|` each
change gives its seed and relative cell. Each seed gets one random tick
on the original plot. The replay checks every resulting state for grass,
mycelium, nylium and ordinary vines. The plots vary the height and cover
of the dirt, time of day, block light, supports and nearby vines. The
covered dirt includes a snow layer, powder snow and a full snow block.

For cave, twisting and weeping vines the replay compares counts of whole
columns, including the new tip's age and berries. Each tip gets 262,144
ticks with `spread_vines` off and another 262,144 with it on. This separates
1 in 10 from 1 in 9 or 1 in 11 at five standard errors.

Each `shrub` line gives the plant, soil and new plant state ids, number of
blocked sides, trial count, doses used and counts of new plants to the
north, east, south and west. Bushes grow more bushes. Tall dry grass grows
short dry grass. Each layout gets 8,192 trials with the same tolerance.

The `biome` line applies to the following `grow` plots. They use the tree
format above with an extra field after the layout for bone meal acceptance
and any dropped items. In a `surface` plot the ground is level with the
clicked block. The replay compares every changed block, including the
flowers picked for each biome, and the pending ticks on grass plots. In
a pale garden, newly placed closed eyeblossoms get a tick. The last
eight plots grow pale moss beside a row of logs. Each uses a fresh level
random seeded with 43 so the replay can check the order in which carpets
grow tall sides independently of the patch seed.

The wall plots check pale moss carpet against a ledge, a two-block wall
and a corner with one or both sides already grown. Glow lichen can turn
an inside corner, wrap around an edge, join another face or grow into
still water. Other plots put dry grass at the edge of sand and shelf
mushrooms of both ages on logs. Observer and lamp ticks distinguish shape
changes from neighbour notifications.

A `tilt` line gives the tick when power arrives (negative for no power)
and whether a projectile hit the leaf. The remaining entries give the
tick, state and any sounds or block events sent to the player. The probe
follows the leaf for 125 ticks. A `bloom` line records the time of day,
whether the tick was scheduled, the original state and the resulting
state and sounds. The `chain` plots compare the positions and order of
nearby eyeblossom ticks and the range of delays at each distance over
256 seeds. A potted flower provides the control.

## Aquatic plants, chorus, amethyst and dripstone

Use a fresh directory for each probe. Both natural replays skip when
`GLOWBERRY_NATURAL_TRACE` is unset.

```sh
work="$(mktemp -d)"
tools/farm-probe/run.sh "$work" natural
GLOWBERRY_NATURAL_TRACE="$work/natural.txt" cargo test -p glowberry-server --lib matches_vanilla_natural_trace
tools/fluid-probe/run.sh "$work/fluids"
GLOWBERRY_FLUID_TRACE="$work/fluids/vanilla.txt" cargo test -p glowberry-server --lib matches_vanilla_fluid_traces
```

The `trial` lines use the spread format. Each amethyst or dripstone
layout gets 8,192 seeds. The replay checks misses as well as every
changed state, including direction, waterlogging, thickness and merged
tips. Each chorus layout gets 128 seeds. The plots include a dark room
and shoots in the End with different heights, ages, supports and obstacles.
Each `chorus` line gives a seed and every cell of a whole plant grown
by ticking successive flowers in breadth-first order.

Each `pool` line records one survival click in a 15 by 15 pool two blocks
deep. The fields give the level seed for that click, floor, centre and
upper block state ids, clicked face and whether the bone meal was used.
Any extra cells before `|` shape the stepped reef. The cells after it
give every change. The preceding `biome` line applies to the whole pool.
The replay checks the full plot after each click, including both halves
of tall seagrass, wall fan orientation and pickle counts.

A `pickle` line gives the initial fluid, click number, resulting state
and emitted light. The replay uses the real placement and light updates.
A `coral` line gives the coral and neighbouring state ids, whether writing
the block queued a tick, the shortest and longest delay after a neighbour
update, the result of running the tick and the original state at that
position. The dry plants and fans start wet and lose their water to
a bucket. Zero delays mean no tick was queued. The replay samples the
delay range with the game clock and keeps fluid ticks paused. The
separate fluid trace follows water after supports are removed.

## Block transformations

Run this in a fresh directory with the generated data and server bundle for
the same version.

```sh
work="$(mktemp -d)"
tools/farm-probe/run.sh "$work" transform
GLOWBERRY_TRANSFORM_TRACE="$work/transform.txt" cargo test -p glowberry-server --lib matches_vanilla_transform_trace
```

The probe finds all 21 tools by component and adds honeycomb, which has
its own item use. It clicks wood, copper, soil and both campfires, including
covered plots and clicks from below. A `+` marks secondary use. Doors,
trapdoors, chests and statues use secondary clicks so the block's own
interaction leaves the click to the item. Logs lie across the plot, stairs
are upside down and waterlogged, and doors open on the right hinge.

Each row gives the item, replacement component source or removal, initial
state id, click mode, final state id, remaining count, damage, then the
player's and observer's sounds and level events in packet order. Next come
the change in the item's use statistic, the starting count and damage,
and the initial and final state of the eastern neighbour. Dropped stacks
come last. The replay loads component changes from saved item NBT and sends
the click through the game thread.

Extra cases cover honeycomb with a changed or removed component, a tool
breaking, stacks of three, both halves of a copper chest and ordinary axe
clicks on statues with either hand and an offhand axe on a door.
The redstone probe's `dispense_transform`
layout checks waxing a pair and dispensing against an already waxed block.

### Pack replacement

Use a separate world and data directory for the axe replacement. The first
rule names a list, the second a tag. Oak logs match both. Stone reaches the
fallback. All four clicks cost two durability.

```sh
work="$(mktemp -d)"
tools/farm-probe/run.sh "$work" transform-pack
cp -as "$(realpath data/generated)" "$work/generated"
cp --remove-destination tools/farm-probe/axe.json "$work/generated/data/minecraft/block_transformer/axe.json"
GLOWBERRY_DATA_DIR="$work/generated" GLOWBERRY_TRANSFORM_TRACE="$work/transform-pack.txt" \
  cargo test -p glowberry-server --lib matches_vanilla_transform_trace
```

Adding `"transform_type": "unknown"` to the action makes vanilla refuse
the pack during registry loading. The server test
`invalid_transformer_names_the_pack_and_field` checks this refusal.

## Copper

Each plot samples 65,536 seeds with the same starting state. The probe
tries every randomly ticking copper family, including lightning rods.
It ticks each half of a door or double chest separately and compares the
number of changes and both resulting state ids. Other plots cover wax
and neighbours from different families four and five steps away.

```sh
work="$(mktemp -d)"
tools/farm-probe/run.sh "$work" copper
GLOWBERRY_COPPER_TRACE="$work/copper.txt" cargo test -p glowberry-server --lib matches_vanilla_copper_trace
```

## Sniffer eggs

```sh
work="$(mktemp -d)"
tools/farm-probe/run.sh "$work" sniffer-eggs
GLOWBERRY_SNIFFER_EGG_TRACE="$work/sniffer-eggs.txt" cargo test -p glowberry-server --lib matches_vanilla_sniffer_egg_trace
```

`sniffer-eggs.txt` holds the plots. They run on the spawn probe's plot runner.
Eggs stand on moss, grass and stone at each stage, lose their moss, have their
state replaced and send their pending tick through its saved form. Others are
placed by hand, mined, flooded, pushed by a piston and blown up. The replay
compares every block change, sound, level event and drop and where the young
one appears. Stage lengths are rolled, so it only checks them against
vanilla's range. The `plant` plot records that torchflower seeds and pitcher
pods can be planted.

## Dried ghasts

```sh
work="$(mktemp -d)"
tools/farm-probe/run.sh "$work" dried-ghasts
GLOWBERRY_DRIED_GHAST_TRACE="$work/dried-ghasts.txt" cargo test -p glowberry-server --lib matches_vanilla_dried_ghast_trace
```

`dried-ghasts.txt` holds the plots, which run on the spawn probe's plot runner.
Blocks are placed dry, in still and in flowing water, filled and drained with a
bucket, mined, soaked, dried out and hatched, boxed in, on Peaceful and at the
edge of a chunk. The replay compares each block change, sound and pending tick
and where the ghastling appears. `dry_dimension` records that one already
waterlogged still soaks in the Nether.

## Player farms

Run `tools/replays.sh record <folder> player-farms`, then
`tools/replays.sh run <folder> player-farms`. Each starts one offline server
on loopback with a nearby creative player. Five rounds rebuild each plot on
a flat world with natural spawning and random block ticks off.

* Three villagers sleep before a zombie appears. Over 12,000 ticks, count
  tagged golems, subtract survivors for kills and count iron in the 26 hoppers
  under the lava. Glass margins keep spawns away from the walls.
* Two adults with bread have a spare bed for 6,000 ticks.
* Three farmers each have a sold out trade, a composter and one ripe wheat
  plant over a hopper cart and hopper. After 6,000 ticks, check stock,
  replanting and how much wheat reached the hoppers.

The probe measures elapsed game ticks, finishing a sprint with one ordinary
step when needed. It checks a lone villager's golem memory through stone and
reports the golem's position above a hidden zombie after both ordinary steps
and a sprint. The replay compares fixed counts and block states exactly.
Read the means in `logs/player-farms.log` for random outcomes. Record vanilla
again in a fresh folder before treating a difference as a change in yield.

## Grinders and machines

Use the same record and run commands with these names.

* `farm-grinders` runs a dark room, a zombie spawner and a low ceiling with
  cats and trapdoors for 4,800 ticks each. The natural rooms flush for 180
  ticks every 480. Count arrivals, arrivals less survivors and hopper items.
  The cat room also counts creepers separately.
* `farm-slime` uses a golem over campfires in chunk (2, 0) on seed 42 for
  4,800 ticks. Arrivals include smaller slimes after a split. `farm-end`
  runs a raised endermite lure above a drop for 2,400 ticks. Both report
  survivors separately as a disappearance need not be a kill.
  The glass under the lure hides it from endermen close to the shaft.
  On this one-block floor a random walk needs a guess just above the
  stone. The distant player lets the idle counter reach 100 in 34 ticks
  under the End sky, after which no new walks start. Compare shaft entries
  as well as pearls. For a longer sample, record with
  `python3 tools/farm-probe/farms.py DIR --mode end --runs 24` and replay
  with `GLOWBERRY_PLAYER_FARMS=DIR/end.json python3 tools/farm-probe/farms.py SERVER`.
* `farm-animals` measures cow cramming, chicken cooking and wool collection.
  Changing grass to dirt starts the first shear. Place the dust as a cross
  because a dot powers the block beneath it but misses the dispenser beside it.
  Check the observer and dispenser on tick 2, the sheared sheep on tick 6
  and wool in the hopper after 6,000 more ticks with random ticks enabled.
* `farm-plants` measures items reaching hoppers from eight columns each of
  cane, bamboo, cactus, kelp, melon and pumpkin over 6,000 random ticking
  game ticks plus 100 ticks to drain. Cane and cactus start near maturity.
* `farm-machines` records the ticks when output counts change for a filter
  and overflow, hopper cart, furnace, dropper lift, shulker box, brewing
  stand, ice stream and two crafters. It also checks the final height in a
  bubble column and the potion. Compare 1,000 active ticks uninterrupted,
  with a restart at tick 24 and with 600 ticks out of range at tick 24.
* `farm-pickup` reads pickup flags after summoning with omitted, empty and
  explicit data, breeding villagers and placing a village template.

For a longer wheat sample, run `python3 tools/farm-probe/farms.py DIR
--mode wheat --runs 40` in a fresh recording directory. Set
`GLOWBERRY_PLAYER_FARMS=DIR/wheat.json` and pass the server binary in place
of DIR to replay the same number of rounds.
