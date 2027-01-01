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

## Startup and view loading

We ran 12 alternating pairs on normal terrain with seed 42, structures on and view and simulation distances of 10. Each server started a fresh world, saved it and restarted it. All runs completed. Times are medians in milliseconds with the minimum and maximum in brackets.

| World | From launch to Play | From launch to first chunk | From Play to full view |
| --- | ---: | ---: | ---: |
| Fresh, Glowberry | 240.7 (239.1 to 289.5) | 242.1 (240.3 to 291.1) | 903.8 (902.8 to 904.6) |
| Fresh, Vanilla | 7,084.3 (6,633.6 to 7,294.6) | 7,128.5 (6,672.8 to 7,336.5) | 5,239.0 (4,888.3 to 5,542.6) |
| Restart, Glowberry | 186.8 (185.7 to 189.1) | 248.8 (246.2 to 251.3) | 854.3 (853.0 to 901.5) |
| Restart, Vanilla | 5,438.4 (5,223.8 to 5,739.1) | 5,494.8 (5,285.4 to 5,806.2) | 1,029.4 (912.0 to 1,109.1) |

Play means the client received the Play Login packet. On both servers the client allowed up to 64 chunks per tick, and a server may send fewer. The timer stopped once the client held all 473 expected chunks around the player. Vanilla loads 625 chunks to fill that view.

From Play Login, vanilla took 5.8 times as long to fill a fresh view. After a restart, Glowberry took 17% less time than vanilla to fill the view. Glowberry reached Play sooner in both cases.

We ran `cargo xtask startup` with 12 pairs on the [RAM benchmark machine](fabric-host.md#how-we-measured) with the [same resource limits](internals/ram.md#the-264-comparison). [Startup setup](internals/ram.md#startup-benchmark) explains what the clock includes. The fresh figures come from `d8732705`, when the one-minute load average went from 3.04 to 4.98. The restart figures come from `c992a2f8`, when it went from 1.82 to 4.95.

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
