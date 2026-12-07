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

The tool builds PatinaMC in release mode and runs its offline pregenerator
through the normal generation pipeline. Vanilla runs from the datagen server
jar or `PATINAMC_SERVER_JAR`, on loopback using a free port from 25771 to 25779.
Running the tool accepts Mojang's EULA for these temporary servers. Vanilla
uses a peaceful normal world with ticks frozen while generating, and no
structures unless `--structures` is given. Vanilla still runs generation
post-processing, so naturally generated bubble columns appear in the saved
sample while ticks are frozen.
Both sides generate a two-chunk margin. Only full chunks inside the
requested square enter the comparison.

Block-state matches include block properties. The report also gives block ID
matches, block counts, quart-resolution biome matches and comparisons of the
saved heightmaps. A column's surface is its highest non-air block, including
fluid and plants. Class breakdowns use the vanilla block at that position.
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

## Structures

With `--structures`, both worlds generate with structures and the report
gains a section on them:

```sh
cargo xtask worlddiff --structures --seed 12345 --center 107,2 --radius 2
```

- Each start both worlds saved in the same chunk, whether the saved NBT is
  the same, and how many blocks, block entities and entities differ inside
  its pieces' boxes. Block entities are compared by id, loot table and loot
  seed; entities by id and position. The first few differences are listed.
- The starts only one world has, by structure. Vanilla has many PatinaMC
  doesn't build yet, and their blocks show up in the block totals above.
- By structure, how many chunks agree on their references to it.

To find something to look at, `tools/structure-probe starts` lists every
start of a seed with its chunk. The servers run on peaceful, so vanilla
leaves out a swamp hut's witch and an igloo's zombie villager, which
PatinaMC saves whatever the difficulty.

## Generation order

With `--twice`, both servers regenerate from scratch with reversed request
order. Vanilla reverses the order of its forceload tiles. Compare each
server's self-diff with the cross-server diff to judge how much this order
change affects that seed and area.

## Exact decoration order

```sh
cargo xtask worlddiff --seed 42 --radius 8 --exact-order --twice
```

`--exact-order` runs the offline Java probe against the server classes unpacked
by `cargo xtask datagen`. The probe opens a fresh vanilla world without a
listener or a tick loop. It waits for each chunk to reach the features stage,
in rows from north to south and west to east. Once decoration has finished,
the probe requests full chunks and runs their generation post-processing.
Flight Recorder records the features stages vanilla actually ran. The probe
checks that every chunk able to write into the full sample finished in
the requested order before lighting began. Finishing the sample can prompt
vanilla to decorate more distant chunks whose writes cannot reach it.
The probe saves the verified order in `decoration-order.txt`. PatinaMC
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

### Random sweeps

```sh
CARGO_BUILD_JOBS=2 RUSTC_WRAPPER= nice -n 15 cargo run --release -p xtask -- \
    worlddiff --sweep 20 --sweep-seed 20261207 --exact-order --radius 4
```

A sweep runs one sample at a time and builds PatinaMC once. It draws signed
64-bit world seeds and centre coordinates between -256 and 255 chunks on
each axis. Omit `--sweep-seed` to draw a new sweep seed, which the tool
prints and records. Use the same sweep seed and radius to repeat a run.
Replay one row with `--seed`, `--center` and `--radius` in exact-order mode.

The root `summary.md` gains a row after each sample, with exact block-state
counts, the three most frequent block ID substitutions and differences in
light values and saved tick queues. Each row links to its full report.
Set `PATINAMC_WORLDDIFF_SERVER` to a release binary to compare revisions
with the same tool and skip the server build.

### Measurements with structures disabled

All of these samples use radius 8 and compare 28,409,856 block states each.
The baseline uses the same vanilla decoration order, replayed on PatinaMC
before the generation fixes. The second comparison uses `860fc3d`, the
starting point for the underground work.

| Seed | Centre | Area | Baseline differences | Differences at `860fc3d` | Current differences |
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
PatinaMC now runs the same immediate update and saves the five-tick fluid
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
absent from PatinaMC's save. Eight already existed before post-processing
in vanilla and one comes from a bubble column. Another 26 chunks have
matching entries in a different order.

Correcting glow lichen placement also restores the seed 12345 dungeon at
`(-89,-16,-27)`, including vanilla's generated spawner and chest data.
In the same sample, both servers start a sculk patch at `(41,-31,-120)`.
The first 182 writes that changed a block agreed. PatinaMC then attached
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

workers and the default structure settings. The benchmark alternated
`860fc3d` and the current build. The figures are medians, and other jobs
shared the machine.

| Seed | CPU ms per chunk before | CPU ms per chunk after | Peak RSS before (MiB) | Peak RSS after (MiB) |
| ---: | ---: | ---: | ---: | ---: |
| 42 | 62.45 | 62.38 | 19.5 | 19.5 |
| -7201781277196754223 | 78.27 | 82.00 | 20.1 | 20.1 |
