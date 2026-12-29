# RAM benchmark

Use `CARGO_BUILD_JOBS=2 cargo xtask ram` on Linux with Java 25 and the
jar from `cargo xtask datagen`. For bots, install nightly Rust and run
`tools/azbot/azalea/fetch.sh` first. Set `GLOWBERRY_SERVER_JAR` to reuse
another checkout's jar. The vanilla comparison accepts Mojang's EULA for
its temporary servers. Leave loopback ports 25731 and 25732 free.

## Choosing a workload

The [runner](../../xtask/src/ram.rs) bakes content before measuring.
By default it reports medians over three fresh worlds each with zero, one
and five bots. Keep the zero case for a baseline. The usage string in the
runner lists the options. Use at least three trials for measurements.
Smoke mode runs once and skips the heap search.

Both sides use offline creative players on Peaceful, both distances at ten
and no structures. Flat worlds have matching plains layers. Normal worlds
default to seed 1. To isolate the cost of structures, enable them in a
Glowberry-only run. The empty world waits two minutes before pausing so
the first minute's status line can supply the idle chunk count.

Bots start at y 320, twelve chunks apart. The fall gives terrain time to
load. Sampling waits for each inner 13 by 13 square, four edge chunks and
ten seconds without a new chunk. A death, disconnect or wrong final
Glowberry player count invalidates the trial. A lost connection stops the
heap search because it gives no evidence about the heap cap. Exit or
interrupt the runner normally so it can stop its children and remove the
worlds.

## Reading the numbers

Peak resident memory includes startup and generation. Divide the increase
in RSS over idle by the increase in loaded chunks. Repeat that calculation
using both settled readings, taken 45 seconds later. Mixing the two baselines
charges idle worker scratch to the chunks. See the [memory layout](../memory.md)
for what survives.

Report both JVM defaults and the smallest heap that repeatedly completes
the workload. The search changes only the heap cap in steps of 32 MiB and
can take several minutes. Other jobs can affect both timing and RSS.

For the paired Fabric case build the [guest tools](../fabric-host.md).
Give the fabric option the installer directory containing
`fabric-server-launch.jar`, `libraries/` and only the Fabric API umbrella
in `mods/`, then the directory of shared mod jars. This case takes a settled
reading on Java too, tracks the peak until then and reports means and ranges
on standard error for confirmed trials.
