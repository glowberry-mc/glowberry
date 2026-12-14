# Fluid probe

This tests water and lava against vanilla as a black box. The Java
driver starts vanilla's game-test overworld with a forced chunk, disables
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
  cargo test -p glowberry-server world::fluid_test::matches_vanilla_fluid_traces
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

The natural waterlogging layout removes the supports of amethyst buds,
pointed dripstone, sea pickles, fans and both heights of seagrass.
It checks the water left behind and subsequent flow into the gaps.

The two sponge layouts check the absorption limit, a second sponge in the
same pool, underwater plants, flowing water, waterlogged blocks and water
arriving beside a dry sponge. Each frame also lists pending fluid ticks as
`t=x,y,z:delay` in the order they were scheduled. The 20 layouts cover
912 frames. The decoration probe also recorded a delay-zero fluid tick from a spring and delay-zero cave-air
block ticks from a lake's carved space.

## Water bottles

The same run writes `bottles.txt`. The player tries to fill a glass bottle
above water, flowing water, lava, a waterlogged slab, seagrass and solid
blocks, then uses a water bottle on every face. The replay checks the ray
hit, resulting block and whether the bottle was used. The last row checks
an Adventure player filling a glass bottle from a water source.

```sh
work="$(mktemp -d)"
tools/fluid-probe/run.sh "$work"
GLOWBERRY_BOTTLE_TRACE="$work/bottles.txt" cargo test -p glowberry-server bottles_match_vanilla
```

## Aquatic buckets

The normal fluid recording includes `bucket_cod` on stone,
`bucket_tropical` on an oak slab and `bucket_axolotl` in flowing water.
An item name in these layouts tells the probe to empty that bucket.
Each case compares block states and the order of pending fluid ticks for
20 ticks. The [mob probe](../mob-probe/README.md#aquatic-mobs) checks the
animal and its item components separately.
