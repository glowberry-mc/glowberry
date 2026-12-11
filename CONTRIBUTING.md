# Contributing

Glowberry is MIT licensed. Keep copyright notices for any permissively licensed
code you adapt. Do not consult or copy GPL or AGPL server sources. Do not copy
or translate Mojang's code, or commit its jars, assets or generated data.

For lighting, world generation, fluids and redstone, check behaviour against
the black-box probes in `tools/`. Keep the implementer away from the relevant
decompiled vanilla code. [AGENTS.md](AGENTS.md) explains the licence rules and
lists the probes. Use British English in comments and user-facing text.

Install Java 25 and the Rust toolchain in `rust-toolchain.toml`, then run the
workspace checks from the repository root.

```sh
cargo xtask datagen
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

To run the offline bot, install nightly Rust and build both binaries. Accept
the [Minecraft EULA](https://aka.ms/MinecraftEULA) before running the test.

```sh
tools/azbot/azalea/fetch.sh
cargo build --locked --release -p glowberry-server
(cd tools/azbot && cargo build --locked --release)
tools/azbot/run-e2e.sh walk-flat target/release/glowberry tools/azbot/target/release/azbot
```
