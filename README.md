# ![Glowberry](docs/banner.svg)

A Minecraft Java Edition server written in Rust, built to use far less memory than vanilla and to be ready for ported mods.

It targets the Minecraft 26.4 client and is early: you can join with your Microsoft account, walk around vanilla's terrain, see other players and their skins, and chat. Survival is under way: digging, drops, health and hunger work, you can craft in the inventory and at a crafting table, the recipe book unlocks and fills in recipes as vanilla's does, chests and barrels hold items, and furnaces, blast furnaces and smokers cook items. Smelting, mining ores and killing mobs can award experience. New overworld chunks can contain pigs, cows, sheep and chickens. They wander, follow food and drop loot when killed. Players and mobs take suffocation damage when a solid block encloses their eyes, including sand or gravel that lands on them. Obsidian portals lead to the Nether and back. Stronghold portal frames and eyes of ender work, and travel to the End is available for testing. The world is saved in vanilla's format. If you want a server to play on today, see [Other servers](#other-servers).

## Running

Run the `glowberry` binary from the directory where you want the server files. On Linux it needs glibc 2.36 or newer. To accept the [Minecraft EULA](https://aka.ms/MinecraftEULA), set `eula=true` in the working directory's `eula.txt` or start with `GLOWBERRY_EULA=true`.

After checking the EULA, Glowberry downloads and verifies Mojang's Minecraft 26.4 server jar in `cache/26.4/server.jar` when it needs to bake content images. It checks the EULA and the images on every start. Java is needed for datagen when building Glowberry from a checkout. Release builds carry the reports needed for compiling mods.

Set `GLOWBERRY_SERVER_JAR` to use a local copy of the pinned jar, or `GLOWBERRY_CACHE` to move the cache. `glowberry bake` prepares the images and exits without opening a world. It also accepts `--jar <path>`.

To build from source, install Rust using the pinned toolchain and Java 25, then run:

```sh
cargo xtask datagen
cargo build --release -p glowberry-server
```

This builds `target/release/glowberry`. In a checkout, `cargo run --release -p glowberry-server` uses `data/generated` by default. When running the binary directly, set `GLOWBERRY_DATA_DIR="$PWD/data/generated"` to use that directory.

On first start Glowberry writes `server.properties` in its working directory with the defaults for the settings it supports. It adds missing settings on later starts, keeps unknown entries and logs each unknown key once per start.

| Property | Default | Environment override |
| --- | --- | --- |
| `server-ip`, `server-port` | Blank IP (all IPv4 interfaces), `25565` | `GLOWBERRY_BIND` takes an IP and port |
| `motd`, `status-contact-details` | `A Minecraft Server`, no contact text | `GLOWBERRY_MOTD`, `GLOWBERRY_CONTACT` |
| `view-distance`, `simulation-distance` | `10` each, both accept 2 to 32 chunks | `GLOWBERRY_VIEW_DISTANCE` |
| `online-mode`, `white-list` | `true` each | `GLOWBERRY_ONLINE_MODE`, `GLOWBERRY_WHITELIST` |
| `level-name` | `world` | `GLOWBERRY_WORLD` |
| `level-type`, `level-seed`, `generate-structures` | `minecraft:normal`, random seed, `true` | `GLOWBERRY_LEVEL_TYPE`, `GLOWBERRY_SEED`, `GLOWBERRY_GENERATE_STRUCTURES` |
| `gamemode` | `survival` | `GLOWBERRY_GAMEMODE` |
| `difficulty` | `easy` | |
| `max-players` | `20` | |
| `spawn-protection` | `16` blocks around Overworld spawn with operators present. `0` disables it | |
| `network-compression-threshold` | `256` bytes. A negative value disables compression | |
| `connection-burst` | `8` connections per address before throttling. `0` disables the per-address throttle and pending connection cap | `GLOWBERRY_CONNECTION_BURST` |

Online mode checks players with Mojang's session server. Set `online-mode=false` for offline UUIDs and no account checks. With the whitelist enabled, add allowed players to `whitelist.json` or set `white-list=false` to allow players without an entry. Operators can join either way. Changes from `/difficulty` and `/whitelist on` or `off` are saved to the file. If a write fails, the server logs a warning and uses the settings for the current session. Environment overrides apply on each start and are kept out of the file.

Choose `minecraft:normal` or `minecraft:flat` for new worlds. The seed can be a number or text, which is hashed. Existing worlds keep their generation settings. Players who have already joined keep their game mode. Use `/gamemode` to change it.

These settings use environment variables.

- `GLOWBERRY_EXPERIMENTAL_END=true` enables travel to the End for testing. It is off by default until terrain generation lands.
- `GLOWBERRY_WORLDGEN_THREADS` sets the number of terrain workers, a quarter of the cores (one to four) by default.
- `GLOWBERRY_TAB_STATS=true` shows tick time, chunk generation and memory under the player list.

The Release build workflow checks Linux x86_64 builds of `glowberry` and its sibling plugin compiler `glowberry-plugc`. It runs manually and for `v*` tags using a fixed Rust version. It generates vanilla data for the build and keeps both binaries on the runner. The server uses the generated data for built-in tables such as protocol ids, block states, item properties and biome parameter lists.

Glowberry keeps its world in vanilla's 26.4 Anvil layout. It opens worlds saved by vanilla 26.4 and vanilla opens Glowberry's. A folder without a `level.dat` becomes a new world, spawning where vanilla would for its seed. Worlds from older versions can't be opened yet: vanilla's own upgrade leaves every finished chunk waiting for its biomes to be worked out again, which Glowberry doesn't do yet. It shows those chunks empty and never saves over them.

Farm animals, villagers, zombies, frostbite, creepers, skeletons, strays, spiders, cave spiders, endermen, piglins, piglin brutes, zombified piglins, hoglins, zoglins, arrows, ice balls, falling blocks, dropped items and experience orbs load and save in each dimension's vanilla entity regions. Unsupported entities and passenger trees stay in the world files for vanilla to load again.

Use `/summon pig`, `/summon cow`, `/summon sheep` or `/summon chicken`. The command accepts vanilla coordinates and optional SNBT, including `/summon sheep ~ ~ ~ {Color:14b}`. Chickens lay eggs and sheep can be sheared. Feed two adults of the same species to breed them and earn experience. Babies follow adults of their species and grow faster when fed. Farm animals plan ground routes when wandering, fleeing or following a target. They can go around walls, jump up a block and pass through open doors.

`/summon zombie` adds a hostile mob. Zombies pursue survival and adventure players, deal melee damage based on difficulty and armour, and burn in daylight if exposed. A helmet protects them while it lasts. Peaceful removes zombies. Use `/summon zombie ~ ~ ~ {IsBaby:1b}` for a faster, smaller zombie. Zombies drop rotten flesh and can drop iron, carrots or potatoes on a player kill.

`/summon creeper` adds a creeper. It swells within three blocks of its target and defuses beyond seven blocks or out of sight. Flint and steel and fire charges ignite the fuse. Use `/summon creeper ~ ~ ~ {powered:1b}` for a charged creeper. Blasts damage and push entities based on distance and cover. The `mob_griefing` rule controls whether they break blocks, and `mob_explosion_drop_decay` controls whether block drops survive. Creepers killed before detonation drop gunpowder and award experience on player kills.

`/summon blaze` adds a blaze. It hovers, charges and fires small fireballs that set fire to what they hit, takes damage from water and drops blaze rods and experience. `/summon wither_skeleton` adds a wither skeleton, whose blows wither the player, and `/summon magma_cube` adds a magma cube that hops, bites and splits into smaller ones when killed, and drops magma cream.

`/summon ghast` adds a flying ghast. Its face changes when it charges a shot in sight of a player. Hit the large fireball to send it in the direction you are facing. A returned shot kills the ghast and can earn the Tears music disc, along with its normal drops and experience. Its explosions damage entities and can break and ignite blocks when `mob_griefing` is on. Ghasts spawn in Nether wastes, soul sand valleys and basalt deltas.

`/summon strider` adds a strider. It walks on lava, shivers and moves more slowly on land, and follows and breeds with warped fungus. Adults can be saddled and drop their saddle on death. Striders spawn in open lava columns throughout the Nether. Player riding and natural strider jockeys still need passenger support.

`/summon skeleton` and `/summon stray` add bow-wielding hostiles. They approach, strafe and shoot, burn in daylight and drop bones, arrows and sometimes their bow. Players can draw and release bows, use Infinity with ordinary arrows, and retrieve eligible arrows from blocks. `/summon arrow` accepts vanilla arrow NBT. Stray arrows inflict Slowness.

Frostbite spawn in cold biomes, throw held ice balls and inflict Freezing with melee hits. Players can throw ice balls too. Zombies convert to frostbite in powder snow, and frostbite turn back into zombies after submersion.

`/summon spider` adds a spider. It hunts only in the dark, but bites back in daylight once hit, and sometimes gives up the chase in bright light. It climbs any wall it walks into, leaps at players two to four blocks away and can't be poisoned. Spiders drop string, and spider eyes on a player kill. `/summon cave_spider` adds the smaller cave spider, whose bite poisons on Normal and Hard; dungeon and mineshaft spawners spawn them, and they spawn naturally in sulfur caves. Spider jockeys are still to come.

`/summon enderman` adds an enderman. Look at its head and it turns on you a moment later, screaming, unless you wear a carved pumpkin. It holds still while you keep looking from within 16 blocks, teleports away from a close stare and teleports towards a player it can't reach. It dodges arrows and fireballs by teleporting, teleports after most other hurts, takes damage in water and rain, and in bright daylight under open sky gives up its target and teleports away. With `mob_griefing` on it picks up and puts down the blocks in `enderman_holdable`. One carrying a block never despawns, and drops the block with its ender pearl. Endermen spawn naturally in the overworld's dark and in the Nether's wastes, soul sand valleys and warped forests. They can also spawn on suitable blocks placed in the End.

`/summon villager` adds a villager, and villages' own villagers come alive with their chunk. Use one to open its trades: offers follow its profession and level, prices move with demand and the gossip about you, and trading levels it up. Unemployed villagers claim a free job site within 48 blocks and take its profession. Villagers keep to vanilla's daily schedule: they work and restock at their job site, gather at a bell, sleep in a bed they have claimed at night, open wooden doors on their way and run from zombies. Villagers pick up and share food. Two adults with enough food can breed if they can reach a spare bed for their baby. Babies grow up after 20 minutes and refuse trades in the meantime. Iron golems, zombie villagers, raids and wandering traders are still to come.

Farm animals, zombies, frostbite, creepers, skeletons, strays, spiders, cave spiders and endermen spawn during play using the loaded biome's weighted packs, mob caps and overworld placement rules. Farm animals get a pass every 400 game ticks. Peaceful and `/gamerule spawn_monsters false` stop natural hostile spawns. The Nether has the same passes with its own light rules, and the wastes, valleys and deltas spawn the mobs Glowberry has. `/gamerule spawn_mobs false` turns off the whole pass. See the [mob probe](tools/mob-probe/README.md#natural-spawning) for the observed spawn rates and remaining differences.

Players and supported mobs keep their status effects in the vanilla save format, including weaker effects queued beneath a stronger one. Operators can use `/effect give` and `/effect clear`. Golden apples, pufferfish, spider eyes, rotten flesh and suspicious stew apply their effects when eaten.

Enchanting tables count nearby bookshelves and roll their offers from the player's saved enchantment seed. Anvils repair and combine gear and books, and rename items. Grindstones remove non-curse enchantments and return experience. Combat, mining and equipment use the effect components in the vanilla enchantment registry.

Plants and fixtures respond when their support goes. Crops and attached faces update at once, and cane, cactus, bamboo stalks and kelp collapse one segment per tick. Blocks use their normal loot tables, and water remains where a waterlogged plant or a kelp segment breaks.

Redstone runs in vanilla's order, tick for tick. Wire, torches, repeaters, comparators, levers, buttons, pressure plates, tripwire, daylight detectors, lamps, redstone blocks, target blocks, note blocks and trapped chests carry and switch power. Pistons and sticky pistons push up to 12 blocks, with slime, honey and quasi-connectivity, and observers watch for changes. Powered and activator rails light along their line, and a rail junction switches with power. Dispensers shoot arrows, prime TNT and throw other items out, and droppers pass items into the container they face. Hoppers move items between containers, collect dropped stacks and lock when powered. Transfers involving brewing stands, composters, crafters, decorated pots, chiseled bookshelves, jukeboxes, shelves and minecarts are still to come. Pistons that break shulker boxes currently lose the contents. Doors, trapdoors and fence gates open when powered, and powered TNT primes, falls and explodes. Comparators read chests, barrels, hoppers, furnaces, dispensers, droppers, shulker boxes, cakes, composters and cauldrons. The [redstone probe](tools/redstone-probe/README.md) records vanilla's block changes in order, and Glowberry has to reproduce them exactly, so clocks and piston timings behave as they do there. `cargo xtask redstone-bench` times heavy circuits on both servers. A daylight detector follows vanilla through the day and in settled rain and thunder, but can step a few ticks apart from it while the weather fades in or out. Detector rails and pistons pushing entities are still to come.

Sand, gravel, anvils and other gravity blocks fall after a support check. Concrete powder hardens in water, unsupported hanging spikes detach, and anvils can injure mobs and players and chip on impact. Natural leaves recalculate their distance from logs and decay with their usual drops when random ticks reach them. Leaves placed by players are persistent.

Brittle ice cracks underfoot. Strays and frostbite cross it safely. Icicles can grow from packed ice and drop when their support breaks or their tips warm up. Ice crystals break when their support goes and leave any water they held.

The terrain probes compare biomes, terrain shape, aquifers, ore veins, surface layers, badlands pillars and icebergs against vanilla. Glowberry also generates caves, canyons, ores, trees, flowers, plants, lush and dripstone caves, lakes, springs and snow. Finished worlds still have block-state differences when both servers decorate the same area in the same order. Kelp, coral, geodes, sculk and dungeons are placed too. Dungeon chests roll their loot when first opened or broken, and spawners show their mob in the cage and spawn it, with vanilla's delays, range and nearby cap, for the mobs Glowberry has. Generated bee nests keep their bees. After features and lighting, new normal chunks get their original farm animals, including biome variants, sheep colours and occasional babies. Superflat worlds skip this generation step, as vanilla does. Fossils are buried, the large icebergs float in frozen oceans and ice spikes stand in their biome. Igloos, with their basements, swamp huts, buried treasure, desert pyramids, jungle temples, shipwrecks, at sea and beached, ocean ruins, cold and warm, alone or in clusters, and ruined portals, on the surface, on the sea floor, sunk in sand or buried, use vanilla’s placement and chest loot seeding. The structure comparisons track remaining block-state differences. Their villagers come alive with the chunk, and their witch, cat, zombie villager and drowned are saved for when Glowberry has those mobs, and the hostile ones stay away on peaceful. Villages, pillager outposts, trail ruins, ancient cities and trial chambers assemble from their jigsaw pools. Villages can generate abandoned. Their pieces shape the terrain, and village streets follow the ground after it is generated. Trail ruins carry seeded archaeology loot in their suspicious gravel. Trial chambers save their chosen spawner configurations, vaults and loot seeds. Strongholds generate in rings with libraries, seeded chests and a silverfish spawner in every portal room. Mineshafts extend through the overworld and badlands with timber bridges, rails, cave spider spawners and seeded chest minecarts. Ocean monuments have flooded rooms, sponge chambers, a gold vault and saved elder guardians. Woodland mansions have branching corridors, hidden rooms, loot chests and cobblestone foundations. All 18 abandoned camp variants use the jigsaw pools for their tents, loot and surrounding vegetation. `GLOWBERRY_GENERATE_STRUCTURES=false` makes a world without structures. Water and lava flow in the overworld, falling, filling waterlogged blocks and mixing into stone, cobblestone or obsidian, and a new spring starts flowing once its chunk ticks. Magma and soul sand turn water sources into bubble columns, including in newly generated terrain. The currents move items, experience orbs, mobs and players. Buckets collect water and lava sources, including bubble columns, drain waterlogged blocks, pick up powder snow and place their contents. Buckets of aquatic mobs place water. Releasing bucketed mobs is still to come. Cauldrons take water, lava and powder snow buckets. Bottles draw and return one water level, and washing dyed leather, banners and shulker boxes uses a water level. Rain, snow and pointed dripstone fill cauldrons. Pointed dripstone also dries mud above it into clay in the overworld. Water puts out burning entities and lava burns them. `cargo xtask worlddiff --exact-order` compares a patch of Glowberry's world with vanilla's using the same decoration order ([how](docs/worlddiff.md)). Chunks are saved finished, as vanilla saves its own, so the ones generated now will never gain what's missing; vanilla opening the world generates the same terrain, with all of it, wherever Glowberry hasn't been. Normal and flat worlds are supported; Glowberry won't open a world of any other type.

Light an obsidian frame with flint and steel or a fire charge and it becomes a nether portal, from two by three blocks up to 21 a side. Standing in it takes you to the Nether after vanilla's delay (at once in creative), at an eighth of your coordinates. You come out of the nearest portal within 16 blocks there, or 128 in the overworld. If there is none, a new one is built where vanilla would put it: on the nearest ground with room, or on an obsidian platform of its own. Breaking the frame puts the portal out. The Nether generates its wastes, both forests, soul sand valleys and basalt deltas with their caves, lava, glowstone, fungi, vines, basalt columns and ores. Fortresses, bastion remnants, Nether fossils and ruined portals generate too. The patches compared so far match vanilla block for block, with and without structures ([numbers](docs/worlddiff.md#the-nether)). A fortress's blaze spawners run, and blazes, zombified piglins, wither skeletons, skeletons and magma cubes spawn naturally inside its pieces. Outside, piglins, zombified piglins, hoglins and magma cubes spawn according to the biome. Bastion piglins, brutes and hoglins are live, including those already saved in existing chunks. Only players go through portals, lava flows at its overworld pace and water doesn't boil away. The Nether takes memory only while someone is in it: it opens with the first traveller and closes half a minute after the last one leaves.

Fill all twelve inward-facing frames of a stronghold portal with eyes of ender to open it. Throw an eye in the overworld to see which way to go. It flies towards the nearest stronghold in a normal world with structures enabled, then drops or shatters. With `GLOWBERRY_EXPERIMENTAL_END=true`, stepping into the portal takes you to the obsidian arrival platform in the End. An exit portal returns you to your respawn point and shows the credits on your first trip back. The End opens on demand like the Nether.

Use the temporary End switch on a test world. New End chunks generate as void outside the arrival platform. An operator can place an exit portal with `/setblock`. Saved void chunks will stay void when terrain generation arrives. Terrain, features and the dragon fight are still to come.

Piglins attack players without gold armour. Opening a chest in sight or mining gold nearby can anger them even through gold armour. Give an adult a gold ingot or drop one nearby and it will admire it before throwing back a reward from the vanilla barter table. Brutes wield golden axes and return to their posts. Zombified piglins start neutral, alert their neighbours when attacked and can drop rotten flesh, gold nuggets or gold ingots. Hoglins toss targets into the air, avoid warped fungus and breed when fed crimson fungus. Hoglins become zoglins after 301 ticks in the Overworld, and piglins and brutes become zombified piglins.

## Compiled mods

Install a trusted Rust mod crate in `mods/` beside the world. Glowberry compiles it with Cargo, caches the resulting server in `mods/.build/` and starts it automatically. Run `glowberry build` to prepare the binary separately. Set `GLOWBERRY_AUTO_BUILD=false` to require that step before startup.

To try [Timber](examples/mods/timber) with a local Glowberry build, run the following from the checkout after datagen.

```sh
mkdir -p run/mods
cp -R examples/mods/timber run/mods/
cd run
GLOWBERRY_SOURCE="$(realpath ..)" GLOWBERRY_EULA=true ../target/release/glowberry
```

Timber fells connected natural logs when you sneak and break one with an axe. It also adds a furnace recipe that turns rotten flesh into leather. See [Extensibility](docs/extensibility.md#3-mods) for the manifest, API and supported data files.

## Plugins

Put ABI v1 `.wasm` files in a `plugins/` folder in the server's working directory. Install the matching `glowberry-plugc` binary beside `glowberry`. On startup the server uses the helper to compile new files and keeps the results in its private `plugins/.cache/` directory. Keep that directory under the server user's exclusive control. Install plugins as `.wasm` and leave cache creation to the server.

`/rtp` is the example plugin. It sends a level 2 operator to a random spot at y 150, within 10,000 blocks of the origin on each axis, keeping their facing. To build and install it from this checkout:

```sh
cargo build --release --locked --manifest-path tools/glowberry-plugc/Cargo.toml --target-dir target
rustup target add wasm32-unknown-unknown
cargo build --release --locked --target wasm32-unknown-unknown -p glowberry-rtp
mkdir -p plugins
cp target/wasm32-unknown-unknown/release/rtp.wasm plugins/
```

Start the server as above. A level 4 operator can run `/glowberry reload rtp` to install or replace it while the server is running. To unload it, remove `rtp.wasm` and run the same command. The `plugins` Cargo feature is enabled by default. Build `glowberry-server` with `--no-default-features` for a server without the runtime. See the [plugin ABI and limits](docs/extensibility.md#2-plugins).

## Data packs

Glowberry finds directory and ZIP data packs in the world's `datapacks/` folder and in the server's `mods/` folder. It reports their contents at startup while support for loading those resources is in development. The server refuses packs that could change world generation. `/datapack list` shows the enabled and available packs found at startup.

A pack that changes world generation or adds a dimension stops the world from opening, and so does a world vanilla made with an experiment turned on. Glowberry would generate vanilla terrain into that world, and the seams would stay. Take the pack out of its folder to start without it. Loading tags, recipes and loot tables from packs is [planned in stages](docs/extensibility.md#data-packs).

## Why the data step

Glowberry's own code is MIT. `cargo xtask datagen` runs Mojang's data generator on your machine and extracts the structure templates Glowberry uses. The build uses that local data for its static tables. Glowberry also bakes content such as registry payloads, recipe displays and world generation definitions into a local cache.

## Why Glowberry exists

My homelab is a tower cobbled (haha) together from second-hand machines I bought off eBay and Facebook Marketplace. RAM is always the first thing to run out, and it isn't cheap at the moment. Every vanilla Minecraft server I host sits on most of a gigabyte before anyone even joins. Almost none of that is the game itself. It's the JVM and an object-heavy design. Paper and Purpur are fast and well tuned, but they're built on vanilla's code, so the same floor sits under them. Getting below it meant starting from scratch.

I started Glowberry to find out how small a Minecraft server can get when you build it around memory. My priorities, in order: low RAM, then speed, then vanilla behaviour, without giving that last one up. On a flat world, Glowberry sits at about 6 MiB idle and 12 MiB with one player, compared to vanilla's 651 MiB and 880 MiB. It accepts players in under a tenth of a second, whereas vanilla takes about 10 seconds. In our tests it also filled a new player's view about five times faster than vanilla, though to be fair vanilla does more work per chunk today.

Glowberry reads and writes vanilla 26.4 world and player files. It aims to match what players observe in vanilla. For example, the lighting tests compare light levels, and the world comparison reports block differences after terrain generation and decoration.

## Other servers

Glowberry is one of several Minecraft servers written in Rust, and some of them are much further along. I looked at the ones below on 2026-12-06, going by each project's README and GitHub page. I haven't run any of them, and the only server I've measured Glowberry against is vanilla, so I can't tell you which is lighter or faster.

Others do things Glowberry does not, and one of them may suit you better:

- **The whole game, today.** [Paper](https://papermc.io) or [Purpur](https://purpurmc.org) with their plugins, [Fabric](https://fabricmc.net) or [NeoForge](https://neoforged.net) for mods. If your machine has the RAM, run one of these. Glowberry's survival is only just getting started.
- **A Rust server with far more of the game in it.** [Pumpkin](https://github.com/Pumpkin-MC/Pumpkin) has inventories, hunger, mobs and a plugin API, ships prebuilt binaries and is adding Bedrock.
- **Vanilla's full world generation.** [SteelMC](https://github.com/Steel-Foundation/SteelMC) tests its terrain block for block against vanilla in all three dimensions. Glowberry generates the overworld and the Nether, and still has differences in finished overworld chunks. Newly generated End chunks are temporarily void.
- **Speed and easy setup.** [Temper](https://github.com/temper-mc/temper), which started as a fork of [FerrumC](https://github.com/ferrumc-rs/ferrumc).
- **Your own game instead of vanilla's.** [Valence](https://github.com/valence-rs/valence) in Rust or [Minestom](https://minestom.net) in Java. Both give you the parts and leave the rules to you.
- **Redstone computers.** [MCHPRS](https://github.com/MCHPR/MCHPRS) compiles redstone and runs each plot on its own thread.

Where Glowberry differs, as far as I could tell:

- **Memory first.** I built it for a homelab of second-hand machines, where RAM runs out before anything else. When memory and speed pull in different directions, memory wins. Temper and FerrumC list low memory among their goals too.
- **MIT.** You can use it in anything, open or closed. Pumpkin and Temper are GPL and SteelMC is AGPL, which keeps work built on them open. If you're only running a server it makes no difference; if you're building on the code, pick whichever fits what you're doing.
- **Ported mods.** Glowberry runs sandboxed WASM plugins today, as [Feather](https://github.com/feather-rs/feather) did years ago. The [mod design](docs/extensibility.md#3-mods) calls for Java mods to be ported as Rust crates that register the same way vanilla's own content does.

This will go out of date. If I've got your project wrong, or it has moved on, open an issue and I'll fix it.

## AI in the loop

A Minecraft server is a huge project for one person. You have the network protocol, world storage, lighting, terrain generation, survival, commands, and all the odd edge cases vanilla has built up over the years. I've been writing software for over a decade, starting with Python Discord bots as a teenager back in 2015, and even so I couldn't build all of this by hand on my own. Coding agents write most of the code here under my direction.

I use pull requests, review agents and CI to check changes. The tests compare wire bytes, block states, light values and generated chunks against vanilla. The probes run Mojang's server locally as a black box and record what it does. Licence audits flagged code in world generation, lighting, world spawn selection, villager restocking and the protocol, as well as wording in the login logs. The terrain rewrites, light occlusion and the world spawn search were checked against the black-box probes. The project rules prohibit copying or translating Mojang's code. I also test in the vanilla client alongside the Azalea bot.

If you spot anything that looks copied from vanilla or another project, please open an issue.

## Licence

MIT. See [LICENSE](LICENSE).
