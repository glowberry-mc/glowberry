# Spawn probe

The clean-room record for the server's spawn search (`world/spawn.rs`). It
asks vanilla's spawn search questions through its inputs and outputs only;
nobody working on the spawn reads the search's source.

```sh
tools/spawn-probe/run.sh seeds 0 42      # where the search lands for each seed
tools/spawn-probe/run.sh trace 0         # every point it samples, in order
tools/spawn-probe/run.sh surface-scan /tmp/spawn-surface
tools/spawn-probe/run.sh placements minecraft:piglin minecraft:zombified_piglin minecraft:hoglin
tools/spawn-probe/run.sh placements minecraft:ghast minecraft:strider
tools/spawn-probe/run.sh score 0,0 100,0 -0.12 0.5
                                         # the score of points under a climate
                                         # of continentalness -0.12, weirdness 0.5
```

What it showed:

- `trace`: rings 512 blocks apart out to 2,048 around the origin, then rings
  32 apart out to 512 around the best point, each ring stepped by its own
  spacing in arc length from +z. Points are truncated offsets from the centre,
  sampled at the corner of their 4 by 4 cell.
- `score`: the squared distance from the origin, plus 2,048 squared for each
  squared quantised step the climate misses the nearest spawn target by.
- `seeds`: over 300 seeds the server's search lands on the same block as
  vanilla's.
- `surface-scan`: a water-covered flat world makes vanilla try every chunk
  before it gives up. Java Flight Recorder shows that spawn selection
  finishes 121 chunks in a square spiral, starting east and reaching five
  chunks out on each axis. The probe records the order in `spawn-chunks.txt`.

The column within the chosen chunk, and the chunks tried after it, come from
vanilla's own `level.dat` spawn for new worlds of chosen seeds, compared with
the terrain around them. `spawns_match_vanilla` in `world/spawn.rs` keeps
those seeds.

Glowberry reads the climate targets from the data generator's overworld
noise settings at build time. Run the spawn tests with
`GLOWBERRY_SPAWN_SCAN=/tmp/spawn-surface/spawn-chunks.txt` to also compare the
full chunk search order against the recorded scan.

`placements` reports the mobs' heightmap, dimensions and placement type using
the [mob probe](../mob-probe/README.md#spawn-rules). Its `rules nether` mode
checks the ground, light and difficulty against vanilla in the Nether. The
same probe's `strider` mode checks the lava columns that accept a strider.

It needs Java 25 and `cargo xtask datagen`'s download in `data/` (or next to
`GLOWBERRY_DATA_DIR`). `tools/run-java.sh` compiles it into `target/tools`.
