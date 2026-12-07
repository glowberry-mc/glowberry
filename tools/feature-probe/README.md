# Feature probe


```sh
tools/feature-probe/run.sh <command> [arguments...] > out.txt
PATINAMC_FEATURE_PROBE=/tmp/probe cargo test --release -p patinamc-features
```

Server log prefixes go to stdout too; strip them with
`sed 's/^\[[^]]*\] \[[^]]*\]: \[STDOUT\]: //'`. The tests read these files
from `PATINAMC_FEATURE_PROBE` and skip when it is unset:

| Command | File | What it shows |
| --- | --- | --- |
| `pyramid` | | Each chunk status, the status its neighbours need and how far it writes |
| `seeds` | `seeds.txt` | Draws after each kind of seeding, for both random sources |
| `order` | `order.txt` | Every overworld placed feature with its step and index |
| `mth` | `mth.txt` | Vanilla's table sine and cosine, by angle |
| `providers <in>` | `providers.txt` | Samples of int, float and height providers given as JSON |
| `ellipsoids` | `ellipsoids.txt` | Cells one carver ellipsoid hands out, and the reach test |
| `carvers <name> <seed> <radius> <limit>` | `carvers_<name>.txt` | Every cell a carver's walks hand a target chunk |
| `carver <name> <seed> ox oz tx tz` | | One carver walk with its draws traced |
| `simplex` | `simplex.txt` | The biome info noise and other simplex samples |
| `states` | `states.txt` | Each block state's solidity and sturdy faces |
| `survival` | | Which blocks each plant survives on |
| `place <placed> <terrain> <seeds> x y z [biome]` | | One placed feature on layered terrain, every draw, read and write traced |
| `places <experiments>` | `places/<name>.out` | Each experiment's final blocks and block entity NBT |
| `loot <table JSON> <seed> [seed ...]` | | Items and slot numbers after vanilla fills an empty 27-slot container |

`place` and `places` run on a fake level: the same column of blocks
everywhere (`bedrock,stone*124,dirt*3,grass_block`, bottom up), one biome,
and one random seeded per run. Boxes of other columns can follow the terrain,
each as ` / x1..x2 z1..z2 : layers`, and a later box wins where two overlap:
`bedrock,stone*61,water*2 / 4..9 -3..3 : bedrock,stone*70` is a sea with a
block of land in it. A placed feature is an id or inline JSON, so
a `sequence` can put blocks in the way first. The experiments the tests
replay are `places/*.txt`, one per line:
`terrain | first..last seed | x y z | biome | placed feature`.

```sh
for f in tools/feature-probe/places/*.txt; do
    tools/feature-probe/run.sh places "$(realpath "$f")" > "/tmp/probe/places/$(basename "$f" .txt).out"
done
```

Set `PATINAMC_FEATURE_PROBE_CASE` to a filename stem, such as `tree_shapes`,
to replay a single experiment file with the `places_match_vanilla` test.
Run the probe with `PROBE_NEXT_RANDOM=1` to also compare the random source's
next value after each placement. The fake level creates vanilla block entities
for new blocks and dumps their save NBT. Replay compares the binary tags,
while the adjacent SNBT lines show their contents in the trace.

The fake level defaults to raw brightness 0, as used by the existing
placement replays. Set `PROBE_BRIGHTNESS` to test survival at a specific
brightness.

The fake level's server has a real structure template manager over the
jar's resources, so features that place templates work. It keeps an empty
save folder, `probe-saves`, in its working directory under `/tmp`.

Never commit the dumps: they are Mojang's output.

## Vanilla worlds

`vanilla-world.sh <dir> <seed> x1 z1 x2 z2 [data pack]` runs the server jar
in `<dir>` on loopback (`PATINAMC_PROBE_PORT`, default 25791) with
structures off, freezes ticking, force loads the box of chunks given (at most
256), saves and stops. The world ends up in `<dir>/world`.
`datapack.py <data dir> <out> nofeatures` writes a pack with every biome's
feature list empty; `only <placed feature ids...>` keeps just those. Fluids
still flow in a frozen world, so the parity tests leave out water and lava
that flowed.

```sh
python3 tools/feature-probe/datapack.py data/generated /tmp/nofeatures nofeatures
tools/feature-probe/vanilla-world.sh /tmp/v42 42 -8 -8 7 7 /tmp/nofeatures
PATINAMC_CARVED_WORLD=/tmp/v42/world cargo test --release -p patinamc-server parity
```

## What the probes showed

- **Stages.** 26.3 runs noise, surface and carvers together as `terrain`,
  which needs only its neighbours' biomes and writes only itself. `features`
  needs the eight neighbours at `terrain` and writes into them. `light` needs
  its neighbours at `initialize_light`, so a full chunk's neighbours are all
  decorated.
- **Random sources.** Both carver and feature randoms draw with
  `java.util.Random`'s algorithms (`nextInt` by rejection, `nextLong` from two
  halves, Marsaglia's gaussian). The bits come from Java's LCG for carvers and
  from the top bits of Xoroshiro128++ for features.
- **Seeds.** The decoration seed comes from the world seed and the chunk's
  lowest block x and z; each feature adds its index and 10000 times its step.
  Carver `i` of a chunk is seeded from the world seed plus `i` and the chunk
  it starts in.
- **Providers.** Matched on all 5,800 samples, including how many draws each
  spends.
- **Carvers.** Walks reach seven chunks, and every chunk within eight is
  tried. They only mark cells. Each column is then carved top down: a marked
  cell becomes what the aquifer holds there at density zero, bedrock and the
  two lowest layers stay, and dirt under a run of marked cells that began at
  grass or mycelium takes the surface rule's top block.
- **Trees.** The trunk height is drawn first, then the foliage's height and
  radius. Each trunk and foliage placer's shape, draws and order came from
  `place` traces, as did the decorators. The fancy oak's crown is measured
  in `patinamc-features`' `tree.rs`.
- **Leaf distance.** Last, a tree walks its leaves outwards from its logs
  and the soil under them, one layer at a time. Each layer is a Java hash
  set, taken first position first, and a leaf reached twice keeps the later
  distance. The walk also takes in other trees' logs and leaves inside the
  tree's box: a log, or leaves that already have a smaller distance, joins
  that layer, and the walk goes back to it at once.
- **Decoration order.** Features read the live `OCEAN_FLOOR` and
  `MOTION_BLOCKING` heightmaps, so trees hanging in from a neighbour move
  where a chunk's own trees go. Vanilla decorates neighbours in whatever
  order its threads finish, so two vanilla runs of one seed disagree in
  dense forests: on seed 42, only 62% of dark oak leaves match between two
  runs.
- **Sugar cane.** A stalk can grow on another stalk or on a substrate in
  `supports_sugar_cane` with water or frosted ice beside that substrate.
  The placed patch has a separate fluid filter, so frosted ice alone is
  insufficient for worldgen placement. Plain ice failed the survival probe.
- **Small mushrooms.** Both colours survive on opaque full blocks at raw
  brightness 12 and fail at 13. Podzol and mycelium pass at 15. In a real
  seed 4 world, a probe replaced the freeze feature with sequences that
  wrote a marker only if a mushroom placed successfully. Grass failed
  both in the open and under a stone roof, while podzol succeeded. The
  generator uses full raw brightness during decoration, before the light
  stage has populated the chunk's sky light.
- **Fossils.** One draw turns the fossil, one picks it. Its box is
  centred on the origin and sits 15 to 24 blocks under the lowest
  `OCEAN_FLOOR_WG` height of its footprint, no lower than ten above the
  world's floor. It is given up when more of the box's eight corners are air,
  water or lava than the feature allows. The bones go in first and the ore
  over them, each block of a template in the file's order: one float against
  the integrity, then a read of the block already there, which stays if it is
  in `features_cannot_replace`. Only `axis` turns with a template. Water or
  lava sources beside a placed block get a fluid tick.
- **Icebergs.** Fitted to `place` traces one draw at a time with a throwaway
  model, then written afresh in Rust; the model replayed all 945 experiments
  before any Rust existed. The findings that took the longest:
  - Sizes are single precision, rounded after every operation, and a circle
    of radius zero divides by zero as Java does, after drawing its float.
  - Halves truncate towards zero, so a width of minus one still tidies its
    middle column.
  - The cut below the waterline draws afresh every time it checks whether
    to go a layer deeper, including the check that ends it.
  - Snow depends on up to three draws that are skipped as soon as an earlier
    condition fails, so the order of the conditions matters.
  - Tidying removes blocks with air beneath, with the block above, and then
    blocks with ice on at most one side. It treats a snow layer like the
    iceberg for the first rule only.
- **Ice spikes.** `minecraft:spike` is data-driven in 26.3: a block, what it
  may stand on and what it may replace. Written from `place` traces; the first
  version replayed all 1,373 `places/spike.txt` experiments.
  - It comes down through air to the ground first, no lower than two above
    the world's floor, and draws nothing if that block doesn't suit it.
  - Four draws settle it: a lift of up to three, a height of 7 to 10, a girth
    of a quarter of that or one more, and for a girth above one, a 1 in 60
    chance of a further lift of 10 to 39.
  - Each layer is a disc narrowing with height. A block on the edge of the
    layer's square is dropped one time in four, and layers wider than one
    are mirrored below the foot.
  - The pillar under it is one column, or three by three for a girth above
    one. It replaces air, what the feature may replace and its own block,
    and stops at the first block that is none of those or at y 50. A middle
    column runs unbroken; a corner goes down in runs of up to four blocks
    with gaps of one to five between them.
