# Pregeneration benchmarks

Run `cargo xtask datagen` once to build from source. The benchmark accepts
Mojang's EULA for its temporary worlds. It runs `glowberry bake` in a
separate process before the trials so the process peak RSS excludes baking.
Each trial uses a fresh normal overworld with structures enabled.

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

`--binary` skips the server build. Both baking and timing use generated
data when available. If the data directory is missing or lacks
`version.json`, the prebuilt binary uses its pinned jar and cache instead.
The commit in the results comes from the binary at build time. It identifies the base revision of a dirty tree.
A build without revision information reports null. Use clean builds when
recording a reference. Recording creates a new file and refuses to replace
an existing one. The first trial records it and any remaining trials
check it. To compare worker counts on a smaller sample, use a separate
reference.

```sh
cargo xtask pregen-bench --threads 1,4,28 --runs 1 --warmup-blocks 128 --radius-blocks 256 --record-reference target/small.json
```

### What the fingerprint checks

`--fingerprint` reports SHA-256 digests without a reference. Recording
also saves the commit, seed, warm-up radius, timed centre and radius, and
structure setting. A check rejects a different workload before generating
chunks. A single reference covers every worker count.

Normally two decorations can run in either order if both are ready.
Overlapping writes can then change blocks and everything derived from
them. For all pregeneration benchmark runs, including ones without a
fingerprint, the IO thread sees a whole eight-row strip before dispatching
decoration. Among centres whose three by three areas overlap, the smaller
pair of non-negative remainders `(z mod 3, x mod 3)` goes first. Centres
with the same pair have disjoint areas. Independent jobs can still run
in parallel. The game thread installs chunks in row order in its usual
lighting batches, retaining the last row for the next strip. The simulation
clock stays fixed so waiting for workers cannot age a tick. These choices
affect benchmark throughput and memory. Normal server scheduling is unchanged.

After shutdown and the settled memory reading, readers split both squares
into tiles for parallel IO. They read the actual block and entity region
files from the timed run, including the warm-up. They fold the tile
digests in coordinate order. No generation runs during verification.
The check rejects a difference in **any** saved digest.

* Every requested chunk must be full, at its expected coordinates, with
  complete sections, `isLightOn` set and no leftover `noise_biomes` or
  protochunk entities. The partial dependency margin is outside the sample.
* The digests include decoded block states and biomes, the four heightmaps,
  all block entity NBT, sky and block light layers and their presence,
  complete structure starts including room flags, and structure references.
  Block and fluid tick lists include order, priority and relative delay.
* Save timestamps, palette numbering and padding, section and heightmap
  order, compound key order, block entity order and the order of each
  structure's reference array carry no world content. They are ignored or
  sorted. No boundary chunks or differing blocks are masked.
* Entity regions contribute a sorted multiset of entity ids and exact
  positions per chunk. Each run generates fresh UUIDs and derives individual
  traits from them, so this checks population and transfer, excluding
  per-entity attributes. Missing or extra entities change the digest.

Use the vanilla probes and [worlddiff](worlddiff.md) to check parity with
vanilla. The benchmark checks for changes against the recorded build.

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
and sweeping the generation pipeline. `disk_reads_ms` separately counts
region reads including misses, decompression and decoding for evicted
partials, requested chunks, room progress and entities. Copies served from
the write queue during a pipeline sweep stay in coordination.
`main_wait_ms` counts waits for chunk replies and `flush_wait_ms` the
final wait for writes. `worker_idle_ms` includes the condition-variable
wait and acquiring and releasing its mutex.

`lock_wait_ms` estimates contention on the worldgen job queue. Only
dispatches that fail to acquire the mutex immediately count. The interval
ends just after releasing the lock, so it includes the queue operation.
Job queue residence runs from submission through removal, including mutex
waits. Other locks, such as structure caches, need a separate profile.
Stage timers include each touching structure start per decoration step,
building and encoding each saved chunk and encoding each entity chunk.
Some work, including population, remains unattributed.

## Profiling on Linux

Use a separate run for profiling. A release build includes line tables.
Run the binary directly so the recording covers one process and its
threads. Omit the fingerprint to keep hashing out of the profile.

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
