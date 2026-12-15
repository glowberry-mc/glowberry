# Storage probe

Run from the repository root with Java 25 and the server jar downloaded by
`cargo xtask datagen`. Use a fresh directory and keep the trace outside Git.

```sh
work="$(mktemp -d)"
tools/run-java.sh tools/storage-probe/StorageProbe.java "$work"
GLOWBERRY_STORAGE_PROBE="$work/vanilla.tsv" cargo test -p glowberry-server storage_matches_vanilla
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
GLOWBERRY_BEACON_TRACE="$work/vanilla.tsv" cargo test -p glowberry-server --lib game::beacons
```

The player opens each tier, inserts a diamond and selects Speed, then
Speed II at level four. The replay checks the menu, property values, payment
tag, selection packet, legal combinations, effect flags, reach and saved
powers. Loading the beacon resets its level until the next scan.

The beam rows give ARGB and height for each section. Red glass followed
by a blue pane gives `ff763968` above the pane. Bedrock transmits the
beam. Tinted glass and stone stop it without changing the saved level.
Glowberry checks transmission and sends the blocks. The client computes
the colours, so the replay checks whether the beam is present.

The conduit plot grows from 15 to 42 blocks, reloads with a target and
shrinks again. A wet player and a zombie stay nearby. The replay checks
the radius in rain, loss of water in the core, air recovery, the effect
used for underwater vision, damage and the saved target. Only the block
entity ticks between attacks, so the zombie still has damage immunity on
the second strike. The replay compares activation, deactivation and attack sounds in order.
The remaining sound, level event and comparator rows are for manual
comparison. Random short ambient sounds vary between recordings.

Run `tools/azbot/run-e2e.sh beacon <server> <bot>` to exercise both
effects over the network on a fresh flat survival world.
