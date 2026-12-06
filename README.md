# Patina

A Minecraft Java Edition server written in Rust, built to use far less memory than vanilla and to be ready for ported mods.

It targets Minecraft 26.3 and is early: you can join a flat world, walk around, see other players and chat. There is no saving, no survival mechanics and no online-mode authentication yet, so only run it somewhere you trust.

## Running

You need Rust (the toolchain is pinned in `rust-toolchain.toml`) and Java 25 for the one-off data step.

```sh
cargo xtask datagen                  # downloads Mojang's server jar and extracts vanilla data
cargo run --release -p patina-server # listens on 0.0.0.0:25565
```

Settings come from the environment for now: `PATINA_BIND`, `PATINA_MOTD` and `PATINA_VIEW_DISTANCE`.

## Why the data step

Patina's own code is MIT. Vanilla's block states, registries and tags belong to Mojang, so they are never committed. `cargo xtask datagen` runs Mojang's data generator on your machine and the build turns its output into Rust.

## Licence

MIT. See [LICENSE](LICENSE).
