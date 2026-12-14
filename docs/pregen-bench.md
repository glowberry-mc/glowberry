# Pregeneration benchmarks

Run `cargo xtask datagen` once to build from source. The benchmark accepts
Mojang's EULA for its temporary worlds. It runs `glowberry bake` in a
separate process before the trials so the process peak RSS excludes baking.
Each trial uses a fresh normal overworld with structures enabled.
For a single trial in another dimension use the server binary directly,
for example `glowberry pregen-bench --dimension minecraft:the_end --threads 2 --seed 42 --warmup-blocks 64 --centre-x 1600 --centre-z -1600 --radius-blocks 192 --json`.
Use `minecraft:the_nether` for the Nether. These offline trials use fresh
worlds and verify the selected dimension's saved chunks. They do not
change the server's End setting.

```sh
cargo xtask pregen-bench --preset far --json-out results.json
```

The `far` preset uses seed `114862964781274189`, a 512 block radius at
the origin to warm up, then a 1,024 block radius centred on block
(1000000, 1000000). The squares are 64 by 64 and 128 by 128 chunks.
It reports the median of three trials with 28 worldgen workers.
Without a preset the same workload runs at 1, 2, 4 and 8 workers.
Explicit options override either set of defaults.

Warm-up ends after flushing both the full chunks and their dirty neighbours.
The clock then runs through the timed square's flush and world shutdown.
It includes terrain, structures, features, shape updates, lighting,
population, serialisation, compression and region writes. Only the 16,384
requested full chunks count towards the rate. The work includes their
neighbours. The server then trims the heap and reads back both squares.
Missing, misplaced or unfinished chunks fail the run. If no chunk arrives
for five minutes while the benchmark is waiting for one, it stops and
leaves the temporary world in place.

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
data when available. If Cargo's default `data/generated` lacks
`version.json`, the prebuilt binary uses its pinned jar and cache.
A different `GLOWBERRY_DATA_DIR` must contain `version.json` or the
command fails before baking.

The commit in the results comes from the binary at build time. It
identifies the base revision of a dirty tree.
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

Only the measured benchmark and its warm-up prioritise earlier rows. They
request up to eight rows at a time, including one completed row kept for
lighting until its southern neighbour finishes. Later rows can finish
first. A gap holds back the window. A two-chunk margin for generation
sits outside that limit. The benchmark pauses unloads when outstanding
full chunks reach the 8 MiB save budget, so a slow disk can delay the
benchmark without adding waits to player ticks. Ordinary pregeneration
and player views keep their existing scheduling.

Game time stays fixed while each square loads, so extra batches of
arrivals cannot shorten saved block or fluid tick delays.
Neighbouring decorations can finish in either order. Their
writes can overlap, changing blocks, light, heights, block entities,
animal placement and scheduled ticks. Even two runs at the same worker
count can differ.

Each fingerprint option checks two worlds. Only the first contributes to
the reported time, CPU, stage counters, queue peaks, bytes and RSS.

1. **Measured world (`saved`).** After shutdown and the settled memory
   reading, check the actual block and entity regions for both squares.
   Compare the decoded biomes and sorted structure reference arrays. The
   other eight digests can vary with scheduling and are excluded from this
   comparison. Starts are among them: decoration settles some starts, such
   as an ocean ruin's height or a desert pyramid's roll, from whichever
   touching chunk decorates first.
2. **Fresh verification world (`ordered`).** Generate both squares again
   with the same seed and worker count, then read back both sets of
   regions. Compare all ten digests. Alongside the two above, these
   cover complete structure starts including room flags, block states,
   block entity NBT, the four heightmaps, both light layers and their
   presence, entities, block ticks and fluid ticks. Tick order, priority
   and relative delay all count.

Both checks require every requested chunk to be full, at the expected
coordinates, with complete sections, `isLightOn` set and no leftover
`noise_biomes` or protochunk entities. Both read the full sample including
its edges, excluding only the partial dependency margin. The two shared
digests must also agree between worlds. `verification_error` identifies
which pass failed. A change confined to order-dependent output on the
live path can escape detection if the ordered path is unaffected.

Only verification uses a fixed order. It requests up to eight columns at
a time within each strip, bounding the reorder buffer at 64 chunks. All
batches share one world and the last row stays loaded across strips.
Within a batch the IO thread sees all requests before dispatching
decoration. Where three by three areas overlap, the smaller pair of
non-negative remainders `(z mod 3, x mod 3)` goes first. Equal pairs
have disjoint areas. Promotion follows row order within the batch and
the level clock stays fixed so waiting cannot age a scheduled tick.

Readers fold tile digests in coordinate order. Save timestamps, palette
numbering and padding, section and heightmap order, compound key order,
block entity order and reference array order do not affect the result.
Each chunk's entities form a sorted multiset of complete NBT records,
including passenger trees in riding order, equipment, loot and memories.
Fresh UUIDs are excluded recursively. On pigs, cows, sheep and chickens
populated during generation (not persistent, unlike template animals),
the UUID also seeds `Age`, `sound_variant`, sheep `Color`,
chicken `EggLayTime` and the amount of the random follow range bonus.
Only those traits are excluded. The attribute base, modifier identity
and operation still count, as do the traits of structure mobs and template animals.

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
from a sustained backlog. Two more peaks describe the window's memory use.
`partial_chunks` counts positions held by the generation pipeline at its
sweep checks, including chunks on loan to workers. `pending_unload_bytes`
counts the estimated heap of full chunks submitted for saving until the
write completes. The last submitted chunk can take it over the budget.
Partial writes and encoded data sit outside that number.

| Wait | Queue peak | What is waiting |
| :--- | :--- | :--- |
| `queue_wait_ms` | `worldgen_jobs` | Terrain and decoration jobs awaiting a worker |
| `result_wait_ms` | `worldgen_results` | Completed jobs awaiting the IO thread |
| `promotion_wait_ms` | `promotion` | Finished chunks in the IO to game channel |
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
threads. Omit the fingerprint to keep the second world and hashing out of the profile.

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
