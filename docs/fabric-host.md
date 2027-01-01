# Running Fabric mods on Glowberry

Glowberry can run a small set of unmodified 26.4 Fabric server mods in one native library. The Rust server owns the tick, all world data, networking, light and persistence. An optional Java guest handles the callbacks the mods registered. A server with no Java mods needs no Java installation or guest library.

**Only install trusted mods.** Building and loading the guest can execute code with the privileges of the server account. The tier check assesses compatibility. A pack that passes can still contain unsafe code.

## Running the tested pack

Use the matching [Glowberry Fabric](https://github.com/glowberry-mc/glowberry-fabric) checkout, JDK 25, GraalVM 25 with Native Image, a system C compiler and zlib. The build and loading path has been tested on Linux x86_64.

1. In the Fabric checkout, run `./gradlew :tier1-host:installGuest`. This stages the SDK, verifier, weaver and runtime jars under `tier1-host/build/guest/`.
2. In the server directory put the four original jars below in `mods/`. The guest supplies the Loader and API calls used by these mods. Leave the Fabric API umbrella out of this directory.
3. Set `GLOWBERRY_FABRIC_HOME` to the Fabric checkout and `GRAALVM_HOME` to GraalVM. Start Glowberry as usual. The first launch runs the verifier and compiler before the server listens. On the next launch, the same pack and tools reuse the library.

| Mod | Version | What the guest handles |
| --- | --- | --- |
| JoinLeaveMessages | 2.1.0 | Custom public and private welcomes and departures |
| Simple Warp TPA Home Back | 1.4 | Commands, tab suggestions, teleport requests and saved locations |
| RightClickHarvest | 4.7.2 | Using an item on a mature crop, replanting and loot |
| JamLib | 2.3.3 | Dependency of RightClickHarvest |

The launcher reads the installed files at startup. Restart after changing a mod. Config files go in `config/` unless `GLOWBERRY_GUEST_CONFIG` names another directory. The guest also receives the world path. Keep the cache private to the operator.

## What happens at startup

A top-level `.jar` must contain `fabric.mod.json`. The launcher hashes the Minecraft version, ABI revision, ordered mod filenames and contents, and the installed host and tool jars. It publishes a complete result by renaming a temporary directory into `cache/26.4/fabric/<hash>/`. `GLOWBERRY_CACHE` changes the cache root. The cache contains the verdict and tier, plus the library for Tier 1. The key also includes the host OS and architecture, C compiler command and version, and zlib path. Remove the relevant cache entry if the GraalVM version, compiler flags or target CPU changes.

| Verdict | Server behaviour |
| --- | --- |
| Tier 0 | No server callbacks. Start Rust without a guest. This does not install data inside jars as data packs. Use the normal data pack path for those resources. |
| Tier 1 | Build or reuse one `libglowberry_mods.so` for the pack. Load it on the game thread and register its commands before accepting logins. |
| Tier 2 | Print the blocking mod, class or member and stop. A larger runtime is still a design option. There is no automatic fallback. |

Startup lists the jars and cache location. A cache miss needs Java 25. Only a Tier 1 verdict triggers the one-time native build. Before weaving, Glowberry checks Native Image, the C compiler and at least 4 GiB of available RAM, taking account of the Linux cgroup memory limit. That allowance covers the Java heap setting. The measured peak for the original pack was 1.24 GiB in about 90 seconds. The launcher uses `GRAALVM_HOME`, then `JAVA_HOME`, then Java on the path. Tier 1 compilation requires `GRAALVM_HOME`. On installations with non-standard tool paths, `GLOWBERRY_NATIVE_GCC` names the C compiler and `GLOWBERRY_NATIVE_ZLIB` names the library directory. For a trusted prebuilt guest, `GLOWBERRY_GUEST_LIB` bypasses discovery and the cache entirely. An invalid library, incompatible ABI or failed guest startup stops the server.

## Building for a smaller machine

1. On a Linux build host with a compatible CPU, architecture and system libraries, follow the tested pack instructions in a separate server directory. Stop the server after the first successful launch.
2. Take `libglowberry_mods.so` from the cache directory printed at startup. Copy it privately to the smaller machine along with the matching Glowberry binary. Check that the destination has the shared libraries the guest links against, including zlib. Copy any mod configuration you want to keep to the destination server's `config/`.
3. Start from the destination server directory with `GLOWBERRY_GUEST_LIB=/absolute/path/libglowberry_mods.so ./glowberry`. The prebuilt route needs no mod jars, JDK or GraalVM there. It bypasses discovery, so rebuild and replace the library when the pack, host or ABI changes.

## Keeping the boundary small

The MIT server exposes version 3 of a C ABI in [game/guest.rs](../crates/glowberry-server/src/game/guest.rs). Minecraft class and member names belong in the Apache licensed Fabric repository. Its hand-written classes expose only the surface the mods need. The contract checker compares these declarations with a locally installed 26.4 server jar. It checks signatures and type relationships. Behaviour needs separate tests.

* A single isolate lives on the game thread. Rust takes the guest out of the game during dispatch, so a callback cannot dispatch recursively through the same guest. World callbacks require the current call's context and thread. A guest cannot keep a pointer to a player or world between calls.
* The Java side looks up players by connection and evicts them on leave. The host uses existing player data to recognise a returning player. It keeps no permanent list of names. Offline profile history and name changes are outside this implementation.
* The guest exports Brigadier literals, argument types, permission levels and dynamic suggestion flags. Rust sends them with its own command tree. Java handles guest command execution and completions. Permission probes cover simple level checks. Guest commands behind `/execute` and unsupported argument types are rejected. The exported tree is limited to 1 MiB and a completion response to 256 KiB.
* A block use reaches the guest only after the normal reach, position, height, spawn protection, teleport and spectator checks. Rust owns the resulting block changes, drops and client updates.
* Player block breaks fire the before hook and either the cancellation hook on veto or the after hook on removal. Death and break hooks defer cross-dimension teleports until the current packet or dimension tick finishes. Other callbacks can move a player immediately. World queries and edits never open a closed dimension. Travel can open the Nether or the End on demand.
* The guest can register play payload codecs and global receivers. Rust forwards custom play payloads of up to 32,767 bytes on the game thread. The guest tracks channel registration per connection. Resource reload listeners are unsupported and select Tier 2.
* `GLOWBERRY_GUEST_LOG_STATS=1` logs live, created and evicted player handles every 1,200 ticks. Mods can retain additional Java objects outside the handle table.

The Java verifier follows server entrypoints and mixins without running the mod. It follows references across mod jars, checks descriptors against the actual runtime libraries and uses the same injection point checks as the weaver. Unsupported static mixin initialisers, local capture and invalid argument slots select Tier 2. It does not implement general Loader dependency resolution, prove reflective links or guarantee that every branch behaves like the original game. A checked pack can still fail during weaving, native compilation or execution.

## What the bots checked

[measured] Two protocol 778 clients ran the same actions on Glowberry and on stock Fabric Loader 0.20.1 with Fabric API 0.169.3+26.4. Both servers used a fresh flat world and the same four mod jars. Both players were operators.

To repeat the comparison, set distinct first join, private first join, returning join and leave messages in `config/joinleavemessages.properties` on both servers. Connect Alice, then Bob. As Alice, run `/swthbconfig backEnabled true` and `/swthbconfig teleportDelay 0`. Use `/sethome base` and `/setwarp hub` at different positions, then move away before trying the suggestions. For the crop check, put Alice in survival with an iron hoe and use it on mature wheat above moist farmland. Restart each server with its original world before testing the returning welcome and home.

| Action | Observed on both |
| --- | --- |
| Join and leave | A custom broadcast replaced the usual join, the newcomer got a private welcome and the remaining player saw a custom departure. |
| Inspect the command packet | The client found all 15 mod command roots. The inspected branches for `/home`, `/sethome`, `/warp` and `/tpa` had matching parsers and suggestion flags. |
| Save a home and a warp, move and use them | `/home b` suggested `base` and `/warp h` suggested `hub` at offset 6, length 1. Both commands reached their saved locations. |
| Request a teleport and accept it | `/tpa bob` and `/tpay` moved Alice to Bob. `/back` returned her to her previous position. |
| Restart and reconnect | The returning welcome replaced the first welcome. The saved home was still suggested and usable. |
| Use an iron hoe on mature wheat | The block changed from age 7 to age 0. The clients received dropped item metadata for wheat. Drop positions and seed counts can vary. |

[measured] The verifier accepted the four jars together. Farmer's Delight and Carpet each selected Tier 2 with concrete missing members. The operator contract check covered 119 SDK classes, 304 methods and 103 fields with no mismatches.

## Server memory on 26.4

On normal terrain with structures on, Glowberry averaged **20.72 MiB idle, 60.84 MiB with one player and 96.29 MiB with five**. These are fresh worlds on Peaceful. The creative bots stand still with a modest view distance of 10 and simulation distance of 10. RSS covers the server process alone.

Each memory column shows the arithmetic mean and range in MiB across five fresh server processes. Settled RSS is resident memory after the wait. We read `VmRSS` and `VmHWM` from Linux `/proc/<pid>/status`. Peak includes startup and generation.

### Normal terrain, seed 42

The runner disables structures on both servers for this comparison. The capped rows show the smallest Java heaps that passed five confirmation runs at each player count. The search uses 32 MiB steps. With five bots the 320 MiB trial timed out and the 352 MiB trial reported a server error. A heap cap only limits part of the process.

| Bots | Server | Chunks | Settled RSS (MiB) | Peak RSS (MiB) |
| ---: | --- | ---: | ---: | ---: |
| 0 | Glowberry | 0 | 20.30 (20.06 to 20.67) | 20.30 (20.06 to 20.67) |
| 0 | Vanilla defaults | 0 | 893.00 (799.14 to 969.54) | 893.00 (799.14 to 969.54) |
| 0 | Vanilla `-Xmx192m` | 0 | 524.02 (508.14 to 535.02) | 524.02 (508.14 to 535.02) |
| 1 | Glowberry | 473 | 59.10 (58.61 to 59.77) | 67.09 (65.35 to 69.31) |
| 1 | Vanilla defaults | 625 | 1,041.66 (985.95 to 1,083.87) | 1,041.66 (985.95 to 1,083.87) |
| 1 | Vanilla `-Xmx288m` | 625 | 687.58 (668.07 to 710.82) | 687.58 (668.07 to 710.82) |
| 5 | Glowberry | 1,434 | 91.31 (90.91 to 91.54) | 103.80 (103.00 to 105.43) |
| 5 | Vanilla defaults | 1,669 | 1,184.69 (1,137.18 to 1,228.23) | 1,184.69 (1,137.18 to 1,228.23) |
| 5 | Vanilla `-Xmx384m` | 1,669 | 821.75 (804.70 to 836.78) | 821.75 (804.70 to 836.78) |

### Normal terrain with structures

The runner can enable structures only when measuring Glowberry alone. These runs used seed 42 and the same bot positions.

| Bots | Server | Chunks | Settled RSS (MiB) | Peak RSS (MiB) |
| ---: | --- | ---: | ---: | ---: |
| 0 | Glowberry | 0 | 20.72 (20.54 to 21.02) | 20.72 (20.54 to 21.02) |
| 1 | Glowberry | 473 | 60.84 (60.45 to 61.14) | 67.92 (66.80 to 68.73) |
| 5 | Glowberry | 1,434 | 96.29 (95.95 to 96.62) | 109.42 (108.46 to 110.42) |

### Flat terrain, seed 1

Both servers use plains with one layer of bedrock, two of dirt and one of grass. Structures are off.

| Bots | Server | Chunks | Settled RSS (MiB) | Peak RSS (MiB) |
| ---: | --- | ---: | ---: | ---: |
| 0 | Glowberry | 0 | 18.88 (18.76 to 19.02) | 18.88 (18.76 to 19.02) |
| 0 | Vanilla defaults | 0 | 788.75 (742.68 to 847.69) | 788.75 (742.68 to 847.69) |
| 1 | Glowberry | 473 | 28.43 (28.20 to 28.66) | 28.43 (28.20 to 28.66) |
| 1 | Vanilla defaults | 625 | 815.78 (804.38 to 821.35) | 815.78 (804.38 to 821.35) |
| 5 | Glowberry | 1,431 | 35.91 (35.57 to 36.45) | 35.91 (35.57 to 36.45) |
| 5 | Vanilla defaults | 1,669 | 864.37 (818.05 to 914.59) | 864.37 (818.05 to 914.59) |

### How we measured

On 1 January 2027 we built `86b2347e` with `cargo build --release -p glowberry-server`, as in the source quick start. We used an AMD Ryzen 9 5950X, 32 GiB of RAM, Linux 7.4.0-6-cachyos and OpenJDK 25.0.5.1. Each run had a 14 GiB memory limit, no swap and a CPU quota of 12 cores. One-minute load averages went from 1.88 to 1.97 for normal terrain, 1.82 to 0.57 for flat and 0.53 to 0.93 with structures.

Each offline bot started at y 320 on a grid spaced 192 blocks apart. We waited for the inner 13 by 13 chunks and four edge chunks per bot, then ten seconds with no new chunks. We sampled both servers another 45 seconds later. Glowberry also had to report its player and chunk counts after the last chunk burst. Idle means no bots joined. Empty servers could pause after 120 seconds.

Glowberry reported its loaded chunks in the server status line. For Java we counted live `LevelChunk` objects with `jcmd <pid> GC.class_histogram` in one separate run per row. This kept the forced collection out of the memory readings. The counts exclude partially generated chunks. Equal distances did not give the two servers equal chunk counts.

See the [commands and sampling changes](internals/ram.md#the-264-comparison). The older Fabric results below used a different machine and different builds.

## Memory with the guest loaded

### Paired comparison on 26.4

[measured] With five stationary bots and the three mods plus JamLib, mean settled server RSS was **50.67 MiB on Glowberry**, **1,105.40 MiB on stock Fabric** with JVM defaults and **711.50 MiB on stock Fabric** with a 256 MiB heap cap. The guest added 14.71 MiB over plain Glowberry. Stock Fabric with default settings averaged less than vanilla at five bots. Their ranges overlap.

Each cell gives the arithmetic mean in MiB followed by the minimum and maximum of three fresh processes. Peak is the mean of the three process high water marks. The smoke run and heap search probes are excluded.

| Bots | Server | Settled RSS (MiB) | Peak RSS (MiB) |
| ---: | --- | ---: | ---: |
| 0 | Glowberry | 23.16 (23.05 to 23.36) | 23.16 (23.05 to 23.36) |
| 0 | Glowberry guest | 35.90 (30.32 to 38.84) | 38.58 (38.36 to 38.84) |
| 0 | Vanilla defaults | 731.73 (723.57 to 740.73) | 731.73 (723.57 to 740.73) |
| 0 | Vanilla `-Xmx160m` | 472.45 (467.91 to 477.20) | 472.45 (467.91 to 477.20) |
| 0 | Fabric defaults | 785.52 (743.16 to 814.99) | 785.52 (743.16 to 814.99) |
| 0 | Fabric `-Xmx160m` | 490.30 (482.27 to 501.84) | 490.30 (482.27 to 501.84) |
| 1 | Glowberry | 29.53 (28.96 to 30.03) | 29.53 (28.96 to 30.03) |
| 1 | Glowberry guest | 44.75 (44.28 to 45.33) | 44.75 (44.28 to 45.33) |
| 1 | Vanilla defaults | 900.12 (803.08 to 1025.93) | 900.12 (803.08 to 1025.93) |
| 1 | Vanilla `-Xmx192m` | 544.38 (535.24 to 554.55) | 544.38 (535.24 to 554.55) |
| 1 | Fabric defaults | 954.19 (890.18 to 1025.52) | 954.19 (890.18 to 1025.52) |
| 1 | Fabric `-Xmx224m` | 627.71 (599.96 to 649.80) | 627.71 (599.96 to 649.80) |
| 5 | Glowberry | 35.96 (35.79 to 36.29) | 35.96 (35.79 to 36.29) |
| 5 | Glowberry guest | 50.67 (50.40 to 51.00) | 50.67 (50.40 to 51.00) |
| 5 | Vanilla defaults | 1160.22 (1107.11 to 1189.52) | 1160.22 (1107.11 to 1189.52) |
| 5 | Vanilla `-Xmx256m` | 604.04 (598.49 to 612.15) | 604.04 (598.49 to 612.15) |
| 5 | Fabric defaults | 1105.40 (1038.76 to 1160.51) | 1105.40 (1038.76 to 1160.51) |
| 5 | Fabric `-Xmx256m` | 711.50 (691.57 to 746.20) | 711.50 (691.57 to 746.20) |

[measured] A later change shares registry names and defers the command tree, which lowers plain Glowberry. We repeated only that server, with the same settings and five processes per row, on `28d627d5b`. The rows above, and the guest's 14.71 MiB, are from the earlier code.

| Bots | Server | Settled RSS (MiB) | Peak RSS (MiB) |
| ---: | --- | ---: | ---: |
| 0 | Glowberry | 18.88 (18.40 to 19.46) | 18.88 (18.40 to 19.46) |
| 1 | Glowberry | 27.60 (27.09 to 28.11) | 27.60 (27.09 to 28.11) |
| 5 | Glowberry | 35.15 (34.02 to 38.22) | 35.60 (34.02 to 38.22) |

Each process started a fresh offline, peaceful plains flat world with seed 1, structures off, both distances 10 and the empty-server pause at 120 seconds. Creative Azbot clients teleported to y 320 on a grid spaced 192 blocks apart. The benchmark waited for each inner 13 by 13 square and four edge chunks, ten seconds without chunk arrivals and another 45 seconds. Glowberry also had to report its player and chunk counts. Both Glowberry runs held 0, 385 and 1,267 chunks respectively. Linux `/proc/<pid>/status` supplied `VmRSS` and `VmHWM` at the end of the wait, including startup in the peak. Client processes and compilation are excluded.

The Java rows used OpenJDK 25.0.5.1+2 with either defaults or only the indicated maximum heap. The benchmark searches in 32 MiB steps and confirms each candidate with three trials. These are the smallest caps that passed this workload. At five bots Fabric's 224 MiB probe hit the watchdog. A heap cap excludes native JVM memory and is smaller than process RSS.

The run used Glowberry release code from `d9ae6e617` on a shared Linux x86_64 i7-6700K with 32 GiB RAM. The one-minute load average rose from 0.70 to 13.10. Fabric closed some connections before chunk delivery. We stopped the search and resumed only the affected one-bot and five-bot Fabric heap searches, allowing three seconds for mod startup after vanilla's ready line before connecting. Load went from 4.55 to 11.38 during that run. The earlier 320 MiB one-bot candidate also passed (702.91 MiB mean RSS), but the corrected search found a smaller passing cap. The benchmark now allows that startup time on stock Fabric with bots. Sampling waits are the same throughout.

Only a handful of mods work in this guest. GraalVM CE 25.0.2 Native Image reported **1 minute 56 seconds and 1.36 GB peak RSS** to build the library once for this pack. Measured launches reused the cache. These figures cover stationary views on this machine. They say nothing about larger packs, sustained gameplay, throughput or general Fabric compatibility.

### Checking the paired pack

[measured] Before measuring RAM, a protocol 778 client joined fresh flat worlds on both servers. Both logs contained `Initializing JamLib on Fabric`, `Initializing Right Click Harvest on FABRIC`, `Simple Warp TPA Home Back 已初始化！` and `[joinleavemessages] Enabled`. JamLib wrote the harvest configuration on both. The guest reported four mods and 15 command roots.

For this check only, enable `first_join_message_enabled`, `custom_first_join_message` and `private_first_join_message` in the join configuration. Set `custom_first_join_message_text=RAM_FIRST` and `private_first_join_message_text=RAM_PRIVATE`. On both servers Alice received both messages, `/sethome base` returned `swthb.home.set_success` with `base`, and using an iron hoe in survival changed wheat above moist farmland from age 7 to age 0 with random ticks disabled. The RAM trials use fresh default configs and stationary clients. They measure the loaded pack without a continuing stream of mod actions.

### Repeating the paired run

Use Linux x86_64, Java 25, the 26.4 server jar and the [guest setup](#running-the-tested-pack). The guest tools were at [c4f3363](https://github.com/glowberry-mc/glowberry-fabric/commit/c4f33636cb1a07652d7b5953235e2cda8e3fb809). Download the four shared jars into `mods/` and put only the Fabric API umbrella in `stock/mods/`. Simple Warp TPA Home Back, RightClickHarvest and JamLib declare Fabric API dependencies. The guest provides their API calls. The benchmark copies the same Minecraft jar into each stock Fabric trial and uses the installer's launcher and libraries directly.

| Download | SHA-256 |
| --- | --- |
| [Fabric installer 2.0.1](https://maven.fabricmc.net/net/fabricmc/fabric-installer/2.0.1/fabric-installer-2.0.1.jar) | `156f5daf48d3a50157c79259cb5221ccb775a19ce7ccfb2ebc4c4284e2715f71` |
| [Fabric Loader 0.20.1](https://maven.fabricmc.net/net/fabricmc/fabric-loader/0.20.1/fabric-loader-0.20.1.jar) | `d0c5a082e07410aaff9de7ab196aa6b4236002870f9ba3ad5c1260fcce5110ad` |
| [Fabric API 0.169.3+26.4](https://cdn.modrinth.com/data/P7dR8mSH/versions/QTMtwM7B/fabric-api-0.169.3%2B26.4.jar) | `53b9c4db99453483854381d6147f1ae4865aed50c348a38c3108765e04cdf926` |
| [JamLib 2.3.3+26.4.x](https://cdn.modrinth.com/data/IYY9Siz8/versions/RZN27fIi/jamlib-fabric-2.3.3-26.4.x.jar) | `9f14b87aa794f416ade16b2860bc8c7bd011d7ba60a35de4f68575ae01142ce4` |
| [JoinLeaveMessages 2.1.0](https://cdn.modrinth.com/data/e0GiFWNa/versions/agXH8ACm/joinleavemessages-fabric-26.4-2.1.0.jar) | `efcab220dc876eee5088b5ded0f33623bc36116665b8de90d886c68aa6b5ba17` |
| [simple-warp-tpa-home-back 26.4-1.4](https://cdn.modrinth.com/data/4Ywm3d1c/versions/o6VMpvxq/simple-warp-tpa-home-back-26.4-1.4.jar) | `56f5aa6116095bb9172e186695ea89ca74b416a082d90e48c7ff1bbdd1b080c3` |
| [Right Click Harvest 4.7.2+26.4.x](https://cdn.modrinth.com/data/Cnejf5xM/versions/bHcbJKAe/rightclickharvest-fabric-4.7.2-26.4.x.jar) | `76024d0d220276b71e081db1d738c11906bbbc474d8922ffab1bb19389271ef6` |

From the Glowberry checkout, with `pack` set to the absolute directory containing the installer, `mods/`, `stock/` and the guest checkout in `host/`, set `GRAALVM_HOME` as in the guest setup, run `cargo xtask datagen` once and then run the following. Running the trials accepts Mojang's EULA for the temporary servers.

```sh
export GLOWBERRY_FABRIC_HOME="$pack/host"
export GLOWBERRY_SERVER_JAR="$PWD/data/server-26.4.jar"
(cd "$pack/host" && ./gradlew --no-daemon :tier1-host:installGuest)
java -jar "$pack/fabric-installer-2.0.1.jar" server -dir "$pack/stock" -mcversion 26.4 -loader 0.20.1
tools/azbot/azalea/fetch.sh
cargo xtask ram --fabric "$pack/stock" "$pack/mods" --smoke --bots 1
cargo xtask ram --fabric "$pack/stock" "$pack/mods" --bots 0,1,5 --runs 3
```

The smoke run checks startup and one client on all four servers. It skips heap probing. The full run prints each sample and the mean and range for each completed group to stderr. The usual median table goes to stdout.

### Earlier single run with ABI 3

[measured] With ABI 3 and five clients, settled RSS on Linux x86_64 was **20.83 MiB** plain and **32.98 MiB** with all four jars. The difference was 12.15 MiB. Anonymous memory rose from 10.07 to 11.15 MiB. Native Image built the 13.94 MiB library in 89 seconds with 1.27 GiB peak RSS. The second launch reused the cache. The two-client gameplay and restart checks above passed again on stock Fabric and the guest.

### Original matrix with ABI 2

[measured] Server RSS in MiB on Linux x86_64. Each cell is one fresh process using the same release build and a new peaceful flat world. The final column gives the native library's size on disk.

| Pack | No bots | One bot | Five bots | Library |
| --- | ---: | ---: | ---: | ---: |
| Plain Glowberry | 11.12 | 15.57 | 21.20 | None |
| JoinLeaveMessages | 19.04 | 23.32 | 28.86 | 10.75 |
| Simple Warp TPA Home Back | 21.38 | 25.82 | 31.35 | 12.19 |
| RightClickHarvest with JamLib | 21.71 | 25.97 | 31.68 | 12.75 |
| All three with JamLib | 23.58 | 28.05 | 33.76 | 13.94 |

The clients requested view distance 10 and stood 192 blocks apart on a grid. The harness read the server process's `smaps_rollup` after five seconds idle or after every client had its view and chunk delivery had been quiet for ten seconds. Client memory and the compiler are excluded.

At five bots the combined library added 12.56 MiB RSS over plain Glowberry and 2.08 MiB over RightClickHarvest with JamLib. Anonymous memory rose from 10.18 to 11.27 MiB between plain and combined. GraalVM CE 25 reported 90 seconds and 1.24 GiB peak RSS for the combined native compilation. The cached launch reused the library. These samples cover settled views. They do not measure tick throughput or CPU parity with stock Fabric.

### Five clients over an hour with ABI 2

[measured] A separate 61-minute run used the combined guest with GC logging. Three clients held their views. Two more exercised commands, tab completion and harvesting, with one reconnecting roughly once a minute. The harness saw a replanted crop and a suggestion in each of 832 cycles. Across 59 reconnects the server recorded five live player handles at every minute check. After disconnecting all clients, the counters showed 64 created, 64 evicted and none live.

| Elapsed minutes | Server RSS (MiB) | Anonymous (MiB) | Guest collections so far |
| ---: | ---: | ---: | ---: |
| 0.50 | 32.48 | 10.13 | 0 |
| 4.52 | 35.09 | 12.43 | 2 |
| 14.55 | 35.01 | 12.29 | 6 |
| 29.61 | 34.86 | 12.13 | 13 |
| 44.68 | 34.88 | 12.16 | 20 |
| 59.75 | 34.90 | 12.18 | 27 |
| 61.00 | 34.91 | 12.19 | 27 |

Across 62 samples, median RSS was 34.89 MiB and the highest sample was 35.35 MiB. Linux recorded a high water mark of 35.77 MiB. All 27 guest collections were incremental. Pauses totalled 26.72 ms, with a median of 0.858 ms, a 95th percentile of 1.605 ms and a maximum of 1.618 ms. With 885 chunks loaded, the reported mean tick time ranged from 1.30 to 1.59 ms and the 95th percentile from 2.07 to 2.26 ms. JoinLeaveMessages logged `unable to find config key private_join_message` on reconnect because that optional key was unset. This checks handle eviction for the tested players. Other mods can still retain objects themselves.

## Scoped hooks and priority

The normal build weaves supported hooks into the hand-written SDK using the Java 25 ClassFile API. JamLib uses an injection at an invocation inside a server lifecycle method. The separate scoped method experiment takes one method from an operator's local server jar, checks outgoing references against the SDK and substitutes it into a class with the same declaration. Unchecked dynamic links and missing targets are rejected. The experiment does not enable arbitrary mid-method injections in the Rust tick.

[measured] Two synthetic mods at priorities 200 and 1500 hooked one vector addition on stock Fabric and on the local scoped method. Stock Fabric, the verifying JVM and the native executable produced the same vector and eight events. At entry and before the call, 200 ran first. The instruction after the call was also the return. Fabric ran both handlers at that instruction for 200 before either for 1500. Resolving hooks against the original instruction before emitting code preserved that order.

## Design evidence and limits

[reasoned] A small server mod can use a few game events without bringing the whole server into the Java image. Content mods need much more. A new block entity, for instance, has to tick in order with the Rust server's existing block entities. A larger guest or a native port may be more appropriate. Neither the corpus counts below nor the current three-mod result establish general pack compatibility.

### Earlier 26.4 reference counts

[measured] The design study counted the declarations referenced by each mod, including nested libraries where indicated. These counts measure bytecode references. They do not predict whether a mod will start.

**Mods and dependencies**

| Mod (26.4, licence) | Role | Fabric API modules used |
| --- | --- | --- |
| `joinleavemessages` (MIT) | Chat / join | none |
| `rightclickharvest` (MIT) | Crop tweak | base, interaction-v0 |
| `simple-warp-tpa-home-back` (CC0) | Commands | base, command-v2, entity, lifecycle, datagen |
| `clumps` (MIT) | XP tweak | base |
| `cropsloverain` (MIT) | Growth tweak | none |
| `fast-rtp` (MIT, root only) | Command | base, command-v2, lifecycle, permission |
| `advanced-chat` (MIT, root + JiJ) | Full chat | base, command-v2, lifecycle, message-v1, permission |
| `vanish` (MIT) | Utility | 7 modules |
| `farmersdelight` (MIT) | Content | 19 modules (+ CCA) |
| `cardinal-components` (MIT) | Content lib | 5 modules |
| `carpet` (MIT) | Technical | none |

**Hooks and fields**

Edge hooks are shown as notify / cancel. The next column counts mid-body hooks and overwrites.

| Mod | Edge hooks | Mid-body / overwrite | Added fields | Vanilla types extended |
| --- | ---: | ---: | ---: | ---: |
| `joinleavemessages` | 3 / 1 | 0 / 0 | 1 | 0 |
| `rightclickharvest` | 0 / 0 | 0 / 0 | 0 | 0 |
| `simple-warp-tpa-home-back` | 1 / 0 | 0 / 0 | 0 | 0 |
| `clumps` | 2 / 4 | 3 / 0 | 2 | 1 |
| `cropsloverain` | 0 / 4 | 5 / 0 | 1 | 1 |
| `fast-rtp` | 0 / 0 | 0 / 0 | 0 | 0 |
| `advanced-chat` | 7 / 2 | 8 / 0 | 5 | 4 |
| `vanish` | 12 / 23 | 61 / 1 | 4 | 6 |
| `farmersdelight` | 9 / 10 | 16 / 0 | 1 | 58 |
| `cardinal-components` | 37 / 3 | 13 / 0 | 11 | 7 |
| `carpet` | 85 / 48 | 144 / 0 | 44 | 30 |

**Vanilla references**

Classes and members count distinct declarations. The class count includes the number with live state in brackets. The member breakdown lists live, pure value, registry and command references in that order. The last column compares references in mid-body hooks alone with all hooks.

| Mod | Classes (live) | Members (breakdown) | Mid-body (all) |
| --- | ---: | ---: | ---: |
| `joinleavemessages` | 10 (6) | 13 (8 / 5 / 0 / 0) | 0 (110) |
| `rightclickharvest` | 55 (23) | 92 (46 / 34 / 12 / 0) | 0 (0) |
| `simple-warp-tpa-home-back` | 51 (15) | 94 (31 / 43 / 3 / 17) | 0 (56) |
| `clumps` | 21 (12) | 29 (16 / 13 / 0 / 0) | 11 (30) |
| `cropsloverain` | 15 (8) | 19 (15 / 3 / 1 / 0) | 36 (45) |
| `fast-rtp` | 67 (n/a) | 130 (488 w/ Jar-in-Jar `placeholder-api`) | 0 (0) |
| `advanced-chat` | 233 (83) | 529 (163 / 288 / 40 / 24) | 118 (286) |
| `vanish` | 245 (101) | 526 (178 / 258 / 37 / 16) | 555 (895) |
| `farmersdelight` | 602 (301) | 2,042 (877 / 235 / 631 / 0) | 129 (305) |
| `cardinal-components` | 115 (69) | 136 (77 / 32 / 6 / 0) | 243 (1,010) |
| `carpet` | 817 (447) | 2,600 (1,536 / 396 / 272 / 170) | 1,486 (2,467) |

### Earlier 250-mod survey

[measured] The original survey grouped 26.x mods by the number of vanilla types they extended and where their hooks ran. It excluded client-only mods, optimisers and Fabric API itself. These estimates of implementation effort predate the verifier.

| Bucket | All 250 mods | Share | Strictly server-only subset (n=37) | Median vanilla members | Examples |
| --- | ---: | ---: | ---: | ---: | --- |
| Tier 0: Data-only or pure library | 21 | 8.4% | 3 (8.1%) | 0 | Dungeons and Taverns, Incendium, Geophilic, Fabric Language Kotlin |
| Tier 1a: Zero vanilla subclasses, zero mid-body hooks | 31 | 12.4% | 6 (16.2%) | 33 | RightClickHarvest, No Chat Reports, Better Than Mending, AttributeFix, Difficulty Lock, Tree Harvester |
| Tier 1b: Tiny tweaks (`<=2` supers, `<=5` mid-body hooks) | 51 | 20.4% | 9 (24.3%) | 77 | Clumps, NetherPortalFix, Double Doors, Forgiving Void, FallingTree |
| Tier 2a: Moderate server mods (`<=5` supers, `<=15` mid-body) | 58 | 23.2% | 8 (21.6%) | 180 | Styled Chat, LuckPerms, WorldEdit, VeinMiner |
| Tier 2b: Heavy content or deep mixin mods | 89 | 35.6% | 11 (29.7%) | 527 | Farmer's Delight, Supplementaries, Carpet, Vanish, Universal Graves |

### Why use a native library

[measured] The early JoinLeaveMessages experiment used a small C host with identical woven bytecode. The figures below are for that host alone. Only the native library path is implemented in Glowberry.

Each runtime used the unmodified `joinleavemessages-fabric-26.4-2.1.0.jar`.

| Runtime | Total RSS | Delta RSS vs bare host | Anonymous RSS | Startup + mod init | Entry crossing | Full round-trip | Build cost |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| Bare C host (control) | 1.59 MiB | 0.00 MiB | 0.10 MiB | n/a | n/a | n/a | n/a |
| **GraalVM CE 25 `--shared` (`libglowberry_jlm.so`, 10.50 MiB, Serial GC, `-O2`)** | **8.56 MiB** | **+6.96 MiB** | **0.38 MiB (+0.27 MiB)** | **1.78 ms** | **15.28 ns** | **25.88 ns** | **76.8 s, 1.08 GiB peak RSS** |
| HotSpot 25 JNI (`-Xmx64m -Xms16m -XX:+UseSerialGC`) | 41.25 MiB | +39.66 MiB | 16.51 MiB (+16.40 MiB) | 34.39 ms | 90.92 ns | 120.10 ns | 0 s (no AOT) |
| HotSpot 25 JNI (default G1) | 42.56 MiB | +40.97 MiB | 16.41 MiB (+16.31 MiB) | 37.20 ms | 83.29 ns | 113.94 ns | 0 s (no AOT) |
