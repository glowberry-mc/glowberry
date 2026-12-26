# Chunk probe

Records the body of each `level_chunk_with_light` packet vanilla sends for an
area of the overworld, byte for byte, by encoding vanilla's own packet for
each chunk without a client:

- `fresh/<x>.<z>.bin`: the packets of a world vanilla has just generated and
  never saved.
- `saved/<x>.<z>.bin`: the packets after a restart that reads the saved world
  back.
- `world/`: the saved world.

```sh
tools/chunk-probe/run.sh /tmp/chunk-packets 42 -3 -3 3 3
GLOWBERRY_CHUNK_PACKETS=/tmp/chunk-packets cargo test -p glowberry-server --lib biome_containers_match_vanilla_chunk_packets
```

The test loads `world/` and encodes the same chunks. Each section's biomes
must decode to vanilla's in both captures, and the saved capture must match
byte for byte. The test reports how many fresh sections match byte for byte
too, which shows whether vanilla orders a palette differently before its
first save.

It needs Java 25 and the server jar from `cargo xtask datagen`, either in
`data/` or next to `GLOWBERRY_DATA_DIR`. Use a fresh directory each time and
keep it outside the repository.

## `--forceUpgrade` retrogen snapshots

`upgrade.sh` creates a small overworld (including a plains village), Nether and
End world on 26.3, upgrades it with 26.4's `--forceUpgrade` into
`<dir>/upgraded`, then loads and resaves the chunks normally in vanilla 26.4
into `<dir>/resaved`. When no older jar path is passed, it downloads and
SHA-1 verifies the 26.3 server jar from Mojang's version manifest into the
cache outside the repository (`${GLOWBERRY_CACHE_DIR:-$XDG_CACHE_HOME/glowberry}/26.3/server.jar`).

```sh
tools/chunk-probe/upgrade.sh /tmp/upgrade-world
GLOWBERRY_UPGRADE_WORLD=/tmp/upgrade-world cargo test -p glowberry-server --lib upgraded_vanilla_world_matches_resaved
```

The gated test converts every retrogen chunk in `upgraded/` (or
`GLOWBERRY_UPGRADE_INPUT`) and checks blocks, block entities, heightmaps,
light, structures, ticks, extras and biomes against vanilla 26.4's `resaved/`
copy (or `GLOWBERRY_UPGRADE_REF`). Keep the output directory outside the
repository.
