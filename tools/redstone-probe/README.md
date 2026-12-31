# Redstone probe

This records redstone behaviour from vanilla as a black box. Glowberry
compares redstone, piston, neighbour updates and tick scheduling against
these traces.

The Java driver starts vanilla's game-test overworld with 25 central chunks and any extra chunks the layouts need,
turns random ticks off, builds each circuit in `layouts.txt` and steps the
world one game tick at a time. A small Java agent adds a recording call to
the start of a few of Mojang's methods (found by name with `javap`), so the
trace holds what happened inside a tick as well as the result. It opens no
network socket.

Run both sides from the repository root with Java 25 and the server jar from
`cargo xtask datagen`.

```sh
work="$(mktemp -d /tmp/glowberry-redstone-probe.XXXXXX)"
tools/redstone-probe/run.sh "$work"
GLOWBERRY_REDSTONE_TRACE="$work/vanilla.txt" \
  cargo test -p glowberry-server --lib matches_vanilla_redstone_traces -- --nocapture
```

The Rust test builds the same circuits, takes the same actions and compares
every line. It seeds the game at the start of each layout and on restart so
mob movement is repeatable when running a layout alone.
Set `GLOWBERRY_REDSTONE_LAYOUTS` to another layouts file, with a
trace recorded from it, to run a few cases, and `GLOWBERRY_REDSTONE_ACTUAL` to a
scratch file to keep Glowberry's trace for a diff. Keep traces and test worlds outside the
repository.

## Experimental wire

The `wires` mode selects the built-in redstone experiment in the game-test
world and checks the active flags. It records neighbour calls and debug
updates that the ordinary replay does not consume. Use separate working
directories. Each layout needs its own space because the world keeps the
previous layout's blocks.

```sh
ref=$(mktemp -d)
python3 tools/redstone-probe/wires.py > "$ref/wires.txt"
tools/redstone-probe/run.sh wires "$ref/one" "$ref/wires.txt"
tools/redstone-probe/run.sh wires "$ref/two" "$ref/wires.txt"
tools/redstone-probe/run.sh wires "$ref/cuts" tools/redstone-probe/wire-cuts.txt
```

To run the full comparison, including the dedicated server login and
debug viewers, use a fresh directory for each recording.

```sh
JOBS=2 tools/replays.sh record "$ref" 'redstone-wire*'
tools/replays.sh run "$ref" 'redstone-wire*'
```

Keep `starts.txt` beside `vanilla.txt`. It records the requested front
and up axes, raw rolls before either axis is fixed, whether the draw
used the level random source, and the resulting fans. A roll without
axes starts a wire walk. A `stale` row marks a callback that received
a state different from the one now in the world. Replay checks the
number and constraints of draws and uses only the unconstrained
random input. It checks every callback and debug value separately.

`wire-sources.py` covers power sources beside a fork, piston trains,
vanishing supports and competing inputs on a sheet and a ring. Pass
`tnt` or `iron_trapdoor` to reproduce the vanilla exception on bridging
a powered gap above that support. Use a separate directory for each
crash reproducer. The normal plots power the completed line instead.

`wire-edges.py` covers inputs
through other blocks, support loss and competing sources. In
`wire-holdout.py`, watch the trapdoor under live dust. Two calls reach
it after the power writes, both having seen it closed when queued.
`wire-steps.py` sends power up and down four kinds of support. The first
two samples of a scattered drop give its free-flight velocity. Replay
that launch so a hopper has the same chance to catch it.

`viewers.py` starts a disposable offline server and four clients. It
compares feature flags and raw block values for a nearby operator,
a late subscriber, a distant operator and a guest, including after
expiry, unsubscribe and loss of permissions.

Each game-test directory contains `vanilla.txt` with two extra kinds of row.

* `n position source orientation` records a neighbour callback at the
  destination, including the source block id. A dash means no orientation.
* `orientation position index` records the debug value submitted for a block.
  A dash means a clear. The probe supplies a subscriber without a socket.
  It observes submission to the synchroniser, before packet delivery.

`features.txt` lists flags, debug expiry in ticks, any newly enabled rules
or changes to item or block availability, then orientation indices, encoded
bytes, axes and direction order. The experiment has no extra data files.

Compare the two arms of each fork on ticks 2 and 9. With an eastward input
the north arm changes first, then the south arm at the same distance.
Rotate the input and the order rotates with it. In `star_*` the source
above the centre leaves four possible orders. Count the first orientation
of each pulse separately for rising and falling power.

```sh
awk '/^star_/ && $3 == "orientation" && last != $1 FS $2 {
    last = $1 FS $2
    print ($2 % 2 ? "rise" : "fall"), $5
}' "$ref/one/vanilla.txt" | sort | uniq -c
```

Keep the callback rows even where the wire writes agree. At tick 11 in
`raised_east`, removing the support starts separate updates on the arms.
At tick 9 in `bypass_east`, reconnecting the wire produces shape and power
writes at the same position and debug values can follow neighbour calls.

The `wire-cuts.txt` cases repeatedly break a powered wire on odd ticks and
replace it on even ticks. Compare `rejoin` with `tee`. The orientation of
the replaced wire varies in both, but only the junction has several
downstream paths whose write order can vary.

## Container comparators

Run `tools/replays.sh record "$ref" redstone-containers` and
`tools/replays.sh run "$ref" redstone-containers` outside the recording directory.
A conductor or a sitting cat above either half of a chest makes it read zero.
Glass, leaves, a slab and a standing cat leave the signal alone. Placing and
removing stone leave the previous reading until a slot changes. The wire
goes dark on tick 9 and lights on tick 17.

The shelf plot puts comparators on all four sides of two shelves, one
facing north and one facing west with stone between it and each comparator.
Only the comparator behind each shelf switches on.

## Sculk sensors

The `sculk_` layouts use `emit x y z event` to send a registry event at
the block centre. Use `step@0.9,0.5,0.5` for offsets from the lower corner.
Add `:sneak` for a crouching source or `:affected` to
include the block state at the source. The frequency plot sends each member
of the vibration tag synthetically to both sensor types. Comparators drive a wire so the
trace includes the frequency as well as the distance-dependent signal.
The other plots cover a powered calibration input, wool, a carpet, competing
events, cooldown, a wet sensor reached through amethyst, a chunk boundary
and live clicks on a note block, lever and chest. Two furnaces ignite on
the same tick as two sensors across a chunk border, in placement order.

`walk x y z` puts a survival player on the floor or carpet at that cell.
Each `stride` moves them a quarter block east. On stone, the seventh move
makes a step on tick 13 and the sensor clicks on tick 15. Carpet suppresses
the vibration. The replay compares the sensor trace and leaves out the
footstep sounds. `interact_sculk_strip` checks a real axe stripping a log.

The calibration plot reloads the block entity during travel. Run the full
server restart separately in a fresh directory. The second visit checks
that a closer step on the first tick back leaves the saved flight intact, then
sends a new vibration after cooldown.

```sh
work="$(mktemp -d)"
layouts="$PWD/tools/redstone-probe/sculk-reload.txt"
tools/redstone-probe/run.sh "$work" "$layouts"
GLOWBERRY_REDSTONE_LAYOUTS="$layouts" GLOWBERRY_REDSTONE_TRACE="$work/vanilla.txt" \
  cargo test -p glowberry-server --lib matches_vanilla_redstone_traces
```

Run `tools/azbot/run-e2e.sh sculk <server> <bot>` to walk past a sensor,
watch its lamp, sneak back and blow a goat horn while crouching.
The ignored `vibration_dispatch_benchmark` times step dispatch for 1,000 pigs
in 108 chunks with no sensors, one distant sensor and 16 nearby sensors.
The ignored `idle_listener_benchmark` times the listener work of a quiet tick
with 10, 100 and 500 mobs. It includes expiry, taking pending vibrations and
updating positions. Run it in release mode with `--ignored --nocapture`.

Shriekers are recorded with the [wardens](../spawn-probe/README.md#wardens)
they call.

## Block interactions

The `interact_` layouts use a survival player. Each `touch x y z item`
starts with a fresh inventory, ten food points and no saturation. Use `air`
for an empty hand. Add `:slot4` to click from hotbar slot four with slot
zero free. Other suffixes select the hit face (`:down` or `:east`), a low
click (`:low`), full hunger (`:full`) or secondary use (`:sneak`).
Other actions are `step`, `sneak` (a crouching step), `mobstep` (a zombie
with mob griefing off), `stand` on a dripleaf, `attack`, `random`,
`water`, `splash`, `arrow` and `flame` (a burning arrow).

In `interact_graze` a sheep bites a snowy grass block beside a piston
powered by quasi-connectivity. The break event names plain grass. The
piston stays retracted until a stone block updates it three ticks later.

The replay checks ordered writes, sounds and events together, including
observer pulses and comparator changes. A `u` row gives the click result,
food, saturation, held item, tool damage and item in slot zero. Each `c`
row records the four cooking timers, recipe times and occupied slots,
including across reloads.
The probe also checks the items sent to the client. Loose items retain
their counts but random offsets can change their order. The farm probe's
growth run compares the distribution of berry yields.

To replay the interaction layouts alone, run the following.

```sh
work="$(mktemp -d)"
awk '/^case / {keep=$2 ~ /^interact_/} keep' tools/redstone-probe/layouts.txt > "$work/layouts.txt"
tools/redstone-probe/run.sh "$work" "$work/layouts.txt"
GLOWBERRY_REDSTONE_LAYOUTS="$work/layouts.txt" GLOWBERRY_REDSTONE_TRACE="$work/vanilla.txt" \
  cargo test -p glowberry-server --lib matches_vanilla_redstone_traces
```

For the farm probe’s harvest distributions and dripleaf timings, keep the
end marker from each complete recording when selecting its rows.

```sh
work="$(mktemp -d)"
tools/farm-probe/run.sh "$work/fruit" growth
tools/farm-probe/run.sh "$work/leaves" spread
grep -E '^pick |^end$' "$work/fruit/growth.txt" > "$work/picks.txt"
grep -E '^tilt |^end$' "$work/leaves/spread.txt" > "$work/tilts.txt"
GLOWBERRY_GROWTH_TRACE="$work/picks.txt" GLOWBERRY_SPREAD_TRACE="$work/tilts.txt" \
  cargo test -p glowberry-server --lib -- matches_vanilla_growth_trace matches_vanilla_spread_trace
```

## Lecterns

`book x y z pages` inserts a book and quill with the given number of pages.
`button x y z id` uses a lectern menu button. Buttons 1 and 2 go back and
forward, 3 takes the book and 100 plus a zero-based page number jumps to it.
`lectern_pages` measures the comparator and dust beside and below the lectern,
including an unchanged page, consecutive turns and a single-page book.
`lectern_interrupt` takes a book during the pulse.

To replay just those circuits, run the following from the repository root.

```sh
work="$(mktemp -d)"
awk '/^case / {keep=$2 ~ /^lectern_/} keep' tools/redstone-probe/layouts.txt > "$work/layouts.txt"
tools/redstone-probe/run.sh "$work" "$work/layouts.txt"
GLOWBERRY_REDSTONE_LAYOUTS="$work/layouts.txt" GLOWBERRY_REDSTONE_TRACE="$work/vanilla.txt" \
  cargo test -p glowberry-server --lib matches_vanilla_redstone_traces
```

## Moving pistons

The `stroke_` layouts sample positions and velocities after each tick. They
cover a bare head, a slab, a wall and a low ceiling, a sticky pull beside
slime, honey on both strokes, a launch and a chicken riding a pig. The
mount moves after its turn in the entity list, so the passenger catches up
on the next tick. Resting items use the same phase of their four-tick clock
in both runs. `stand x y z` places a survival player on the surface with no
client movement reports. In this probe the player receives no position or
velocity correction for the stroke. Lifts clear ground contact, while horizontal
pushes and honey keep it. The comparison skips the footstep in
`stroke_drag` because the server does not track player walking distance.
`stroke_tnt_slime` checks all three velocity and position components as
well as the fuse. The cloud beside the slime in `stroke_cloud` stays put.

`stroke_save` saves and reloads a carried block halfway through each stroke.
The saved progress trails the live progress by half a block after a tick.
`stroke_resave` reloads twice before the next tick, keeping the progress
from the first save. The collision comparison hashes occupied sixteenths
of a block in coordinate order, so different ways to divide the same shape
into boxes compare equal.

`tools/azbot/run-e2e.sh piston-entities <server> <bot>` runs the flat survival
check. Azalea lacks moving piston physics, so the bot predicts the slime
impulse from the extension event and checks the server's launch of a dropped
item alongside it. Relative block placements check the server's player
position after the stone lift and honey drag. The bot then collects the
piston drop and reads its container component.

## Containers

`shulker_colours` compares the number, colour, slot and stack count of
every dropped box, including the undyed box, a name and lock, and a separate
unopened loot table with its seed.
`shulker_piston` breaks a filled blue box directly and another through a
pushed block. The item trace includes the occupied slots in a dropped box.
`shulker_hoppers` and `shulker_dropper` check ordinary items and rejected
nested boxes with comparators. `trapped_viewers` opens a chest twice,
changes the contents and closes each viewer separately. `shulker_viewers`
also checks the position of an ingot pushed by the opening lid each tick.
`crafter_slots` checks the signal for full and partial stacks in different slots.
For these layouts the replay compares block writes, block event requests,
level events and sounds together in order within each tick.

To record and replay just these layouts, run the following from the repository root.

```sh
work="$(mktemp -d)"
awk '/^case / {keep=$2 ~ /^(shulker_|trapped_viewers|crafter_slots)/} keep' tools/redstone-probe/layouts.txt > "$work/layouts.txt"
tools/redstone-probe/run.sh "$work" "$work/layouts.txt"
GLOWBERRY_REDSTONE_LAYOUTS="$work/layouts.txt" GLOWBERRY_REDSTONE_TRACE="$work/vanilla.txt" \
  cargo test -p glowberry-server --lib matches_vanilla_redstone_traces
```

## Respawn anchors

The `anchor_charges` layout takes an anchor from zero charges to four and
back to zero. The wire beyond its comparator records each signal change.
To record and replay just this circuit, run the following from the root.

```sh
work="$(mktemp -d)"
awk '/^case / {keep = $2 == "anchor_charges"} keep' tools/redstone-probe/layouts.txt > "$work/anchor.txt"
tools/redstone-probe/run.sh "$work" "$work/anchor.txt"
GLOWBERRY_REDSTONE_LAYOUTS="$work/anchor.txt" GLOWBERRY_REDSTONE_TRACE="$work/vanilla.txt" \
  cargo test -p glowberry-server --lib matches_vanilla_redstone_traces
```

## Brewing stands

The five `brew_` layouts are part of the full replay above. They record standard and custom fuel
use, replacing or removing ingredients, reloading a stand mid-brew, bottles
in all three slots and the order of hopper and comparator changes. The lower
hopper takes the lingering potion and then the glass bottle left by dragon
breath. Changing the ingredient cancels an unfinished batch, but a swap
with one tick left finishes the batch with the new ingredient. To record
just these layouts, use the commands below.

```sh
work="$(mktemp -d)"
awk '/^case / { keep = $2 ~ /^brew_/ } keep' tools/redstone-probe/layouts.txt > "$work/layouts.txt"
tools/redstone-probe/run.sh "$work" "$work/layouts.txt"
GLOWBERRY_REDSTONE_LAYOUTS="$work/layouts.txt" GLOWBERRY_REDSTONE_TRACE="$work/vanilla.txt" \
  cargo test -p glowberry-server --lib matches_vanilla_redstone_traces
```

## Trace lines

Each line starts with the case name and the tick.

| Kind | Meaning |
| --- | --- |
| `s x,y,z=id` | A block state written during the tick, in the order written. |
| `e x,y,z block type data` | A block event as it was queued. |
| `l event x,y,z data` | A level event. |
| `p sound x y z volume pitch` | A sound. The test leaves the pitch out, since many are random. |
| `x X Y Z power` | An explosion. |
| `=` | Every sampled block that differs from the tick before. |
| `g grounded` | Player ground contact after a stroke tick. |
| `f fuse` | Ticks left on the primed TNT in the slime layout. |
| `v type x y z vx vy vz` | Position and velocity in a piston layout. |
| `b x,y,z progress hash` | Saved progress and live collision shape. |
| `m x,y,z state direction extending source progress` | A moving piston block. |
| `n type x y z ...` | An entity, sorted. |
| `b left total fuel capacity ...` | Saved brewing counters and occupied slots, with bottle contents. |
| `slot item index allowed` | Whether the stand menu accepts the item in this slot. |
| `property index value` | A stand menu property when opened. |

## Layouts

A case names a base Y, a tick count, the range of relative Y values to sample
and, optionally, the sampled area. Coordinates are relative to the base. Tick
0 is the setup and isn't recorded in order. Later actions happen just before
that numbered tick runs, and a tick written `n%p` repeats every `p` ticks.

| Action | Meaning |
| --- | --- |
| `tick x y z [x2 y2 z2] state` | Sets the blocks as written, with neighbour updates. |
| `tick place x y z [x2 y2 z2] state` | Shapes each block to its neighbours first, as wire needs. |
| `tick use x y z` | Right clicks the block, empty handed. |
| `tick summon entity x y z [nbt]` | Summons an entity. |
| `tick open x y z viewer`, `tick close x y z viewer` | Adds or removes viewer 0 or 1 at a container. |
| `tick items x y z slot item count` | Fills one slot of a container. |
| `tick kill` | Removes every entity. |
| `tick time ticks` | Sets the time of day. |
| `tick weather clear\|rain\|thunder` | Changes the weather. |

The `hopper_composter` layout feeds one seed and six cakes from above, tries
a side input and unlocks the output hopper after the bin is ready. Two
comparators read the bin and the output hopper throughout the cycle.

Each case starts on a game time that divides by 20, so a daylight detector
looks at the sky on ticks 20, 40 and so on. Sky light in the probe's world
doesn't follow what a layout builds (a detector under a roof reads as one in
the open), so keep the daylight case on top and its detectors uncovered.
The `daylight` layout records the normal and inverted detectors and a `sky`
row with the sky darkening every tick. Only time commands move the probe's
day clock. Rain and thunder fade together and separately so the replay
checks the weather between detector updates too.

`run.sh bench <work> <layouts>` times each tick of the given layouts instead,
with the actions made just before it, and writes `vanilla-bench.txt`.
`cargo xtask redstone-bench` runs it on the heavy circuits in `bench.txt`,
times Glowberry on the same circuits and prints both.

## Wind charges

The wind layouts fire a charge at a door, a button wired to a lamp, a
trapdoor and a bell. The `wind_lit` layout puts a lit candle and a lit
campfire on opposite sides of a burst. Only the candle goes out. The
comparison includes sounds, block events and the button's release tick.
The dispenser layout records the smoke, click or launch sound and the
entities that leave the five dispensers. The
[velocity probe](../velocity-probe/README.md#thrown-items) measures their
random spread. The `rocket_dispensers` layout fires south, up and down.
It checks the order of smoke, shoot and launch sounds, then compares
positions to a tenth of a block for two ticks to allow for the spread.
To replay just these circuits, run the following.

```sh
work="$(mktemp -d)"
awk '/^case / {keep = $2 ~ /^wind_/ || $2 == "thrown_dispensers" || $2 == "rocket_dispensers"} keep' tools/redstone-probe/layouts.txt > "$work/wind.txt"
tools/redstone-probe/run.sh "$work" "$work/wind.txt"
GLOWBERRY_REDSTONE_LAYOUTS="$work/wind.txt" GLOWBERRY_REDSTONE_TRACE="$work/vanilla.txt" \
  cargo test -p glowberry-server --lib matches_vanilla_redstone_traces
```

A breeze's charge has a larger burst. Make its layouts from the same circuits.

```sh
awk '/^case / {keep = $2 ~ /^wind_/} keep' tools/redstone-probe/layouts.txt |
  sed 's/ wind_charge/ breeze_wind_charge/; s/^case wind_/case gust_/' > "$work/gust.txt"
```

## Honey

The `honey` layout drives dispensers holding bottles and shears, then
tries the shears again on a partly filled nest. It checks honey levels,
comparator and dust changes, the three combs and the order of sounds,
events and block writes within each tick. Layouts beyond the central
square load their own chunks.

```sh
work="$(mktemp -d)"
awk '/^case / { show = $2 == "honey" } show' tools/redstone-probe/layouts.txt > "$work/honey.txt"
tools/redstone-probe/run.sh "$work/probe" "$work/honey.txt"
GLOWBERRY_REDSTONE_TRACE="$work/probe/vanilla.txt" \
  GLOWBERRY_REDSTONE_LAYOUTS="$work/honey.txt" \
  cargo test -p glowberry-server --lib matches_vanilla_redstone_traces
```

## Minecarts

The `cart_` layouts cover a loaded chest cart passing a detector with a
lamp and comparator, a hopper cart between a chest and a block hopper, and
a TNT cart reaching a powered activator. Dispensers place carts on a rail
in front of them and one block lower. The `n` rows record each cart
after the tick, including contents, hopper activation or fuse. The replay
also compares block changes, events and sounds in order within each tick.
The mixed detector layout adds two carts before killing all three.
`cart_stopped` holds a loaded hopper cart on the detector through two
retests, then removes it. `cart_junction` sends a cart at full speed
towards a T junction with a lamp on each side of the detector.
`cart_dip` follows a cart down a slope and onto a bare floor until it stops.
The replay totals loose items by type because the stacks split and
scatter randomly. The blast layout runs past the 80 tick fuse and checks
that the rail and its support survive while an exposed stone breaks.
Only one exposed block can break, since blasts shuffle the affected blocks.

```sh
work="$(mktemp -d)"
awk '/^case / {keep=$2 ~ /^cart_/} keep' tools/redstone-probe/layouts.txt > "$work/layouts.txt"
tools/redstone-probe/run.sh "$work" "$work/layouts.txt"
GLOWBERRY_REDSTONE_LAYOUTS="$work/layouts.txt" GLOWBERRY_REDSTONE_TRACE="$work/vanilla.txt" \
  cargo test -p glowberry-server --lib matches_vanilla_redstone_traces
```

## Copper

`bulb_edges` reads all eight finishes through comparators and dust over
two pulses. `bulb_rod` strikes a waxed rod twice with cosmetic lightning.
Its base powers a waxed bulb and a bell. The replay checks the order of
the writes, sounds and bell events. The [light harness](../light-harness)
checks each finish across a chunk boundary.

The `copper` layout in the main recording pulses bare and waxed bulbs twice,
reads them through comparators and runs items through a pair of copper
chests between two hoppers. The replay checks block changes and sounds in
order, including the rising edge that toggles each bulb. In
`interact_copper` a player waxes and scrapes copper beside working
circuits. The replay checks the order of block writes, sounds and level
events, including both halves of a double chest.

## Aquatic buckets

The `aquatic_buckets` layout at x 3200 powers three dispensers. The first
pours water and the second releases a cod. A tick later a stone block
stops the third from emptying an axolotl bucket. The replay checks
water placement and flow, comparator output, the order of sounds and
level events, and the tick the cod or dropped bucket appears. The cod's
random swimming direction is ignored.

## Dispenser actions

Run the original pulse and dropper circuit together with the item layouts.

```sh
work="$(mktemp -d)"
awk '/^case / {keep = $2 ~ /dispenser|^dispense_|^honey$|^aquatic_buckets$/} keep' tools/redstone-probe/layouts.txt > "$work/layouts.txt"
tools/redstone-probe/run.sh "$work" "$work/layouts.txt"
GLOWBERRY_REDSTONE_LAYOUTS="$work/layouts.txt" GLOWBERRY_REDSTONE_TRACE="$work/vanilla.txt" \
  cargo test -p glowberry-server --lib matches_vanilla_redstone_traces
```

The `dispense_` layouts record a `d` row after each tick for each loaded
dispenser or dropper. Each occupied slot gives its index, item, count and
damage. The replay keeps writes, level events and sounds in order. The
comparators beside the dispensers show when a changed inventory becomes
visible.

* `fluids` pours and collects lava and powder snow, fills a bottle and
  drains a slab. Stacked empties return the filled item to a different slot.
* `blocked` and `fallback` distinguish dropping an item from keeping it.
  A full anchor plays its failure click after the smoke. An unsuccessful
  tool plays it before the smoke.
* `blocks`, `tools` and `copper` cover waxing, charging, ignition, breaking
  a worn tool, growing berries, making mud, both shulker orientations and
  constructing a copper golem.
* `animals` checks sheep shearing, saddling a pig, equipping a zombie and
  the item dropped beside a cow. Wool quantity varies from one to three.
* `shear` seeds each hive with two bees using `data x y z <nbt>`. It checks
  both harvests, a mooshroom turning into a cow, a saddled pig and an
  already shorn sheep. A packet test checks the entity sounds separately.
* `leash` checks the snip, dropped lead and shears wear. `chest` checks
  one wax sound before both chest events, a slab, a campfire and a dropper
  facing a hive. `eject` faces droppers towards a sign and a bell.
* `ammo`, `boats` and `eggs` check the entities after their first tick.
  Projectile spread and the animal's random voice variant can vary.
* `brush` takes scutes off a grown armadillo, wears a brush out and finds
  nobody and a baby.
* `overrides` selects a named and an inline behaviour, drops a lava
  bucket from a dropper and launches a boat above water.

The original `dispensers` circuit emits event 2000 with data 5 at tick 5,
then event 1000. The next empty pulse emits only event 1001.

The `equipment` layout lets mobs tick before equipping them. Unlike newly
summoned mobs they make an equip sound. Two zombies differ only in their
loot pickup flag. In `return` any of nine identical stacks can be chosen.
The replay compares all nine remaining counts and the ejected bucket.

Use `dispense-pending.txt` in place of `layouts.txt` for a vanilla-only
record of armour stands, snow and iron golems, the Wither and fitting a
donkey chest. These need the corresponding mobs
before the server can replay them.

## Shelves and jukeboxes

Run each plot in its own fresh world. The plots share the same
`interact_shelves` recording format. The `display` rows give the z coordinate,
last bookshelf slot, elapsed song ticks, playlist position and occupied
slots after each tick. While a playlist position is saved, the row also
lists the chest slots. The `eject` rows give the disc’s spawn block before
the item moves.
A missing slot or timer reads as -1. The `:north` hit faces the front of
the shelves and `:edge` moves the hit towards the east of the player's view
at x = 0.125 within the block.

```sh
work="$(mktemp -d)"
for plot in shelves playlist song-end sparse place double chains long-chain repower creative hoppers pistons bridge posreset order comparator hopperclock reinsert; do
    layout="$PWD/tools/redstone-probe/$plot.txt"
    tools/redstone-probe/run.sh "$work/$plot" "$layout"
    GLOWBERRY_REDSTONE_LAYOUTS="$layout" GLOWBERRY_REDSTONE_TRACE="$work/$plot/vanilla.txt" \
        cargo test -p glowberry-server --lib matches_vanilla_redstone_traces
done
```

The first plot covers insertion, rejected clicks, exchanges, powered shelf
connections, the last book slot, wire strength, interruption, reload and
a hopper with a rejected item before a disc. The playlist plot tries a
barrel and two chests, then ejects the discs in turn. The `song-end` plot
starts near the end of a song with zero, one or three queued discs.
`sparse` checks wrap-around, swaps and the order in which three jukeboxes
change songs. `place` puts a jukebox under a stocked chest. `double` tries
both halves of a double chest.

`chains`, `long-chain` and `repower` check group boundaries and hotbar
exchanges on rows of five, eleven and seven shelves. `creative` tries
single and powered exchanges in creative mode. `hoppers` includes pulling
a different book from the last one inserted. `pistons` checks that the
three filled blocks prevent extension.

`bridge` checks the order of shelf sounds and neighbour reactions when
groups meet. `posreset` drains and refills a playlist. `order` starts two
jukeboxes in reverse creation order and ends both songs on the same tick.
`comparator` reloads playing and stopped discs before a player ejects one.
`hopperclock` checks the tick and sound of a hopper pulling a finished disc.
`reinsert` compares the order of stops for jukeboxes placed full, filled
in reverse order and emptied before restarting.

The [storage probe](../storage-probe/README.md#jukeboxes) also records
the menu and both listeners.

## Decorated pots

The first pot takes diamonds, rejects a different stack and an empty
hand, then reloads before a hopper drains it. The second takes a single
unstackable item from a hopper. Follow the sounds, wobble events and
comparator output in tick order.

```sh
work="$(mktemp -d)"
layout="$PWD/tools/redstone-probe/pots.txt"
tools/redstone-probe/run.sh "$work" "$layout"
GLOWBERRY_REDSTONE_LAYOUTS="$layout" GLOWBERRY_REDSTONE_TRACE="$work/vanilla.txt" cargo test -p glowberry-server --lib matches_vanilla_redstone_traces
```

## Crafters

Record the complete suite with `tools/redstone-probe/run.sh "$work"`.
For just the automatic crafting plots, use a fresh directory and run:

```sh
awk '/^case / {keep=$2 ~ /^craft_/} keep' tools/redstone-probe/layouts.txt > "$work/layouts.txt"
tools/redstone-probe/run.sh "$work" "$work/layouts.txt"
GLOWBERRY_REDSTONE_LAYOUTS="$work/layouts.txt" GLOWBERRY_REDSTONE_TRACE="$work/vanilla.txt" \
  cargo test -p glowberry-server --lib matches_vanilla_redstone_traces
```

Each plot has a crafter four blocks east and four south of its corner.
The probe records its saved countdown, power and disabled slots and both
inventories after each tick. A comparator and wire show the signal. The
pulse plots cover held and short pulses, a reload during the animation
and a reload while another pulse is pending. Other plots check hopper and
dropper balancing, chained crafters, mirrored axes, rockets, invalid grids,
cake buckets, honey bottles and a missing map. The cart plots compare each
slot of the chest and hopper minecarts. Two crafters powered in reverse
placement order and a quasi-powered piston check the last animation tick.
An item command re-enables a disabled slot before a reload.
Ejection plots use a solid block, a full hopper and a nearly full hopper.
The probe records each item as it enters the world, before collision or
merging. Both sides seed the world random stream at the start of the
animation and record the actual spawn velocity. Ejections, block writes,
events and sounds share one ordered comparison.

See the [storage probe](../storage-probe/README.md#crafter) for the menu packets.

## Hopper and dropper transfers

Run the two recordings separately. The restart layout owns its world and
the driver opens it in a second JVM at the marked tick.

```sh
work="$(mktemp -d)"
python3 tools/redstone-probe/transfers.py > "$work/faces.txt"
for plot in faces reload; do
    layouts="$work/faces.txt"
    if [ "$plot" = reload ]; then layouts=tools/redstone-probe/reload.txt; fi
    tools/redstone-probe/run.sh "$work/$plot" "$layouts"
    GLOWBERRY_REDSTONE_LAYOUTS="$(realpath "$layouts")" \
    GLOWBERRY_REDSTONE_TRACE="$work/$plot/vanilla.txt" \
        cargo test -p glowberry-server --lib matches_vanilla_redstone_traces
done
```

Each target has six droppers per row, one per face. The rows offer an
ordinary input, the same input to a full destination and dirt to check
item filters. The upper deck repeats the first two rows with all five
hopper orientations and two successive offers. Only slot one is enabled
on the crafters. Chest carts and disabled hopper carts run separately so
the cart cannot collect an item before the dropper fires. The last lane
records the occupied slots available for extraction through each face
before the hopper underneath draws from the full target. The replay
checks slot counts, cart contents and ordered block changes and events.

The first reload plot locks the middle hopper during its cooldown, saves,
unloads the chunk and waits for the old block entity to be removed.
It unlocks the chain, adds enough hoppers to grow the position map and
restarts. Each recorded tick starts with the layout actions and includes
the actual hopper and furnace calls, comparator changes, contents and
remaining cooldowns. Chunk loading can take several world steps before
the machines first tick. The probe records that first tick as it happens.

Vanilla saves block entities in hash set bucket order. On reload it inserts
them into a fastutil position map and visits occupied slots backwards.
Every block with a block entity type counts, including empty containers
and decorative blocks. With six entries the downstream hopper ticks first.
With 25 entries the map has grown and the upstream hopper ticks before
the furnace and the downstream hopper. Glowberry breaks bucket ties by
local position. Vanilla can use placement history since the last load,
so an edited chunk can still give a different order.

The other plots check the second resize at 49 entries, machines mixed
with decorative blocks below y 0, and two chains with empty containers
added between loads. Use a `transfer_reload` prefix for the ticker trace.
Each restart case runs in its own world and resumes in a second JVM.
Keep each reload plot inside one chunk away from the forced spawn area.
The probe does not check tick order between chunks.

## Wither

The first layout fires two dispensers together. Only one faces a complete base
and two skulls. The others check both axes, the middle and end skulls, a flat
and an upside-down T, and a command placing the last skull without summoning.
The hand and dispenser plots also try skulls beside the head row, in an air
corner and outside the search window. Compare placement, removal order,
place sounds, block events, dispenser feedback and
the first ticks of the boss in a fresh directory.

```sh
export GLOWBERRY_REDSTONE_LAYOUTS="$PWD/tools/redstone-probe/wither.txt"
tools/redstone-probe/run.sh "$ref" "$GLOWBERRY_REDSTONE_LAYOUTS"
GLOWBERRY_REDSTONE_TRACE="$ref/vanilla.txt" cargo test -p glowberry-server --lib matches_vanilla_redstone_traces
```

## Command blocks

`commands.txt` covers impulse, chain and repeating blocks and command carts:
power that flickers, conditions, turning and looping chains, the sequence
limit, comparators, the game rules, commands that change their own chain,
`/setblock`, `/fill`, `/clone` and `/data`, reloads and activator rails.
`run <command>` gives a console command whose `~` counts from the layout's
corner and `rule <name> <value>` sets a game rule.

The `command_` cases add these rows. The replay checks the first two in order
with the block changes.

| Row | What it holds |
| --- | --- |
| `run x y z command` | A block or cart giving its command, and from where |
| `t pos block delay priority` | A scheduled tick being asked for |
| `k pos auto powered conditionMet TrackOutput UpdateLastExecution SuccessCount age output` | What the block entity would save. `age` counts ticks since `LastExecution` |
| `out pos signal` | What a comparator puts out |

A TNT blast tears up random blocks, so that tick only compares the command
blocks.

```sh
export GLOWBERRY_REDSTONE_LAYOUTS="$PWD/tools/redstone-probe/commands.txt"
tools/redstone-probe/run.sh "$ref" "$GLOWBERRY_REDSTONE_LAYOUTS"
GLOWBERRY_REDSTONE_TRACE="$ref/vanilla.txt" cargo test -p glowberry-server --lib matches_vanilla_redstone_traces
```

## Projectiles, bells and heads

`switches.txt` shoots at things that react. Its rows are the usual ones, with
`summon` for the shots.

```sh
export GLOWBERRY_REDSTONE_LAYOUTS="$PWD/tools/redstone-probe/switches.txt"
tools/redstone-probe/run.sh "$ref" "$GLOWBERRY_REDSTONE_LAYOUTS"
GLOWBERRY_REDSTONE_TRACE="$ref/vanilla.txt" cargo test -p glowberry-server --lib matches_vanilla_redstone_traces
```

What it showed:

- Only arrows, spectral arrows and tridents press a wooden button, and only by
  touching its outline as it stands. The button looks again every 30 ticks and
  stays in while an arrow touches the pressed outline. Stone ones never notice.
- Every projectile but llama spit presses plates and tripwires, on its own turn
  after moving and before its hit. A rocket does so before its launch sound and
  before it bursts, even when its fuse ends inside a tripwire. A shot a breeze
  turns back presses what is under it first.
- A rocket without stars doesn't burst on a target. It strikes it again on every
  tick it pushes against it, so the target lights up again as soon as it goes
  out.
- A target changes state before the hit sound. Arrows and tridents hold it for
  20 ticks, everything else for eight.
- A bell takes the same sides from a projectile as from a hand. A wind charge
  rings it twice, once for the hit and once for the burst.
- A note block plays the head on top of it. A player head plays its
  `note_block_sound`, or nothing without one. Heads on a wall don't count.
- Every head and skull follows power, on the floor or on a wall.

## World edits

`edits.txt` runs `/setblock`, `/fill`, `/clone` and `/place` beside wire,
lamps, observers and comparators: the order rows fill in, `strict`, `destroy`,
clones that overlap, move or carry pending ticks, a feature and a template.
The `command_shape_` cases put down one of nearly everything in the air, on
stone, on sand and beside water. A block takes its shape from its neighbours
and asks for the ticks that calls for, so a cactus on nothing breaks a tick
later. Its rows are the command block ones above.

```sh
export GLOWBERRY_REDSTONE_LAYOUTS="$PWD/tools/redstone-probe/edits.txt"
tools/redstone-probe/run.sh "$ref" "$GLOWBERRY_REDSTONE_LAYOUTS"
GLOWBERRY_REDSTONE_TRACE="$ref/vanilla.txt" cargo test -p glowberry-server --lib matches_vanilla_redstone_traces
```
