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
uses a peaceful normal world with structures disabled and ticks frozen while
generating. Vanilla still runs generation post-processing, so naturally
generated bubble columns appear in the saved sample while ticks are frozen.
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
