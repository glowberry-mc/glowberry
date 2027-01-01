# Why Glowberry exists

My homelab is a tower cobbled (haha) together from second-hand machines I bought off eBay and Facebook Marketplace. RAM is always the first thing to run out, and it isn't cheap at the moment. Every vanilla Minecraft server I host sits on most of a gigabyte before anyone even joins. Almost none of that is the game itself. It's the JVM and an object-heavy design. Paper and Purpur are fast and well tuned, but they're built on vanilla's code, so the same floor sits under them. Getting below it meant starting from scratch.

I started Glowberry to find out how small a Minecraft server can get when you build it around memory. My priorities, in order: low RAM, then speed, then vanilla behaviour, without giving that last one up.

| Normal terrain, seed 42 | Glowberry | Vanilla defaults | Vanilla with a heap cap |
| --- | ---: | ---: | ---: |
| Idle | 21 MiB | 920 MiB | 519 MiB (cap 192 MiB) |
| One player | 61 MiB | 1,075 MiB | 738 MiB (cap 320 MiB) |
| Five players | 97 MiB | 1,303 MiB | 863 MiB (cap 416 MiB) |

Each figure is mean settled server RSS over five fresh worlds with structures on. The last column uses the smallest Java heap that passed all five confirmation runs at each player count. RSS includes memory outside the heap.

This is a light workload. Creative bots stand still on Peaceful. View and simulation distances are both 10. Vanilla held more chunks than Glowberry at those distances (625 versus 473 with one player, 1,669 versus 1,434 with five).

The [full results](fabric-host.md#server-memory-on-264) include ranges and flat worlds. Use the [same resource limits and commands](internals/ram.md#the-264-comparison) to repeat the comparison. The JVM chooses its defaults based on the memory and CPU resources it sees.

These timings come from separate tests.

| Metric | Glowberry | Vanilla |
| --- | --- | --- |
| Time to accept players | <0.1 s | ~10 s |
| Filling a new player's view | ~5x faster | baseline |

To be fair on view fill speed, vanilla still does more work per chunk today.

Glowberry reads and writes vanilla 26.4 world and player files, and aims to match what players observe in vanilla. For example, lighting tests compare light levels and the [world comparison](worlddiff.md) reports block differences after terrain generation and decoration. See [Memory layout](memory.md) for where vanilla spends RAM and how Glowberry stores worlds.

## Other servers

Glowberry is one of several Minecraft servers written in Rust, and some of them are much further along. I looked at the ones below on 2026-12-06, going by each project's README and GitHub page. I haven't measured the other Rust servers. Alongside vanilla, I've measured [stock Fabric and Glowberry with the same three mods and JamLib](fabric-host.md#paired-comparison-on-264). That comparison covers server RAM on a flat world with up to five stationary bots.

### When another server may suit you better

- **The whole game, today.** [Paper](https://papermc.io) or [Purpur](https://purpurmc.org) with their plugins, [Fabric](https://fabricmc.net) or [NeoForge](https://neoforged.net) for mods. If your machine has the RAM, run one of these. Glowberry's survival is only just getting started.
- **A Rust server with far more of the game in it.** [Pumpkin](https://github.com/Pumpkin-MC/Pumpkin) has inventories, hunger, mobs and a plugin API, ships prebuilt binaries and is adding Bedrock.
- **Vanilla's full world generation.** [SteelMC](https://github.com/Steel-Foundation/SteelMC) tests its terrain block for block against vanilla in all three dimensions. Glowberry generates all three dimensions, but finished overworld chunks can still differ.
- **Speed and easy setup.** [Temper](https://github.com/temper-mc/temper), which started as a fork of [FerrumC](https://github.com/ferrumc-rs/ferrumc).
- **Your own game instead of vanilla's.** [Valence](https://github.com/valence-rs/valence) in Rust or [Minestom](https://minestom.net) in Java. Both give you the parts and leave the rules to you.
- **Redstone computers.** [MCHPRS](https://github.com/MCHPR/MCHPRS) compiles redstone and runs each plot on its own thread.

### Where Glowberry differs

As far as I could tell:

- **Memory first.** I built it for a homelab of second-hand machines, where RAM runs out before anything else. When memory and speed pull in different directions, memory wins. Temper and FerrumC list low memory among their goals too.
- **MIT.** You can use it in anything, open or closed. Pumpkin and Temper are GPL and SteelMC is AGPL, which keeps work built on them open. If you're only running a server it makes no difference; if you're building on the code, pick whichever fits what you're doing.
- **Ported mods.** Glowberry runs sandboxed WASM plugins today, as [Feather](https://github.com/feather-rs/feather) did years ago. The [native guest](fabric-host.md) also runs a handful of unmodified Fabric mods. [Rust ports](extensibility.md#3-mods) register the same way vanilla content does.

This will go out of date. If I've got your project wrong, or it has moved on, open an issue and I'll fix it.
