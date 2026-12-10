# Compact velocity probe

Prints the bytes that vanilla's low precision vector codec emits for the
inputs used by the Rust fixtures in `crates/glowberry-protocol/src/codec.rs`.
The probe calls the codec directly through the public vector API.

Run with Java 25 and the files from `cargo xtask datagen` in `data/` or next
to `GLOWBERRY_DATA_DIR`.

```sh
tools/run-java.sh tools/velocity-probe/VelocityProbe.java "$(mktemp -d)"
```

Keep the server files and probe output outside version control. The Rust
tests store just the expected bytes for the chosen inputs.
