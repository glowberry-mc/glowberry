# Storage probe

Run from the repository root with Java 25 and the server jar downloaded by
`cargo xtask datagen`. Use a fresh directory and keep the trace outside Git.

```sh
work="$(mktemp -d)"
tools/run-java.sh tools/storage-probe/StorageProbe.java "$work"
GLOWBERRY_STORAGE_PROBE="$work/vanilla.tsv" cargo test -p glowberry-server storage_matches_vanilla
```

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
