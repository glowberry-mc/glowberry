# Benchmark kit

`cargo xtask bench` runs one fixed set of black-box scenarios against Glowberry and vanilla Minecraft 26.4, verifies that each trial completed the work, and writes a versioned JSON report alongside a summary table.

## Prerequisites

- Linux x86_64 or aarch64 with `/proc`
- Rust stable (from `rust-toolchain.toml`) and Rust nightly for `tools/azbot`
- Java 25 (`JAVA_HOME` pointing to JDK 25, or `--java PATH`)
- Generated data and Mojang's 26.4 server jar from `cargo xtask datagen` (or `GLOWBERRY_SERVER_JAR`)
- Patched Azalea checkout from `tools/azbot/azalea/fetch.sh`

Running the benchmark accepts Mojang's EULA for its temporary worlds.

## Running the suite

Quick smoke check (one trial per scenario with shorter settle times and fewer explore bots/waypoints, never publishable):

```sh
cargo xtask bench --quick --out results-quick.json
```

Full comparison between Glowberry and vanilla 26.4 (three trials per scenario with alternated server order):

```sh
cargo xtask bench --memory-cap 12G --out results-full.json
```

Glowberry only, for comparing two builds:

```sh
cargo xtask bench --servers glowberry --memory-cap 12G --out baseline.json
cargo xtask bench --servers glowberry --binary target/release/glowberry --memory-cap 12G --out candidate.json
```

Options:

- `--trials N`: trials per scenario (full mode requires at least 3).
- `--scenarios startup,memory,explore`: subset of scenarios to run.
- `--servers glowberry,vanilla`: servers to run.
- `--binary PATH`: test a prebuilt Glowberry binary instead of building the workspace.
- `--vanilla-jar PATH` and `--java PATH`: override the vanilla jar or Java executable.
- `--vanilla-heap MIB`: pass `-Xmx<MIB>m` to vanilla. Omitted uses JVM defaults.
- `--memory-cap SIZE`: run every server inside a `systemd-run --user --scope` cgroup with `MemoryMax=SIZE` and `MemorySwapMax=0`.
- `--cpu-quota PCT` and `--nice N`: apply identical OS scheduling limits to every server.
- `--work-dir DIR`: parent directory for temporary worlds (removed on completion, failure and Ctrl+C).
- `--out FILE`: write results JSON atomically only after the whole run completes.

`cargo xtask bench` builds Glowberry and `azbot`, bakes Glowberry's content images and pre-extracts vanilla's bundled libraries before timed trials. In full mode, if preparation raised host load above the busy limit, the runner waits up to 90 seconds for load to settle before starting measurements. Inherited `GLOWBERRY_*`, `RUST_LOG` and JVM-altering variables (`JAVA_TOOL_OPTIONS`, `JDK_JAVA_OPTIONS`, `_JAVA_OPTIONS`, `JAVA_OPTS`, `CLASSPATH`, and similar) are stripped before launching each server.

## Scenarios and metrics (scenario version 3)

Every scenario binds each server to a free loopback port in a fresh temporary directory with identical world settings: offline mode, whitelist off, creative peaceful bots with flight allowed, view distance 10, simulation distance 10 and max players 32. Server order alternates on every trial.

1. **`startup` (`startup_cold`, `startup_warm`).** Normal overworld, seed 42, structures enabled. Both servers skip one-time asset unpacking (Glowberry uses pre-baked content images; vanilla symlinks pre-extracted `versions/` and `libraries/`). A small wrapper inside the cgroup emits a start marker right before `exec` so `systemd-run` setup is excluded from timing for both servers. Both `startup_play_ms` (time to Play `Login`) and `startup_first_chunk_ms` (time to first chunk) are timestamped event-driven from that same start point; the client retries TCP connects every 2 ms. Validity requires `PlayerPosition` and at least one chunk. Cold stops cleanly (`stop`) and checks `world/level.dat` before warm restarts on the saved world.
2. **`memory` (`memory_0`, `memory_1`, `memory_5`, `memory_20`).** Flat plains world (bedrock, two dirt, grass block), seed 1, structures off. Bots join on a 4-column grid spaced 192 blocks apart at y 320, load their views, stay quiet for 5 seconds and remain connected through a 20-second settling window (`2 s` / `3 s` in `--quick`). Reports `settled_memory_kib` and `peak_memory_kib` (displayed in MiB). Idle verifies reachability with a status ping after the settled reading.
3. **`explore`.** Normal overworld, seed 42, structures enabled. Four bots (`2` in `--quick`) start 1,024 blocks from the origin along disjoint cardinal rays, load their starting views, then fly 12 waypoints spaced 4 chunks apart (`4` waypoints in `--quick`) at 4 blocks/tick (9.6 s fixed movement pacing in full mode, 3.2 s in `--quick`). Each bot waits at every waypoint gate for the identical 9 by 9 chunk core around that waypoint before moving on, so neither server can skip intermediate chunks. This measures fixed-path corridor completion rather than maximum generation throughput.
   - Headline metrics: `elapsed_ms` (bot-timed wall duration from start until the last bot clears its final waypoint gate, excluding server-side position confirmation), `settled_memory_kib` (sampled as soon as gates finish while bots are still connected), `peak_memory_kib`, and `/tick query` (`tick_mspt_mean`, `tick_mspt_p95`, `tick_mspt_p99`).
   - Informational metrics (no ratio headline, not a regression gate): `corridor_wait_ms` (maximum across all bots of each bot's direct monotonic time spent blocked inside waypoint gates, excluding movement pacing and final confirmation; kept informational because on fast servers wait sits at 0 to a few server ticks, so tick-boundary jitter creates large relative swings between identical builds), `corridor_chunks_required`, `unique_new_chunks` (includes optional outer-ring chunks, which differ between square and cylindrical views), and `cpu_time_ms` (from cgroup `cpu.stat` when a scope is active, otherwise `/proc` tree ticks).
   - Validity checks: all bots stay connected, zero server position corrections (`rubber_bands == 0`), 100% of required corridor chunks received, and each bot's final position confirmed by the server via `/data get entity @s Pos`.

### Memory measure and process cleanup

Both servers use **process-tree RSS** (`process_tree_rss_kib`): the sum of `/proc/<pid>/status` `VmRSS` across all live processes in the server's cgroup (when `--memory-cap` or `--cpu-quota` is active) or process tree, sampled every 100 ms. Peak memory is `max(sampled_sum, root_VmHWM)`.

We use `VmRSS` rather than cgroup `memory.current` so volatile OS file cache from region files does not distort server footprint. Note that summing `VmRSS` across multiple processes counts shared pages once per process when a server spawns child processes. Cleanup uses kernel atomic `cgroup.kill` when a dedicated scope is active and process-group kill (`setsid`) otherwise, so orphaned descendants are removed on failure or Ctrl+C.

### Publishability and headlines

A report sets `publishable: true` only when all of the following hold: not `--quick`, clean git tree, no busy-host warning (1-minute load must be at or below `clamp(0.10 * logical_cores, 0.75, 2.0)`), at least 3 trials per scenario, and 100% valid trials across every scenario.

Ratio headlines (such as `2.5x lower`) require at least 3 valid trials on both sides, non-overlapping min..max ranges, a non-informational metric, and medians above the metric's near-zero floor.

## Comparing two runs

```sh
cargo xtask bench compare baseline.json candidate.json --threshold 10
```

`compare` refuses files with differing `schema_version`, `scenario_version`, `quick` mode, workload settings or machine hardware unless `--allow-mismatch` is passed. Missing scenarios or metrics are reported explicitly rather than silently dropped.

Exit codes:

- `0`: clean pass (no regressions, no missing candidate entries, no inconclusive shifts).
- `1`: error, incompatibility, missing candidate scenario/metric, candidate has a higher invalid-trial failure rate than baseline, or a metric worsened past `--threshold` with disjoint trial ranges (`REGRESSION`).
- `2`: no confirmed regression, but at least one metric worsened past `--threshold` while trial ranges still overlapped (`INCONCLUSIVE`). Rerun both builds with more `--trials` (for example `--trials 5`).

## What this benchmark does not show

- **Default thread pools.** Under identical host CPU limits (`--cpu-quota`, `--nice`), Glowberry caps worldgen workers at 2 to 4 by default while vanilla scales background threads with host cores.
- **Gameplay breadth.** Busy survival worlds (mobs, AI, redstone, farms, combat) and dedicated save/load throughput are not covered yet.
- **Long-term memory drift.** A 20-second settle catches per-view footprints and idle worker release, not multi-hour leaks or long-horizon GC behaviour.
- **Machine privacy.** Reports omit hostname, username, filesystem paths and IP addresses.
