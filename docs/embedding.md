# Embedding Glowberry

For a circuit or a bounded build, [glowberry-block-updates](../crates/glowberry-block-updates/README.md)
provides `Sim`. It runs the server's neighbour updates, scheduled ticks,
block events and moving pistons without players or runtime content.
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

The first seed controls terrain. Supply a fresh `u64` entropy seed on each
start for gameplay randomness and UUIDs. The clock is a non-decreasing
`Fn() -> Duration` since the Unix epoch. Call `tick()` 20 times a second.
Each call handles queued events and runs one full tick across the open
dimensions. A return value of `false` means `/stop` requested shutdown.
Generation and lighting run inline and can take longer than a tick.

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

Call `server.snapshot()?` between ticks for a checkpoint without disconnecting
players. It saves the current state of all open dimensions, leaving queued
packets for the next tick. Budget time and memory for a synchronous flush
and a separate copy of the saved files. As with `save-all flush`, generation
still in progress can resume from the last saved terrain.

Call `server.finish()?` to shut down and take the files, including partial
terrain still held by the generator. Both methods return `WorldFiles`, which
maps relative paths to bytes and uses `/` on every platform. It includes
Anvil regions, entities, player files and level data. Pass the trusted map back to
`Embedded::restore(content, settings, files)`. The saved generator,
difficulty and game rules take precedence. Operator and ban lists last
only for the session. Dropping the server discards the world.
