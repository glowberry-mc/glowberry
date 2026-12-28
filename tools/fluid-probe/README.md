# Fluid probe

This tests water and lava against vanilla as a black box. The Java
driver starts vanilla's game-test server with a forced chunk, disables
random ticks, places the blocks in `layouts.txt` and advances the world one
game tick at a time. It samples block state IDs after each tick, including
states that change to air, and records a line even when nothing changes.
It opens no network socket. Glowberry's implementation was written without
reading the decompiled fluid flow code.

Run both sides from the repository root with Java 25 and the server jar from
`cargo xtask datagen`.

```sh
work="$(mktemp -d /tmp/glowberry-fluid-probe.XXXXXX)"
tools/fluid-probe/run.sh "$work"
GLOWBERRY_FLUID_TRACE="$work/vanilla.txt" \
  cargo test -p glowberry-server --lib matches_vanilla_fluid
```

The Rust test uses the same edits and compares every changed state in the
sampled chunk. Set `GLOWBERRY_FLUID_ACTUAL` to a scratch file to save Glowberry's
trace for a full diff. Set `GLOWBERRY_PROBE_TICK_ORDER` to a layout name when
running the Java side to inspect vanilla's queued fluid ticks for that layout.
Keep trace output and both games' test worlds outside the repository.

Each case in `layouts.txt` names a base Y, tick count, inclusive range of
relative Y values to sample, and the value of `water_source_conversion`.
Edit coordinates are relative to that base Y. Tick 0 shows the setup.
Subsequent edits happen immediately before that numbered tick. Each case
uses a different height so earlier layouts can finish draining in the same
world. The layouts cover flat spread and decay, stairs and drop selection,
source conversion, both directions of water and lava contact, waterlogged
slabs, falling water and a blocked source whose neighbour is removed.
They also cover the scheduled creation, extension, reversal and collapse
of bubble columns, how waterlogged blocks stop them, and how a column
supplies flowing water when a side opens.

In `bubble_kelp`, magma and soul sand start columns beside kelp tips and
stalks. On tick 27 the bubbles queue the water in neighbouring kelp in
shape update order. Even the unsupported tip above the middle bubble
gets a water tick before it breaks on tick 28. The column reaches the
surface on tick 33. Each frame includes pending fluid ticks in order.

The natural waterlogging layout removes the supports of amethyst buds,
pointed dripstone, sea pickles, fans and both heights of seagrass.
It checks the water left behind and subsequent flow into the gaps.

The two sponge layouts check the absorption limit, a second sponge in the
same pool, underwater plants, flowing water, waterlogged blocks and water
arriving beside a dry sponge. Each frame also lists pending fluid ticks as
`t=x,y,z:delay` in the order they were scheduled. The decoration probe also
recorded a delay-zero fluid tick from a spring and delay-zero cave-air block
ticks from a lake's carved space.

## Dimension rules

The same command runs `dimensions.txt` in the overworld, Nether and End.
The last two columns of each header toggle water and lava source conversion
independently. Two troughs check both liquids on the same tick under all
four settings, including water flowing into a slab.
The clock belongs to the overworld, so the probe advances it explicitly
when stepping another dimension. Every frame records the changed states
and pending fluid ticks in scheduling order, including delays.

On a level channel Nether lava advances every ten ticks through level 7.
Overworld and End lava advance every 30 ticks through levels 2, 4 and 6.
A drop four blocks away diverts only the Nether flow on the first tick.
The channel cases also remove the lava source and let the flow recede,
or send water towards the lava. Lava that turns to cobblestone on arrival
leaves no pending tick there.
The basalt channels check lava over soul soil with blue ice beside or above
it. Diagonal blue ice, soul sand and packed ice leave the lava flowing.
When water and blue ice compete, the first qualifying neighbour wins in
the order above, north, south, west, east.
The Rust test `saved_fluid_delays_resume_in_each_dimension` saves both
fluids three ticks after placement and checks when each fires after
loading the chunk on a different clock.

Keep `interactions.txt` next to `vanilla.txt`. The player and observer
visit all three dimensions. The replay compares the final block, held
item, count and wear, sounds, level events and particle packets. Cases cover
water and lava buckets, the fizz and bucket sound when pouring lava onto
a basalt generator, a dry slab, filling and draining a cauldron,
placing a wet sponge, mining ice over stone, water, air, a waterlogged
light block, kelp, seagrass, a bubble column and lava, Silk Touch,
creative mode, and melting ordinary and frosted ice beside glowstone.
Only the playback seed is ignored when comparing sounds.

## Water bottles

The same run writes `bottles.txt`. In the overworld the player tries to fill a glass bottle
above water, flowing water, lava, a waterlogged slab, seagrass and solid
blocks, then uses a water bottle on every face. The replay checks the ray
hit, resulting block and whether the bottle was used. The last row checks
an Adventure player filling a glass bottle from a water source.

```sh
work="$(mktemp -d)"
tools/fluid-probe/run.sh "$work"
GLOWBERRY_BOTTLE_TRACE="$work/bottles.txt" cargo test -p glowberry-server --lib bottles_match_vanilla
```

## Aquatic buckets

The normal fluid recording includes `bucket_cod` on stone,
`bucket_tropical` on an oak slab and `bucket_axolotl` in flowing water.
An item name in these layouts tells the probe to empty that bucket.
Each case compares block states and the order of pending fluid ticks for
20 ticks. The [mob probe](../mob-probe/README.md#aquatic-mobs) checks the
animal and its item components separately.

## Surface heights

`SurfaceProbe.java` records what happens near the top of a block of fluid.
Eyes and feet stand at heights around the open surface (8/9 of a block for a
source) with water, flowing water, a waterlogged slab, air, ice, stone or lava
overhead. Items, orbs, arrows, tridents, snowballs, carts and boats start at
five heights and drift for 20 ticks. The last rows list every block state that
closes the gap above a source for a pair of eyes.

```sh
work="$(mktemp -d)"
tools/run-java.sh tools/fluid-probe/SurfaceProbe.java "$work"
GLOWBERRY_SURFACE_TRACE="$work/surface.txt" cargo test -p glowberry-server --lib matches_vanilla_surface_trace
```

A block with the same fluid above it is full. Eyes also count as under water in
the top ninth of a source below a block with a solid underside, such as ice.
Feet, items and vehicles there are above the surface.

A swimmer stops when the body no longer reaches water by 0.001 blocks.
Honey closes the gap for eyes. A boat entering water settles at the surface
only if there is room for its hull, so it keeps falling under ice.
The replay skips the path of a shot that starts inside a slab.

## Streams

`StreamProbe.java` records what moving water and lava do to everything that
can drift. Each ride puts one entity in a scene and notes its position,
velocity, footing and fall distance every tick, with the packets a viewer gets.

```sh
work="$(mktemp -d)"
tools/run-java.sh tools/fluid-probe/StreamProbe.java "$work" all
GLOWBERRY_STREAM_TRACE="$work/streams.txt" cargo test -p glowberry-server --lib streams_match_vanilla
```

The [impact plots](../mob-probe/README.md#steps-and-falls) cover the damage
and sound order when a mob crosses shallow lava and lands in the same turn.

Recording one part at a time is quicker. Give each its own directory, then point
`GLOWBERRY_STREAM_TRACE` at the folder that holds them.

| Part | Covers |
| --- | --- |
| `cells` | The flow in random cells, which blocks hold a stream in or guide it, first contact and the edge of an unloaded chunk |
| `water`, `lava` | Every level, corners, falls, meeting streams, sources, slivers, ice, honey and soul sand |
| `mobs` | Every entity type, walking and swimming against a stream, crossing a river, and an item stream, sorter, bubble lift and flush farm |
| `control` | The walking and swimming scenes on their own |
| `floors` | Sliding on soul sand, honey and ice, dry and in either fluid |
| `dives` | Bodies thrown past, through and into scattered water, for what breaks a fall |
| `stands` | An armour stand wherever the other parts put a pig |
| `nether` | Fast lava |
| `idle` | Mobs without AI in either fluid, some of which get it back halfway |
| `bounces` | Falling and sliding on slime and beds, and past the sides and underside of honey |
| `carts` | Carts thrown in and out of scattered water and lava |
| `bubbles` | Bodies thrown past and through bubble columns, corners included |
| `resting` | What a viewer is sent about items and TNT with little happening to them |

The replay checks where a body goes. In `resting` it also checks which packets
go out. `skip` in `game/tests/streams.rs` lists what it leaves out and why,
such as mobs that swim or fly by rules recorded elsewhere. Mobs crossing the
river paddle at random, so those only have to end up within three quarters of a
block of vanilla's.

The shulker needs its support check after movement. With the probe's seed,
odd entity ids attach under the floor on turn four and even ids stay put.
This holds in both still and flowing water and lava. A shulker bullet
feels the current before it steers, starting on the first turn. In the
water stream a bullet without a target gains 0.014 along X each turn.
With a target and an initial course of 0.15 along X, the first two X
velocities are 0.04195 and 0.07627875.

## Rivers

`RiverProbe.java` records which way mobs go when there is water or lava about,
and which of them float in it, for every mob and its young.

```sh
work="$(mktemp -d)"
tools/run-java.sh tools/fluid-probe/RiverProbe.java "$work" all
GLOWBERRY_RIVER_TRACE="$work/rivers.txt" cargo test -p glowberry-server --lib rivers_match_vanilla
```

`all` takes a long time. Name a part instead, and add `0/3`, `1/3` and `2/3` to
share its scenes between three servers. Give each a directory of its own and
point `GLOWBERRY_RIVER_TRACE` at the folder that holds them.

| Part | Covers |
| --- | --- |
| `costs` | What each mob makes of every kind of ground, its step height and its range |
| `cells` | How random cells look to a planner and where it can go from them |
| `shore` | The same for frogs, turtles, axolotls and drowned, which plan on land and in water |
| `far` | Goals near the end of a mob's range and beyond it |
| `aloft` | Routes that start in mid air |
| `routes` | Whole routes round and over rivers of several widths, depths and detours, with and without a bridge, and among random ponds |
| `crossings` | How long mobs take to get over and how high they are on the way |
| `floats`, `shallows` | How high each mob settles in still, flowing and shallow water and lava |
| `breath` | The air and health of every mob held under water for 440 ticks |

A missing cost means the usual one, including both fire costs for shulkers.
Costs, cells, routes and breath repeat exactly and have to match exactly, apart
from the route in `KNOWN` and the mobs in `RESTLESS`. A warden and a silverfish
can leave before a run ends. The replay names those and fails for any other.
Paddling is chance, so `crossings`, `floats` and `shallows` compare means over
their seeds, within four standard errors.
