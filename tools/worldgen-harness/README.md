# Worldgen harness

Dumps reference values from Mojang's own worldgen classes for
own Java and calls Mojang's classes as a black box.

```sh
tools/worldgen-harness/run.sh /tmp/worldgen-ref          # everything, a few minutes
tools/worldgen-harness/run.sh /tmp/worldgen-ref chunk 0 5 7
```

The worldgen crate's README describes each file. Never commit the dumps: they
are Mojang's output.

It needs Java 25 and `cargo xtask datagen`'s download in `data/` (or next to
`PATINAMC_DATA_DIR`). `tools/run-java.sh` compiles it into `target/tools`.
