# Light harness


```sh
tools/light-harness/run.sh /tmp/light-ref
PATINAMC_LIGHT_REF=/tmp/light-ref cargo test -p patinamc-light
```

Keep the dumps outside the repository. The third field on each `STEP` line is
a reserved zero. The threaded engine does not expose the old update count.

It needs Java 25 and `cargo xtask datagen`'s download in `data/` (or next to
`PATINAMC_DATA_DIR`). `tools/run-java.sh` compiles it into `target/tools`.
