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
default to seed 1. The runner writes `generate-structures=false` for Java
and rejects `--structures` unless you pass `--glowberry-only`.
The empty world waits two minutes before pausing so the first minute's
status line can supply the idle chunk count.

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

## The 26.4 comparison

The [published figures](../fabric-host.md#server-memory-on-264) use these workloads.

```sh
cargo xtask ram --level normal --seed 42 --bots 0,1,5 --runs 5
cargo xtask ram --level normal --seed 42 --bots 0,1,5 --runs 5 --glowberry-only --structures
cargo xtask ram --level flat --seed 1 --bots 0,1,5 --runs 5
```

The standard command prints medians. Outside the Fabric comparison, Java
stops at the first RSS reading. For the published means and ranges we
instrumented a copy of [the runner](../../xtask/src/ram.rs). To repeat
the sampling, make these changes in a disposable checkout before running
the commands above.

1. In `Benchmark::trial`, bypass the early return under
   `java && self.fabric.is_none()` for default heaps and confirmed runs.
   Keep it for the binary search probes. Set a flag when the confirmation
   loop begins and clear it when the loop finishes. This uses the existing Fabric
   wait of 45 seconds on Java as well as Glowberry.
2. In `Benchmark::summary`, use the existing range output for all servers
   by changing its guard to `if !self.smoke`. Use those means and ranges
   from standard error. Exclude heap probes. We skipped the flat heap search.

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
excluded from medians.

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
