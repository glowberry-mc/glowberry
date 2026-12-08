# PatinaMC

An MIT-licensed Minecraft Java Edition server in Rust. Targets 26.3 (protocol 777).

Priorities, in order: low RAM, then speed, then vanilla parity. Parity still matters: never trade away vanilla behaviour or update order for a saving without saying so. The codebase has to stay ready for ports of Java mods, so vanilla content and mod content register the same way.

## Licence rules

- PatinaMC is MIT. Never read, fetch or copy source from GPL or AGPL servers (Pumpkin, SteelMC, Temper and similar). Treat any copyleft Minecraft project the same way.
- Azalea (MIT) is fine to read and adapt. Keep its copyright notice on anything substantial you adapt.
- Mojang's code is under the Minecraft EULA. Read the decompiled server to understand behaviour, then write our own code. Never paste or line-by-line translate Mojang code.
  - In practice: don't carry over Mojang's class, method or local variable names, or its statement-by-statement structure. Registry ids, NBT keys, translation keys and protocol field names are fine. Design the code our own way and check parity on outcomes (wire bytes, block states, light values, generated chunks), not by mirroring the source.
  - Where vanilla's behaviour is intricate (lighting, worldgen, fluids), work clean room: the implementer doesn't read that part of the decompiled server and checks against a harness that runs vanilla as a black box.
- Never commit Mojang's jar, data generator output or assets. `data/` is gitignored for this reason.

## Layout

- `xtask`: `cargo xtask datagen` downloads the server jar and runs Mojang's data generator into `data/generated`. The generator leaves out structure templates, so the task also copies the templates PatinaMC places (fossils, igloos, shipwrecks, ocean ruins, ruined portals, villages, pillager outposts, trail ruins, ancient cities, trial chambers, Nether fossils and bastions) from the jar to `data/generated/data/minecraft/structure/`. Run it once after cloning, after bumping `MC_VERSION` and whenever a build script asks for it.
- `crates/patinamc-data`: its build script turns the generated data into static Rust (block states, registries, tags, packet ids). Static data lives in rodata, not on the heap.
- `crates/patinamc-protocol`: wire format. Framing and compression, primitives, network NBT, text components, packets. Clientbound packets implement `Clientbound`; serverbound packets decode into one enum per phase.
- `crates/patinamc-anvil`: region files, chunk compression, the 26.3 block and entity chunk NBT models and player files (`players/data/<uuid>.dat`), with no server dependencies. Unmodelled NBT is kept so saving is lossless.
- `crates/patinamc-server`: the `patinamc` binary. `net.rs` runs each connection up to play, `game.rs` is the game thread, `game/dimensions.rs` swaps the dimension it works in, `game/portals.rs` takes players through nether portals, `world/` holds one dimension's chunks, `world/io.rs` is the chunk IO thread, `world/pipeline.rs` steps new chunks through terrain, structures and features, and `world/generation.rs` runs those jobs on its worldgen threads.
- `crates/patinamc-plugin`: the Rust guest API for the versioned core WebAssembly plugin ABI. `examples/rtp` builds the optional `rtp.wasm` plugin.
- `tools/patinamc-plugc`: the sibling compiler binary used by the plugin loader. Its separate Cargo workspace keeps Cranelift out of server builds.
- `docs/memory.md`: the memory layout design. Read it before changing world storage.
- `tools/azbot`: an Azalea bot used as a strict test client. Not a workspace member: Azalea needs nightly.
- `tools/*-harness`, `tools/spawn-probe`, `tools/feature-probe`, `tools/structure-probe`, `tools/fluid-probe`, `tools/gravity-probe`, `tools/mob-probe`, `tools/explosion-probe`, `tools/redstone-probe`: our own Java that runs Mojang's classes as a black box to dump reference values. Each has a README. Their output never goes in the repository.

## Design rules

- One game thread owns the world and runs the 20 TPS tick in vanilla's order. Tokio tasks only do networking. The game thread hands each connection encoded packet bodies as `Bytes`; the connection's writer task frames and compresses them.
- Encode a broadcast once and clone the `Bytes`.
- The game thread works in one dimension at a time. `Game`'s world, players, entities and pending block changes are that dimension's; the other open dimensions wait in `Game::parked` and `Game::enter` swaps them. Each tick runs the overworld, then the Nether, as vanilla orders its levels. Game time, weather, game rules and difficulty belong to the level and move with the swap. Code that handles a packet or ticks a dimension never asks which dimension it is in. Anything that reaches every player (chat, the tab list, commands with selectors) goes through `all_players`.
- Only the overworld is always open. The Nether opens, with its own IO and worldgen threads, when a player or a command first needs it, and closes half a minute after its last player and chunk have gone. An empty Nether costs no memory and no threads. The End isn't there yet.
- Each dimension has its own `Structures`, which only looks at the sets whose biomes are that dimension's. The Nether's are fortresses, bastions, Nether fossils and its ruined portals, started from the Nether terrain's estimate of its caverns.
- Heights come from the dimension (`World::min_y`, `World::max_y`, `Chunk::min_y`), not from the overworld's constants: the Nether runs from y 0 to 255.
- A lit frame becomes a portal when fire is placed in it, and the portal goes out with its frame. A player who has stood in one for the game rule's delay travels: the game thread loads the chunks around the way out, then finds the nearest portal within vanilla's radius (16 blocks in the Nether, 128 in the overworld) or builds one where vanilla would. The player stays put until those chunks are in, where vanilla blocks its tick instead. Only players travel.
- PatinaMC keeps no points of interest. Each dimension lists its portal blocks in `data/patinamc/portals.dat` under its folder, so a portal in an unloaded chunk can be found. `World::set_block` and every chunk load keep the list right, which also picks up portals lit in vanilla once their chunk has loaded.
- Block storage keeps vanilla's palette widths and bit packing, so encoding a chunk is a copy. Uniform sections and light layers cost no heap.
- Feature block entities travel with the chunk through decoration, including writes across chunk boundaries. Dungeon chests save their loot table and seed until opened or broken. Spawners save their mob and send it in the chunk packet. Bee nests save their occupants.
- A structure's start and what its pieces remember are saved in the chunk it starts in, and each chunk it reaches saves a reference to that chunk, both as vanilla's own chunk NBT (`structures.starts`, `structures.References`). Each decorated chunk places the part of the structure inside it, before that step's features. A structure whose blocks PatinaMC can't place yet never starts: vanilla would take the saved start as built. A structure's hostile mobs (a hut's witch, an igloo's zombie villager, a ruin's drowned) aren't spawned on peaceful, and what a drowned holds or rides comes from the chunk's own random, as in vanilla.
- Village starts come from the jigsaw pools and retain their junctions. Terrain generation uses nearby pieces and junctions to shape the ground before carving. Streets then follow the worldgen heightmap during decoration.
- Unsupported crops, attached plants and other fixtures break or reshape on the neighbour update. Kelp, growing vines, bamboo stalks, sugar cane and cactus schedule a one-tick support check, so each segment can queue the next. Existing block loot rules determine the drops, and the block's own fluid stays behind. World generation uses its decoration shape pass without the live support tick rules.
- Pending block and fluid ticks belong to their chunks. The game thread runs scheduled block ticks, fluid ticks, natural spawning, random block ticks, then entities. The `random_tick_speed` rule sets how many positions to sample in each eligible section. Natural leaves at distance 7 decay with their normal loot. Players place persistent leaves. Chunk NBT stores both queues as relative delays. New springs queue a fluid tick during decoration.
- Natural spawning uses baked biome packs and shared global and per-player caps. The four farm animals get a pass every 400 game ticks. Zombies, creepers, skeletons and strays get a pass each tick on non-peaceful difficulty. The `spawn_mobs` rule gates both passes and `spawn_monsters` gates the hostile pass. Newly spawned mobs can take an entity tick immediately. The chunk-generation animal pass still runs after decoration and lighting for new normal chunks.
- Pigs, cows, sheep, chickens, zombies, creepers, skeletons, strays, arrows, falling blocks, dropped items and experience orbs load with their chunks and save to their dimension's `entities/` folder on its chunk IO thread. The current position determines the save slot. Each type has a pool and all live entities share one insertion-ordered tick list. Unsupported entities keep their encoded NBT, including passengers, without joining the simulation. Leave unreadable entity chunks untouched on disk.
- Live gravity checks turn unsupported blocks into falling entities. Their pool keeps the block state and carries block entity NBT when present. The generation shape pass uses its existing rules, so generated gravity blocks wait for a live update.
- Creepers detonate within their own tick, before movement. Explosions sample entity exposure against the original terrain, then remove blocks through the usual light, fluid and neighbour update paths.
- Neighbour updates queue instead of recursing, newest first, and carry the block that caused them. A change tells its neighbours west, east, down, up, north, south; shape updates go west, east, north, south, down, up. Wire tells the blocks around it in the order a Java hash set would hold them, because contraptions depend on it.
- The game thread runs scheduled block ticks (by priority, then in the order they were queued), fluid ticks, random block ticks, block events, entities and players, then block entities: moving piston blocks first, in the order they set off, then furnaces. Pistons and note blocks act in the block event phase. A block event queued while the events run still runs that tick.
- Redstone components keep no heap of their own. Their state is the block state and their timers are scheduled ticks. A block a piston is moving is a block entity in its chunk, and the world keeps one list of them in the order they set off. The piston's working lists, the update queue and the block event queue reuse their capacity.
- A block change without the `SEND` flag stays off the wire. Piston blocks move that way: the client moves them itself from the block event.
- Blocks see entities only through `EntityView`, which is how a pressure plate counts what stands on it and a tripwire feels what is in it. Dispensers and droppers pick their slot and tell comparators inside their scheduled tick; the item, arrow or TNT they let go of becomes an entity when that batch of ticks ends.
- Daylight detectors read the sky on every twentieth game tick, after furnaces, from a list of the loaded ones: one position each, the only heap a redstone component keeps. The sky's darkening is fixed as the tick starts, before the clock moves, and its figures are the `day` timeline's. The fade of rain and thunder isn't matched to vanilla yet; the settled states are.
- Comparators hear of a container's change before the next scheduled ticks and after block entities tick. Trapped chests count their viewers in the world, so blocks can read the signal.
- Anything that makes redstone faster must leave the trace unchanged. A faster algorithm that changes update order would have to be an opt-in game rule, off by default and documented as non-vanilla. There is none yet.
- Recipe book entries are encoded at build time into one blob in rodata; a player's book is two bitsets over the learnable recipes, and the join sync and unlocks copy entry bytes from the blob. Display and group ids follow sorted recipe ids, which matches vanilla's display ids. PatinaMC has no advancements, so `recipe_book.rs` checks the `recipes/*` advancements' triggers itself. A recipe taken with `/recipe take` stays taken until given back, but only for the session: advancement progress isn't saved.
- WASM plugins handle chat and registered commands on the game thread. Their writes wait until the triggering action finishes. Use the ABI in `docs/extensibility.md` and add imports or fire sites when a plugin needs them.
- No ECS: it would reorder updates that vanilla players can observe.

## Working here

- On pull requests and pushes to `main`, CI checks formatting, runs Clippy with warnings as errors and runs the workspace tests.
- Tests should check behaviour against vanilla (wire bytes, ids, shapes), not restate the code.
- British English in comments and user-facing text. Comments explain why, briefly.
- End to end: run the server in offline mode on a spare port (`PATINAMC_ONLINE_MODE=false PATINAMC_BIND=127.0.0.1:25599`), then `cargo run --release -- alice 127.0.0.1:25599` in `tools/azbot`. On a flat world (`PATINAMC_LEVEL_TYPE=flat`) it should spawn at y -60, echo its chat and walk about 21 blocks. On a normal world it spawns on the surface and stops at the first step up; `PATINAMC_SEED=42` spawns at -31.5 71 0.5, as vanilla does. Any packet Azalea can't parse shows up as an ERROR line. With `--survival` after the address (a survival player on a flat world), the bot digs the grass under it by hand and should end with `minecraft:dirt x1` in its inventory, which covers digging, loot, item entities and pickup. With `--craft` after the address (with the bot opped in `ops.json`), it runs `/give @s oak_log 1`, crafts oak planks and then a crafting table in the 2x2 inventory grid, and should end with `minecraft:crafting_table x1` in its inventory. With `--smelt` (op required on a flat world), it places and fuels a furnace, smelts raw iron and diamond ore, and checks for `minecraft:iron_ingot x1` and experience. With `--bucket` (op required on a flat world), it pours and collects water, fills and drains a waterlogged slab, makes obsidian by pouring lava beside water, and verifies it ends with two empty buckets. Azalea never claims vanilla's data pack, so it also covers the full registry data path; a vanilla client covers the known-pack path. Azalea has no Microsoft account, so it can't join in online mode; the in-process login tests in `net.rs` cover that path against a fake session server.
- With `--plants` after the Azalea bot address, use an op on a flat survival world. The bot builds past spawn, places two segments each of sugar cane, cactus and kelp, mines their sand supports and collects both drops from each column. It checks that air replaces the dry plants and water replaces kelp.
- With `--gravity` after the Azalea bot address, use an op on a fresh flat survival world. The bot mines the support beneath a sand column, checks both blocks land and collects sand dropped onto a torch. Then it removes a tree's log and raises `random_tick_speed` to check that the natural leaves decay while a persistent leaf survives.
- With `--mob` after the Azalea bot address, use an op on a flat survival world. The bot summons a pig, hits it twice with an iron sword, checks that it moves and disappears after death, and collects its porkchop.
- With `--breed` after the Azalea bot address, use an op on a flat survival world. The bot gives itself wheat, summons two cows and feeds them. It checks that a calf appears, that it collects breeding XP, and that the parents refuse more wheat while in love or on cooldown. It then feeds the calf.
- With `--path` after the Azalea bot address, use an op on a fresh flat world. The bot builds a two-block-high wall, summons a cow on the other side and holds wheat. It checks that the cow goes round an end of the wall and reaches the bot.
- With `--zombie` after the Azalea bot address, use an op on a fresh flat survival world. The bot sets Normal difficulty and midnight, summons an adult zombie, checks that it approaches with raised arms and lands a hit, then kills it with an iron sword and collects 5 XP. It sets noon and checks that an exposed zombie catches fire. Put `ops.json` in the server's working directory.
- With `--spawning` after the Azalea bot address, use an op on a fresh normal world with seed 42. The bot keeps still in creative, sets midnight and waits up to 30 seconds for a natural zombie. It checks for 300 ticks without a zombie on peaceful and 200 ticks with `spawn_mobs` disabled on normal. The `--mob`, `--zombie`, `--creeper` and `--skeleton` runs disable natural spawning before summoning their test mobs.
- With `--creeper` after the Azalea bot address, use an op on a fresh flat survival world. The bot sets Normal difficulty, checks that a creeper swells and explodes, and verifies the crater, damage and explosion packet. It then sprints away from a second swelling creeper and checks that it defuses beyond seven blocks.
- With `--nether` after the Azalea bot address, use an op on a fresh normal survival world. The bot clears a spot beside its spawn, builds an obsidian frame, lights it with flint and steel and walks in. It checks that it arrives in the Nether inside a new portal near its scaled position, steps out, walks back in and checks that it returns to the first portal. Run it against vanilla with structures off to compare the lines: with `PATINAMC_SEED=42` both arrive at -7.5 72.0 4.5.
- With `--recipe` after the Azalea bot address, use an op on a fresh flat survival world and a player name that hasn't joined it. The bot checks that the crafting table recipe arrives without a toast, that a log unlocks oak planks with one, that placing the planks recipe fills the 2x2 grid and crafts, that a shift-placed crafting table fills all four cells, that placing with nothing to hand gets a ghost recipe, and that `/recipe take` removes the entry. `--recipe-dump <file> <recipe folder>` (with `data/generated/data/minecraft/recipe`) gives every recipe one at a time and writes each book entry with its ids normalised; run it against vanilla and PatinaMC and diff the files. This Azalea can't read one smithing trim display, so that entry is missing from both.
- With `--enchant` after the Azalea bot address, use an op named `enchanter` on a fresh flat survival world. Run `python3 tools/enchantment-probe/fixture.py <test directory>` first to write the operator list and a player file with seed 42 and 34 levels. Run the server from that directory with its `world` subfolder as the world. The bot moves away from spawn, builds the table with 15 bookshelves, checks the offers and payment, repairs and renames its pickaxe, checks golden apple effect packets, checks whether Efficiency IV breaks sandstone on the start packet, and verifies the grindstone returns XP. The offline [enchantment probe](tools/enchantment-probe/README.md) checks the offer rolls, anvil prices and combat calculations against vanilla.
- With `--redstone` after the Azalea bot address, use an op on a fresh flat survival world. The bot builds away from spawn with `/setblock`. It pulls a lever and checks that a lamp lights through three wires and goes dark again, starts a two repeater clock and counts its switches, extends and retracts a sticky piston with a block on it and checks the block events, then presses a button beside TNT, moves away and checks the explosion packet and the crater.
- With `--skeleton` after the Azalea bot address, use an op on a fresh flat survival world. The bot sets Normal difficulty and midnight, summons a skeleton at range, watches it fire and takes an arrow hit. It gives itself a bow and arrows, shoots the skeleton dead and collects bones or XP.
- Run the server with `cargo run --release -p patinamc-server`. `PATINAMC_BIND`, `PATINAMC_MOTD`, `PATINAMC_VIEW_DISTANCE`, `PATINAMC_ONLINE_MODE` (default `true`), `PATINAMC_WORLD` (default `world`), `PATINAMC_LEVEL_TYPE` (`normal` or `flat`), `PATINAMC_SEED`, `PATINAMC_GENERATE_STRUCTURES` (default `true`, for a new world), `PATINAMC_WORLDGEN_THREADS`, `PATINAMC_GAMEMODE` (default `survival`) and `PATINAMC_TAB_STATS` (default `false`) override the defaults. Point `PATINAMC_WORLD` at a folder under /tmp for test runs.
- A chunk on disk that fails to load is shown empty and never saved, so the stored copy survives for repair. Don't change that to regenerate.
- Tests against a real vanilla world skip unless `PATINAMC_VANILLA_WORLD` points at a 26.3 world (and `PATINAMC_VANILLA_SAMPLES` at block samples for `blocks_match_vanilla_samples`). `PATINAMC_VANILLA_PLAYER` points at a player's `.dat` from such a world, saved in creative in the overworld, for the player file round trips. Test worlds stay under /tmp.
- To cover the entity NBT codecs with `PATINAMC_VANILLA_WORLD`, freeze ticks in a vanilla 26.3 test world, force-load a chunk, summon an item, an experience orb, a pig, a cow, a sheep, a chicken, a creeper and a mob with a passenger, then save and stop.
- Run `cargo xtask worlddiff --seed 42 --radius 8` for a headless vanilla comparison. See [World generation comparisons](docs/worlddiff.md) for slices, generation order checks, `--dimension the_nether` and `--structures`, which compares saved starts, references and the blocks inside each structure both worlds have.
- `tools/structure-probe/run.sh rings minecraft:strongholds 42` dumps the candidate chunks after the preferred biome search. The structure tests replay `rings.txt` under `PATINAMC_STRUCTURE_PROBE`.
- `tools/structure-probe/places.sh /tmp/probe monument` captures monument placement in flat and frozen seas, with guardian placement on Normal and Peaceful.
- `tools/structure-probe/places.sh /tmp/probe fortress` (or `bastion`, `fossil`, `nportal`) captures the Nether's structures on layered Nether terrain. `PROBE_DIMENSION=the_nether tools/structure-probe/run.sh starts 42 -96 -96 95 95 all pieces` dumps Nether starts for `starts/nether_42.txt`.
- `tools/structure-probe/places.sh /tmp/probe mansion` captures mansion foundations, room templates, chests and mobs. For larger start samples, `place` takes a range of seeds and can skip decoration with `none` as its chunk selection.
- `PATINAMC_STRUCTURE_PROBE` points the structure tests at `tools/structure-probe` dumps: starts over a wide area per seed, block states under every rotation and mirror, and placements on layered terrain. They skip without it. See the [structure probe](tools/structure-probe/README.md).
- A player file that fails to load is logged, the player starts afresh, and the file is never saved over that session, as with broken chunks. Saved item components PatinaMC has no protocol value for are kept as NBT and written back unchanged; clients don't see them.
- When bumping `MC_VERSION`, recheck the README's "Other servers" section against each project's README and update its date.
- Run `tools/fluid-probe/run.sh` in a fresh temporary directory to capture vanilla water and lava block states per tick. Set `PATINAMC_FLUID_TRACE` to the resulting `vanilla.txt` to compare the trace with PatinaMC. See [Fluid probe](tools/fluid-probe/README.md).
- Run `tools/redstone-probe/run.sh <directory>` to record every block change, block event, level event and sound of the circuits in `tools/redstone-probe/layouts.txt` on vanilla, in order. Set `PATINAMC_REDSTONE_TRACE` to its `vanilla.txt` when running `matches_vanilla_redstone_traces`; `PATINAMC_REDSTONE_ACTUAL` names a file for PatinaMC's own trace. Add a layout for anything new and record again. See the [redstone probe](tools/redstone-probe/README.md).
- `CARGO_BUILD_JOBS=2 cargo xtask redstone-bench` times the heavy circuits in `tools/redstone-probe/bench.txt` (a wire grid, a repeater array, a wall of pistons and observer chains) on PatinaMC and on vanilla, and prints the mean and 95th percentile per tick. Both run without players, so the figures are simulation cost and leave packets out. `--patinamc-only` skips Java.
- Run `tools/block-support-probe/run.sh` in a fresh temporary directory to capture vanilla plant support changes. Set `PATINAMC_BLOCK_SUPPORT_TRACE` to its `vanilla.txt` when running `matches_vanilla_block_support_trace`.
- No test may call Mojang's servers. Anything live is `#[ignore]`d.
- To read vanilla: decompile `data/server-<version>.jar` (the inner jar under `META-INF/versions/`) with Vineflower into a directory outside the repo.

## Versions and backports

- `main` always targets the newest Minecraft release. When a new release comes out, tag the last commit for the old one (`v26.3`), then bump `MC_VERSION`, run `cargo xtask datagen` and work through what breaks: the build scripts, the tests, the probes and `cargo xtask worlddiff` show where.
- Older versions live on long-lived branches named `mc/<version>` (`mc/26.2`), cut from main or from a version tag and adapted down. Each branch has its own `MC_VERSION`, generated data and probe output, and its AGENTS.md names its version.
- A change lands on main first, then gets cherry-picked to the version branches it applies to. Don't develop features on a version branch.
- Versions before 26.1 ship an obfuscated jar, so their probes need Mojang's mappings to run.
- Write code so a backport stays small:
  - Take packet ids, block state ids, registry order and anything else that changes between versions from generated data, never from constants in code.
  - Keep behaviour that differs between versions in one obvious place, not spread through the game code.
  - Probes and comparison tasks take the jar they run against, rather than assuming 26.3.

## RAM benchmark

Run `CARGO_BUILD_JOBS=2 cargo xtask ram` on Linux with Java 25, the server jar
from `cargo xtask datagen` and nightly Rust for Azbot. Set `PATINAMC_SERVER_JAR`
to reuse the jar from another checkout. Running the vanilla comparison accepts
Mojang's EULA for its temporary servers.

The default is three trials each with 0, 1 and 5 bots. Use `--runs 5` for more
repetitions, `--bots 1,5` to select scenarios, or `--patinamc-only` to skip Java
and the heap search. With `--patinamc-only`, `--structures` turns PatinaMC's
structures on, to measure what they cost. Each trial uses a fresh world under `/tmp`, offline
mode and both distances set to 10. The world is flat unless you pass
`--level normal` (with `--seed 42`, say; the default seed is 1). On flat worlds
vanilla uses the plains biome and matching bedrock, dirt and grass layers. Both
servers run with structures disabled and peaceful difficulty. The servers use loopback ports 25731 and 25732. The benchmark
removes its trial directories and stops its children on exit or Ctrl-C.

The bots teleport to fixed positions 12 chunks apart. A trial samples once
they are in place, have received the inner 13 by 13 chunks and four view-edge
chunks, and have seen no new chunks for 10 seconds. PatinaMC also waits for its
chunk count from the status line, which prints once per minute. RSS and peak RSS
are read from Linux `/proc`, so peak RSS includes startup and fresh terrain
generation. PatinaMC's per-chunk figure divides the increase in RSS by the
increase in loaded chunks from idle. PatinaMC also gets a settled reading 45
seconds later, once idle worldgen workers have dropped their scratch and trimmed
the heap; the settled per-chunk figure compares settled with settled, so fixed
worldgen growth shows up as the gap between the two per-chunk figures.

Vanilla runs with JVM defaults and with the smallest heap found at 32 MiB
resolution that passes the workload repeatedly. Allow several minutes for
the heap probes. The benchmark uses stock JVM ergonomics apart from the
reported `-Xmx` cap. Other jobs on a shared machine can affect timing and memory.
