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
GLOWBERRY_CHUNK_PACKETS=/tmp/chunk-packets cargo test -p glowberry-server biome_containers_match_vanilla_chunk_packets
```

The test loads `world/` and encodes the same chunks. Each section's biomes
must decode to vanilla's in both captures, and the saved capture must match
byte for byte. The test reports how many fresh sections match byte for byte
too, which shows whether vanilla orders a palette differently before its
first save.

It needs Java 25 and the server jar from `cargo xtask datagen`, either in
`data/` or next to `GLOWBERRY_DATA_DIR`. Use a fresh directory each time and
keep it outside the repository.
