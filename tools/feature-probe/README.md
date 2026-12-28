# Feature probe

Black-box probes of vanilla's carvers and features for `glowberry-features`.
The probe runs the local vanilla server jar and records the results, including
random draws where they matter. Glowberry's tests use these dumps to check
carver, feature and seeding behaviour.
The implementation also uses the data generator's JSON. The carver, ore,
geode and sculk code flagged by the licence audit has been rewritten.

```sh
tools/feature-probe/run.sh <command> [arguments...] > out.txt
GLOWBERRY_FEATURE_PROBE=/tmp/probe cargo test --release -p glowberry-features
```

Server log prefixes go to stdout too; strip them with
`sed 's/^\[[^]]*\] \[[^]]*\]: \[STDOUT\]: //'`. The tests read these files
from `GLOWBERRY_FEATURE_PROBE` and skip when it is unset:

| Command | File | What it shows |
| --- | --- | --- |
| `pyramid` | | Each chunk status, the status its neighbours need and how far it writes |
| `seeds` | `seeds.txt` | Draws after each kind of seeding, for both random sources |
| `order` | `order.txt` | Every overworld placed feature with its step and index |
| `mth` | `mth.txt` | Vanilla's table sine and cosine, by angle |
| `providers <in>` | `providers.txt` | Samples of int, float and height providers given as JSON |
| `ellipsoids` | `ellipsoids.txt` | Cells one carver ellipsoid hands out, every cell it offers with the y its test sees, and the reach test |
| `reach` | `reach.txt` | The carvers' reach test for walks spread well beyond a chunk |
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
block of land in it. Layers are split on commas, so a layer can't be a block
state with more than one property. A placed feature is an id or inline JSON, so
a `sequence` can put blocks in the way first. The experiments the tests
replay are `places/*.txt`, one per line:
`terrain | first..last seed | x y z | biome | placed feature`.

```sh
for f in tools/feature-probe/places/*.txt; do
    tools/feature-probe/run.sh places "$(realpath "$f")" > "/tmp/probe/places/$(basename "$f" .txt).out"
done
```

Set `GLOWBERRY_FEATURE_PROBE_CASE` to a filename stem, such as `tree_shapes`,
to replay a single experiment file with the `places_match_vanilla` test.
Run the probe with `PROBE_NEXT_RANDOM=1` to also compare the random source's
next value after each placement. The fake level creates vanilla block entities
for new blocks and dumps their save NBT. Replay compares the binary tags,
while the adjacent SNBT lines show their contents in the trace.

The `command_features` and `bonus_support` cases place desert wells and bonus chests by name without biome or placement filters. Set `PROBE_NEXT_RANDOM=1` to check the draws for template turns, sand offsets and the two shuffled axes of the chest search.

The `sculk` files hold patches that spread on open ground, over old veins and
from spots with nowhere to go. Sculk catalysts share the same walk, so replay
these after changing `glowberry-features/src/sculk.rs`.

The fake level defaults to raw brightness 0, as used by the existing
placement replays. Set `PROBE_BRIGHTNESS` to test survival at a specific
brightness.

The fake level's server has a real structure template manager over the
jar's resources, so features that place templates work. It keeps an empty
save folder, `probe-saves`, in its working directory under `/tmp`.

Never commit the dumps: they are Mojang's output.

## Recording the End

Set `ref` to a fresh absolute directory outside the checkout. From the repository root run

```sh
mkdir -p "$ref/places"
GLOWBERRY_PROBE_WORK="$ref" PROBE_NEXT_RANDOM=1 tools/feature-probe/run.sh places "$PWD/tools/feature-probe/places/end.txt" > "$ref/places/end.out"
GLOWBERRY_PROBE_WORK="$ref" tools/feature-probe/run.sh order minecraft:end > "$ref/end-order.txt"
GLOWBERRY_FEATURE_PROBE="$ref" GLOWBERRY_FEATURE_PROBE_CASE=end cargo test -p glowberry-features places_match_vanilla
GLOWBERRY_END_ORDER="$ref/end-order.txt" cargo test -p glowberry-features end_order_matches_vanilla
```

Use the `worldgen` and `end-fight` cases in [the replay script](../replays.sh)
for terrain and the live fight. Compare [whole chunks](../../docs/worlddiff.md#the-end)
separately.

## Vanilla worlds

`vanilla-world.sh <dir> <seed> x1 z1 x2 z2 [data pack]` runs the server jar
in `<dir>` on loopback (`GLOWBERRY_PROBE_PORT`, default 25791) with
structures off, freezes ticking, force loads the box of chunks given (at most
256), saves and stops. The world ends up in `<dir>/world`.
`datapack.py <data dir> <out> nofeatures` writes a pack with every biome's
feature list empty; `only <placed feature ids...>` keeps just those. Fluids
still flow in a frozen world, so the parity tests leave out water and lava
that flowed.

```sh
python3 tools/feature-probe/datapack.py data/generated /tmp/nofeatures nofeatures
tools/feature-probe/vanilla-world.sh /tmp/v42 42 -8 -8 7 7 /tmp/nofeatures
GLOWBERRY_CARVED_WORLD=/tmp/v42/world cargo test --release -p glowberry-server parity
```

## What the probes showed

- **Stages.** Vanilla runs noise, surface and carvers together as `terrain`,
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
  tried. A walk gives up on a chunk once its flat distance from the chunk's
  middle, squared, passes the steps it has left squared plus its thickness
  and 18 squared. The margin is added up in single precision, 2 and then 16:
  the last part of the `reach` dump puts walks between the ways of adding it
  up, and only that one fits all of them. An ellipsoid offers only columns
  whose middle is inside its ellipse, each from one above the highest whole
  y it reaches down to the lowest, above the world's floor and no higher
  than the top it is given. With a horizontal radius of zero, a column's
  offset on an axis whose middle the centre sits on is 0/0, which no test
  refuses: the dump's zero radius cases show vanilla then offering the
  column to the west or north as well as the one under the centre. Its
  vertical offset is taken half a block below the cell, which is why a
  canyon's widths are read one layer down. They only mark cells. Each
  column is then carved top down: a marked cell becomes what the aquifer
  holds there at density zero, bedrock and the two lowest layers stay, and
  exposed dirt takes the surface rule's top block using the original
  water level. In the [swamp recording](../datapack-probe/README.md#pack-terrain),
  surface rules put water on dry ground before carving. The exposed
  floor still gets grass even when the opening fills with water.
- **Trees.** The trunk height is drawn first, then the foliage's height and
  radius. Each trunk and foliage placer's shape, draws and order came from
  `place` traces, as did the decorators. The fancy oak's crown is measured
  in `glowberry-features`' `tree.rs`.
- **Leaf distance.** In 26.4 each leaf takes its nearest distance from the
  new logs and their soil. The walk crosses existing leaves in overlapping
  canopies when the new path is equally short or shorter. A placed leaf at
  distance seven still updates the plants beside it. The detached leaf fixture
  grows one through a hanging vine and checks that the lower vine disappears.
- **Leaf litter on slopes.** Ground decoration centres its vertical range
  one block above the lowest trunk or soil write. A poplar that leaves
  existing dirt beneath its trunk draws one block higher than a tree that
  writes soil there. Its horizontal range starts at the footprint of the
  lowest writes and expands by the configured radius on each side. A dark
  oak whose slope blocks three of its four lowest logs uses a 9 by 9 area
  at radius 4. With two logs it uses 9 by 10 or 10 by 9, according to which
  axis the writes span. A shifted draw can change which trees grow later
  in that chunk.
- **Decoration order.** Features read the live `OCEAN_FLOOR` and
  `MOTION_BLOCKING` heightmaps, so trees hanging in from a neighbour move
  where a chunk's own trees go. Vanilla decorates neighbours in whatever
  order its threads finish, so two vanilla runs of one seed disagree in
  dense forests: on seed 42, only 62% of dark oak leaves match between two
  runs.
- **Glow lichen at corners.** Initial attachment shuffles the permitted
  directions with walls in north, east, south, west order. Spreading
  shuffles all six directions in enum order instead. On a synthetic
  corner with several suitable walls, seed 2 attaches to the south wall
  first, then adds the west face at the same position.
- **Disk and lake shape updates.** A disk queues up to two non-air
  positions above each uninterrupted run of writes in a column. Ice
  patches remove snow layers they leave unsupported when the chunk
  finishes. Ice spikes leave no marks, and vanilla can save snow and
  grass above their packed ice. Sand and gravel disks can remove both
  halves of a marked tall grass plant. Lava lakes queue the same two
  positions above each cavity-air and lining write.
- **Sugar cane.** A stalk can grow on another stalk or on a substrate in
  `supports_sugar_cane` with water or frosted ice beside that substrate.
  The placed patch has a separate fluid filter, so frosted ice alone is
  insufficient for worldgen placement. Plain ice failed the survival probe.
- **Small mushrooms.** In 26.4 both colours survive on a sturdy upper face.
  A top slab, glass and glowstone all passed the support probe at full light.
  Leaves and farmland failed. Overworld patches test the configured heightmap
  separately. A position at the heightmap itself failed and the block below
  passed.
- **Mushrooms on fallen logs.** `attached_to_logs` puts its block on a log
  whatever the brightness, and vanilla keeps it: in a real seed 42 world
  with fallen oaks made common and their mushroom chance set to 1, 81 of
  121 logs kept one, 49 red and 32 brown. Where vanilla and Glowberry grow
  the same fallen tree its mushrooms match in colour and place, far from
  the origin too (`places/fallen_far.txt`). In dark forests the count
  still differs, because decoration order changes which fallen trees
  grow. On seed 42 vanilla grew a fallen oak with two red mushrooms at
  -117 70 5 in both runs of one forceload layout and in none of four
  other layouts, and Glowberry's own runs disagree with each other in the
  same way.
- **Shelf mushrooms.** On a fallen tree the decorator works differently
  from a standing trunk (`places/shelf_x.txt`, `places/shelf_y.txt`):
  - It draws no starting side. Each log tries the two sides across its
    axis, north then south for a log along x, east then west otherwise
    (the upright stump included), one float each, and a success doesn't
    end the log's turn.
  - Logs at any height take part, not only the four above the origin.
  - A spot is refused when a shelf mushroom is beside it or beside its log
    on any of the four sides. A standing trunk only looks under the spot.
  - Both kinds refuse a spot with water beside it
    (`places/shelf_w.txt` for a standing trunk). Lava, leaves, snow,
    glass, cobwebs and short grass don't matter.
  - At the placement position they replace leaf litter, short grass,
    snow, glow lichen and lava. They refuse water, leaves and small
    mushrooms. Taking a shelf's age draw in a patch of leaf litter can
    change all the later tree attempts in that chunk.
- **Stone swaps.** Andesite, diorite and granite swapped against vanilla
  are decoration order, not ore placement. Each of these ores replaces
  the other two, so where blobs from two chunks overlap the chunk
  decorated last wins. Three checks on seed 4, chunks -4,-116 to 3,-109,
  with data packs from `datapack.py` and Glowberry built against the same
  data through `GLOWBERRY_DATA_DIR`:
  - With only `ore_andesite_upper` and `ore_andesite_lower`, vanilla and
    Glowberry match on every block.
  - With all six stone ores, every difference is one of the three stones
    for another, never stone for a variant: 657 blocks between the two
    servers, 242 between two identical vanilla runs, and 6,626 between
    Glowberry and itself in reverse order.
  - With the blobs kept inside their chunks (size 24, a fixed offset of 8
    in place of `in_square`, 30 per ore between y 20 and 30), the two
    servers match on all 40,963 stone blocks, and Glowberry matches itself
    in reverse order.

  `places/stone.txt` replays the overlap on the fake level: three or four
  stone ores in a `sequence`, each a few blocks from the last.
- **Ore veins.** `size` balls are strung evenly from one end of the vein to
  the other, each drawing one double for its girth before any block is read,
  and fattest half way. Each block inside any ball is offered once, in x,
  then z, then y order; `places/ore_exposure.txt` shows that order through
  which air exposure draw each block takes. A block goes to the first target
  that accepts it, and losing the exposure draw doesn't pass it to the next:
  tuff above y 4 matches two of coal's targets. Blocks outside the world
  draw nothing, even for a target that takes anything: the last cases in
  `places/ore_exposure.txt` fill the column to the build limit and put
  balls over it. Leaving out balls
  that sit inside others can't change the result, so Glowberry doesn't.
  The rounding decides a block on a vein's edge now and then, so it was
  pinned down with veins picked to tell the candidates apart: a search
  kept seeds with a block within 2e-6 of a ball's edge where the ways of
  rounding disagreed, and vanilla placed them (`places/ore_edge.txt`,
  `places/ore_sine.txt`). Only one way fits all of them: the ends lie along
  the single precision angle by its sine and cosine in double precision, a
  ball sits its fraction of the way along in single precision, and it
  swells by the quantised sine plus one, added in single precision.
- **Fossils.** The reference data is the `place` traces, feature JSON and
  template files. One draw turns the fossil, one picks it. Its box is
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
- **Ice spikes.** `minecraft:spike` is data-driven: a block, what it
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
- **Ice caves.** Written from `place` traces of 26.4's icicle clusters, large
  icicles and crevasses, and of copies with their settings changed.
  `places/ice.txt`, `places/large_speleothem.txt` and `places/crevasse.txt`
  replay them.
  - **Icicle clusters.** A `ceiling_only` cluster gives up on a column with
    no ceiling before it draws anything for it, even over a floor. Where it
    finds both, it still draws the floor's chance, then stops each icicle
    short of whatever is in its way. `set_attached` marks the block touching
    the ceiling. Without `allow_water_placement` only air is open to a
    column and water ends its search for a ceiling, but the cluster itself
    may still start in water, drawing its settings as usual.
  - **Large icicles.** Once a column is in the cave it passes through
    anything solid except overworld base stone, whatever the feature's
    `replaceable_blocks` say. Packed ice from a neighbouring column bent by
    the wind and a calcite shelf don't stop it; diorite does. Dripstone's
    replaceable tag is that same set, so dripstone never showed it. Lava
    above or below doesn't stop the feature, only the formation on that
    side, which finds no foundation. The wind's lean on each axis stops at
    16 blocks less the drawn radius, which only shows in caves taller than
    about 25 blocks; large dripstone does the same.
  - **Crevasses.** `crevasse.rs` lists the rules. The ones that took longest:
    the water stands below the lowest floor however shallow the fill;
    a side is sealed unless it is a barrier or the same block the cut
    position becomes, so lava and seagrass are sealed off under water but
    water from an earlier crevasse is kept; and a column beside fluid at its
    floor is left untouched. Vanilla throws on a `max_length` outside 4 to
    16, a `max_width` under 2, a `turn_factor` over 1, a `twistiness` over
    16 or a `min_footprint` over 32.
- **Geodes.** A geode draws its distribution points first and reads the
  block at each. Air there counts against `invalid_blocks_threshold` just as
  a block in `invalid_blocks` does, though the tag lists only bedrock, water,
  lava and the ices. With the threshold at one, two points in a cave end the
  geode before it writes anything. `places/geode.txt` covers plain air,
  `cave_air` and `void_air` at the points. It also has shells that run into
  air, water, lava and bedrock, which are replaced or kept as the feature's
  `cannot_replace` says. On seed 7 this removed a whole geode at chunk
  -21,30 that vanilla never placed.
  `places/geode_buds.txt` puts falling water inside and around a small
  shell. Buds replace air and full water blocks. Only a source waterlogs
  the bud. Falling water (levels 8 to 15) leaves it dry, and shallower
  flows, waterlogged slabs and seagrass stay in place. The single-block
  plot checks a placement chance just above the seed 1 draw. Rounding
  the chance to a float loses the bud and changes the next random draw.
- **The End.** The [recording commands](#recording-the-end)
  use `order minecraft:end` and `places/end.txt`. The spike experiments
  cover all ten centres on world seed 42, including the two cages and the
  crystals' positions. The remaining trials include obstructed and clear
  chorus growth, small islands, the obsidian platform, the return gateway
  and active exit fountains in air and in solid stone. Set
  `PROBE_NEXT_RANDOM=1` to compare the draw after each placement as well.
  To separate the two chorus support tags, set `PROBE_PACK` to a directory
  containing `data/minecraft/tags/block/`. In that folder replace
  `supports_chorus_plant.json` with `{"replace":true,"values":["minecraft:dirt"]}`
  and `supports_chorus_flower.json` with the same for stone. Run this input
  with `places`, replacing dirt with stone and then End stone.

  ```text
  generator minecraft:end
  dirt*128 | 1 | 0 64 0 | minecraft:end_highlands | {"feature":"minecraft:chorus_plant","placement":[]}
  ```

  Vanilla accepts dirt and connects the stem downwards. It rejects stone
  and End stone. The flower tag applies to live flowers.
- **The Nether.** `places/nether.txt` holds the experiments below. The
  fake level's sea level is 63, so lava that a predicate measures against
  sea level sits at y 62 to 64 there. A `generator minecraft:nether` line
  in an experiment file gives the experiments after it a generator with
  those noise settings: sea level 32 and a filled range of y 0 to 127.
  The fake level keeps its own height.
  - **Heights.** Vertical anchors measure from the 128 blocks the Nether's
    generator fills, not from the dimension's 256. A carver never cuts
    the top seven layers of that range.
  - **Every-layer counts.** `count_on_every_layer` takes its columns a
    floor at a time, from the top floor down, and stops at the first
    floor that yields nothing. It draws the count again before every
    column, so a random count ends a floor early. Air, water and lava are
    open, bedrock is no floor, and a plant on a floor counts as the floor.
    Every position is found before the feature runs at any of them.
  - **Scattered ore.** Ancient debris draws how many blocks to try, then
    three offsets for each, which reach one block further per try up to
    seven.
  - **Huge fungi.** Height first, one in twelve doubled, then the wide
    stem roll. The hat's depth is drawn after the stem is built. Each hat
    block draws its decoration, hat and vine floats in that order, and a
    warped fungus still draws the vine float it has no use for. A fungus
    whose origin plus height reaches the top layer the generator fills
    (y 127) isn't grown, and draws nothing after its height. On seed
    12345 a doubled fungus at -88 107 58 would have been 24 tall; vanilla
    has nothing there, and the fungi after it in that chunk differ.
  - **Blobs.** A basalt or blackstone blob starts at the first netherrack
    at or under its origin and never looks at the two lowest layers. It
    draws a reach for each axis and visits offsets nearest first.
  - **Deltas.** A delta draws whether it has a rim, the rim's two widths
    if so, then its two sizes. A rim with no width on either axis isn't
    drawn at all. A block joins the pool when it has air over it and
    something on its other five sides. A mushroom on top keeps a block
    out, so the mushrooms of a chunk decorated earlier shape a pool.
  - **Basalt columns.** A cluster needs a replaceable origin on sound
    ground and draws its height once. Each column draws an offset no
    further than that height or the cluster's reach, and is left out
    when it is further away than the cluster is tall. A column's middle
    gets no stack of its own. Every other block looks for footing within
    as many steps as it is from the middle: down from an open position,
    up from a buried one. A stack counts existing basalt towards its
    height and stops at anything else it can't replace.
  - **Basalt pillars.** A pillar draws a float for every block it could
    replace, and its cap runs one step back from where it stopped, even
    when it placed nothing. The patchy square keeps a column when a draw
    below ten plus the product of its two offsets stays within nine.
  - **Mushrooms.** A 26.4 feature marks each small mushroom for a support
    check. It can stay on a sturdy upper face at any light level. Seven red
    mushrooms in the seed 42 Nether sample survive post-processing at block
    light 13 or 14. Overworld placements filter by the motion-blocking
    heightmap unless the ground belongs to the light-override tag.
