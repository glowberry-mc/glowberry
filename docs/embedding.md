# Embedding Glowberry

Depend on `glowberry-server` with `default-features = false` and
`features = ["embedded"]`. The library runs on native targets and
`wasm32-wasip1`. The host owns the event loop. The server uses no sockets,
filesystem, background threads, plugins or Fabric guests.

Ask the player to accept the Minecraft EULA before fetching content.
Supply the files under `data/` as pairs of resource path and bytes, keeping
the `data/` prefix. Alternatively, pass a `JarSource` over a cursor on the
verified inner server jar. Call `Content::open` once per process or Wasm
instance. You can then drop the source and reuse the content for other worlds.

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

`join` uses an offline name and can grant operator access. Only give it
trusted names. `command` queues an ordinary play command. Permissions and
`/help` come from the server's command tree. Feed client replies back through
`server.packet(player, &body)?`. Both directions use play packet bodies
starting with the packet id, without framing, compression or encryption.
Drain regularly and acknowledge teleports, chunk batches and keep-alives
as a client would. Use `leave(player)` to disconnect.

To keep a world, call `let files = server.finish()?;` and store the returned
relative paths and bytes together. They include Anvil regions, entities,
player files and level data. Pass the trusted map back to
`Embedded::restore(content, settings, files)`. The saved generator,
difficulty and game rules take precedence. Operator and ban lists last
only for the session. Dropping the server discards the world.
