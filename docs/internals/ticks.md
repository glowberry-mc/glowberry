# Tick order and travel

## Choosing a clock

Decide whether the world advances once per tick in
[pace.rs](../../crates/glowberry-server/src/game/pace.rs). Gate phases
there and in the tick driver. A freeze still allows player actions, player
mount trees, chunk installation, lighting and sleep. Use `World::game_time`
for timers that stop and `Game::ticks` for player time. Stopwatches use the
host clock. Autosaves count ticks and must adjust when the rate falls or a
sprint ends. Keep the socket backpressure during fast ticks.

Load and tick functions run before clocks advance. Scheduled functions run
afterwards, before scheduled blocks. Sleep skips the night after clocks and
weather advance. The wake tick shows morning, but the storm starts fading
next tick. A timed border resize advances even for a closed dimension.
The overworld writer saves remaining ticks and retries failed writes.

## Ordering within a dimension

* Run scheduled blocks by priority then queue order, then fluids. Raids
  precede natural spawning. Precipitation precedes random block ticks.
  Drain block events, including those added while draining, before entities.
* A new natural spawn can act immediately. A drop from an entity's turn
  waits for the next pass. Preserve vehicle and passenger turns in
  [mob order](mobs.md). Lightning and players follow the entity pass.
* Moving pistons go first among block entities, in start order. Preserve
  the shared insertion order of ticking inventories. Splitting machines
  into separate passes changes transfers.
* After inventory updates, resolve spear contacts and health together per
  player in join order. A defender earlier in that order sees damage next
  tick. The attacker sees wear on the next inventory update.

## Waiting for chunks

Forced chunks tick fully. The first ring runs block work and hoppers.
The second is only loaded. Use `World::ticking_chunk` for `execute if loaded`
and `World::loaded` for block access. Saved tickets can open a dimension
at startup and prevent its closure.

Vanilla can block its tick on portal searches. We hold the traveller at
the source across ticks instead. Only the root initiates a trip. Keep the
whole tree saveable there until the destination is ready. Transfer seats,
UUIDs, cooldowns and lead data together. Recreate missing-holder grace and
knot support checks on load. Non-player arrivals hold the surrounding nine
chunks. Gateway searches request candidates one at a time.

Death and End returns share placement checks. Spend an anchor charge only
on successful unforced death respawn. Send a dimension change before the
sleep overlay. An already open fountain counts as a previous dragon kill,
including in imported worlds. Wait for the full arena before advancing
the fight. Commit exit, egg and gateway in order, saving unfinished work
across pauses. Leave contradictory fight files untouched. Suspend on an
unreadable arena chunk until the dimension reopens. See the
[dragon probe](../../tools/dragon-probe/README.md).
