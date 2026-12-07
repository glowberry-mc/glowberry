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

### Measurements with structures disabled

All of these samples use radius 8 and compare 28,409,856 block states each.
The baseline uses the same vanilla decoration order, replayed on PatinaMC
before the generation fixes.

| Seed | Centre | Area | Baseline differences | Remaining differences |
| ---: | --- | --- | ---: | ---: |
| 42 | 0,0 | Dark forest and lush caves | 195,363 | 19,974 |
| 4 | 0,-112 | Ice spikes and frozen river | 828 | 3 |
| 7 | -23,33 | Dappled forest, plains and coast | 3,423 | 44 |
| 12345 | 0,0 | Ocean, lush caves and deep dark | 92,213 | 28,749 |
| 12345 | 39,-50 | Cherry grove, ice spikes and dappled forest | 26,067 | 24,208 |
| -7698004251479945323 | 0,0 | Ocean, beach and lush caves | 9,252 | 1,480 |
| -7698004251479945323 | -42,6 | Mangrove swamp and lukewarm ocean | 32,614 | 32,383 |
| -7201781277196754223 | 0,0 | Frozen peaks, grove and deep dark | 56,743 | 56,115 |
| -7201781277196754223 | -45,177 | Badlands, desert and dripstone caves | 3,018 | 2,339 |

Both servers reproduced all 28,409,856 block states in the seed 42 and
seed 7 repeats. On seed 42,
the surface height and top block match across servers in 98.7497% of the
73,984 columns. The four saved heightmaps differ in 263 to 909
columns. Biomes match in every cell. Sky light matches at 99.9683% of
positions and block light at 99.9137%. Of 289 chunks, one differs in
block entities, 269 in pending block ticks and 137 in pending fluid ticks.

The three remaining seed 4 differences appear during vanilla's generation
post-processing. Marked water flows into `(52,55,-1782)` and `(76,55,-1747)`
and makes a source at `(77,55,-1746)`. Each position starts as air and gets
a five-tick fluid entry. PatinaMC does not run this immediate fluid update
during generation.

On seed 7, both servers wrote the same logs and canopy at `(-400,64,523)`.
The poplar kept its coarse dirt. Vanilla then drew its litter heights
one block above the lowest trunk write, which changed the random draws
for all subsequent candidates. The fix removes every tree difference
from the sample. Refreshing blocks marked by disks and lava lakes clears
the grass differences. The remaining 44 positions are water absent in
PatinaMC. The vanilla sample has 36 new flowing states and eight new
sources from generation post-processing. Block entities and block light
match throughout this sample. Pending block ticks differ in 122 chunks,
pending fluid ticks in 152, and sky light at 10 positions.

Correcting glow lichen placement also restores the seed 12345 dungeon at
`(-89,-16,-27)`, including vanilla's generated spawner and chest data.
In the same sample, both servers start a sculk patch at `(41,-31,-120)`.
The first 182 writes that change a block agree. PatinaMC then attaches
vein faces at `(37,-29,-122)` across a solid corner that vanilla skips.
Rejecting that corner alone leaves differences in the patch and makes
the sample worse elsewhere. The remaining sculk spread rules are open.

Other differences include moss and clay in lush caves, dripstone in
badlands caves, and canopies in mangrove swamps and cherry groves. The
ordered run completes decoration before lighting. A run that interleaves
lighting is needed to check grass mushrooms near partly lit neighbours.

In the mangrove sample a tree in chunk `(-43,3)` removes unsupported
vines at `(-671,66,59)` and `(-671,65,59)` after placing its roots and
canopy. PatinaMC leaves those vines in place. The following tree in
chunk `(-42,3)` tries to hang a propagule there and the next candidates
diverge. The cherry sample also has trees with the same trunk origin
and differing leaves, including `(634,109,-914)`. These traces locate
the divergences. The full tree shape refresh and the cause of the
remaining cherry leaf differences are open.

The live generation path uses the same multithreaded ticket pipeline.
In three alternating 11 by 11 chunk runs with two workers on Linux,
the median CPU time for seed 4 was 9.93 seconds before and 9.51 seconds
after. Peak RSS went from 17,940 to 18,896 KiB. For seed 42 the median
CPU time was 10.02 and 10.11 seconds, and peak RSS was 19,152 and
19,704 KiB. Median wall time was 10.28 and 7.39 seconds for seed 4,
and 8.26 and 9.34 seconds for seed 42. Other tasks were running on the
host, so wall time varied between runs.
