# Advancement progress in 26.4

Run `cargo xtask datagen` once. From the repository root, use Java 25 and
a fresh, empty directory outside the checkout.

```sh
ref=$(mktemp -d)
tools/advancement-probe/run.sh "$ref"
GLOWBERRY_ADVANCEMENT_PROBE="$ref" cargo test --locked -p glowberry-server --lib game::advancements
```

The probe runs two vanilla processes on the same game test world. It
joins a survival player with a recording connection, fills the biome,
gives the player an oak log and crafts a table through the inventory
menu. It opens visible and invisible tabs, closes and reopens the
screen, selects a non-root and reopens a revoked tab. It kills a zombie,
fires three crossbows, visits a desert, sleeps, observes a lightning
strike near a villager and attributes a second strike to the player.
It grants and revokes each command scope, including a named criterion,
then takes a recipe. A second login and another log check the saved
progress and the recipe book independently.

The crossbow steps separate loading, firing and impact. Multishot kills
two phantoms and a pillager in separate lanes. Firing earns Ol' Betsy
and the pillager kill earns Who's the Pillager Now? Only the next shot,
a single Piercing arrow through both phantoms, earns Two Birds, One Arrow.
A final Piercing shot kills five different types and earns Arbalistic.
The replay uses stationary targets with the phantom and pillager registry
ids until those mobs have their own simulation. It runs the usual item
use, arrow flight, damage and kill checks.

Each visit writes a TSV and a copy of the player's advancement JSON.
The TSV records the action, packet kind and payload. An `update` row
contains the network payload in hex without the packet id. The other
rows expose additions, removals, display coordinates, toast flags,
progress, chat, recipe notifications, biome ids, command feedback and
tab selections. The probe also queries the spyglass use duration.

The Rust test replays inventory changes, events and commands on a game.
It decodes both packet streams, comparing resets, visible nodes,
parents, display icons, frames, flags, backgrounds, depth, telemetry,
requirements, individual earned criteria, removals, tab responses,
recipe notification flags, command translation keys and counts, and
the three announcement counts. Both lightning cases run through the
strike simulation. The replay checks when the spyglass stops being used.
It ignores map order, wall clock values and vertical positions, since
sibling order changes between vanilla runs.
It compares both saves without their clock values and separately
round trips each vanilla document including the original timestamps.
The Azalea `advancements` scenario checks the actual pickups, recipe
notifications, client menu and server restart.

Keep recordings and game files outside the repository.

## Player actions

Run `tools/advancement-probe/run.sh /tmp/actions actions` in a fresh directory.
Replay `actions.tsv` with `GLOWBERRY_ACTIONS` and `action_criteria_match_vanilla`.
The crafter makes another crafter with the player at offsets from its centre.
The player's hitbox must overlap the block expanded by eight in each direction.
Spectators miss out. Load neighbouring chunks too, or crossing a chunk edge
can look like the distance limit.

The same player inserts and ejects discs, builds a working beacon a layer
at a time, tries a dispenser and then shears on a tame wolf, enchants a book
with the third offer and travels to the Nether. Only insertion counts. The
beacon awards the first layer only, even after revocation. The pack checks
the enchanted book and three levels spent together. The entry rows show
the saved overworld coordinates.

The two death trips record the saved entry after an overworld respawn
and after a charged anchor respawn. Both retain it. Entering again from
the overworld replaces it. The first trip starts near the exit, so only
the second entry, 10,000 blocks away, qualifies for Subspace Bubble.
The anchor trip uses its original distant entry. Returning through the
portal clears the field in both cases.
