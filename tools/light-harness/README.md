# Light harness

Builds small worlds of vanilla chunks, lights them with Mojang's light engine
and dumps every light value, which sections store light, the sections each
edit reports as changed and the exact `light_update` packets. It is our own
Java and calls Mojang's classes as a black box. A temporary headless game test
server supplies the chunk map and world context for vanilla's chunk status
pipeline. The lighting engine receives the in-memory fixtures and runs its
tasks on the harness thread. Glowberry's parity tests compare against these
dumps. Light occlusion was rewritten clean room and checked against this
harness's dump of every occluding face pair.

```sh
tools/light-harness/run.sh /tmp/light-ref
GLOWBERRY_LIGHT_REF=/tmp/light-ref cargo test -p glowberry-light
```

`open_air_sources` checks light across a chunk border from both campfires, both lit redstone ores, a candle, a candle cake, torches, lanterns and glowstone, then switches every bare and waxed copper bulb on and off, charges a respawn anchor across the border from zero to four and back to zero before placing and removing a brown mushroom. To replay just this case after recording the harness, run `GLOWBERRY_LIGHT_REF="$work" cargo test -p glowberry-light open_air_sources` with `work` set to the recording directory.

Keep the dumps outside the repository. The third field on each `STEP` line is
a reserved zero. The threaded engine does not expose the old update count.

It needs Java 25 and `cargo xtask datagen`'s download in `data/` (or next to
`GLOWBERRY_DATA_DIR`). `tools/run-java.sh` compiles it into `target/tools`.
