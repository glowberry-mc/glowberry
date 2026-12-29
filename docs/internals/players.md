# Player actions and movement

## What the client sees

[Movement recordings](../../tools/velocity-probe/README.md) need the
ticks between packets. The server's sweep decides grounding, jump costs
and statistics. Check distance from the tick start, but correct to the
last accepted position. Derive pose, eyes and collision from the same
clearance. Sneaking can change without a pose change.

Spawn new observers at the shared tracking base before the next relative
move. Round both ends before subtracting. A turn combines current body
angles with the previous tick's head yaw. A mount supplies position until
dismount. Never push a player's position from the server for ordinary
entity overlap. Still check cramming and push the other body.

Spectator visibility changes on a tracking check. A stationary pairing can
survive a mode change. Clear the camera through `take_player` on every
departure. Check both clients with the
[admin probe](../../tools/admin-probe/README.md).

## Contact and flight

* Collision and outline boxes can shift independently by column. Use the
  shared offset even for rays, embedded arrows, smoke and drips. A cushion
  needs outline support. See [column offsets](../../tools/movement-probe/README.md#column-offsets).
* Share `Floor` within a move for landing, grip and drag. Use `BlockContact`
  and `LandingRule` even for non-living bodies. Keep tiny speeds because
  slime acts between moves.
* Read `Immersion` once per turn and again after a drowning teleport.
  Apply current on the body's own side of movement. Follow each axis,
  down first, for water breaking a fall. Carts use only the endpoint.
  Within one block of an unloaded chunk a body counts as dry. Only eyes
  include the gap under a solid ceiling. Check the
  [fluid probe](../../tools/fluid-probe/README.md).
* Lava contact precedes drag. A fatal hit can still leave landing dust,
  sound and trampling. A teleport moves the vibration but keeps the old
  floor. Apply only the excess damage during immunity.
* Thrown items and fireballs start with air drag even under water.
  Keep pearl tickets in the flight dimension when the owner travels.
  Wait for collision chunks without changing velocity. A freeze can leave
  a ticket alive after removal. Check the [throw recordings](../../tools/velocity-probe/README.md#thrown-items)
  and [save ownership](saves.md) together.

## Item and map identity

Resolve each component against the stack patch and generated defaults
independently. Mining speed and drops can come from different rules.
Equipment attributes change on ticks, but wear and shield cooldowns apply
at impact. An offhand charge wears that stack while enchantment and death
message checks can use the main hand. Test the wearer and an observer,
including a new pairing after modifiers disappear.

Map copies and loaded frames share pixels by id. Only a held map surveys
the matching dimension. Send a full initial patch per viewer and remove
markers even during loading. Nether maps sample rotation on a marker update.
Banners keep their placement angle while frames and player arrows refresh.
A compass check of an unloaded imported lodestone can take extra ticks.

Reserve map ids on taking the result and cache the header immediately.
Wait for missing headers before previewing an extension. A shift click can
create two maps. We refuse a full inventory shift click or creative cursor
merge before reserving an id, so later ids can trail vanilla. Check the
[map](../../tools/map-probe/README.md) and
[workstation](../../tools/workstation-probe/README.md) probes.
