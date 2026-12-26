# Storage probe

Run from the repository root with Java 25 and the server jar downloaded by
`cargo xtask datagen`. Use a fresh directory and keep the trace outside Git.

```sh
work="$(mktemp -d)"
tools/run-java.sh tools/storage-probe/StorageProbe.java "$work"
GLOWBERRY_STORAGE_PROBE="$work/vanilla.tsv" cargo test -p glowberry-server --lib storage_matches_vanilla
```

For each copper pairing the player places the second chest by hand. The
recording includes both resulting states and the menu opened from the first
half. Plain and trapped chests stay separate. Two copper chests take the
younger stage and keep wax only if both started waxed.

A survival player in the vanilla game test world opens an ender chest and
tries named containers with an empty hand and then two sticks. The replay
compares screen ids, menu types and titles, the locked overlay and the
refusal sound packet apart from its random seed. It also checks clearance
with stone, glass, a top slab and air above each kind of lid. A spectator
then tries locked containers, obstructed lids and containers with unrolled
loot. The replay checks the refusal overlay and the next menu id.

For the lock itself, the probe saves predicates and stacks through vanilla's
codecs and records the match result. Examples cover all 15 component
predicate types, including attributes inherited from the item, custom data
stored as SNBT, enchantments, book pages and items inside a box or bundle.

The probe saves the last player ender slot and a named, locked blue shulker
with diamonds in slot 3. It records the dropped stack as both NBT and wire
bytes. The [redstone probe](../redstone-probe/README.md#containers) checks
lid movement, viewer counts, pistons and transfers separately.

## Chest boats and rafts

```sh
work="$(mktemp -d)"
tools/run-java.sh tools/storage-probe/StorageProbe.java "$work" boats
GLOWBERRY_BOAT_STORAGE="$work/vanilla.tsv" cargo test -p glowberry-server --lib chest_boat_hopper_matches_vanilla
```

A sneaking player opens an oak chest boat and a bamboo chest raft. The
replay checks the screen id, menu type, title and 27 slots. It follows
three diamonds from the last slot into a hopper below for 18 ticks. The
hopper takes one on ticks 1, 9 and 17. A powered detector rail gives a
comparator signal of zero with a loaded chest boat or raft above it.

## Bundles and wearable items

Run in a fresh directory. Keep the saved world alongside the trace so the
replay can load the same player's patched stacks from disk.

```sh
work="$(mktemp -d)"
tools/run-java.sh tools/storage-probe/StorageProbe.java "$work" bundles
GLOWBERRY_BUNDLE_TRACE="$work/vanilla.tsv" cargo test -p glowberry-server --lib bundles_match_vanilla
```

Each step records the cursor and menu slots as network stacks, client
prediction hashes and saved NBT. The replay checks every sound heard by
the player and a nearby witness, including steps where neither hears one.
It checks the active use flag and bundle use statistic through drops,
release and the 200 tick timeout on an empty bundle. Equipment changes
before the first tick are silent.

The sequence fills a bundle with two stack sizes, selects the older entry,
nests a coloured bundle and holds use to empty it. It tries both hands,
binding, headwear, a glider, a stackable wearable, an entity filter and
an explicit component removal. An apple and a shield with the same
equippable patch check hand use order. A stone with bundle contents checks
ordinary clicks and bound boots check failed insertion. Slots 9 to 20 hold
saved component samples, including typed and presence predicates.

## Beacons and conduits

Use a fresh work directory for the flat test world. The range checks wait
until vanilla ticks entities in every chunk along the test strip.

```sh
work="$(mktemp -d)"
tools/run-java.sh tools/storage-probe/StorageProbe.java "$work" beacon
GLOWBERRY_BEACON_TRACE="$work/vanilla.tsv" cargo test -p glowberry-server --lib beacon
```

Both plots sit at (0, 140, 0), where four chunks meet. The Rust replay
also unloads the diagonal neighbour between checks. The beacon must keep
its level and the conduit its target. Revoking the construction award
after activation makes a second trigger observable. The order rows give
the vanilla ticker list after placing a beacon, hopper, conduit and furnace
and ticking the level.

The player tries Strength at level one and keeps the diamond, then buys
Speed at each tier and Speed II at level four. The replay checks the menu
against every item, the selection packets, property values, legal power
combinations, effects, sounds, saved powers and update tags. The level
shown on load starts at zero. A separate test reopens a saved world and
checks the chunk stays clean when the base is unchanged.

The beam rows give ARGB and height for each section. Red glass followed
by a blue pane gives `ff763968` above the pane. Bedrock transmits the beam.
Tinted glass and stone stop it without changing the saved level. The
client computes the colours. The replay compares the block update bytes
for both filters, then checks transmission, effects and sounds on each tick. A glass block 19 blocks above the beacon stretches
the scan over three ticks. The column rows also measure the construction
award area. The height rows put the player above the build limit.

The conduit grows from 15 to 42 frame blocks, reloads with a target and
shrinks again. The replay checks the radius in rain, loss of water in the
core, air recovery, underwater vision, damage, update tags and the saved
target. Only the block entity ticks between attacks, so the zombie still
has damage immunity on the second strike. A wet cow and a dry zombie
share the plot. Once both zombies are wet, either is a valid random pick.
The replay compares activation, deactivation and attack sounds in order.
Ambient conduit timing, comparator and level event rows are for manual
comparison.

Run `tools/azbot/run-e2e.sh beacon <server> <bot>` to exercise both
effects over the network on a fresh flat survival world.

## Jukeboxes

```sh
work="$(mktemp -d)"
tools/run-java.sh tools/storage-probe/StorageProbe.java "$work" jukebox
GLOWBERRY_JUKEBOX_TRACE="$work/vanilla.tsv" cargo test -p glowberry-server --lib jukebox_listeners
```

The probe waits for the forced chunk to tick before recording. The
player clicks the block above the jukebox, then the jukebox itself.
Compare an uncovered jukebox, a barrel, a chest and a copper chest. The
recording includes menu bytes, slot count, properties, saved disc and
elapsed ticks. The Rust replay compares the menu bytes and playlist
properties, including the previous slot on reopening. It checks start
and stop events at both connections for all four covers.

## Archaeology

Use the structure probe to generate a warm ocean ruin. The storage probe
places its first suspicious block's saved data on a clear plot so the
player can brush it from a fixed angle.

```sh
work="$(mktemp -d)"
GLOWBERRY_PROBE_WORK="$work/structures" tools/structure-probe/places.sh "$work" ruin_warm_large_8
tools/run-java.sh tools/storage-probe/StorageProbe.java "$work/brush" archaeology "$work/place/ruin_warm_large_8.txt"
tools/run-java.sh tools/storage-probe/StorageProbe.java "$work/extra" archextra
tools/run-java.sh tools/storage-probe/StorageProbe.java "$work/pots" potproj
tools/run-java.sh tools/storage-probe/StorageProbe.java "$work/potdrops" potdrops
GLOWBERRY_STRUCTURE_PROBE="$work" cargo test -p glowberry-structures --test place
GLOWBERRY_BRUSH_TRACE="$work/brush/vanilla.tsv" GLOWBERRY_BRUSH_EXTRA="$work/extra/vanilla.tsv" \
  GLOWBERRY_POT_TRACE="$work/pots/vanilla.tsv" GLOWBERRY_POT_DROPS_TRACE="$work/potdrops/vanilla.tsv" \
  cargo test -p glowberry-server --lib game::tests::archaeology
```

The structure placement replay checks the generated loot table and seed
against the same ruin dump. The brushing replay checks what happens to
that saved data on the clear plot.

The witness receives the chunk before brushing begins. Its block entity
packets show the preview after a stroke on the next world tick, and
during decay on the tick that changes the dust level. Each tick records
the hand, wear, block, saved data and client preview. Sand and gravel use
different faces. Two more runs turn away or switch items at tick 68. The
last two reload the block entity at that tick, including the ruin sample.
The first stroke consumes the table and seed. The rolled item survives
the reload, while the face and stroke count are transient.

The extra plots check eight seeds for each of the six archaeology tables,
a cow blocking the view, walking out of reach and two players brushing
different faces. Removing support after tick 29 or 30 gives the same
fall on tick 31. The falling entity carries no loot.

The projectile plot fires every supported type at a fresh pot with
`projectiles_can_break_blocks` on and off. The large fireball has zero
blast power to isolate the impact. A wither skull still blows up the pot
with the rule off. A blaze owns the next two shots with
`mob_griefing` on and off. A player throws snowballs in survival and
adventure with mob griefing disabled. The last plots place a filled pot from item
components, explode it and check a comparator beside an unopened loot pot.

A seeded trial chamber pot reveals its contents on first use. The other
pots get empty, compatible and incompatible clicks before breaking by hand,
pickaxe, Silk Touch or arrow. Compare the saved item and decorations, the
client tag, particle packets and ordered drops. See the [pot circuits](../redstone-probe/README.md#decorated-pots)
for machine transfers and the [gravity probe](../gravity-probe/README.md)
for unsupported sand.

## Brewing stands

Compare a freshly placed stand with the stand loaded from an igloo basement.
The trace records the input NBT, the next save and all four menu properties.
The fresh stand saves explicit zero totals. The template omits both totals.

```sh
work="$(mktemp -d)"
tools/run-java.sh tools/storage-probe/StorageProbe.java "$work" brew "$PWD/data/generated/data/minecraft/structure/igloo/bottom.nbt"
GLOWBERRY_BREW_TRACE="$work/vanilla.tsv" cargo test -p glowberry-server --lib stand_totals_match_vanilla
```

## Crafter

Run in a fresh directory outside the checkout:

```sh
tools/run-java.sh tools/storage-probe/StorageProbe.java "$work" crafter
GLOWBERRY_CRAFTER_MENU="$work/vanilla.tsv" cargo test -p glowberry-server --lib crafter_menu_matches_vanilla
```

The player disables the first slot, shift clicks four logs into the grid
and tries to disable the occupied slot. The replay compares the open packet,
slot count, ten properties and slot changes including the preview after the
hotbar. The recording also shows the saved grid over ten ticks of power.
The [redstone probe](../redstone-probe/README.md#crafters) compares saved
values and the order of block changes through a reload.

## Data carried by placed items

The [placement plots](../mob-probe/README.md#placement-and-contact) use
the mob probe's two clients to record placement in creative and survival,
including a dispenser placing shulker boxes. Replay with
`GLOWBERRY_PLACED_TRACE` pointing to the folder containing all three recordings.
