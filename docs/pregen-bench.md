# Pregeneration benchmarks

Run `cargo xtask datagen` once. The benchmark accepts Mojang's EULA for
its temporary worlds. Each trial uses a fresh normal overworld with
structures enabled.

```sh
cargo xtask pregen-bench --preset far --json-out results.json
```

The `far` preset uses seed `114862964781274189`, a 512 block radius at
the origin to warm up, then a 1,024 block radius centred on block
(1000000, 1000000). The squares are 64 by 64 and 128 by 128 chunks.
It reports the median of three trials with 28 worldgen workers.
Without a preset the same workload runs at 1, 2, 4 and 8 workers.
Explicit options override either set of defaults.

The clock starts after warm-up and runs through the timed square's
save flush. It includes terrain, structures, features, shape updates,
lighting, population, serialisation, compression and region writes.
Only the 16,384 requested full chunks count towards the rate. The work
includes their neighbours. The server then shuts down, trims the heap
and reads back both squares. Missing, misplaced or unfinished chunks
fail the run.

Set `TMPDIR` to choose the filesystem for the temporary worlds. Keep
that filesystem, worker count, build settings and machine load the same
between measurements. A memory-backed temporary directory measures the
cost of the write and sync calls without waiting for physical storage.

## Comparing revisions

```sh
cargo build --release -p glowberry-server
cp target/release/glowberry target/baseline
cargo xtask pregen-bench --preset far --binary target/baseline --runs 1 --record-reference target/far.json
# Build the candidate in the usual way or omit the binary option to build it here.
cargo xtask pregen-bench --preset far --check-reference target/far.json --json-out target/candidate.json
```

`--binary` skips the server build. The commit in the results comes from
the binary at build time. It identifies the base revision of a dirty tree.
A build without revision information reports null. Use clean builds when
recording a reference. Recording creates a new file and refuses to replace
an existing one. The first trial records it and any remaining trials
check it. To compare worker counts on a smaller sample, use a separate
reference.

```sh
cargo xtask pregen-bench --threads 1,4,28 --runs 1 --warmup-blocks 128 --radius-blocks 256 --record-reference target/small.json
```

### What the fingerprint checks

`--fingerprint` reports both sets of SHA-256 digests without a reference.
All fingerprint work follows timing and the settled memory reading.

* `saved` covers every requested full chunk read from the two squares.
  It includes decoded block states and biomes, block entity NBT, the four
  heightmaps and saved light layers. Section order, palette numbering,
  block entity order, compound key order and chunk timestamps do not
  affect the result. Partial chunks in the dependency margin are excluded.
* Overlapping decoration jobs can run in either order. Shape updates can
  also see different neighbours. The saved biomes must agree exactly.
  The other saved digests help investigate differences, but a different
  order alone can change them.
* `ordered` covers the same coordinates using the
  [fixed decoration order path](worlddiff.md#exact-decoration-order).
  Independent tiles of up to 16 by 16 chunks each have a one-chunk
  decoration margin and another chunk of terrain. Each tile decorates
  and promotes in row order, encodes and decodes chunk NBT in memory,
  and contributes its digests in coordinate order. Tiles can run in
  parallel. This bounds memory and makes their results independent of
  the worker count.

A check fails if any ordered digest changes or the saved biomes disagree
with the replay. This catches changes to generation and chunk encoding.
It cannot rule out a fault confined to concurrent decoration or promotion
that only affects order-sensitive fields. Use the vanilla probes and
[worlddiff](worlddiff.md) for parity work.

## Reading a run

The JSON contains one result per worker count, each with the individual
`runs` and a `summary` of median, minimum and maximum for each metric.
`timed_cpu_ms` counts CPU time across all threads. Peak RSS includes startup
and warm-up. Settled RSS follows shutdown. On Linux `bytes_written` is the
change in the process's `wchar` counter during timing, including rewrites.
Directory growth measures file sizes from the end of warm-up through
shutdown. Unavailable CPU or write counters are null.

Stage times are elapsed milliseconds summed across threads. Parallel
work overlaps. Queue residence is summed over entries and overlaps the
work itself. Dividing a queue's wait by elapsed milliseconds gives its
mean depth. Compare that with `queue_peaks` to distinguish short bursts
from a sustained backlog.

| Wait | Queue peak | What is waiting |
| :--- | :--- | :--- |
| `queue_wait_ms` | `worldgen_jobs` | Terrain and decoration jobs awaiting a worker |
| `result_wait_ms` | `worldgen_results` | Completed jobs awaiting the IO thread |
| `promotion_wait_ms` | `promotion` | Finished chunks awaiting the game thread |
| `save_wait_ms` | `save_requests` | Saves awaiting the IO thread |
| `write_wait_ms` | `pending_writes` | Chunk writes queued on the IO thread |

For example, if pending writes grow and compression approaches elapsed
time, look at the IO thread's compression work. If promotion backs up,
inspect lighting and the game thread. `coordination_ms` covers advancing
and sweeping the generation pipeline. `main_wait_ms` counts sleeps awaiting
chunks and `flush_wait_ms` counts the final wait for writes.
`worker_idle_ms` counts time on the job condition variable.
`lock_wait_ms` covers acquisition of the worldgen queue mutex. It excludes
other locks, including structure caches. Stage timers run at job and batch
boundaries and leave some work, such as population, unattributed.

## Profiling on Linux

Use a separate run for profiling. A release build includes line tables.
Run the binary directly so the recording covers one process and its
threads. Omit the fingerprint to keep the second generation pass out of
the profile.

```sh
export GLOWBERRY_EULA=true GLOWBERRY_DATA_DIR="$PWD/data/generated"
target/release/glowberry bake
perf record -F 99 -g --call-graph dwarf -o target/cpu.data -- target/release/glowberry pregen-bench --threads 28
perf report -i target/cpu.data --sort comm,symbol
```

Where kernel tracing is available, collect call stacks at futex system
calls to locate contended user-space locks. This also includes wakeups
and deliberate sleeps. Compare call sites with the idle and queue figures.

```sh
perf record -e syscalls:sys_enter_futex -g --call-graph dwarf -o target/futex.data -- target/release/glowberry pregen-bench --threads 28
perf report -i target/futex.data --sort comm,symbol
```
