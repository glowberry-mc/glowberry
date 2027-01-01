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

Both sides use offline creative players on Peaceful with view and simulation
distances of ten. Structures are off by default. Pass `--structures` to
enable them on both servers or on Glowberry alone with `--glowberry-only`.
Fabric runs keep structures off. Flat worlds have matching plains layers.
Normal worlds default to seed 1. The empty world waits two minutes before
pausing so the first minute's status line can supply the idle chunk count.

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
using both settled readings, taken at least 45 seconds later. Mixing the two baselines
charges idle worker scratch to the chunks. See the [memory layout](../memory.md)
for what survives.

Report both JVM defaults and the smallest heap that repeatedly completes
the workload. The search changes only the heap cap in steps of 32 MiB.
The full normal world comparison took about 70 minutes including the heap
search. Other jobs can affect both timing and RSS.

For the paired Fabric case build the [guest tools](../fabric-host.md).
Give the fabric option the installer directory containing
`fabric-server-launch.jar`, `libraries/` and only the Fabric API umbrella
in `mods/`, then the directory of shared mod jars.

## The 26.4 comparison

The [published figures](../fabric-host.md#server-memory-on-264) use the
means and ranges printed on standard error. The table on standard output
shows medians. Both servers get at least 45 seconds to settle after the
first reading.

The JVM chooses defaults based on available RAM and CPU cores. On the
benchmark machine, OpenJDK 25 chose a 224 MiB initial heap and a 3.5 GiB
maximum inside the scope below. Outside it, the same JVM chose 436 MiB
and 6.8 GiB. Check `InitialHeapSize` and `MaxHeapSize` with
`java -XX:+PrintFlagsFinal -version` under the same limits as the server.

We limited the whole run to 14 GiB of memory, no swap and a CPU quota
equivalent to 12 cores.

```sh
systemd-run --user --scope --quiet --collect -p MemoryMax=14G -p MemorySwapMax=0 -p CPUQuota=1200% \
  cargo xtask ram --level normal --seed 42 --structures --bots 0,1,5 --runs 5
systemd-run --user --scope --quiet --collect -p MemoryMax=14G -p MemorySwapMax=0 -p CPUQuota=1200% \
  cargo xtask ram --level flat --seed 1 --bots 0,1,5 --runs 5
```

## Startup benchmark

Use `cargo xtask startup [--runs N]` on Unix to compare Glowberry and
vanilla 26.4 startup latency on a normal overworld (seed 42, structures on,
view distance 10). It needs Java 25 (`JAVA_HOME` or `PATH`), the generated
data (`cargo xtask datagen` or `GLOWBERRY_DATA_DIR`, required even when
`GLOWBERRY_SERVER_JAR` overrides the jar path), and
`tools/azbot/azalea/fetch.sh`. Running it accepts Mojang's EULA for its
temporary worlds.

It bakes Glowberry content and unpacks vanilla libraries beforehand, then
runs three alternating pairs by default: a fresh world (`new`) stopped cleanly
and restarted (`existing`). The clock starts right before server `exec` and
measures time to Play Login and the first chunk. Failed runs are listed and
excluded from medians. Full view runs from Play Login until the client holds all 473 expected chunks at distance 10.

To compare two Glowberry builds against each other, pass two compiled
binaries: `cargo xtask startup --compare BASE CANDIDATE [--runs N]`. This
skips Java and vanilla, bakes each binary into its own cache, runs six
alternating pairs by default, and reports each median, the median change
between pairs, and how far pairs typically sit from it (median absolute
deviation, or MAD). It only says faster or slower when at least five sixths of
the pairs agree and the median change is at least 2% and more than twice the
MAD. Use a quiet machine and keep the default of six runs or more: on a noisy
one, chance alone can look like a change.

## Explore benchmark

Use `cargo xtask explore [--runs N] [--compare BASE CANDIDATE]` on Unix to
measure chunk streaming across new normal overworld terrain (seed 42,
structures on, view distance 16) at two diagonal flight speeds: `elytra` (about
34 blocks/s, normal elytra speed) and `stress` (about 141 blocks/s, a stress
test). It shares the startup benchmark's server setup, alternating order,
`--compare` binary mode and paired MAD verdicts.

All three metrics (`chunk mean`, `chunk p50`, `chunk p95`) are observed
directly by the client across every chunk in the destination view circle, with
no flight-time floor: each chunk is timed from the move packet that first
brought it into view distance until `LevelChunkWithLight` arrives. Chunks that
arrive early count as 0 ms and their typical share is reported. Watch the
`elytra` mean and the `stress` p95: `elytra` p50 can sit at 0 ms once most
chunks arrive early, and that is fine. Server end-position confirmation runs
after timers stop. A 20% generation slowdown is the smallest we have shown it
can catch, not a guarantee for every change.
