# PatinaMC

A Minecraft Java Edition server written in Rust, built to use far less memory than vanilla and to be ready for ported mods.

It targets Minecraft 26.3 and is early: you can join with your Microsoft account, walk around vanilla's terrain, see other players and their skins, and chat. The world is saved in vanilla's format. There are no survival mechanics yet.

## Running

You need Rust (the toolchain is pinned in `rust-toolchain.toml`) and Java 25 for the one-off data step.

```sh
cargo xtask datagen                  # downloads Mojang's server jar and extracts vanilla data
cargo run --release -p patinamc-server # listens on 0.0.0.0:25565
```

Settings come from the environment for now:

- `PATINAMC_BIND`: address to listen on, `0.0.0.0:25565` by default.
- `PATINAMC_MOTD`: the server list message.
- `PATINAMC_VIEW_DISTANCE`: 2 to 32 chunks, 10 by default.
- `PATINAMC_ONLINE_MODE`: `true` by default, as in vanilla: connections are encrypted and players are checked with Mojang's session server. `false` lets anyone join under any name, with an offline UUID and no skin.
- `PATINAMC_WORLD`: the world folder, `world` by default.
- `PATINAMC_LEVEL_TYPE`: `normal` (the default) or `flat`, as vanilla's `level-type`. Only a new world reads it.
- `PATINAMC_SEED`: the seed for a new world, as vanilla's `level-seed`: a number, or any text, which is hashed. Random when unset.
- `PATINAMC_WORLDGEN_THREADS`: threads that generate new terrain, a quarter of the cores (one to four) by default.
- `PATINAMC_GAMEMODE`: the game mode new players start in, as vanilla's `gamemode`: a name or its number, `survival` by default. Players who have played keep theirs; `/gamemode` changes it.

PatinaMC keeps its world in vanilla's 26.3 Anvil layout. It opens worlds saved by vanilla 26.3 and vanilla opens PatinaMC's. A folder without a `level.dat` becomes a new world, spawning where vanilla would for its seed. Worlds from other versions must be opened once in vanilla 26.3 first.

New terrain matches vanilla's block for block up to the surface: biomes, terrain shape, aquifers, ore veins and surface layers. There are no caves, trees, scattered ores, lakes or structures yet. Chunks are saved finished, as vanilla saves its own, so the ones generated now will never gain them; vanilla opening the world generates the same terrain, with all of them, wherever PatinaMC hasn't been. Normal and flat worlds are supported; PatinaMC won't open a world of any other type.

## Why the data step

PatinaMC's own code is MIT. Vanilla's block states, registries and tags belong to Mojang, so they are never committed. `cargo xtask datagen` runs Mojang's data generator on your machine and the build turns its output into Rust.

## Licence

MIT. See [LICENSE](LICENSE).
