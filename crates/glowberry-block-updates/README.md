# Block update engine and standalone simulation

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
  allocate on the first change. Uniform sections store a single state. Filling untouched air with air costs no
  chunks. A piston stops if the stroke would move a block
  outside the box. Use `Sim::experimental_redstone(min, max)` for the wire
  behaviour of a world created with `redstone_experiments`.
- `set(pos, state)` writes a state and notifies its neighbours. `fill(min,
  max, state)` accepts any two opposite corners, checks both and orders each
  axis independently. It includes both ends and writes in ascending order,
  with x changing fastest, then y, then z.
- `place(pos, state)` uses the server's player placement rules at that exact
  position. It returns `Error::BadState` without writing if the target cannot
  be replaced or the block cannot stay there. Isolated dust starts as a
  cross. Repeaters and comparators placed against power react on the next tick.
- `use_block(pos)` uses an empty hand to switch a lever, press a button,
  change a repeater's delay, toggle a comparator's mode, invert a daylight
  detector or tune a note block. It also opens and closes doors, trapdoors
  and fence gates that can be operated by hand.
- State strings accept either `stone` or `minecraft:stone` and optional
  properties such as `repeater[delay=2,facing=west]`. Omitted properties
  come from the default state for `set` and `fill`, or from placement for
  `place`. Placed wire always takes its connections and power from the circuit.
  Edits return `Error::UnknownBlock`, `Error::BadState` or `Error::OutOfBounds`
  on failure.
- `get(pos)` returns the namespaced id and all properties. `state_id(pos)`
  returns the numeric state id for this build's Minecraft version. Outside
  the box both read as `minecraft:void_air`.
- `step()` runs one game tick and returns the new `tick()`. Call it 20 times
  a second for normal speed. Immediate edits carry the current tick. Changes
  during a step carry the new tick.
- `drain_changes()` returns every write in order as `Change { tick, pos,
  state }`, including intermediate `moving_piston` states.
- `drain_events()` returns accepted block events such as piston strokes and
  notes in execution order as `Event { tick, pos, kind, data }`. Duplicate
  pending requests count once. Cancelled and rejected requests produce no
  event. An event queued by an edit appears when `step()` runs it and carries
  that step's tick, the same as any `moving_piston` writes it causes.
  Drain both histories regularly. Each drain clears only its own history.

There are no players or other entities. Plates and tripwires sense nothing.
Primed TNT and falling blocks leave the grid without an entity, so TNT never
explodes. Containers stay empty, hoppers move nothing and broken blocks drop
no loot. The simulation skips player-driven random ticks, sounds and menus.

## How the server uses the engine

[`BlockWorld`](src/block/level.rs) runs the update queue against either the
server's world or the simulator's [sparse grid](src/sim/grid.rs). Both build
the same [table](src/block/table.rs) of [block families](src/block/vanilla/family.rs).
Placement, support, connections, waterlogging, sponge absorption and redstone
run in both hosts. The server adds callbacks for actions such as opening a
menu or generating loot. Vanilla and mod blocks use `Table::register` with
a block id and a `Behaviour`. Family checks use the registered family id.

The [host traits](src/block/host.rs) supply block access, sky light and time,
comparator inputs, moving blocks and an `EntityView` for pressure plates,
tripwires and the item frames comparators read. [`TickStorage`](src/scheduled.rs) keeps the queues in the
host's chunks. This lets the server record a chunk before its first change
during a save. The host decides when to run each phase and handles effects
such as item drops and dispensing.

`Policy` supplies game rules and callbacks for actions such as dispensing.
The grid runs without players, so it skips crop growth and other random ticks.

## Building and checking

Run `cargo xtask datagen` once to build the same block state and registry
tables the server uses. Depend on `glowberry-block-updates` for the Rust API.
The server depends on this crate. Its optional `block-updates` feature
re-exports the API for existing callers. A Wasm host supplies its own bindings.

```sh
cargo test -p glowberry-block-updates
cargo test -p glowberry-server --lib standalone_matches_redstone_traces
cargo build -p glowberry-block-updates --target wasm32-unknown-unknown --release
```

The ordinary server tests compare the simulator with the server on all 25
layouts that use only set, place and empty-hand actions. The replay checks
edit and step timestamps, ordered writes, block events and tick snapshots.
Set `GLOWBERRY_REDSTONE_TRACE` to the [probe's](../../tools/redstone-probe/README.md)
`vanilla.txt` to include the recorded vanilla traces.

The build also links a measurement binary at
`target/wasm32-unknown-unknown/release/glowberry-block-updates.wasm`.
Instantiate it with no imports. In fresh instances call `piston_qc(0)`
for construction alone or `piston_qc(200)` for a 16 by 16 by 16 circuit
run with both queues drained each tick. The latter returns two events.
Read `memory.buffer.byteLength` after each call for the linear memory size,
including code's static data, stack and allocator space.
