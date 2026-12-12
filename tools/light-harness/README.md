# Light harness


```sh
tools/light-harness/run.sh /tmp/light-ref
GLOWBERRY_LIGHT_REF=/tmp/light-ref cargo test -p glowberry-light
```

`open_air_sources` checks five sources and two variants across a chunk border, then checks a brown mushroom on placement and removal.

Keep the dumps outside the repository. The third field on each `STEP` line is
a reserved zero. The threaded engine does not expose the old update count.

It needs Java 25 and `cargo xtask datagen`'s download in `data/` (or next to
`GLOWBERRY_DATA_DIR`). `tools/run-java.sh` compiles it into `target/tools`.
