# Standalone block updates

`Sim` runs Glowberry's block behaviour, including redstone, on the calling
thread. It uses the same neighbour and shape updates, scheduled ticks,
block events and moving pistons as the server. A simulation opens no files,
starts no threads and needs no server jar, content images or network at run time.

```rust
use glowberry_block_updates::{Error, Pos, Sim};

fn main() -> Result<(), Error> {
    let mut sim = Sim::new(Pos::new(0, 0, 0), Pos::new(15, 15, 15));
    let lever = Pos::new(2, 1, 2);
    let lamp = Pos::new(5, 1, 2);
    sim.fill(Pos::new(2, 0, 2), Pos::new(5, 0, 2), "stone")?;
    sim.set(lever, "lever[face=floor]")?;
    sim.place(Pos::new(3, 1, 2), "redstone_wire")?;
    sim.set(Pos::new(4, 1, 2), "repeater[facing=west]")?;
    sim.set(lamp, "redstone_lamp")?;
    sim.drain_changes();

    sim.use_block(lever)?;
    sim.step();
    sim.step();
    assert_eq!(sim.get(lamp), "minecraft:redstone_lamp[lit=true]");
    Ok(())
}
```

## Driving a build

- `Sim::new(min, max)` starts at tick zero with air throughout. Supply ordered,
  inclusive corners in overworld coordinates (y from -64 to 319). Chunks
  allocate on first write. A piston stops if the stroke would move a block
  outside the box.
- `set(pos, state)` writes a state and notifies its neighbours. `place` first
  shapes it against its neighbours, for example to connect dust. `fill(min,
  max, state)` checks both corners before writing in x, then y, then z order.
- `use_block(pos)` uses an empty hand to switch a lever, press a button,
  change a repeater's delay or tune a note block.
- State strings accept either `stone` or `minecraft:stone` and optional
  properties such as `repeater[delay=2,facing=west]`. Unspecified properties
  keep their defaults. Edits return `Error::UnknownBlock`, `Error::BadState`
  or `Error::OutOfBounds` on failure.
- `get(pos)` returns the namespaced id and all properties. `state_id(pos)`
  returns the numeric state id for this build's Minecraft version. Outside
  the box both read as `minecraft:void_air`.
- `step()` runs one game tick and returns the new `tick()`. Call it 20 times
  a second for normal speed. Immediate edits carry the current tick. Changes
  during a step carry the new tick.
- `drain_changes()` returns every write in order as `Change { tick, pos,
  state }`, including intermediate `moving_piston` states. `drain_events()`
  returns `Event { tick, pos, kind, data }` in queue order, including piston
  strokes and notes. As in the probe, events are recorded when requested,
  before deduplication. Drain both regularly. Each clears only its own history.

There are no players or other entities. Plates and tripwires sense nothing.
Primed TNT and falling blocks leave the grid without an entity, so TNT never
explodes. Containers stay empty, hoppers move nothing and broken blocks drop
no loot. The simulation skips player-driven random ticks, sounds and menus.

## Building and checking

Run `cargo xtask datagen` once to build the same block state and registry
tables the server uses. Depend on `glowberry-block-updates` for the Rust API.
It enables the server's `block-updates` feature with default features off.
The host supplies its own Wasm bindings.

```sh
cargo test -p glowberry-block-updates
cargo test -p glowberry-server --no-default-features --features block-updates --lib standalone_matches_redstone_traces
cargo build -p glowberry-block-updates --target wasm32-unknown-unknown --release
```

The replay compares the simulator with the server on `repeater_delays`,
`piston_qc` and `observer_chain`. Set `GLOWBERRY_REDSTONE_TRACE` to the
[probe's](../../tools/redstone-probe/README.md) `vanilla.txt` to check the
same changes, block events and tick snapshots against vanilla too.

The build also links a measurement binary at
`target/wasm32-unknown-unknown/release/glowberry-block-updates.wasm`.
Instantiate it with no imports. In fresh instances call `piston_qc(0)`
for construction alone or `piston_qc(200)` for a 16 by 16 by 16 circuit
run with both queues drained each tick. The latter returns two events.
Read `memory.buffer.byteLength` after each call for the linear memory size,
including code's static data, stack and allocator space.
