# Mobs and other entities

## Registration and memory

Keep `Mob` at 280 bytes. Register behaviour through `MobHooks` and riding
rules. Use inline space for common counters and allocate rare state on
first use. Drop it once blank. A goal that owns a search can take its
entry each turn and return it only to continue. That releases held chunks
on every exit, including interrupted dolphin searches. Restart a search
from saved intent, without saving its worker state.

* Register ground costs and flotation independently. Breathing comes from
  the tag, with `holds_breath` for exceptions. Use `Afloat` for mixed
  land and water routes. A goal returning `None` can start a shared stroll
  on top of a custom one.
* Register sounds and wingbeats. No listener means the sound calculation
  can be skipped. The vibration must still happen. Check steps and falls
  with the [mob probe](../../tools/mob-probe/README.md).
* Use shared gear drops. `belongings` covers items that must drop even
  with mob drops disabled. After a direct equipment write call
  `Mob::dressed`. The stack can affect damage immediately while derived
  behaviour changes next turn.
* A custom `turn` replaces ordinary processing. Save the body during
  death. Resolve multipart hits through registered boxes and the hit part.
  Reserve their entity IDs immediately after the parent's.

## Turns and movement

Use `begin_pass` and `next_turn`. A command cart can remove a later entry
without invalidating its slot. New entries wait until the next pass.
Release riders before removal or a blast. A dying mount still has seats
until removed. Tick the vehicle first, place player passengers on its turn
and place mob passengers after their own turns in seat order. Never give a
thrown rider a second turn. Hopper carts transfer here, ahead of block
hoppers.

A driver can send positions or input. Client-reported momentum stays with
that client. Carrying it over gives a new driver or a reloaded mount a
spurious push. Both paths need landing rules for every rider. Equines,
llamas and camels take the hit first. Other mounts pass it to riders first.
Check [mount plots](../../tools/mob-probe/README.md#horses-llamas-and-camels)
and [vehicle motion](../../tools/velocity-probe/README.md).

Refile a mob immediately if it moves outside its movement turn. Wake a
settled body with `Mob::wake`. Solid bodies must renew their collision
entry each turn. Move a fixture's `block_pos` with its template even when
its saved centre differs. Send a seat or lead link when the second end
becomes known, whichever end that is.

Keep navigation cooldowns and pending goals on the mob. A failed search
or finished partial path must not reset them. Replan towards the saved
destination and carry over stuck progress. A collision edit and a surface
classification change invalidate different things. See the
[navigation tests](../../crates/glowberry-server/src/entity/mob/navigation/tests.rs).
Fox shelter searches examine up to 96 cells where vanilla examines 512.

## Population and ownership

Use [spawn recordings](../../tools/spawn-probe/README.md) for caps, placement
and initial traits. Keep unregistered entries in weighted draws and skip
placement if one wins. Count a successful placement against local budgets
immediately. Live groups and spawners share the walk random stream.
New chunk populations draw separately after lighting. Explicit entity data,
even an empty compound, differs from an id alone for equipment. Custom
spawner rules bypass ordinary comfort checks. An idle vault's next check
only reaches disk on another change, unlike vanilla.

A perched bird belongs to its player and a housed bee to its hive.
Detach leads and seats before storing a bee. Leave passengers outside.
Count hive time at the snapshot and deposit nectar on exit. A tame animal
can only find an owner in the active dimension.

Only cross-chunk villager claims need a second record during unload.
A passenger returns with the root chunk. Claims never time out. Replacing
a site releases it and the previous owner must respect a new claimant.
Village cats and patrols can miss unloaded claims. Raids can miss an unloaded owner's
local claim. After reload we allow up to 300 ticks for raider chunks before
deciding a wave or result. Vanilla can start the next wave immediately.

Cartographers and chest maps wait for worker searches. Serialise draws
sharing a named sequence. Commit rolls only when offers are complete and
never overwrite an intervening command draw or reset. Closing a dimension
abandons pending rolls. Save pending level-ups for retry. Spend references
even on a start saved before terrain. Keep chest loot pending until all
destinations resolve.
