# ![Glowberry](docs/banner.jpg)

<sub>NOT AN OFFICIAL MINECRAFT PRODUCT. NOT APPROVED BY OR ASSOCIATED WITH MOJANG OR MICROSOFT.</sub>

A Minecraft Java Edition 26.4 server written in Rust, built for low RAM and vanilla parity. It reads and writes vanilla 26.4 worlds directly, so you can move a world between Glowberry and vanilla.

- **Low RAM.** On [normal terrain with structures](docs/fabric-host.md#server-memory-on-264), Glowberry averaged 21 MiB idle and 61 MiB with one player, compared with 920 MiB and 1,075 MiB on vanilla with JVM defaults. With the smallest heaps that passed, vanilla used 519 MiB and 738 MiB. The bot stands still on Peaceful.
- **Startup.** On a new normal world, a player could join 0.24 seconds after launch, compared with 7.1 seconds on vanilla ([how it was measured](docs/comparison.md#startup-and-view-loading)). Their view then filled in 0.9 seconds, compared with 5.2. After a restart, the view filled in 0.85 seconds on Glowberry and 1.03 seconds on vanilla.
- **Vanilla parity.** Lighting, terrain, structures, mobs, fluids, redstone and world saves are checked against black-box probes running Mojang's own server, comparing wire bytes, block states, light values and generated chunks.
- **Fabric mods, unmodified.** Three server-side Fabric mods already run together on Glowberry, adding about 15 MiB. See the [Fabric host](docs/fabric-host.md) for what works and its limits.
- **Rust mods and plugins.** Trusted Rust crates in `mods/` compile straight into the server binary, and sandboxed WebAssembly plugins reload while the server runs.

Glowberry is early, so try it on a copy of your world and [check whether it's ready for you](docs/known-limits.md). [Try it in your browser](https://glowberry.dev/demo) or read the [docs](https://docs.glowberry.dev). If you want a complete server to play on today, see [other servers](docs/comparison.md#other-servers).

## Quick start

On Linux with glibc 2.36 or newer, look for the portable `glowberry-linux-x86-64.tar.gz` archive on [GitHub Releases](https://github.com/glowberry-mc/glowberry/releases). Choose the latest build for your Minecraft version. For example, `v26.4.2` is Glowberry build 2 for Minecraft 26.4. If your version has no [Linux package](docs/running.md#linux-packages), build from source below.

Extract the archive and run the server from the directory where you want its files.

```sh
GLOWBERRY_EULA=true ./glowberry
```

Setting `GLOWBERRY_EULA=true` (or `eula=true` in `eula.txt`) accepts the [Minecraft EULA](https://aka.ms/MinecraftEULA). On first start Glowberry downloads and verifies Mojang's 26.4 server jar into `cache/26.4/server.jar`, bakes its local content cache and writes `server.properties`.

To build from source, install the pinned Rust toolchain and Java 25:

```sh
cargo xtask datagen
cargo build --release -p glowberry-server
GLOWBERRY_EULA=true cargo run --release -p glowberry-server
```

For `server.properties`, environment overrides, compiled mods, WASM plugins and data packs, see [Running Glowberry](docs/running.md).

## What works

| Area | Status |
| --- | --- |
| Accounts and worlds | Online Microsoft auth or offline mode, skins, chat, vanilla 26.4 Anvil saves, every vanilla world type |
| Survival | Digging, drops, health, hunger, suffocation, crafting, recipe book, chests, barrels, furnaces, experience, status effects, enchanting, anvils, grindstones |
| World generation | Overworld terrain, caves, biomes, structures, water, lava, cauldrons, gravity blocks, leaf decay; Nether terrain, biomes and structures (opened on demand); End islands, cities, ships, biomes, spikes, chorus, gateways and dragon fight |
| Mobs | Farm animals (with breeding), villagers (trades, jobs, schedules, breeding), zombies, frostbite, creepers, skeletons, strays, spiders, cave spiders, slimes, endermen, blazes, wither skeletons, magma cubes, ghasts, happy ghasts, breezes, wardens, allays, striders, piglins, brutes, zombified piglins, hoglins, zoglins; natural spawning, spawners and trial spawners |
| Redstone | Vanilla tick order: wire, torches, repeaters, comparators, pistons with slime, honey and quasi-connectivity, observers, rails, dispensers, droppers, hoppers, doors, TNT |
| Extensibility | Unmodified Fabric server mods through the [Fabric host](docs/fabric-host.md), sandboxed ABI v1 WASM plugins with hot reload, compiled Rust mods in `mods/`, data packs with `/reload` |

`/place feature` accepts registered names. Glowberry deliberately refuses inline feature definitions because validating them safely would need parsers for about 58 feature types.

Full details, `/summon` examples and known limits: [What works](docs/features.md).

## Docs

- [Running Glowberry](docs/running.md): `server.properties`, environment overrides, building, why the data step exists, compiled mods, plugins and data packs
- [Is it ready for my world?](docs/known-limits.md): what to use it for, known problems and choices made on purpose
- [What works](docs/features.md): survival, world generation, dimensions, mobs, redstone and current limits
- [Why Glowberry exists](docs/comparison.md): motivation, measurements against vanilla and [other servers](docs/comparison.md#other-servers)
- [Memory layout](docs/memory.md): where vanilla spends RAM and how Glowberry stores worlds
- [Extensibility](docs/extensibility.md): WASM plugin ABI, compiled Rust mods and staged data pack design
- [Connection limits](docs/network.md): packet bounds, rate limits and fuzzing
- [World generation comparisons](docs/worlddiff.md): comparing overworld and Nether chunks against vanilla

## AI in the loop

A Minecraft server is a huge project for one person: network protocol, world storage, lighting, world generation, survival, mobs, redstone and all the edge cases vanilla has built up over the years. I've been writing software for over a decade, starting with Python Discord bots as a teenager in 2015, and coding agents write most of the code here under my direction.

Changes go through pull requests, review agents, CI, the vanilla client and an Azalea test bot. Tests compare wire bytes, block states, light values and generated chunks against black-box probes running Mojang's server locally. Project rules prohibit copying or translating Mojang's code. Earlier licence audits flagged code in world generation, lighting, world spawn selection, villager restocking, the protocol and login logs; the terrain rewrites, light occlusion and world spawn search were checked against those probes.

If you spot anything that looks copied from vanilla or another project, please open an issue.

## Licence

MIT. See [LICENSE](LICENSE).

The banner is a render of a world Glowberry generated (seed 42), shown with Minecraft's block textures. It is not covered by the MIT licence: the textures belong to Mojang.

Builds include tables generated from reports produced by Mojang's data generator: block states, registries, packet ids, tags, item and entity properties, and the overworld and Nether biome climate parameters. They're the numbers the client and vanilla worlds expect, and only vanilla's own code can produce the climate parameters. Everything else Glowberry uses from the game, such as worldgen data, loot, recipes and structure templates, is read from the server jar on your machine, downloaded from Mojang and never bundled.
