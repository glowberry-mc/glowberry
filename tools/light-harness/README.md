# Light harness


```sh
tools/light-harness/run.sh /tmp/light-ref
PATINAMC_LIGHT_REF=/tmp/light-ref cargo test -p patinamc-light
```

Never commit the dumps: they are Mojang's output.

It needs Java 25 and `cargo xtask datagen`'s download in `data/` (or next to
`PATINAMC_DATA_DIR`). `tools/run-java.sh` compiles it into `target/tools`.
