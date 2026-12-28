# World generation comparisons

Run `cargo xtask datagen` first and have Java 25 on your path.

```sh
cargo xtask worlddiff --seed 42,12345 --radius 16 --center 0,0 --slice -20,0,40 --twice
```

Radius and centre are in chunks. The square includes both endpoints, so radius
16 compares 33 by 33 chunks. The defaults are seed 42, radius 8, centre 0,0 and
no slices. For faster comparison processing, use
`cargo run --release -p xtask -- worlddiff` with the same options.

The command prints the results directory under `/tmp`. To choose a directory,
pass `--out` with a path that does not exist yet. Each seed has a Markdown
summary, a full JSON report, and three PNGs for the surface and each requested
slice. Successful runs clear the temporary worlds. Generation failures leave
the world and server log in place for inspection.

The tool builds Glowberry in release mode and runs its offline pregenerator
through the normal generation pipeline. Vanilla runs from the datagen server
jar or `GLOWBERRY_SERVER_JAR`, on loopback using a free port from 25771 to 25779.
Running the tool accepts Mojang's EULA for these temporary servers. Vanilla
uses a peaceful world with ticks frozen while generating, and no
structures unless `--structures` is given, which also puts it on easy, as a
new Glowberry world is. Vanilla still runs generation
post-processing, so naturally generated bubble columns appear in the saved
sample while ticks are frozen.
Both sides generate a two-chunk margin. Only full chunks inside the
requested square enter the comparison.

Block-state matches include block properties. The report also gives block ID
matches, block counts, biome matches per block (26.4 saves one biome for
each block) and comparisons of the saved heightmaps. A column's surface is its
highest non-air block, including fluid and plants. Class breakdowns use the vanilla block at that position.
Water and lava are fluid, the three air IDs are air, and other IDs count as
solid. Feature counts use block IDs associated with vegetation, ores and
similar changes. They count blocks, so a two-block plant contributes twice.
In JSON, left and right follow the comparison name. In each self-comparison
the first run is on the left.

In the PNGs, east is right and south is down. Each pixel covers one block column.
The column diff uses black for exact matches and increasingly bright orange
for higher counts of differing block states, with brightness increasing each
time the count doubles. Each slice compares a single block per pixel. Grey in
a diff map marks a missing or unfinished chunk. The tool caps the combined
image buffers at 256 MiB.

## World types

`--level-type` compares any of the [world types](running.md#world-types) and
`--generator-settings` takes the JSON of a superflat world. Both servers read
them from `server.properties`.

```sh
cargo xtask worlddiff --level-type amplified --radius 6 --exact-order
cargo xtask worlddiff --level-type flat --radius 6 --structures --exact-order \
  --generator-settings '{"layers":[{"block":"minecraft:stone","height":60}],"features":true,"lakes":true}'
```

## World spawn

The [spawn probe](../tools/spawn-probe/README.md) records vanilla's chunk search
and saved spawn without running a full world comparison. When all 121 chunks
lack a dry column, a normal world places its spawn at the centre of the
starting chunk at y 64. The flooded noise probe measured that height with the
water surface set to 90.

## The End

```sh
cargo xtask worlddiff --dimension the_end --seed 42,0,12345 --radius 6 --exact-order
cargo xtask worlddiff --dimension the_end --seed 42,0,12345 --radius 5 --center -54,-36 --exact-order
cargo xtask worlddiff --dimension the_end --seed 42 --radius 3 --center -78,-47 --exact-order
cargo xtask worlddiff --dimension the_end --seed 42 --radius 4 --center 100,-100 --exact-order
cargo xtask worlddiff --dimension the_end --seed 42 --radius 4 --center 100,-100 --twice
```

The first square covers the spikes and the arrival platform. The other
squares cover the outer islands, including a return gateway near
block (-1233, -749) on seed 42. The tool enables the End for its temporary
worlds and compares all 256 blocks of height. It also compares saved
crystal positions in each chunk where either side has one. Offline runs have no
players, so the dragon fight never puts down an exit fountain.
The [End bot](../tools/azbot/README.md) checks the live exit and a crystal
on both trips. The [explosion probe](../tools/explosion-probe/README.md#end-crystals-and-the-exit)
records the saved fight state, crystal packets and blast.
For a city and its ship, run `cargo xtask worlddiff --dimension the_end --structures --seed 42 --center 3,-115 --radius 3`.

On 2026-12-14 the four recorded-order commands above matched all
65,536,000 block states and block biomes across 1,000 chunks. The four
heightmaps, both light channels, block entities, tick queues and all 30
crystal positions also matched. The gateway square had one return gateway,
1,211 chorus stems and 150 flowers.

With live tickets at (100, -100), reversing the requests changed no blocks
or biomes on either side. Of 7,962,624 sky light values, 25 differed
between servers and 37 between vanilla runs. Glowberry's two runs matched.
Replaying the recorded order on that square gave identical lighting.

## The Nether

`--dimension the_nether` compares Nether chunks of the same world instead:

```sh
cargo xtask worlddiff --dimension the_nether --seed 42 --radius 8 --exact-order
```

Vanilla force-loads the square in the Nether (or, with `--exact-order`, the
probe requests the Nether level's chunks), and Glowberry runs
`glowberry pregen ... --dimension minecraft:the_nether`. Only the Nether's 256
blocks of height are counted. `--structures` works there as in the overworld.

With structures off, radius 8 and `--exact-order`, six squares had no
differences on 2026-12-08: seed 42 at 0,0 and 40,-25, seed 4 at 0,0 and
0,-112, and seed 12345 at 0,0 and 39,-50. Each compares 18,939,904 block
states, 295,936 biome cells, both light channels, block entities and the
pending tick queues of 289 chunks. The one exception was seed 4 at 0,-112,
where the fluid tick queues of 3 chunks differ.

With `--structures` as well, the same six squares had no block state
differences on 2026-12-08, and no start that only one world has. They hold
four fortresses, a ruined portal and 17 Nether fossils. Smaller squares around
a bastion at `(-16, -62)`, a treasure bastion at `(-60, -9)` and a ruined
portal at `(-79, -71)` on seed 42 match too: start records, references,
82,496 and 130,626 blocks, 18 block entities and all 67 piglins, brutes and
hoglins. Two tick queues differ:

- Seed 4 at 0,-112 has the same 3 fluid tick queues as with structures off.
- Seed 12345 at 0,0 has one block tick queue. Vanilla saves a tick, two game
  ticks away, for two blocks of gravel that an ore put back where the ruined
  portal at `(1, 0)` had laid netherrack, each directly above or below the
  portal's magma. Glowberry saves none. Both blocks are supported, so the tick
  does nothing when it runs.

Without `--exact-order`, expect a handful of differences where features
overlap, as in the overworld. Vanilla also saves the chunks on the edge of its
square before their neighbours exist, so a mushroom that the light of a
later neighbour would remove can still stand there.

## Structures

With `--structures`, both worlds generate with structures and the report
gains a section on them:

```sh
cargo xtask worlddiff --structures --seed 12345 --center 107,2 --radius 2
```

- Each start both worlds saved in the same chunk, whether the saved NBT is
  the same, and how many blocks, block entities and entities differ inside
  its pieces' boxes. Block entities are compared by id, loot table and loot
  seed; entities by id and position. The first few differences are listed,
  those between the saved records by piece and key.
- The starts only one world has, by structure. Their blocks also count
  towards the totals above.
- By structure, how many chunks agree on their references to it.

To find something to look at, `tools/structure-probe starts` lists every
start of a seed with its chunk. Both servers run on easy here, so a swamp
hut's witch, an igloo's zombie villager and an ocean ruin's drowned are
spawned and compared; on peaceful neither server spawns them.

Two strongholds on seed 42 were compared with `--exact-order --structures`.
The start records, all 143 reference chunks and all 22 block entities in
the two samples match. The stronghold at `(-25, -141)` matches all 31,595
blocks inside its pieces. At `(107, 48)`, all 34,485 match once the
intersecting mineshaft is also placed. That mineshaft starts in `(108, 46)`
and matches all 20,946 block states, five block entities, five chest minecarts and
110 reference chunks.
The badlands mineshaft at `(-48, 179)` on seed `-7201781277196754223` matches
its full start record, all 13,196 blocks, one block entity, three minecarts
and 120 reference chunks.

The ocean monument at `(-18, -88)` on seed 42 matches all 77,372 blocks
inside its box, its start, 16 reference chunks and three elder guardians.
Across all 81 compared chunks, block states, biomes, heightmaps and both
light channels agree. The saved tick queues still differ in some chunks.

The seed 7 mansion at `(197, 126)` matches all 103,308 blocks inside its
pieces, its start, 30 reference chunks, nine block entities and 17 mobs.

Two earlier 26.4 samples used `--structures --exact-order --twice`. Each server
repeated its own block states exactly across both squares. Both starts
and all their references match between servers.

- Seed 7, mansion at `(-214, -155)`, radius 6. Inside its pieces, 197 of
  100,449 blocks differ, including the south sides of cobblestone walls
  at x -3425, z -2513. All 33 block entities and 32 mobs match. The
  surrounding forest differs in logs, leaves and leaf litter.
- Seed 42, ancient city at `(51, -47)`, radius 10. Inside its pieces,
  2,947 of 395,664 blocks and 95 of 466 block entities differ. Most
  block differences across the square involve sculk or sculk veins.

With the same centres and radii, the 26.4 exact order comparison now gives
the following counts across the whole squares. A structure's box can
overlap another, so the piece counts above do not add up to these totals.

| Seed and centre | Compared blocks | Different before | Different now |
| --- | ---: | ---: | ---: |
| 7, mansion (-214, -155) | 16,613,376 | 31,492 | 0 |
| 42, ancient city (51, -47) | 43,352,064 | 16,157 | 0 |

At the mansion, pale moss draws from the level for its tall sides. Taking
those draws from decoration changed the rest of the forest and which ores
followed it. Wall joins also depend on which side changed last, and a
template can take the support from leaf litter. At the city, rounding the
clipped mineshaft's centre towards zero moved a biome check from x 903 to
902. Placing the missing tunnel changed where sculk spread. Two remaining
vein faces came from spreading onto sculk.

Both squares match light, structure starts and references. The raw block
entity tags match too. Empty chests keep an empty `Items` list once they
have no loot table, and comparators keep an empty `components` compound.
The formerly missing fields affected 29 chests and two comparators.
The 32 mansion mobs agree in position, equipment, handedness and follow
range. Two independent vanilla saves agreed on both tick queues and all
block entity tags in each square.

Tree edges queue gravity checks and checks of paths covered by the tree
at delay zero. Marked sand and gravel wait two ticks, including gravel
above a magma vent at (823, 36, -901). The two passes account for the
missing block ticks in six mansion chunks and 42 ancient city chunks.

On seed 42 at (31, -79), radius 4, the cold ocean ruin already matched
all 6,154 blocks in its pieces, 68 block entities and 21 drowned and
riders. Five outlying ruins left 15 of the 24 layers at y 90 in the
start record. Their origins and bounding boxes now start at y 47.
The 81 chunks match on blocks, light, block entities and both tick queues.
Two vanilla runs agreed on every tick and its position in the list.

The abandoned bamboo jungle camp at `(-56, -125)` on seed 7 and the forest
camp at `(-103, 16)` on seed 42 match all 1,012 and 812 blocks inside their
pieces, respectively. Both match their starts, 12 reference chunks each,
loot seeds and cushions.

## Generation order

A seed fixes the terrain through carving. During decoration a tree can
occupy a spot another tree needs, or a vein can replace the stone another
vein would have used. Both can reach into neighbouring chunks.

Glowberry lends a decoration job its entire 3 by 3 region. Overlapping jobs
take turns. Which goes first depends on when workers finish terrain and
release neighbouring chunks. Even with one worker, the IO thread can queue
more work while that worker runs. Fixing the request order alone does not
guarantee identical blocks, heightmaps or light.

With `--twice`, both servers regenerate from scratch with reversed request
order. Vanilla reverses the order of its forceload tiles. Compare each
server's self-diff with the cross-server diff to judge how much this order
change affects that seed and area.

### Seed 42 around spawn

On 26.4 with structures enabled, we ran `glowberry pregen -3 -1 -1 1` ten
times per worker count. With 1, 2 and 4 workers we saw 2, 2 and 7 distinct
block layouts respectively. Four fresh vanilla worlds with the same
force-load requests gave four layouts. Compared with the first, the others
differed at 1,312, 436 and 2,973 positions. All runs had identical biomes
and no block entities in the nine chunks around spawn.

Requesting one chunk at a time gave 12 decoration orders across another
30 runs. Replaying each order reproduced every block, heightmap and light
value. One pair of orders differed only in whether `(-4, -2)` decorated
before or after `(-4, -1)` and `(-4, 0)`. Moving it earlier shifted a dark
oak. In chunk `(-3, -1)`, 75 block states changed, including air becoming a
log at `(-48, 74, -3)`. Another 118 changed in `(-3, 0)` and one leaf litter
block disappeared in `(-3, 1)`. Replaying the pair on vanilla changed the
same 194 positions between the same states.

## Exact decoration order

```sh
cargo xtask worlddiff --seed 42 --radius 8 --exact-order --twice
```

`--exact-order` runs the offline Java probe against the server classes unpacked
by `cargo xtask datagen`. Add `--structures` to compare starts, references
and placed blocks with the same decoration order on both servers. The probe
opens a fresh vanilla world without a listener or a tick loop. It waits for
each chunk to reach the features stage,
in rows from north to south and west to east. Once decoration has finished,
the probe requests full chunks, runs their generation post-processing and
waits for the resulting light updates before saving.
Flight Recorder records the features stages vanilla actually ran. The probe
checks that every chunk able to write into the full sample finished in
the requested order before lighting began. Finishing the sample can prompt
vanilla to decorate more distant chunks whose writes cannot reach it.
The probe saves the verified order in `decoration-order.txt`. Glowberry
replays those rows using its terrain, carver, feature and lighting code
through its offline pregenerator.

In this mode, `--twice` runs the same sequence a second time on both sides.
Worlddiff writes both self-comparisons and fails if either changes a block
state. The generation phases here isolate decoration from lighting and
ordinary world ticks. They represent one particular order. The ticket-based
mode above is useful for studying how a live server interleaves those phases.

The comparison includes both light channels in chunks saved with lighting on.
It expands implicit light values and compares positions within the build
height. The block entity and tick rows count chunks whose saved lists differ.
Block entities are compared by position. Pending ticks retain list order.

### Scheduled ticks

The `generated-ticks` replay compares the block and fluid queues in all
81 chunks at radius 4 on seed `-7201781277196754223`, without structures.
Two vanilla runs agreed on every entry and its position in the list.

The water at (9, 45, -62) has two marks. Keeping just the first made a
bubble column without a block tick. Keeping both scheduled a check five
ticks later. Removing both marks at (20, 83, -32) left water. Each new
bubble wakes water beside it before the blocks below and above. Water spreading over gravel at
(50, 86, -57) and (51, 86, -57) schedules two-tick gravity checks.

The `ruin-ticks` replay covers the 81 chunks around the cold ocean ruin at
(31, -79) on seed 42. Terrain marks each fluid position once, in X then Z
order down each column. This includes water in carved openings. At
(549, 34, -1242) the first bubble wakes three sources before the seagrass
at (549, 32, -1237) gets its turn. Decoration keeps repeat marks. Three
layers of the ruin put magma at (491, 46, -1276), so the first visit builds
the column and a later one schedules its check. Each bubble wakes kelp
beside it before the water above it.

To record and replay both samples, run `tools/replays.sh record <folder> generated-ticks ruin-ticks`
and `tools/replays.sh run <folder> generated-ticks ruin-ticks`.

### Growth across chunk edges

The `edge-growth` replay records marked glow lichen and sculk veins at chunk
edges on seeds 7 and 31337. It feeds each block and its six neighbours to
the shape pass with only the centre chunk in the world. At (-33, 35, -12)
on seed 7, waterlogged lichen faces east onto stone in the next chunk.
The server checks this case again after saving the stone chunk and
reopening just the lichen chunk. A departing chunk also answers marked
faces in its neighbours before it can unload. All 658 marked positions
in the two recordings match.

A second read of a saved neighbour can answer both an unresolved
face and an animal placement check in shade within six steps of the edge.
Grass and flowers leave the sky open. Only sections needed for support
or near the surface have their block palettes resolved. The temporary
light pass takes the brighter channel at each border cell within reach.

On seed 42 with structures, loading the 17 rows from z -8 to 8 around
the origin and saving after row 0 used to cause 38 extra border reads
(37 for light and one for growth). All the chunks were still loaded.
Settling light and checking growth directly against loaded
cardinal neighbours left ten reads, all for light from diagonals
in row 0 reaching shaded corners in row 1 through a neighbour still
in generation. If a cardinal neighbour unloads before the game takes
the reply, it leaves a support mask and the light on its faces for
that reply. Its blocks and entities stop ticking on the usual turn.

A load request carries the current light of unsaved diagonals that can
reach the centre through an unfinished side. This replaces older cached
faces. A full save invalidates the cache so the worker uses the queued
copy, then the disk copy. Edits after the request do not revise a
population check already in flight. Permanent lighting uses live blocks.

Native workers light the centre first. They light a neighbour only if
its light could reach a dark spawn check, including the inset for wide
animals at both surface heights. The order of chunk loans and promotion
stays the same. This skips work on open ground but did not reduce
settled RSS in the one-bot check (see [memory measurements](memory.md#population-light)).

With seed 42 and structures off, loading (3, -1),
saving and reopening just (4, -1) used to leave six of 256 surface checks
too dark. All 256 now agree with the light after loading the neighbours.

### Random sweeps

```sh
CARGO_BUILD_JOBS=2 RUSTC_WRAPPER= nice -n 15 cargo run --release -p xtask -- \
    worlddiff --sweep 20 --sweep-seed 20261207 --exact-order --radius 4
```

A sweep runs one sample at a time and builds Glowberry once. It draws signed
64-bit world seeds and centre coordinates between -256 and 255 chunks on
each axis. Omit `--sweep-seed` to draw a new sweep seed, which the tool
prints and records. Use the same sweep seed and radius to repeat a run.
Replay one row with `--seed`, `--center` and `--radius` in exact-order mode.

The root `summary.md` gains a row after each sample, with exact block-state
counts, the three most frequent block ID substitutions and differences in
light values and saved tick queues. Each row links to its full report.
Set `GLOWBERRY_WORLDDIFF_SERVER` to a release binary to compare revisions
with the same tool and skip the server build.

### 26.4 block-state comparisons

At radius 8 with structures enabled, seed 42 matches all 28,409,856 overworld
blocks and all 18,939,904 Nether blocks. Its mineshaft and fortress match
vanilla's saved starts, references, blocks and entities.
Both dimensions also match every saved block biome, one per block, and both
light channels. The Nether's tick queues match in all 289 chunks; 238 of the
overworld's block tick queues and 36 of its fluid tick queues still differ, as
in the samples below. Without `--exact-order`, the same overworld square
differs in 207,204 blocks (99.27%), all from decoration order, and its biomes
still match every block.

With structures disabled, all nine fixed overworld samples below match every
block. Seed 4 at chunk centre (0, -112) had 9,698 differing block states,
nearly all in ice caves, until icicle clusters, large icicles and crevasses
matched vanilla. The biome lookup matches vanilla at block resolution in all
eleven comparisons.

Three more samples are centred on ice caves. The first figure is the server
before the ice cave work, the second the current one.

| Seed | Centre | Area | Before | Current |
| ---: | --- | --- | ---: | ---: |
| 25 | 2,-72 | Ice caves and frozen ocean | 21,502 | 13 |
| 10 | -26,80 | Ice caves and taiga | 27,093 | 1 |
| 21 | 122,-66 | Ice caves | 42,174 | 0 |

Of seed 25's 13, one is at `(-35,29,-1073)`, where Glowberry's terrain
already has air before any feature runs and vanilla's has packed ice. The
other 12 are around an iceberg and the frozen ocean floor. Seed 10's one is
the upper half of a large fern at `(-423,66,1372)` that vanilla doesn't have.

### 26.3 measurements with structures disabled

All of these samples use radius 8 and compare 28,409,856 block states each.
The baseline uses the same vanilla decoration order, replayed on Glowberry
before the generation fixes. The second comparison uses `45c13fa`, the
starting point for the underground work.

| Seed | Centre | Area | Baseline differences | Differences at `45c13fa` | Current differences |
| ---: | --- | --- | ---: | ---: | ---: |
| 42 | 0,0 | Dark forest and lush caves | 195,363 | 10,751 | 0 |
| 4 | 0,-112 | Ice spikes and frozen river | 828 | 0 | 0 |
| 7 | -23,33 | Dappled forest, plains and coast | 3,423 | 0 | 0 |
| 12345 | 0,0 | Ocean, lush caves and deep dark | 92,213 | 13,632 | 0 |
| 12345 | 39,-50 | Cherry grove, ice spikes and dappled forest | 26,067 | 139 | 0 |
| -7698004251479945323 | 0,0 | Ocean, beach and lush caves | 9,252 | 4 | 0 |
| -7698004251479945323 | -42,6 | Mangrove swamp and lukewarm ocean | 32,614 | 11 | 0 |
| -7201781277196754223 | 0,0 | Frozen peaks, grove and deep dark | 56,743 | 27,486 | 0 |
| -7201781277196754223 | -45,177 | Badlands, desert and dripstone caves | 3,018 | 391 | 0 |

Both servers reproduced all 28,409,856 block states in the seed 42 and
seed 7 repeats before the cave fixes.

On seed 4, marked water flows into `(52,55,-1782)` and `(76,55,-1747)`
and makes a source at `(77,55,-1746)` during generation post-processing.
Glowberry now runs the same immediate update and saves the five-tick fluid
entries. Aquifer marks come from differences in fluid level or type between
nearby cells and survive when a partial chunk is saved. All 963 pending
fluid entries match on seed 4. Their order differs in 18 chunks, mainly
around bubble columns. Block entities, biomes, both light channels and
all four heightmaps match throughout the sample.

On seed 7, both servers wrote the same logs and canopy at `(-400,64,523)`.
The poplar kept its coarse dirt. Vanilla then drew its litter heights
one block above the lowest trunk write, which changed the random draws
for all subsequent candidates. The fix removes every tree difference
from the sample. Refreshing blocks marked by disks and lava lakes clears
the grass differences. Generation post-processing accounts for the final
44 positions. Both servers now place 36 flowing states and eight sources
with the expected pending fluid entries. Nine other water entries are
absent from Glowberry's save. Eight already existed before post-processing
in vanilla and one comes from a bubble column. Another 26 chunks have
matching entries in a different order.

Correcting glow lichen placement also restores the seed 12345 dungeon at
`(-89,-16,-27)`, including vanilla's generated spawner and chest data.
In the same sample, both servers start a sculk patch at `(41,-31,-120)`.
The first 182 writes that changed a block agreed. Glowberry then attached
vein faces at `(37,-29,-122)` across a solid corner that vanilla skipped.
Veins now try one placement per direction and can grow through replaceable
plants such as short grass. The isolated patch replay matched all
1,329 writes and the next random draw after those fixes. A patch can
also start on earlier sculk or keep moving along an existing vein
whose support cannot be converted. A cursor crossing a diagonal now
checks the face of each intervening block. A sensor's base can block a
path that its side allows. With that change, the isolated patch at
`(-119,-12,-116)` in the frozen peaks sample matched all 325 positions
it touched, every cursor move and the next random draw. A later patch at
`(-66,-22,-85)` exposed a cursor that reread its own vein after conversion
had added a face. Discharging the state it had picked aligns all 1,099 writes
from that patch. The frozen peaks sample now matches every block state and
block entity.

Vegetation patches apply the same Java hash-set iteration order to the columns
they select. This restores the random sequence for the moss and clay plants.
Tall plants can replace upper blocks such as dry glow lichen. Glow lichen
also stops its initial search on a supported face it already owns, and
spreads only to new faces. Dungeons clear unsupported floors before placing
chests and spawners. Underwater magma requires full, occluding neighbours,
so cave vines can prevent magma and its bubble column from forming.
Tree litter also needs full, occluding ground, which rules out ordinary ice.

Dripstone and sulphur clusters measure the gap between the first non-air,
non-water blocks they reach. That gap can end at a plant even when the plant
cannot anchor a spike. Large dripstone checks the cave floor and ceiling
before looking for a foundation wide enough for its cone. The badlands
sample now matches every block state.

Generation post-processing applies the registered shape rules to the blocks
disks and lakes mark for refresh. This removes the dandelion at
`(512,63,-759)` after a sand disk replaces its support. Falling water can
displace sufficiently deep lava, and the aquifer checks how close together
its centres are before scheduling water directly above the lava floor.
Solidifying lava notifies adjacent blocks, so the reaction can continue
along a water and lava seam. The fluid spread search looks past dry
dripstone for a drop. This restores the last missing flowing water block
at `(699,16,-707)` in the cherry grove.

Biomes, all four heightmaps and block entities match in all nine samples.
Light counts are positions and tick counts are chunks.

| Area | Sky light | Block light | Block tick queues | Fluid tick queues |
| --- | ---: | ---: | ---: | ---: |
| Dark forest | 0 | 0 | 269 | 62 |
| Ice spikes | 0 | 0 | 50 | 18 |
| Dappled coast | 0 | 0 | 122 | 32 |
| Ocean | 0 | 0 | 145 | 44 |
| Cherry grove | 0 | 0 | 141 | 25 |
| Beach | 0 | 0 | 169 | 67 |
| Mangrove | 0 | 0 | 183 | 62 |
| Frozen peaks | 0 | 1,025 | 234 | 15 |
| Badlands | 17 | 0 | 91 | 20 |

A focused frozen peaks run let vanilla's lighting queue finish after
post-processing. All 1,025 differences were in two chunks and vanished
after that wait. At `(56,-30,-100)`, the queue removed light from lava
that had become cobblestone. Two focused badlands runs likewise cleared
all 17 sky light differences by draining the queue. The table uses the
unmodified ordered probe's saved data.

Block queues omit leaf updates, falling sand and gravel updates, and
bubble column checks. Fluid queues still differ in contents or order.
The fluid tests cover solidification across two loaded chunks during
post-processing. Generation at a live advancing chunk boundary still
needs comparison against vanilla.

Three paired 11 by 11 chunk runs of the ticket pipeline on the shared test machine used two
workers and the default structure settings. The benchmark alternated
`45c13fa` and the current build. The figures are medians, and other jobs
shared the machine.

| Seed | CPU ms per chunk before | CPU ms per chunk after | Peak RSS before (MiB) | Peak RSS after (MiB) |
| ---: | ---: | ---: | ---: | ---: |
| 42 | 62.45 | 62.38 | 19.5 | 19.5 |
| -7201781277196754223 | 78.27 | 82.00 | 20.1 | 20.1 |

### Sweep findings

The seed 2024 cave traces located the first large differences in giant
dripstone. Its wind turns through half a revolution, and a cone continues
past pointed dripstone and other obstacles outside its replaceable rock
tag. The changed caves also change where later clusters and clay pools can
grow. A cluster's pool can replace an ore or lava at its centre, but keeps
existing spikes. The badlands material probe found a surface depth below
zero that truncates to zero, allowing the terracotta bands to reach y 40.

In seed 1, a marked water source flows sideways into deep lava. A shallow
lava block can guide the slope search even though the spread stops there.
At `(128,32,116)`, underwater magma marks the seagrass above it for a shape
update. The shape pass leaves water and queues a later bubble column check.

The sweep also found wildflowers above sand laid by a later chunk and a
small dripleaf that grew through a vine. The wildflowers use the usual
vegetation support rules. The top half of a small dripleaf can replace dry
vegetation and snow, and still requires a source to grow into water.

Sulphur pools test their placement predicate along the cavity boundary.
An existing spike can survive on the boundary by causing the whole pool
to reject that site. A spike inside the cavity can be overwritten. The
largest sample also exposed missing sulphur spring templates. At
`(-2070,70,-42)` vanilla's spring clears grass before tree decoration,
changing the positions of leaf litter and the random draws for the
remaining trees. Replaying the spring restores the cave, forest and
both light channels. Run `cargo xtask datagen` in an existing checkout
to extract the spring templates.

In the second sweep, sand and gravel disks also left firefly bushes
unsupported. Vanilla removes them during post-processing. A marked,
waterlogged dripstone tip at `(-746,16,573)` lost its merged shape when
the other tip was missing. Glowberry now refreshes that shape too.

In the jungle sample, a tree refreshes short grass over sand even when
the changed neighbour is beside it. That changes what the grass patch
can place afterward. A gravel vein in the second sweep also reached one
block too far. Vanilla rounds the sum of the quantised sine and its
offset at single precision, before scaling the vein's radius.

On seed 1, the saved block queues lack 1,033 vanilla entries across 96
chunks. They consist of 738 gravel checks, 274 sand checks, 20 bubble
column ticks and one water tick. The fluid queue contents match but
appear in a different order in 27 chunks. Another 11 chunks have
different entries, mostly vanilla water ticks with no delay and extra
Glowberry lava ticks with a 30-tick delay.

Sample 14 of the initial sweep has 2,093 differing block light values in
the ordered probe's save. Repeating it while waiting for vanilla's
lighting queue to drain gave 0 light differences.

The fresh sweep found a cave vine whose tip lava removes during
post-processing at `(3021,-24,-570)`. Vanilla turns the body above it into
a new tip. The original save has age 22 and a replay with the same
decoration order has age 19. In 26.4 the same plot had air above the
lava on both servers. All 7,962,624 blocks, both light channels and
both tick queues match in that square. The `cave-vines` replay puts marked lava beside
two tips, one below a stem with berries. Both become level 2 lava and
both stems become tips, keeping their berries. Five vanilla runs gave ages
0, 1, 10, 10 and 16 at the bare tip and 9, 2, 20, 4 and 4 at the other.
Glowberry chooses an age from 0
to 24 using the world seed and position so it stays stable across workers.

The fresh cave-vine sample also had 189 block light differences. A
second comparison after draining vanilla's lighting queue matched
every light value and still had the one vine difference.

### Sweep results

Both servers used the same decoration order, with structures disabled.
Each radius 4 sample compares 7,962,624 block states. Before and after
are exact counts from the per-seed reports. The first sweep compares
`e62227c` with the completed fixes. The second sweep's before column
includes the initial dripstone, terrain and fluid fixes. The fresh
sweep uses the completed fixes on eight new seeds and centres.

Tick columns count chunks with differing saved lists. Light columns
count positions. The paired runs and fixed samples reuse the saved
vanilla worlds and their recorded decoration order.

#### 20-sample sweep with seed 20261207

| Sample | Seed | Centre | Before | After | Block ticks | Fluid ticks | Sky light | Block light |
| ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 5136735609204658477 | 5,-122 | 0 | 0 | 41 | 12 | 0 | 0 |
| 2 | 8459770011048550429 | -7,-205 | 0 | 0 | 26 | 6 | 0 | 0 |
| 3 | 7274293669673171288 | 246,56 | 0 | 0 | 68 | 18 | 0 | 0 |
| 4 | 5722095566782869092 | 146,-114 | 2,643 | 0 | 6 | 4 | 0 | 0 |
| 5 | 7675212023487097302 | -151,-217 | 0 | 0 | 79 | 13 | 0 | 0 |
| 6 | -899801043023712062 | 79,21 | 0 | 0 | 43 | 20 | 0 | 0 |
| 7 | -6626750405251596659 | 173,-247 | 0 | 0 | 80 | 16 | 0 | 0 |
| 8 | 1845725692440299763 | -90,19 | 0 | 0 | 26 | 25 | 0 | 0 |
| 9 | 2677846237122676386 | 214,21 | 2 | 0 | 81 | 8 | 0 | 0 |
| 10 | 1201781167150176053 | 30,11 | 4 | 0 | 80 | 19 | 0 | 0 |
| 11 | 6051635884924165403 | 61,-244 | 0 | 0 | 74 | 15 | 0 | 0 |
| 12 | -6709133430328610652 | -25,-148 | 2 | 0 | 80 | 4 | 0 | 0 |
| 13 | 2636787720504278915 | -57,-230 | 0 | 0 | 21 | 6 | 0 | 17 |
| 14 | 7117509049474453987 | -177,218 | 0 | 0 | 49 | 20 | 0 | 2,093 |
| 15 | 7181842022571026002 | -161,-106 | 0 | 0 | 58 | 19 | 0 | 0 |
| 16 | 2695209999015427895 | 167,140 | 0 | 0 | 27 | 18 | 0 | 0 |
| 17 | -5323093434815840632 | -199,-143 | 776 | 0 | 47 | 18 | 0 | 0 |
| 18 | -9164259602969795329 | 23,24 | 0 | 0 | 48 | 34 | 0 | 0 |
| 19 | -8831974165288365638 | -129,-2 | 19,528 | 0 | 59 | 11 | 0 | 0 |
| 20 | -952243041088404322 | 235,-129 | 0 | 0 | 28 | 13 | 0 | 139 |

Total block states different across these samples fell from 22,955 to 0.

#### Second 10-sample sweep with seed 20261208

| Sample | Seed | Centre | Before | After | Block ticks | Fluid ticks | Sky light | Block light |
| ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 2424586158403615125 | 36,-233 | 577 | 0 | 40 | 21 | 0 | 0 |
| 2 | 8360657771074158227 | -119,-59 | 0 | 0 | 16 | 3 | 0 | 0 |
| 3 | 6173689256370173275 | -79,191 | 0 | 0 | 28 | 17 | 0 | 0 |
| 4 | 2314275150852386757 | 16,175 | 0 | 0 | 48 | 17 | 0 | 0 |
| 5 | -2316048493000774172 | -151,-189 | 0 | 0 | 45 | 19 | 0 | 0 |
| 6 | -1238280361053788438 | -121,40 | 0 | 0 | 7 | 0 | 0 | 0 |
| 7 | -8958342739856269270 | 192,141 | 1 | 0 | 78 | 3 | 0 | 0 |
| 8 | 8722443341294713810 | 120,-202 | 0 | 0 | 78 | 9 | 0 | 0 |
| 9 | -4988003878259849947 | -8,143 | 0 | 0 | 24 | 21 | 0 | 0 |
| 10 | 1464958221658498276 | -45,31 | 22 | 0 | 74 | 28 | 0 | 13 |

Total block states different across these samples fell from 600 to 0.

#### Fresh sweep with seed 20261209

| Sample | Seed | Centre | Block states | Block ticks | Fluid ticks | Sky light | Block light |
| ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: |
| 1 | -4638422148632272208 | 135,-156 | 0 | 26 | 26 | 0 | 0 |
| 2 | -6580385909225615862 | 184,-35 | 1 | 23 | 16 | 0 | 189 |
| 3 | -1746345163302762520 | -226,101 | 0 | 27 | 10 | 0 | 0 |
| 4 | 5962083058495314189 | 246,-255 | 0 | 30 | 16 | 0 | 0 |
| 5 | -248082921822887375 | 71,-165 | 0 | 2 | 0 | 0 | 0 |
| 6 | -8794008118116905867 | 3,-113 | 0 | 79 | 4 | 0 | 0 |
| 7 | 7469891484244114776 | -202,-141 | 0 | 80 | 13 | 0 | 0 |
| 8 | -8103331162466114782 | 209,-27 | 0 | 32 | 1 | 0 | 39 |

#### Fixed radius 8 samples

| Seed | Centre | Block states | Block ticks | Fluid ticks | Sky light | Block light |
| ---: | --- | ---: | ---: | ---: | ---: | ---: |
| 42 | 0,0 | 0 | 269 | 62 | 0 | 0 |
| 4 | 0,-112 | 0 | 50 | 18 | 0 | 0 |
| 7 | -23,33 | 0 | 122 | 32 | 0 | 0 |
| 12345 | 0,0 | 0 | 145 | 44 | 0 | 0 |
| 12345 | 39,-50 | 0 | 141 | 25 | 0 | 0 |
| -7698004251479945323 | 0,0 | 0 | 169 | 67 | 0 | 0 |
| -7698004251479945323 | -42,6 | 0 | 183 | 62 | 0 | 5 |
| -7201781277196754223 | 0,0 | 0 | 234 | 15 | 0 | 0 |
| -7201781277196754223 | -45,177 | 0 | 91 | 20 | 0 | 0 |
| 1 | 0,0 | 0 | 96 | 38 | 0 | 0 |
| 2024 | 40,-25 | 0 | 107 | 32 | 0 | 0 |

Both initial problem samples have zero differing block states and light
values. The initial seed 1 comparison had 4 block-state and 268 block
light differences. Seed 2024 had 5,341 block-state and 815 block light
differences.

### Generation cost

The ticket-based benchmark alternated `e62227c` and the completed fixes
on fresh 11 by 11 chunk worlds with the default structure settings.
Each row shows the median CPU time and peak RSS across paired runs.
The pinned run used two different physical cores on the shared test machine.

| Seed | Workers | Pairs | CPU ms per chunk before | CPU ms per chunk after | Peak RSS before (MiB) | Peak RSS after (MiB) |
| ---: | --- | ---: | ---: | ---: | ---: | ---: |
| 42 | 1 | 5 | 67.36 | 69.73 | 18.9 | 18.8 |
| 2024 | 1 | 5 | 67.33 | 64.92 | 17.9 | 18.1 |
| 42 | 2 | 3 | 52.62 | 58.08 | 19.7 | 19.5 |
| 2024 | 2 | 3 | 70.53 | 69.32 | 18.7 | 18.8 |
| 42 | 2, pinned | 5 | 38.63 | 36.66 | 19.4 | 19.6 |

Seed 42's CPU results varied with load on the shared host. Its two-worker
median cost rose in the unpinned run and fell in the pinned run. Peak RSS
medians moved by at most 0.2 MiB.
