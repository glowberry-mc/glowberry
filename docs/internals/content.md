# Content images and reloads

Read [extensibility](../extensibility.md) for pack selection and supported
resources. The distinction that matters for caching is when an id or an
index can change.

## Building and opening images

Keep record layouts with the baker in `src/bake.rs` or `src/bake/`.
The build script hashes those files into the image key. A layout change
outside that input can leave stale bytes looking current. Read only source
files and compiled facts. Keep full ids across namespaces. Export the
image spec as `IMAGE` so startup can check it without paging in the reader.
Defer unrelated sections independently. Opening an index should not pull
every template or reward into memory.

Verify the pinned jar before opening the inner archive. For a generated
directory, replay recorded input dependencies to detect changes. Publish
without removing other images. Builds and running servers share the cache.

## Startup identities

Check generation graphs before opening images. Keep the schema closed,
count expanded references and lattice slots, and check carver order.
Include direct worker reads and fixed state flags in `check_generation_tags`
beside dependencies found in JSON. Use the source's possible biomes.

Validate pack dimension paths, saved extents and skylight before registry
installation. Resolve biome ids and structure sets after opening images.
Retain the terrain handle needed for population and unloaded lookups.
Refuse incompatible recorded bounds. Relight incompatible imported sky
layers. A missing dimension must leave its files intact. Preserve the
player file before falling back to the overworld.

Declare synced entries before opening the data image. Replacements retain
ids. Additions follow stock entries in path then namespace order. Resolve
through `SyncedRegistry` and use the corresponding image. Check references
after loading tags. Structure lookup order differs from placement order.
Placement, overlaps and seeds use path then namespace. Keep an unknown
biome's original palette and indices on both save paths, even when showing
plains. A biome edit replaces only the affected cells.

## Between ticks

Keep `TagKey` between operations. A search spanning ticks can use
`TagKey::snapshot` for its duration. `ids()` preserves wire and random
selection order. `contains()` can use sorted storage. A reload prepares
all tables together, checking functions with new names and old members.
Publish only after complete validation through
[swap_tables](../../crates/glowberry-server/src/game/reload.rs).
Old references remain valid in memory but indices can change. Remap or
discard recipe, advancement and criterion numbers and anything derived
from tags. Invalidate navigation surfaces in every open dimension.
Existing merchant offers survive. Test installations in separate processes
with `packs::tests::alone`.

## Pack evaluation

Reject unknown fields, missing references and cycles during validation.
Keep pack-only context behind `Stage`. Charge decoded size and execution
separately. Propagate exhausted roll budgets out of nested work. Keep the
original input for retry or use stock drops where the caller cannot wait.
Avoid retrying a permanently over-budget table every machine tick.
A stopped advancement reward must be settled before saving the player.
Check the [pack recordings](../../tools/datapack-probe/README.md) and
exercise reload and disable with the bot.
