# Block updates and redstone

Work clean room. Compare the [redstone probe](../../tools/redstone-probe/README.md)
trace in full, including sounds and events within a tick. Add a layout for
new behaviour and record again. `cargo xtask redstone-bench` measures
simulation without packets. Any faster order that changes the trace would
need a documented non-vanilla game rule, off by default.

## Which path to use

Register families through `Behaviour` so the server and
[simulator](../../crates/glowberry-block-updates/README.md) share scheduling,
event dispatch and piston progression. Keep state in blocks and timers in
chunk tick queues. Use `blocks!` or `Game::edit_blocks` when an edit can
observe entities. A bare `BlockWorld::new` cannot see frames, arrows or
pressure plate occupants.

Choose the wire family when registering the level. With
`redstone_experiments`, carry the incoming orientation through the
neighbour queue. Dust stages the final strengths in discovery order.
Direct wire calls remember the receiver's state. The trapdoor in
`wire-holdout.py` changes between two calls but both saw it closed.
Calls through a conductor read the receiver when they run. Capturing
that state too primes an extra TNT in `wire-sources.py`.
Send debug values after submitting the calls. When a neighbour turn
is already running, those calls will execute after the debug batch.

Queue neighbour work newest first and retain its cause. Ordinary updates
visit west, east, down, up, north, south. Shape updates visit west, east,
north, south, down, up. Ordinary wire follows Java hash set order. Do not combine
these walks. A projectile checks switches after moving but before impact.
Other bodies check after movement finishes. Resolve a dispenser's target
before the next scheduled tick can reuse it.

A moving piston sweeps after travel. Use current progress for collision,
but save the beginning of the last step, or loaded progress before the
first step. The client predicts movement from the event. Respect the
absence of `SEND` or a second update will undo that prediction.

## Machines and listeners

Preserve [tick order](ticks.md) through reload. Rebuild inventory order from
hash buckets including blocks with an entity type but no saved payload.
We break ties by local position. Vanilla can retain placement history.
A receiving hopper needs both machines' last turns to compute its delay.
A moving item can transfer before merging or despawning. Notify comparators
at the mutation, including during machine turns. Frame clicks, hits and
`item` changes notify them, while placement, load, `data` and `kill` do not.
For map extensions recheck the header on the craft tick. Leave the grid
alone if still unavailable.

Keep the original block for vibration dampening. Restore `World::cause`
after a nested action. A mob's response precedes the player's interaction
event and the wearer owns gear changes. Use the exact source for vibration
selection and delay, block centres for range and power. Preserve remaining
flight on save and protect it through the load tick. Record the
[game events](../../tools/mob-probe/README.md#game-events) in order in
three fresh worlds and compare all events in earshot.

## Live growth

Decoration and live growth share features but differ at unloaded edges.
Stage blocks, block entities and ticks until success. Leave a plant for a
later attempt if a chunk is missing. Vanilla loads it. Notify as blocks go
down and run shape changes along the finished boundary in feature order.
Keep live support and gravity ticks out of decoration. A catalyst also
waits at an unloaded edge. Replay both catalyst and feature plots for the
shared sculk walk.

Sky darkening is fixed after clocks advance. Saplings, grass spread and
daylight detectors need the time and weather effect. Crops, berries,
bamboo and spreading mushrooms use undimmed light. Mangrove propagules
ignore light. Check the [farm plots](../../tools/farm-probe/README.md).
