# Embedding Glowberry

For a circuit or a bounded build, [glowberry-block-updates](../crates/glowberry-block-updates/README.md)
provides `Sim`. The server and simulator share neighbour updates, scheduled ticks,
block events and moving pistons. Only the server needs players and runtime content.
Call `step()` once per game tick and drain the ordered changes and events.
The crate builds for bare Wasm and leaves the bindings to the host.

## Embedding the full server

Depend on `glowberry-server` with `default-features = false` and
`features = ["embedded"]`. The library runs on native targets,
`wasm32-wasip1` and `wasm32-unknown-unknown`. The host owns the event loop.
The server uses no sockets, filesystem, background threads, plugins or
Fabric guests. Construct and drive `Embedded` on one thread. It is `!Send`
so the clock can use thread-local state.

Use bare Wasm for a module with no host imports. On WASI, Rust's standard
library needs `random_get` to seed its hash maps and can import
`clock_time_get` for its channels. No preopened directories are needed.

Ask the player to accept the Minecraft EULA before fetching content.
Supply the files under `data/` and `assets/minecraft/lang/en_us.json` as
pairs of resource path and bytes, keeping the full paths. The language file
provides names for entity selectors. Alternatively, pass a `JarSource` over
a cursor on the verified inner server jar. Call `Content::open` once per
process or Wasm instance. You can then drop the source and reuse the
content for other worlds.

```rust
use glowberry_server::embedded::{Content, Embedded, LevelType, MemorySource, RuleValue, Settings};

let content = Content::open(&MemorySource::new(resources))?;
let mut settings = Settings::new(42, entropy_seed, clock);
settings.level_type = LevelType::Flat;
settings.view_distance = 4;
settings.game_rules.push(("spawn_mobs".into(), RuleValue::Bool(false)));
let mut server = Embedded::open(content, settings)?;
let player = server.join("Builder", true)?;
server.command(player, "/time set 25000")?;
server.tick();
for body in server.drain(player)? {
    client.receive(body);
}
```

For `LevelType::Flat`, set `settings.generator_settings` to the same JSON
object as `generator-settings` in `server.properties`. An empty string
selects classic flat. Set `settings.bonus_chest = true` to place supplies
at the first spawn in a new non-debug world. Restoring a world keeps both
saved choices, even if the spawn chunk has yet to generate.

`Settings::max_world_size` limits each horizontal axis in every dimension,
including on restore. It uses the same range and default as
[`max-world-size`](running.md).

The first seed controls terrain. Supply a fresh `u64` entropy seed on each
start for gameplay randomness and UUIDs. The clock is a non-decreasing
`Fn() -> Duration` since the Unix epoch. Call `tick()` 20 times a second, or
every `tick_interval()` to follow `/tick rate` and `/tick sprint`.
Each call handles queued events and runs one full tick across the open
dimensions. A return value of `false` means `/stop` requested shutdown.
By default, generation and lighting run inline and can take longer than a tick.

`join` uses an offline name. Each successful login sets operator access
from the boolean you pass, including revoking it on a later login. Operators
bypass the whitelist. Bans and `max_players` apply to everyone. The default
limit is 20 players and `spawn_protection` defaults to 16 blocks. Only give
the server trusted names. `command` queues an ordinary play command.
Permissions and `/help` come from the server's command tree. Feed client
replies back through `server.packet(player, &body)?`. Both directions use
play packet bodies starting with the packet id, without framing,
compression or encryption.
Drain regularly and acknowledge teleports, chunk batches and keep-alives
as a client would. Use `leave(player)` to disconnect.

Keep ticking after `join` because login can take several ticks and calling
`finish` before it completes discards commands queued during login.

Call `server.snapshot()?` between ticks for a checkpoint without disconnecting
players. It saves the current state of all open dimensions, leaving queued
packets for the next tick. Budget time and memory for a synchronous flush
and a separate copy of the saved files. Generation
still in progress can resume from the partial chunks in the checkpoint.

Call `server.finish()?` to shut down and take the files, including partial
terrain still held by the generator. Both methods return `WorldFiles`, which
maps relative paths to bytes and uses `/` on every platform. It includes
Anvil regions, entities, player files and level data. Pass the trusted map back to
`Embedded::restore(content, settings, files)`. The saved generator,
difficulty and game rules take precedence. Operator and ban lists last
only for the session. Dropping the server discards the world.

## Dispatching world generation

Set `settings.external_worldgen = true` before opening or restoring the
server to dispatch terrain, decoration and interior lighting yourself.
The default still runs inline. Open the same content once in each Wasm
instance, then create one `WorldgenWorker` per worker. A worker needs
neither a world nor a clock.

```rust
// On the host, after a tick and whenever a worker replies.
while let Some(reply) = workers.try_receive() {
    server.complete_worldgen_job(&reply)?;
}
while workers.has_capacity() {
    let Some(job) = server.take_worldgen_job() else { break };
    workers.send(job);
}

// In each worker, reuse the generator and scratch across messages.
let mut worker = WorldgenWorker::new(content);
while let Some(job) = host.receive() {
    host.send(worker.run(job));
}
```

The queues belong to the host. Use `WorldgenJob::into_bytes` and
`WorldgenJob::from_bytes` across the worker boundary, and the corresponding
`WorldgenReply` methods on the way back. In a browser, copy only the message
range out of Wasm memory and transfer its own `ArrayBuffer` with
`postMessage`. These messages are trusted and private to one build. Keep
them away from clients and persistent storage. Give every server a fresh
random entropy seed, including on restore. The server mixes in per-instance
entropy and the start clock where available, but bare Wasm instances with a
deterministic clock still rely on a distinct seed to separate each other's
replies.

Keep one job per worker. To recover from a worker crash, retain the job
until its reply is accepted. Send a clone or copy from `job.as_ref()` and
resend the same input to a replacement worker if necessary. The job already
contains its random input. Only the first valid reply counts. Both directions
check the length and checksum, including the server and loan ids. If
`from_bytes` fails, resend the retained job. Mismatched and duplicate
replies fail completion. These errors leave outstanding loans intact. The scheduler keeps no backup of the
lent sections, so losing both the job and its reply prevents a save.

Stop dispatching and drain replies until `server.worldgen_in_flight()`
is false before calling `snapshot` or `finish`. Queued jobs can stay queued.
With outstanding jobs, `snapshot` leaves the server running and `finish`
returns `Err(FinishError::Outstanding(server))`. Return the replies to that
server and retry. A `FinishError::Save` reports an error after shutdown.

The scheduler checks the current dimension first, then the other open
dimensions. Within each it uses the native distance, stage and submission
priorities.
A decoration job takes exclusive ownership of the centre and up to eight
neighbours. The host keeps their noise biomes and saved metadata while
the worker has their packed sections. A light job reads just the blocks
and returns provisional light. The game thread handles shape updates,
lighting across shared faces and population when it installs the chunk.
A mineshaft that needs a spawner check outside the loan returns its
original inputs for a synchronous rerun inside `complete_worldgen_job`.
Map searches and saved early starts can also stall the host inside
`take_worldgen_job`. Simple flat chunks without villages run locally.

Workers may finish in any order. As with native generation, timing can
change the order of overlapping decorations. See
[exact decoration order](worlddiff.md#exact-decoration-order) for parity
checks. Drop an idle worker to reclaim its generator cache and scratch.

To time the byte transfers and generation on native threads, run
`cargo test --release -p glowberry-server --no-default-features --features embedded --lib worldgen_host_benchmark -- --ignored --nocapture`.
This uses the same seed 42 square as the default worldgen benchmark,
225 finished chunks plus their dependencies.

On x86-64 the inline driver adds one pointer per dimension. External
generation allocates a 48 byte loan list and 10 bytes of generator settings
per staged dimension, plus the flat settings for a village world. Each
reserved list entry takes 48 bytes, including its job id. The list grows
with peak concurrency. Wasm also gains a four byte counter per dimension
for pending light jobs. There are no new fields on chunks. Each worker keeps
one generator and its own scratch, so include those and the per-instance
content images when choosing the pool size. See the
[world generation memory figures](memory.md#world-generation-benchmarks).
