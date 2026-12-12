# Light harness


```sh
tools/light-harness/run.sh /tmp/light-ref
GLOWBERRY_LIGHT_REF=/tmp/light-ref cargo test -p glowberry-light
```

`open_air_sources` checks a 17×17 area on seven layers as five sources, a hanging lantern and an unlit redstone torch are placed, moved across a chunk border and removed.

Keep the dumps outside the repository. The third field on each `STEP` line is
a reserved zero. The threaded engine does not expose the old update count.

It needs Java 25 and `cargo xtask datagen`'s download in `data/` (or next to
`GLOWBERRY_DATA_DIR`). `tools/run-java.sh` compiles it into `target/tools`.
