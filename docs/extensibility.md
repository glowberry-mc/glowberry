# Extensibility

Glowberry supports WASM plugins and compiled Rust mods for vanilla clients. Section 7 lists what the wider APIs still need.

- **Plugins** react to events and act through a narrow API. They are untrusted, sandboxed, capped and hot reloadable. Vanilla clients connect unchanged.
- **Mods** are trusted Rust crates in `mods/`. Glowberry builds a server with them linked in. The mod API lets them react to player block breaks and nearby game events, and their data can add recipes and change supported tags, loot and world generation.

## 1. Recommendations

1. **Plugins run as WASM on Wasmtime, loaded precompiled.** The server links the Wasmtime runtime. A helper binary compiles `plugins/*.wasm` to a cached `.cwasm` in a child process. Prototype measurements were about 0.5 MiB of RSS for the runtime and first plugin, about 20 KiB per further instance and 46 ns per event. The engine is created on demand.
2. **The plugin ABI is plain core WASM**: one export per event, scalar arguments, strings as pointer and length. No component model. wasmi can run the same plugins if the helper binary ever becomes a nuisance.
3. **Events fire at fixed points on the game thread, and plugin writes are queued.** A handler may cancel before the action runs. Its queued writes apply after the triggering action in handler order. Vanilla actions keep their existing order.
4. **Mods are Rust crates in `mods/`, compiled into the server.** An admin drops a mod in and starts the server. `glowberry` sees that the set of mods has changed, builds a server with them linked in, caches it under a hash of the set and runs it. Calls are native, static facts are in rodata, and there is no dynamic library ABI and no WASM for mods. Building a mod needs Rust and Cargo, plus JDK 25 to generate any missing vanilla inputs. A cached mod build can run on a machine without a toolchain.
5. **Mods compile against `glowberry-mod-api`, a versioned crate, never against the server.** It is a self-contained leaf with its own id types, so the server's internals can change in any release without breaking a mod.
6. **Mod data follows the same split as vanilla's.** Build scripts write merged tag facts to rodata. The existing bakers combine mod content with vanilla in the content images. Recipe matching and unlock tables still compile from the same inputs as the baked displays.
7. **Data packs load without a build.** A pack in `mods/` or in the world's `datapacks/` is an overlay on the baked tables, built at startup and on `/reload` only when there is a pack beyond the built-in ones. No packs, no heap. What a pack holds that Glowberry can't apply is reported, never ignored silently.
8. **Compiled mods are trusted native code.** Cargo build scripts and linked mod code run with the server account's permissions. The server hashes each installed mod when it selects a build.
9. **Three client tiers are planned.** Tier A is implemented.
   - A, data only: vanilla clients, nothing to map.
   - B, server-side content: real blocks and items on the server, each mapped to a vanilla stand-in on the wire (as Polymer does). Vanilla clients, with an optional resource pack.
   - C, client mod required: a Fabric client with the original Java mod. Glowberry speaks Fabric's registry sync. A server with any tier C mod refuses clients without it, so every client sees the same bytes and broadcasts are still encoded once.
10. **Shared machinery: one event bus, one command dispatcher, one set of registries.** Mods use them natively; plugins see a narrow, versioned slice.

## 2. Plugins

### ABI v1

Each `plugins/<id>.wasm` file defines one plugin. Plugin ids and command names are 1 to 32 ASCII characters drawn from lowercase letters, digits, underscores and hyphens. Wasmtime loads core WebAssembly. The host supplies just the `glowberry` imports below. Players are identified by their entity id. An action can target the current handler's player.

| Export | WASM signature | When called |
| --- | --- | --- |
| `glowberry_abi` | `() -> i32` | Required at load. Returns `1`. |
| `glowberry_init` | `() -> ()` | Optional. Runs once after version checking. |
| `glowberry_command` | `(player: i32, handler: i32) -> ()` | Required when a plugin registers a command. The handler number is the one supplied at registration. |
| `glowberry_buffer` | `(len: i32) -> i32` | Required for `on_chat`. Returns the offset of a writable buffer in the exported `memory`. |
| `on_chat` | `(player: i32, ptr: i32, len: i32) -> i32` | Optional. Fires after chat validation, before relay. Returns `0` to continue or `1` to cancel. |
| `glowberry_client_buffer` | `() -> i32` | Required for `on_client`. Returns a writable buffer of 5,376 bytes. |
| `on_client` | `(player: i32, kind: i32, key_len: i32, len: i32) -> ()` | Optional pack or cookie reply. |
| `memory` | wasm32 linear memory | Required when passing strings in either direction. |

String pointers and lengths are unsigned byte offsets and byte counts in linear memory, passed as `i32` values. The host checks bounds and UTF-8. The buffer handed to `on_chat` is valid during that call. Mutating imports return `0` when accepted or `1` when rejected.

| Import in `glowberry` | WASM signature | Effect |
| --- | --- | --- |
| `register_command` | `(ptr: i32, len: i32, level: i32, handler: i32) -> i32` | Registers a literal command during `glowberry_init`. The required op level is 0 to 4. |
| `random_f64` | `() -> f64` | Samples uniformly in [0, 1) from a random source per plugin. |
| `teleport` | `(player: i32, x: f64, y: f64, z: f64, feedback: i32) -> i32` | Queues an absolute teleport through the server's existing path, preserving rotation. Set `feedback` to `1` for vanilla's translated command feedback or `0` for silence. The same coordinate limits and feedback rule as `/teleport` apply. |
| `client_update` | `(player: i32, kind: i32, key: i32, key_len: i32, value: i32, value_len: i32) -> i32` | Queues a client update. The two byte slices are described below. |
| `send_message` | `(player: i32, ptr: i32, len: i32) -> i32` | Queues a plain system message. |

The [Rust guest crate](../crates/glowberry-plugin) wraps these imports and exports. [The RTP example](../examples/rtp) shows how to register and run a command. [Running Glowberry](running.md#plugins) gives the build and install commands. The example is shipped as source, so admins choose whether to install it.

### Client updates

Only an extension starts a change. The [client configuration example](../crates/glowberry-plugin/examples/client_config.rs) registers a test command and uses the Rust guest's `client` handler. The optional imports and exports extend ABI v1. A successful import queues a validated action. At dispatch the server skips duplicate outstanding requests, actions beyond the connection limits and switches while a question is outstanding or the player's file is unreadable.

| Kind | Key | Value |
| --- | --- | --- |
| 0 or 1 | 16 UUID bytes in network order | Optional (0) or required (1) pack. HTTP or HTTPS URL, NUL, SHA-1 or empty string, optionally NUL and a plain text prompt |
| 2 | UUID bytes or empty for all packs | Empty |
| 3 | Namespaced cookie key | Binary cookie |
| 4 | Namespaced cookie key | Empty |
| 5 | Empty | Report details as alternating keys and values, each terminated by NUL. Empty clears the details |
| 6 | Empty | Empty. Return to configuration and run subsequent client updates there |

Strings are UTF-8. URLs take up to 2,048 bytes, hashes 40 hexadecimal digits, prompts 1,024 bytes, cookie keys 256 bytes and cookies 5,120 bytes. A report has at most 32 distinct keys of up to 128 bytes and values of up to 1,024 bytes. The complete guest value slice is capped at 5,120 bytes. A player can have 16 packs and 16 cookies awaiting replies. A switch can queue 16 updates. Each callback has the usual action and fuel limits.

The host writes the key followed by the value to `glowberry_client_buffer`. The last argument to `on_client` counts both together. Pack replies have a UUID key, empty value and kind 0 to 7 for loaded, declined, download failed, accepted, downloaded, invalid URL, reload failed and discarded respectively. Cookie replies have a UTF-8 key and kind 8 for missing or 9 for present, including an empty value. Only the requesting plugin instance gets the reply. Reloading a plugin drops its interest in old requests.

Native mods use `Registrar::on_client` in `glowberry-mod-api` 0.1.1. Keep the returned handle to send actions from an existing break hook through `BlockBreak::client`. The callback gets the player's UUID, a `ClientEvent` and a function that submits a `ClientAction`. Start work on `Joined`, handle `Pack` and `Cookie` replies and distinguish a return with `Returned`. Configuration replies are delivered on return to play. On a failed configuration, callbacks can observe replies and attempts to change the player return refusal.

The switch applies to the whole connection. Once one extension queues it, updates from any extension before departure run during configuration in queue order. Empty slices need no exported memory.

### Events and queued actions

The game thread calls chat handlers by plugin file name. The first cancellation stops dispatch and suppresses the chat packet. Accepting a message sends it through the existing vanilla chat path. Successful handlers' queued actions are applied after that decision, in handler order. A plugin command likewise applies its writes after the callback returns. If a callback traps, the server drops its writes, logs the trap, unloads the plugin and resends command trees.

The chat fire site tests a subscription bit before calling the host. When the plugin folder is missing or empty there is no engine, store, compiler child or plugin thread. The dispatcher also works for an empty plugin set, so an operator can load the first plugin while the server is running. The default build still maps some file-backed code pages at startup. A build with `--no-default-features` leaves the runtime out entirely.

### Planned events and actions

Chat gives ABI v1 a testable cancellation path without freezing block, inventory or entity layouts. Add other events as plugins need them.

| Proposed event | Fire site | Effect of cancellation |
| --- | --- | --- |
| `on_join(player)` | After the player joins | Suppress the join message |
| `on_leave(player)` | Before removal | Suppress the leave message |
| `on_command(player, text)` | Before parsing | Swallow the command |
| `on_block_break(player, pos, state)` | After validation, before the write | Send the unchanged block to the client |
| `on_block_place(player, pos, state, hand)` | Once the placement state is chosen | Leave the block unchanged and correct client prediction |
| `on_interact(player, pos, face, hand)` | Before right click handling | Skip the interaction |
| `on_damage(victim, amount, type)` | Before health changes | Skip the damage |
| `on_tick(tick)` | Start of the tick before `world.tick()` | No cancellation |

Block events are for direct player actions. The existing neighbour and fluid update order stays inside each action. Future queued block writes would use [`BlockWorld::set_block`](../crates/glowberry-block-updates/src/block/level.rs) to get the normal updates. Possible additions include world reads, block writes, item grants, sounds, permission checks, logging and per-plugin storage.

### Runtime

Measured on a shared x86-64 Linux machine in a standalone process: Wasmtime 51.0.1, wasmi 2.0.5, Luau through mlua 0.12.3. The plugin counts block breaks per player in a hash map, calls back into the host once per event and formats a message every thousandth; the WASM build is a 20 KB Rust guest with `std`. RSS is from `smaps_rollup`, and "private" is its anonymous part.

| Runtime | Binary | RSS, runtime and first plugin | Of which private | Per further instance | Per event |
| --- | --- | --- | --- | --- | --- |
| Wasmtime, runtime only, precompiled plugin | +0.9 MB | +0.54 MiB | 56 KiB | 23 KiB | 46 ns |
| Wasmtime with Cranelift in process | +11.5 MB | +8.6 MiB | 1.4 MiB | 16 KiB | 47 ns |
| wasmi (interpreter) | +2.4 MB | +1.4 MiB | 200 KiB | 94 KiB | 272 ns |
| Luau | +1.9 MB | +0.5 MiB, on a baseline 3 MiB higher from the C++ runtime | 264 KiB | 208 KiB | 273 ns |
| Native `cdylib` | 0 | 0 | 0 | The library | A call |

A second, different plugin also maps its own code: about 0.3 MiB for Wasmtime (a 78 KB `.cwasm`, file backed) and about 0.7 MiB for wasmi. For scale, an idle Glowberry is 8.4 MiB.

**Runtime implementation.** The separate `glowberry-plugc` workspace keeps Cranelift out of production server builds. The server invokes the sibling executable with source bytes on stdin and accepts its compiled output in a fresh private file. Cache keys include the source, target, Wasmtime version and engine settings. The compiler targets baseline CPU features, so machines on the same target can reuse compatible artifacts.

- **Cache trust.** Only matching files under `plugins/.cache/` are eligible for native loading. The cache directory is owned by the server user with mode 0700. The loader opens paths relative to the cache directory descriptor, rejects symlinks and only maps server-owned, read-only files. The server publishes artifacts by atomic rename because Wasmtime can read mapped pages after loading. The cache and sibling helper have the same trust requirements as the server binary. Delete cache files to reclaim space.
- **Memory and CPU.** A store has one linear memory capped at 8 MiB, one table capped at 4,096 elements and a 256 KiB WASM stack. Loading has 100,000 fuel for the start function, version check and initialisation together. Each command and each chat dispatch to a plugin gets 100,000 fuel. Fuel bounds guest work without a timer thread. Every invocation can enqueue up to 16 actions. Text is capped at 1,024 bytes. Each plugin gets 16 command registrations. The limits are fixed for ABI v1. The server loads up to 32 plugins, with source files capped at 1 MiB and compiled files at 16 MiB.
- **Hot reload.** A level 4 operator runs `/glowberry reload <id>`. A worker prepares the compiled module outside the game thread. At the start of a tick, the game thread initialises it, swaps it in and resends the command trees. If compilation or initialisation fails, the current plugin keeps running. Removing the source file and reloading unloads the plugin. A successful replacement starts with fresh guest state.

Rejected:

- **Luau.** The friendliest language and no compile step, but one language only, ten times the per-plugin memory, a C++ toolchain in the build, and six times the call cost.
- **wasmi.** The fallback. It loads `.wasm` directly with no helper binary and no `unsafe`, for about 1 MiB more and six times the call cost. The ABI above keeps this door open.
- **Native.** Free to run, but no sandbox, no memory cap and no sound unload. Trusted native code is what mods are for, and they get it by being compiled in.
- **The component model.** Typed interfaces for free, but it ties the ABI to Wasmtime and adds weight a dozen imports do not need.

### Commands and permissions

Plugin commands use the existing game dispatcher, including parsing, completion, help and the client command tree. Requirements are numerical op levels from `ops.json`. The dispatcher uses native function pointers and plugin handler ids as two forms of execution.

Vanilla commands keep priority on name clashes. A plugin's command is also available as `plugin:command`. If two plugins claim the same bare name, the earlier file name gets it. The dispatcher owns plugin names and replaces the plugin nodes on reload.

Literal registration covers `/rtp`. Parsed arguments, custom suggestions, permission nodes, per-player grants and a console source remain future work.

## 3. Mods

### The `mods/` folder

`mods/` sits next to the world. What is in it is the whole mod set: there is no separate list to keep in step.

| Entry | Recognised by | Handling |
| --- | --- | --- |
| Mod crate | A directory with a `Cargo.toml` that has `[package.metadata.glowberry]` | Compiled in. A symbolic link to the directory works too |
| Data pack | A directory or `.zip` with `pack.mcmeta` at its root | Loaded at startup through the overlay. No build, no toolchain |
| Fabric mod (`.jar`) | `fabric.mod.json` | [Experimental native guest](fabric-host.md) for compatible packs. Unsupported packs stop startup. Only install trusted mods. |
| `.build/` | | Generated workspaces, Cargo output and cached binaries |

Other entries are ignored. Archive installation is planned after the mod API is published.

The manifest lives in the crate's own `Cargo.toml`, so there is one file and cargo already owns the name, the version and the API requirement:

```toml
[package]
name = "glowberry-timber"
version = "0.1.0"

[dependencies]
glowberry-mod-api = "0.1"

[package.metadata.glowberry]
id = "timber"        # namespace of its content, unique in the folder
minecraft = "26.4"
client = "vanilla"
```

Glowberry checks the manifest before compiling. Optional `depends` entries map mod ids to version requirements. Dependencies register first, with id order breaking ties.

### Registration

A mod exports `pub static MOD: glowberry_mod_api::Mod`. Its registration function can look up tags by registry and name and install a block break handler. Handlers run on the game thread after a successful player break, in registration order. The action exposes sneaking, the held item's tags and the world blocks. Extra breaks use normal protection, block updates, drops and wear. They stop before breaking the player's tool and run without re-entering the handlers. [Timber](../examples/mods/timber) shows the API and a recipe with an item tag.

`Registrar::listen` takes a block id by name, a radius from 1 to 16 blocks
and a callback. Each matching block hears events within that radius, measured
between block centres. The callback gets the listener position and state,
the event name, the exact source coordinates, whether the source was sneaking
and any affected block state. It runs on the game thread before sensor
filters such as wool occlusion. `Registrar::vibration` assigns an existing
game event a sensor frequency from 1 to 15. The last registration wins.

### Planned registration and events

The wider registrar design is below.

```rust
// farmers-delight/src/lib.rs
pub static MOD: Mod = Mod { id: "farmersdelight", register };

// generated by the build
fn main() {
    glowberry_server::run(&[&create::MOD, &farmers_delight::MOD]);
}
```

`glowberry-server` becomes a library with `run(mods)`, and every server binary, stock or modded, is that generated `main`. Mods are listed with dependencies first and then by id, so registration order, event order and id allocation depend only on the set.

`Registrar` hands out what vanilla itself registers through: block behaviours and item placement (`Rules`), commands, event handlers, and as they come to exist, entity types and their pools, block entity types, recipe and loot function types, worldgen feature and density function types, tier B client views and tier C payload channels. Vanilla is the first `Mod` in the list.

Farm animals, zombies, creepers, skeletons and strays use this registration
pattern inside the server. At startup, [the vanilla mob module](../crates/glowberry-server/src/entity/mob/vanilla.rs)
calls `MobRegistry::register` for pig, cow, sheep, chicken, zombie, creeper,
skeleton and stray. To register a mob, give it a baked `minecraft:entity_type`
id and a static `MobType`. The
definition configures the shared living simulation and supplies any extra
metadata, NBT, spawn, tick, interaction and sound hooks. Pig, cow and chicken
register their variant metadata and sound selection. Sheep register wool
metadata and shearing. Chickens also register egg laying and their descent
settings.

Set `MobType::navigation` to a static evaluator and `follow_range` to the
type's base follow distance. The current mobs register `FARM_GROUND`,
which checks feet, headroom, landing height and hazards and supplies weighted
edges to the shared search. Other movement types can implement
`Navigation` to supply their own start, destinations, edges and waypoints.
Searches run in entity tick order and read loaded terrain on the game thread.

Set `MobType::breeding` and give the mob a food tag to enable feeding,
courtship and following adults of its own type. The definition supplies
baby dimensions, following speed and an offspring hook that receives both
parents. Pigs, cows and chickens use the hook to inherit an appearance.
Sheep look up the parents' dye combination in the crafting recipes.
The common simulation handles timers, growth and experience, and the entity
codec saves `Age`, `AgeLocked`, `ForcedAge`, `InLove` and `LoveCause`.

Set `MobType::hostile` to configure player targeting and its sight memory,
despawning, daylight burning, combat and experience. A melee definition
supplies attack reach, interval, damage and approach speed. The game thread
checks despawning before goals, target selection before melee, and melee
before ground navigation moves the mob. A hostile type can supply its own
metadata and NBT hooks. The zombie uses them for the baby flag and preserves
its door-breaking and conversion state in the entity codec.

Creepers use a hostile pursuit hook to stop navigation while swelling, and
a pre-tick hook to advance their fuse before movement. The explosion entry
point takes a centre, power, optional source, fire flag and block interaction.
Block, mob and TNT interactions select their own drop decay rules. The mob
interaction also respects `mob_griefing`. Sources can use the same entry
point without a mob definition.

Set `Hostile::ranged` for a hostile that shoots. The definition picks the
weapon, registered projectile, ammunition, range, movement speed, draw time,
firing intervals and sound. It uses the same target selection and ground
navigation as melee, and reserves the first four type-specific state bytes
for sight, strafing, draw time and hand flags. Skeletons and strays share
this goal and choose different ammunition.

[Projectile definitions](../crates/glowberry-server/src/entity/projectile.rs)
associate a baked entity id with a simulation pool. Arrows use the shared
launch calculation, ray clipping and damage pipeline. A new projectile can
share those paths and add its own pool dispatch, persistence and client
metadata. Entity ticks still follow insertion order, including projectiles
created by goals.

Set `MobType::natural_spawn` for a ground-spawning type. The definition
chooses a ground tag for animals or the monster light checks and group baby
chance. Strays additionally require open sky above any powder snow in their
column. The shared cycle reads weights and group sizes from the baked biome
lists, and resolves the entry through the same `MobRegistry::register` table
used by commands, worldgen population and the entity codec. The baked entity
category supplies the cap. Ground placement and the currently supported
overworld categories use the same path for every registered type.

Registration gives the type a pool and makes it available to `/summon` and
the entity chunk codec. New normal chunks select original animals from the
biome's baked creature groups. The registry controls which of the selected
types enter the simulation. A generated mob can initialise type-specific
state through a hook, as sheep do for wool and chickens do for egg timers.
Unknown entity ids and passenger trees stay encoded
on disk. The future `Registrar` can expose the same registration call once
mod entity ids are part of the baked data.

Java mods lean on mixins, which have no general equivalent. A port replaces a vanilla block's `Behaviour` with a wrapper, or listens to events, and where neither reaches it adds a hook upstream. Being compiled in is what makes that workable.

### The build

`glowberry build` checks the EULA and the manifests, then builds the selected mod set if needed. Its key covers the stock executable, target triple, mod API version and ordered mod hashes. Local builds also hash the checkout's crate files and Cargo configuration, and any generated data supplied to the build. The launcher skips Cargo and runs the cached binary when the key matches. `GLOWBERRY_AUTO_BUILD=false` requires an explicit build.

1. Copy the crate directories into a staging directory under `mods/.build/` and check the snapshots against the selected hashes.
2. Prepare the vanilla build inputs. Releases contain compiled facts only. On the first build, Glowberry verifies the pinned jar and runs the same data generator and Java extractor as `cargo xtask datagen`. It caches the result under `cache/<version>/mod-data/`, keyed by the jar and the generator and extractor code, and copies it into staging before merging mods. A checkout's `data/generated` or an explicit `GLOWBERRY_DATA_DIR` skips generation.
3. Merge tag files in registration order, honouring `replace`. Stage the mod resources for the build's resource path table and write them to a stored ZIP.
4. Generate a Cargo workspace with the server and its matching `glowberry-mod-api` patch, the mod crates and a small entry point that embeds the content ZIP. Use the server workspace's Cargo lockfile, toolchain configuration and release profile. Build into `mods/.build/target` and install the binary atomically at `mods/.build/bin/glowberry-<key>`.

Normal startup and `glowberry bake` exec the selected binary before checking any content images. A mismatched binary stops startup with both keys in the error. A stock server with an empty mod set starts without a build. Start through the stock launcher to switch mod sets. The next build clears any staging directories left after a hard kill. Cached binaries and images are retained across mod-set changes and can be removed from their cache directories once those builds are no longer in use.

### Static data

Vanilla block, item and registry ids are unchanged. The build script resolves merged tags for networked registries into the usual static tables. Recipes, their displays and unlocks, supported loot and worldgen data go into the same content images as vanilla's. Bakers read the embedded mod ZIP above the verified jar or `GLOWBERRY_DATA_DIR`. Paths are keyed by full namespace and id, and display ids follow the sorted recipe list.

A mod puts its resources under `data/<namespace>/` in its crate. Recipes, advancements, chest loot tables and predicates belong in the mod's namespace. Tags may use the mod's own namespace or `minecraft`. Block loot overrides use the vanilla namespace. The worldgen bakers accept carvers, features, placed features, noise settings, noises, density functions and material rules and conditions. Existing vanilla definitions can reference mod resources. Custom blocks, items, biomes and structures require further registry or client work.

The merged source id covers both layers. The mod set has its own image directory under `cache/<version>/mods-<key>/`, so switching between mod sets and stock keeps each one's images available. Pack reporting recognises overrides of baked mod resources.

### Planned distribution

A mod is published as an ordinary crate. `glowberry mod add` fetches one and writes it into `mods/` as a `.pmod`, so every route ends with the same file in the same folder:

| Source | Install | Pinned by |
| --- | --- | --- |
| crates.io | `glowberry mod add farmers-delight` or `farmers-delight@1.2.0` | Version and checksum |
| Git | `glowberry mod add --git <url> --rev <commit>` | Commit and checksum |
| Archive | Download a `.pmod` from anywhere and drop it in | Checksum, on first sight |

- **Pinning.** The file in the folder is the pin. Nothing updates by itself; `glowberry mod update [id]` fetches a newer version from the recorded source and says what changed.
- **`mods/mods.lock`** records each mod's id, version, source and SHA-256. An archive whose bytes differ from its lock entry stops the build until the admin accepts it with `mod update`. Source directories are hashed for the cache only, since they are meant to change.
- **`mods/Cargo.lock`** is cargo's lockfile for the generated workspace and pins every transitive dependency with its checksum. A build with both lockfiles present resolves nothing afresh.
- **Reproducible** here means the same sources for the same folder and lockfiles. Identical binaries across machines are not promised.
- **Prebuilt bundles.** `glowberry bundle` packs `mods/` (archives, lockfiles, data packs) and `.build/bin/glowberry-<key>` into one archive per target triple. An admin extracts it into the server folder and starts as usual; step 3 of startup finds the binary and no toolchain is involved. A modpack is a bundle. Since the sources travel with it, anyone with a toolchain can rebuild it instead of trusting the binary.
- **What a bundle holds.** Its binary holds no Mojang content, and `glowberry bundle` never packs `cache/`. A bundle's first start on a new host does the EULA, the download and the bake like any first run. A mod that ships an edited vanilla file ships its author's derivative, as a data pack does.

### Publishing

The two crate names intended for publishing are `glowberry-mod-api` and `glowberry-plugin`. Everything else stays `publish = false`: server, data, protocol, nbt, anvil, light, terrain, features, structures and bake.

- **`glowberry-mod-api`**, a leaf that depends on nothing of ours. A mod author keeps normal cargo tooling, docs.rs and `cargo package`. Its id newtypes and `BlockPos` have the server's layout, and the server converts at the boundary. The name is reserved now.
- **`glowberry-plugin`**, the guest crate, reserved and published when the ABI is public. It stays apart from the mod API: different targets, different versioning.

The server's source does not come from crates.io, because `glowberry-data` cannot build there. It comes by git revision, with the URL and revision baked into the binary at our build time. The generated workspace reads:

```toml
[dependencies]
glowberry-server = { git = "<repo>", rev = "<revision baked into the running binary>" }
farmers-delight = { path = "../src/farmers-delight" }

[patch.crates-io]
glowberry-mod-api = { git = "<repo>", rev = "<the same>" }
```

The patch makes the mods and server share one `Mod` type. Cargo fetches and caches the pinned checkout. A release build embeds its repository URL and commit, so the build host needs access to that revision.

`GLOWBERRY_SOURCE=<directory>` switches to path dependencies for local checkouts, forks and air-gapped hosts. Point it at the checkout used to build the stock launcher so the linked server uses the same mod API and selection logic. A release build never falls back to its own `CARGO_MANIFEST_DIR`, which would put a home path into the binary.

### Trust

A compiled mod is native code in the server process. It can read and write anything the server's user can, and there is no sandbox, memory cap or permission system that could honestly be claimed for it. Its build script and proc macros also run during the build, so building a mod already means running its author's code. Installing a mod is trusting its author and every crate it depends on, exactly as with a Java mod.

Glowberry builds the installed directories and prints each mod's id, version and path when building. Cargo may fetch dependencies during that build. Keep `mods/.build/bin` writable only by the server's user, since Glowberry runs the executables stored there.

Anything that should run untrusted belongs in a plugin.

### API stability

Mods depend on `glowberry-mod-api` and nothing else of ours. It holds `Mod`, `Registrar`, the `Behaviour` and world traits, event and command types, and its own id newtypes and `BlockPos` with the same layout as the server's. It depends on nothing of ours, so it publishes alone. The server depends on it too and implements it, converting ids at the boundary, so the dependency points away from the internals and a mod never sees them. A mod gets blocks, items and tags by name from `Registrar` while it registers.

- The crate has its own semver, separate from the server's. A mod asks for `"1.3"`; any server shipping API 1.3 or a later 1.x builds it unchanged. Additions are minor versions.
- A server release ships exactly one API version. Step 1 of the build compares it with each mod's requirement and names the mods that need an update, before cargo is involved. The `[patch.crates-io]` entry in [Publishing](#publishing) only applies when the API version satisfies each mod's requirement, which is why this check runs first.
- Breaking versions are saved up for Minecraft version bumps where possible. Mods need porting then anyway, since vanilla's blocks, ids and packets move.
- Until the API reaches 1.0, every 0.x release may break, as cargo's semver already assumes.
- An `unstable` feature exposes server internals for ports that need a hook the API lacks. A mod using it is pinned to one exact server version and says so in the startup log. The fix is to add the hook to the API.

### Data packs

Vanilla loads its data pack and the world's `datapacks/` at startup. Glowberry bakes vanilla's pack, and the content of compiled mods, into the content cache's images at first run: the 30 MB of JSON becomes file pages that are resident only where touched. Facts stay in rodata.

Packs in `mods/` and in the world's `datapacks/`, as directories or `.zip` files, can supply tags, recipes, advancements, functions, loot tables, predicates, item modifiers, number providers and merchant trades. Glowberry reads the enabled packs under the world lock at startup and again on `/reload`, and builds the tables they change in memory over the baked ones (`glowberry_data::reload`). Recipes can use items, tags and trim patterns known at startup. Brewing accepts lists of bottles, base potions and reagents, including item tags for bottles and reagents. The finished stack takes its components from the recipe. Unsupported brewing predicates are skipped with a warning. Stonecutting and transform results accept an item and count. Transforms carry the base stack’s components across. Stonecutting and smithing reject explicit result component patches. Crafting accepts names, enchantments, damage, maximum durability, repair cost, dye colour, map id and suspicious stew effects. Unsupported crafting patches are an error that names the recipe. Startup discovery may allocate temporary paths and lists. A packless server retains no pack entries or overlay heap.

**Order.** Baked vanilla and compiled mods go first, followed by packs in `mods/` by file name. These apply to every world and stay out of `level.dat` (ids `mods/<name>`). The world's packs (ids `file/<name>`, as vanilla) follow in the order of `Data.DataPacks.Enabled`, with newly found packs appended in Java's UTF-16 id order. `Disabled` is honoured. A pack may sit below vanilla's own, and then vanilla's files win. If the selection is empty, vanilla's fallback applies and an explicit disable stays in `level.dat`. An explicitly enabled ZIP the server cannot inspect stops startup before the lists can be rewritten.

**`pack.mcmeta`** follows vanilla's format. The data format is the generated `DATA_PACK_VERSION` (129.0 in 26.4). A pack gives `min_format` and `max_format`. `supported_formats` is the legacy range field. A newer pack may still give an in-range `pack_format`. A pack outside the range still loads and is labelled incompatible, as on a vanilla dedicated server. Overlay directories apply when their range holds the current format, with later entries taking priority. `filter.block` hides files of the packs below when any pattern matches a substring of the namespace and any pattern matches a substring of the path. A pattern can compile to 1 MiB at most and runs in time proportional to the path. World packs that require an experiment stay off unless the world has that feature. Unknown feature flags invalidate the metadata.

Discovery rejects symbolic links in directory packs. The ZIP reader supports stored and deflated metadata, including ZIP64 and streamed entries. The central directory is limited to 32 MiB. Metadata is limited to 1 MiB after decoding and 2 MiB compressed.

**`/reload` and `/datapack`** follow [recordings of vanilla](../tools/datapack-probe/README.md#reloads). A thread reads the packs and builds every table while the game ticks on, then the game thread swaps them in between two ticks, saves the pack lists with the next `level.dat` and sends everybody the tags, recipes, recipe book and advancements, whether or not they changed. `#minecraft:load` runs in the next functions phase. A pack that doesn't load changes nothing, and the reason goes to whoever asked as well as to the log. Requests queue and run in the order given. As in vanilla, `/reload` and `/datapack list` see new packs, `/reload` turns them on, and `enable` and `disable` only know the packs those have seen. `/datapack create` needs level 4. Pack title and description hover text is deferred.

It differs from vanilla in these ways:

- Vanilla stops its tick for a reload. Here the command waits, as `/locate` does, and so does the rest of its function. Commands given after it don't, so they still see the old data.
- Vanilla's own pack can't be turned off. A pack in `mods/` is always on and sits right above it.
- A pack that breaks the rules in the table below fails the reload.
- Progress in an advancement that goes away is kept and comes back with it. Vanilla forgets it.
- Block transformers and anything in a compiled mod need a restart. `/reload` says so when a pack changes the former.

**Functions.** `/function`, `/return`, `/schedule`, `execute if|unless function` and the `#minecraft:load` and `#minecraft:tick` tags follow recordings of vanilla. `commands/functions/library.rs` keeps every name and distinct line once in one string, and running a line parses it again. That trades time for memory: parsed arguments would take hundreds of bytes a line. A server whose packs have no functions keeps nothing and ticks nothing. `commands/run.rs` carries out every command that can lead to a function, from a stack on the heap, so endless recursion ends at `max_command_sequence_length`. A run stops, as vanilla's does, once ten million entries wait in it. It also stops once they take 64 MiB, which vanilla doesn't limit. Command blocks can start there too. `/schedule` saves to `data/minecraft/scheduled_events.dat` as vanilla does.

A command that waits, such as `/locate`, holds up the rest of its function and whatever called it. Vanilla stops its whole tick instead, so there nothing else runs in between. If the server stops before the command finishes, the rest of the function is lost. A scheduled function is saved until it finishes and starts again from the top. A function that is running finishes with the text it started with, and one that is scheduled runs the text there is when its time comes.

**Loot tables, predicates, item modifiers and number providers.** These follow [recordings of vanilla](../tools/datapack-probe/README.md#loot-tables-predicates-and-item-modifiers). `glowberry_data::definitions` keeps the packs' files as text beside the baked tables. Vanilla's own loot tables stay baked records, so a block or mob whose table no pack replaces rolls as it does without packs. The first use of a pack's file reads it into closures in `game/tables.rs`, and the next swap drops them. A chest or a function that waits rolls the tables in force when it carries on. A saved chest whose table has gone opens empty, as in vanilla.

Like vanilla's, a reload fails for any file here that doesn't parse, for a reference to something that isn't there and for files that lead back to themselves. Errors name the unsupported field or type.

With an entity context, modifier text can read NBT from `@s` or command storage, including plain and interpreted values. An explicit `source` takes precedence. Otherwise the first source present in the order `entity`, `block`, `storage` wins. Other selectors and block NBT stay refused. A loot roll can run with only a merchant or a saved entity, without access to the command selector's full view of the game.

Entity predicates read `custom_name`, `custom_data`, variants, sound variants, sheep and shulker colours, cat and wolf collars, salmon size, and tropical fish patterns and colours. Other item components stay refused because a saved entity has no general mapping to an item stack.

The `environment_attribute` provider and check use the scene’s position and clock. Fluid predicates accept exact values and inclusive ranges for `level` (1 to 8) and `source` (`"true"` or `"false"`). Empty fluid has neither property. A file may nest 128 levels deep, where vanilla takes 255.

One roll can take 200,000 steps and give 8,192 stacks, and all the rolls of a tick share a million steps. Making a stack takes 20 of them. Lists, texts and item data count by their size. Vanilla has no such limit, so the log says when a pack reaches one, once for each set of packs.

Being stopped never costs anybody anything. A modifier leaves the item as it was and the command fails. A container keeps its table and stays shut until a later try gets through, and a vault keeps its key and a pot its item. Hoppers and other machines wait a second before they try again, or until the packs or the table change. If the table used all the steps one roll can have, they leave it until the packs change. A player who opens the container always gets another try. What can't wait, such as a broken block, a dead mob or a catch, gives what vanilla's own table does, or nothing if vanilla has no table by that name. So ordinary drops still come in a tick whose steps are gone.

**Merchant trades.** On [vanilla 26.4](../tools/datapack-probe/README.md#merchant-trades), `villager_trade` and `trade_set` entries load at startup. A set can list trade ids or name a tag. To extend a level, add ids to its `tags/villager_trade` file. To empty it, replace the tag with an empty list. These tags reload. If a set's tag disappears on reload it keeps the last list. A villager keeps the offers it has already rolled, even after a restart without the pack. Only future rolls see a change.

A changed set refers to the same baked offers as before wherever it can. A pack's own offers use the loot evaluator for inline predicates, item modifiers and number providers. Vanilla cannot look up a named item modifier while reading a trade. Glowberry rejects named loot definitions in trades, new sets that no merchant uses, and unsupported fields with the file name. Both villagers and wandering traders accept `exploration_map` in an inline `given_item_modifier`. A failed search leaves the stack unchanged. To omit the offer, follow the search with a `filtered` modifier that discards stacks without a `map_id`. Both `enchant_randomly` and `enchant_with_levels` accept `include_additional_cost_component`. The trade adds the surcharge to the first payment before clamping its count. A stored enchantment in `double_trade_price_enchantments` doubles the surcharge. The temporary cost is removed from the sold item and cannot be set or removed directly in a pack. Doubling and addition wrap as signed 32-bit integers before clamping. A nonpositive total drops the offer.

Vanilla pauses its tick while looking for a destination. Glowberry keeps ticking and opens the menu when all the searches finish, provided the customer is still in reach. Up to 64 menus can wait. A menu or `/loot` command can request up to 32 searches. A waiting `/loot` command counts towards the 16 waiting commands. Its `execute store` and the rest of its function wait with it. A reload cancels pending loot commands. A trade keeps the set it started drawing.

Commands and merchants using the same named random sequence draw in request order. Even a plain `/loot` waits behind a map search on its sequence. A `/random` draw or reset takes effect immediately. The pending search still gives its original roll and leaves the new sequence state alone. Without a named sequence, a search repeats its original choices and spends the final roll’s draws from the current world stream when it finishes.

Trade and set files together have a limit of 4,096 entries and 8 MiB. Trade tags have 4,096 files, 4 MiB and 65,536 nested member visits. Each file has 64 KiB and a path of up to 512 bytes, with 32 levels of nesting for a trade. Each set can offer up to 32 trades from 256 candidates. Items with components in one offer can take up to 8 KiB together after modifiers. Changed sets share the loot step limits. A stopped draw leaves existing offers alone and can be tried again.

#### Pack dimensions

A pack can add up to five dimensions and 64 types outside the Minecraft namespace. For example, `data/test/dimension/deep/one.json` defines `test:deep/one`. Travel with `/execute in test:deep/one run teleport @s 0 10 0`. The server opens the dimension on demand. Its generator comes from the current pack on each start. A reload warns about invalid dimensions and types. Restart to apply edits. The three preset generators stay in `world_gen_settings.dat`.

Use a built-in type or a copy of the overworld, Nether or End type with changes to `min_y`, `height`, `logical_height`, `coordinate_scale`, `has_ceiling` and `has_skylight`. The world must fit between y -64 and 319 in whole sections of 16. A flat generator accepts registered biomes and an empty layer list gives a void. Noise needs the height and skylight of its built-in generator. Overworld, amplified and large biomes accept the overworld preset, a fixed biome or a [biome list](#pack-biomes). Nether and End noise use their usual biome sources. Other combinations stop startup. Files have a 1 MiB limit and 32 levels of nesting. Ids have a 255 byte limit.

The folder is `dimensions/test/deep/one`. Keep the bottom, height and skylight fixed. Glowberry checks existing sections on first import and records the extent in `glowberry-height` after validation. It recalculates lighting when imported sky light layers disagree with the type. Once recorded, a change to the extent or skylight stops startup. Keep each dimension in its own folder, including when a pack is removed. Changing the generator affects new chunks and can leave seams. Removing a pack leaves the folder intact. On the next login a player saved there keeps their coordinates in the overworld. The original file stays beside the player file as `<uuid>.missing-dimension-<id>.bak`, where the last id is random. Keep your own backup before changing packs.

Pack dimensions never run a dragon fight. Explorer maps only search the overworld. At zero logical height, chorus fruit cannot find a landing and leaves the player in place.

#### Pack biomes

A pack can add or replace up to 48 `worldgen/biome` files. Start with a vanilla biome, keep its attributes and effects together and use a shipped sequence of features. You can insert named pack placements into the sequence. A new biome can name up to eight carvers. A replacement keeps the original biome's carver list. Change `temperature` between -2 and 2, `downfall` between 0 and 1 and `has_precipitation` as needed. Use the full biome id in a flat generator or a fixed overworld noise source. The built-in multi-noise presets keep their existing biome lists.

Extra overworld noise dimensions can use a `minecraft:checkerboard` source with a list of full biome ids and a scale from 0 to 16 (default 2). For `minecraft:multi_noise`, replace `preset` with a `biomes` list of objects containing `biome` and `parameters`. Each of temperature, humidity, continentalness, erosion, depth and weirdness takes a number or an ordered pair between -2 and 2. Offset takes one number from 0 to 1. Both sources take 1 to 64 entries. Avoid overlapping climate ranges. All their biomes must have the same carvers in the same order. Overworld noise dimensions generate initial animal groups in new chunks using their own biomes.

Restart to change biomes. New chunks can have seams where they meet existing terrain. If a biome disappears from a finished chunk, it behaves like plains until the pack returns. Glowberry saves the original palette even after block edits. A biome fill changes only the affected cells and leaves other missing names intact. Unfinished chunks that need a missing biome cannot finish until it returns.

#### Pack terrain

Start with the shipped overworld `worldgen/noise_settings` file. Replace it or give it a new name and use its full id in a dimension's generator settings. Up to eight files can change `sea_level` (0 to 128), `noise_router.final_density` and `material_rule`. Keep the other fields intact.

* `worldgen/noise` accepts new ids and replacements of `minecraft:surface`, `minecraft:surface_secondary` and `minecraft:clay_bands_offset`. Use 1 to 12 octaves within -16 to 0 and a base amplitude from 0.0001 to 4. Optional amplitude modifiers must cover every octave, range from 0 to 4 and include at least one value of 0.0001 or more.
* `worldgen/density_function` accepts new ids and replacements of `minecraft:overworld/final_density`. Use named pack functions, constants from -64 to 64, add, sub, min, max, mul with a right constant from -8 to 8, abs, negate, squeeze, cache, ascending Y coordinate gradients, named noises with scales from 0 to 8 and linear 4 by 8 by 4 upscale. Each graph has at most 16 levels, 256 expanded visits and 16 upscale nodes. Upscales cannot nest.
* Keep `minecraft:overworld` as the material rule or use a block whose default state contains no fluid and is neither air nor a block entity. Sequences can include `minecraft:bedrock_floor` and conditions testing `minecraft:above_preliminary_surface`. End with an unconditional block. Allow up to eight entries per sequence, four levels below the root and 64 rules in total.

See the [recording scripts](../tools/datapack-probe/README.md#pack-terrain) for working definitions.

#### Decoration and structures

Restart after editing generation files. The same definitions apply to extra dimensions, the overworld, the Nether and the End. Changes apply to new chunks and can leave permanent seams against saved chunks. Structure and set order follows resource paths across namespaces. An earlier path can change the blocks and loot seeds of later structures in the same step. Back up the world before changing packs.

Use full resource ids. Glowberry accepts additions and replacements in these 26.4 registries under `worldgen/`.

| Registry | Accepted definitions |
| --- | --- |
| `feature` | `no_op`, `simple_block` with a single `to_place.id` without a block entity, shipped ore targets with size 1 to 64 and discard chance 0 to 1, shipped scattered ores and sequences of ores |
| `placed_feature` | A pack feature with up to 16 modifiers or an exact copy of a shipped placement with a single `block_predicate_filter` using `would_survive` on an unmodified shipped tree. Custom modifiers are `in_square`, `biome`, `height_range` with uniform absolute endpoints within -64 to 319, `heightmap` with `WORLD_SURFACE_WG`, `rarity_filter` with chance 1 to 65536 and `count` with 1 to 256 attempts, at most 4096 combined |
| `carver` | A shipped definition with probability from 0 to 1 |
| `structure` | Shipped jungle temples, desert pyramids, swamp huts, igloos and shipwrecks. Shipwrecks may change `is_beached`. Replacements keep their type |
| `structure_set` | One to eight supported structures with individual weights from 1 to 256 and `random_spread`, spacing 16 to 128, separation from zero to one less than spacing and nonnegative signed 32 bit salt. Concentric rings cannot be replaced |
| `template_pool` | Up to 16 rigid feature elements naming pack placements with weights 1 to 16 and fallback `minecraft:empty`. Start pools cannot be replaced and the empty pool must stay empty |
| `processor_list` | Up to eight `block_rot` processors with integrity from 0 to 1. Fossil processors cannot be replaced |

Startup checks references across packs and shipped files before baking. Generation files together have a limit of 8 MiB, with up to 8 noise settings, 8 carvers, 16 structures, 16 sets, 48 biomes and 128 entries per other registry. JSON is limited to 32 levels and arrays to 512 entries. Dependency chains have at most 16 levels. Each root can expand to 65536 visits including repeated placements, with 524288 visits across pack roots. Cycles and conflicting feature orders stop startup.

#### What a pack may change

A pack cannot add blocks, items or entity types. Glowberry reports pack content as follows.

| Content | Action |
| --- | --- |
| Extra `dimension/**` and `dimension_type/**` outside `minecraft:` | [Loaded at startup](#pack-dimensions) |
| `worldgen/biome/**` | [Validated at startup](#pack-biomes) |
| Listed [terrain files](#pack-terrain) | Validated at startup |
| Listed [decoration and structure files](#decoration-and-structures) | Validated at startup |
| Other `worldgen/**`, vanilla dimensions or types, replacements for shipped `minecraft:` structure templates | Error. Vanilla terrain generated into such a world leaves permanent seams |
| New structure templates, including new names under `minecraft:` | Available to commands and editors |
| Worldgen or dimension tags, and changes to the resolved members of block and fluid tags read by generation workers | Error naming the protected resource. Reordering is allowed only where every reader tests membership |
| Changes to membership of block tags used by fixed state flags, listed below | Error naming the protected resource |
| Any other tag, including vanilla block and fluid tags | Applied, with `replace`, nested and optional entries |
| A world whose `enabled_features` is more than `minecraft:vanilla` | Error |
| A filter that might hide world generation resources | Error. Broad patterns are treated conservatively |
| Vanilla crafting serializers, `minecraft:stonecutting`, `minecraft:smithing_transform` and `minecraft:smithing_trim` under `data/<namespace>/recipe/` | Applied in pack order. Later definitions of an id take priority |
| Advancements under `data/<namespace>/advancement/` | Applied with the recipes. Only implemented gameplay events fire. A function reward runs once the command, packet or dimension tick that earned it is done |
| Functions under `data/<namespace>/function/` and tags under `tags/function/` | Checked and kept as text. A function with a line that doesn't parse is logged and left out, as is a tag that requires it |
| Loot tables, predicates, item modifiers and number providers | Applied in pack order. One that doesn't load, or asks for what isn't supported, is an error that names it |
| `villager_trade` and `trade_set` | Applied at startup in pack order, including the three wandering trader sets. Changing entries needs a restart |
| `tags/villager_trade` | Applied at startup and on reload. A required reference that cannot resolve is an error |
| `tags/trade_set` | Warning per file. Merchants choose a set by name |
| Other changes to vanilla resources that Glowberry cannot apply yet | Warning per file, or once for an unsupported filter section |
| New resources of a kind Glowberry doesn't load yet | One line per pack with counts per kind |
| `data/minecraft/block_transformer/` | Applied at startup only |
| Pre-1.21 directory names such as `recipes/` or `tags/blocks/` | One line per pack. Vanilla skips these directories too |

An error stops the world opening at startup and fails a `/reload`. The refusal and reporting policy lives in `packs::policy`. The build bakes a sorted table of hashes of vanilla's and the mods' resource paths for the report to consult when it scans a pack, or a pack that overrides a mod's recipe would look like a new resource.

**Storage.** Baked ids never move.

- One immutable generation holds every table a pack can change. A single atomic pointer leads to it and starts out pointing at rodata. A pack swaps in a leaked generation that still points at rodata for everything it left alone, so every table stays `&'static` and no reader changes shape. Leaked tables are found again by their content, so a reload that changes nothing keeps nothing, and nor does going back to an earlier set of packs. Each new set of recipes and advancements takes about 0.9 MB. The next generation is built as owned data and only leaked once nothing more can fail, so a set of packs that is refused takes no memory and no tag indices. At 128 MiB `/reload` refuses more until a restart.
- Tags are read through `TagKey`, a registry and an index, with a generated const per vanilla tag. `ids()` gives the members in vanilla's order, which is what the client receives and what worldgen indexes into; `contains()` searches a sorted copy. A point of interest search takes one snapshot of its block tags for both loaded and saved chunks. The next search sees the latest tags. Tool rules and bubble column bases look up the current members. The game drops the pathfinding surface table and each dimension’s cached cells on a swap. Existing blocks and routes stay in place until the next update or search. The data image also holds the source files of vanilla's tags, recipes and advancements, read only when a pack changes them: a pack that adds to the item tag `#minecraft:logs` changes every tag that refers to it. The overlay never goes back to the jar or the mod data, since in a mod build the definition is the jar plus the mod layers, and a server without the jar could not `/reload`.
- Tag files stack bottom to top, `replace` clears what lower packs gave, references expand in place and the first occurrence wins. A file that isn't JSON is logged and skipped. A missing optional reference is skipped. A missing required reference in a tag for an extensible synced registry stops the load. Other broken tags are logged and dropped. A tag a pack empties is present and empty.
- Recipes and advancements: the bakers run again over vanilla's files and the packs' together. Books and progress are renumbered by name. A recipe a player knows that goes away is still saved.
- Synced registries: pack entries append after the baked ones and overrides keep their id. Each registry's entries go through its own network projection, since a malformed entry would disconnect every client. A filter that hides a baked entry stops startup.

**Wire.** The known pack offer stays `minecraft:core`. The client numbers a registry's entries in the order they arrive, so appended entries get the ids Glowberry uses and stock ids are unchanged. An entry goes without contents only when it is baked, not overridden, and the client echoed the offer exactly. A vanilla server would sort pack entries in among its own; the client doesn't depend on that, and matching it would end copy encoding of chunks.

A player who was configured before a reload and joins after it is sent the new tags on joining. Generation jobs carry on through a swap. The loader checks their block and fluid tags after resolving nested references and filters. For example, changing `#minecraft:oak_logs` can change the protected block tag `#minecraft:logs`. Both `#minecraft:water` and `#minecraft:lava` are protected fluid tags. Registry entries load at startup. A reload that changes them asks for a restart. A new tag referring to an entry that is not loaded yet can prevent the reload. A tag needed by an existing entry stays available empty if its pack is disabled.

Several block tags also affect facts extracted before a server starts. The same checks apply to edits at startup, on reload and when turning packs on or off.

| Block tag | Effect |
| --- | --- |
| `blocks_motion`, `blocks_motion_in_heightmap`, `blocks_motion_in_heightmap_no_leaves`, `leaves` | Protected. Movement flags and chunk heightmaps must agree with generation. This also covers changes through `blocks_motion_no_leaves` |
| `replaceable` | Protected. Features use the fixed replacement predicate. Changing the tag alone did not change that predicate in the 26.4 extractor |
| `causes_suffocation` | Protected. The extracted result depends on the state as well as membership |
| `fire`, `campfires`, `default_immune_to` | Protected. The extracted spawn space check includes fire hazards, whether a campfire is lit and immunity |
| `prevent_mob_spawning_inside` | Live. Removing rails lets mobs spawn in dry rails unless they supply a redstone signal |

A block added to `beds` keeps its usual landing behaviour. A change to that tag can still be refused if it changes a protected heightmap tag.

Packs can add or replace chat types, damage types, enchantments, armour trim materials and patterns, banner patterns, jukebox songs, instruments, painting variants, dialogs and animal variants and sounds. Only the data image is baked again. Missing entries stay in saved items and mobs. Paintings with a missing variant stay saved until the pack returns. World generation picks animal variants by biome without testing structures or moon brightness. Stock wolves and cats keep their default voice.

Each registry holds up to 4,096 entries, or 256 for variants. Each registry allows 4,096 spawn condition tests and 1 MiB of network NBT from packs. The enchantments together can have up to 16,384 steps, 256 actions and eight explosions or disks. Unsupported enchantment effects and conditions stop the load and name their file.

Value effects can nest `all_of` up to 32 levels to apply arithmetic in order. Requirements run once per group, even if it is empty. A `random_chance` can use an explicit constant wherever the effect provides a random stream. An empty `weather_check` always passes.

For `item_damage`, `block_experience` and `ammo_use`, `match_tool` can combine item ids or tags, an exact count or inclusive count range, and an exact `minecraft:damage` component. Ammunition checks see the whole stack before the shot. A missing damage component differs from zero.

The enchantment baker still refuses these cases.

* `exponential` multiplies by the base raised to the exponent. To avoid undefined powers, it needs a positive constant, linear, squared or clamped base at all levels, or a constant non-negative integer exponent.
* `projectile_spawned` can nest unconditional ignition actions up to 32 levels. Other nested sequences need ordered dispatch across targets and a shared condition. The existing handlers run by action type. Arbitrary summons need entity creation and ownership rules, disks need bounded block predicates and placement, and explosions need their own damage and block interaction settings. Only the specialised forms used by Channeling, Frost Walker and Wind Burst are supported.
* Requirements can only use inputs supplied by their effect. For example, the weather input tracks thunder but lacks rain. Tool component checks beyond damage are unsupported. Other loot conditions, providers and entity fields need a richer event context before they can be evaluated reliably.

**Worldgen packs** are deferred. Terrain and features already parse vanilla's JSON when a generator is built, so an override is a merge before parsing, but the parsers trust their input, types vanilla doesn't use aren't written, biome placement is baked from the generator's report, and structures are static tables with hand-written pieces.

RAM: a pack costs roughly its compact size, a few hundred bytes per recipe or loot table and two bytes per tag member in each order. The risk is the transient parse, so files are parsed one at a time and the heap is trimmed afterwards.

Stages 1 to 8 are implemented. The stages:

| # | Stage | Proven by |
| --- | --- | --- |
| 1 | Find packs, read `pack.mcmeta`, select from and write back to `level.dat`, report what is ignored, `/datapack list` | Fixture packs built in the tests |
| 2 | Tag keys and vanilla's member order | `tools/datapack-probe` tag dump from vanilla |
| 3 | Tags from packs at startup | `tools/datapack-probe` tag dump with packs |
| 4 | `/reload`, `/datapack enable`, `disable` and `create` | `tools/datapack-probe` reload recordings, Azbot |
| 5 | Recipes | Probe grid fixtures, `--recipe-dump` with a pack |
| 6 | Loot tables, predicates, item modifiers and number providers | `tools/datapack-probe` loot recordings, Azbot |
| 7 | Synced registry entries | Registry recordings and the datapacks bot |
| 8 | Villager and wandering trader trades | Merchant packets across reloads and restarts in `tools/datapack-probe` |

### Clients

What the protocol allows is the constraint, so it comes first.

- **Built-in registries are never synced.** Blocks, block states, items, entity types, menus, particles, sounds, block entity types: the vanilla client has them compiled in and no packet teaches it more. A state id it does not know is a decode failure.
- **Data-driven registries are synced in configuration.** Biomes, dimension types, damage types, enchantments, painting, wolf, cat and other variants, trims, banner patterns, jukebox songs, instruments, chat types, dialogs. The datagen extractor exports vanilla's synced registry list in packet order to `glowberry/synced_registries.json`. The build sorts each registry's entry names from the generated data. The client assigns entry ids in the order it receives them, so appending keeps vanilla's ids.
- **Known packs.** The client says which packs it has, and entries from those are sent as bare ids. A vanilla client knows only `minecraft:core`. Every mod, pack or override entry is sent in full, so the choice is per entry, not per connection.
- **Server-only data.** Loot tables, worldgen beyond biomes, structures and most of a recipe never leave the server. Recipes reach the client only as displays made of items it knows.
- **Custom payloads** are ignored by a vanilla client and are how modded clients negotiate.

So, by tier:

| | Vanilla client | With a resource pack | Fabric client with the mod |
| --- | --- | --- | --- |
| Recipes, loot, tags, advancements, worldgen, structures | Yes | | Yes |
| New biomes, dimensions, enchantments, damage types, variants | Yes | Textures and names | Yes |
| New items | A vanilla item with components (name, model, food, tool, equipment) | Own model and texture | Real item |
| New blocks | A vanilla state standing in | Retextured sacrificial states, or a display entity per block | Real block |
| New entities | A vanilla type or display entities | Models through item displays | Real entity |
| New screens, key binds, rendering, client prediction | No. Vanilla menus and dialogs only | No | Yes, if the port implements the mod's payloads |

**Tier B mechanics.** Each server-only state declares a vanilla state to show, and each server-only item a vanilla item plus components and a `custom_data` marker to map it back when the client sends it.

- Chunks stay a copy. Sections carry local palettes, so a paletted section rewrites only its palette entries and copies its packed words untouched. A uniform section maps one value. Only a direct section holding mapped states needs a pass over its entries, and those are rare.
- Everything else that carries a state or item id crosses one `wire()` function at the encode boundary: block updates, level events, particles, entity data, item stacks, and the stack hashes the client sends in container clicks.
- The stand-in should share the real state's collision shape, since the client predicts movement against it. Registration warns when it does not.
- Limits to be honest about: mining progress and sounds are the stand-in's, sacrificial states are a finite pool, and display entities cost client frame time and server tracking.

**Tier C mechanics.** Fabric's sync is one clientbound payload in configuration: for each modded registry, entry name to raw id. The client remaps to the server's ids, which is why allocation rule 2 is enough. Glowberry sends it, refuses clients that cannot receive it (as Fabric servers do), and gives ports a way to register their own payload channels. NeoForge has a larger handshake of its own and comes later, when a wanted mod exists only there.

**One wire view.** A server either requires the mod set or it does not, so all clients decode the same bytes. Per-client views would mean encoding broadcasts and chunks twice.

### Why compiled-in crates

| | For the port's author | For the server |
| --- | --- | --- |
| **Rust crate, compiled in from `mods/`** (recommended) | Typed API, generics, the compiler checking hooks. Published like any crate | Zero call overhead, static facts in rodata and content in the cache, one binary. A build when the set changes, a toolchain or a bundle to get one, no sandbox, no reload |
| Dynamic library | The same code, plus an ABI to respect. Rust has no stable one, so library and server must share a compiler and every dependency version, which is static linking with more ways to fail | Drop-in with no build. Tables can no longer be baked, so heap copies. Unloading is unsound |
| WASM with a wide API | A sandbox and drop-in installs, but every hook crosses a boundary with marshalled state: six `reshape` calls per block change, AI every tick | The whole world model frozen as a stable ABI. All content on the heap |

A content mod is thousands of hook calls per tick into code that must not reorder anything. That wants direct calls and shared types. Building from the folder keeps those and still lets an admin install a mod by dropping in a file; what it costs is the build.

## 4. Shared and separate

Shared:

- **Events.** One bus, one mask, the same fire sites. Mods register `fn` handlers with typed arguments and run first; plugins get the scalar form.
- **Commands and permissions.** One dispatcher, one permission model.
- **Registries.** Plugins read the same tables mods and vanilla fill. Vanilla ids are stable across every build; mod ids are stable for a given build.
- **Client views.** A plugin's custom item is the tier B item trick done by hand.
- **Caches.** `plugins/.cache` and `mods/.build` work the same way: keyed by content hash, built by a child process so the compiler's memory never counts against the server, holding native code and so writable only by the server's user, and safe to delete. A mod build's content images live in the content cache, under `cache/<version>/mods-<key>/`.

Different:

| | Plugins | Mods |
| --- | --- | --- |
| Trust | Sandboxed, capped | Full, like a Java mod |
| Lifetime | Loaded and reloaded while running | Fixed at build; changing the set means a build and a restart |
| Installing | Drop a `.wasm` in `plugins/` | Put a mod crate directory in `mods/` and build it with Cargo |
| Adds registry entries | Never | Yes |
| Behaviour hooks | Events at the edges of actions | `Behaviour` tables inside them |
| API | Narrow, versioned ABI | Wide, typed `glowberry-mod-api` with its own semver |
| Clients | Always vanilla | By tier |
| Cost when absent | One mask test per site | One directory listing at startup |

The rule of thumb: what a block, item or entity *is* belongs in a mod's tables; reacting to what players *do* belongs in events.

## 5. Open questions

- **Building on small hosts.** Panel hosts and 512 MiB machines cannot build. Bundles cover them; a container image with the toolchain, or a build service, could come later if bundles prove awkward.
- **Baking data packs.** When a build happens anyway, a pack in `mods/` could become one more bake layer and cost no heap. Not worth building until a large pack shows up.
- **Dumping a Java mod's data.** Only the fact fragments need an extractor. Running the mod under Fabric with our extractor would give exact `blocks.json` and `block_data.json` fragments as a black box, as `datagen` does for vanilla. It probably works and has not been tried. Otherwise a port's author writes the fragments by hand. The content is the `data/` folder of the Java mod's own jar, copied as it is.
- **Mod biomes.** The biome parameter list is a fact in the binary, so a mod that adds overworld biomes would have to change a fact table through a merged fragment. Out of scope until a port needs it. Worldgen mods on an existing world also leave seams, as worldgen packs would.
- **A generated consts module.** Mods look names up at registration instead of using consts such as `block::OAK_LOG`. A generated consts module per Minecraft version could come later if ports miss it.
- **Fabric's client after a remap.** The design assumes it renumbers block states in server block order. Check with a real Fabric client before building on it.
- **Signed chat.** The current relay is unsigned. If signed chat is added, a plugin rewriting a message would need to send it as a system message.
- **Handlers after a cancel.** Logging plugins want to see cancelled events. A later `observe` flag would do; not in the first cut.
- **Removed mods.** One unknown block empties a whole chunk on screen. A placeholder state that round-trips the saved name would be kinder, at the cost of a side table per chunk.
- **Per-plugin budgets.** Tune fuel and memory caps as plugins develop more demanding handlers.
- **Platforms.** The cache uses Unix file permissions and descriptors. Benchmarks and integration checks run on Linux.
- **Tick timers.** `on_tick` at 46 ns is cheap enough that a wake-me-in-N-ticks import can wait.

## 6. Staged plan

Sizes are rough lines of Rust, tests included.

| # | Build | Unlocks | Size |
| --- | --- | --- | --- |
| 1 | `glowberry-mod-api` with `Mod`, `Registrar` and the traits moved out of the server; `glowberry-server` as a library with `run(mods)`; vanilla becomes the first mod | Everything below | 600, mostly moves |
| 2 | Event bus: mask, native handlers, the fire sites in section 2, cancellation along vanilla's refusal paths | Mods reacting to players; built-in features such as spawn protection | 400 |
| 3 | Dispatcher: `Execute` and requirement as data, a console source, permission nodes, per-player trees | Commands from mods and plugins | 400 |
| 4 | Plugin host: Wasmtime runtime, `glowberry-plugc`, the ABI, the guest crate, action queue, caps, reload, one example plugin | Plugins | 1,800 |
| 5 | Fact merge as a library shared with `xtask`, namespaces in the build scripts and bakers, the mod id check, the content ZIP | Tier A mods and compiled-in content, built by hand | 600 |
| 6 | The `mods/` folder: recognition, manifest checks, the build key, workspace generation, `glowberry build`, the startup check and exec, the no-toolchain error, one example mod. Publish `glowberry-mod-api` (reserve the name now) and `glowberry-plugin` | Drop-in mods for admins with a toolchain | 900 |
| 7 | `mod add` and `mod update`, `mods.lock`, `glowberry bundle` | Pinned installs from crates.io and git; modpacks; admins without a toolchain | 500 |
| 8 | `wire()` views, palette remap, item mapping both ways, resource pack push | Tier B: custom content on vanilla clients | 1,200 |
| 9 | Data packs, in the stages listed under [Data packs](#data-packs): the report, tag keys, tags, `/reload`, recipes, loot, synced registry entries | Data packs | 4,500 |
| 10 | Custom payload packets, Fabric registry sync, payload channels for ports | Tier C | 600 |

ABI v1 implements the plugin portions of steps 2 to 4. Timber exercises the server library, the native break hook and the Tier A build and content paths in steps 1, 2, 5 and 6. Steps 8 and 10 widen what a mod can show clients. As entity, recipe and loot support expand, keep new types in tables keyed by id and their data in the compact baked form. Worldgen should do the same for feature, carver and density function types, which `glowberry-features` and `glowberry-terrain` still match by name. Every type that enters `glowberry-mod-api` is a promise, so add to it as ports need things, not ahead of them.

## 7. What blocks this today

- **Distribution.** The crate names are reserved. Installing, updating and bundling mods still needs commands and lockfiles.
- **Command extensions.** The dispatcher handles native commands and plugin literals, and command trees use op levels. A mod registrar still needs access to the private builder. Console input, plugin arguments, plugin suggestions and per-player permission grants need their own designs.
- **More fire sites.** Placement decides its state inside `block::use_item_on`, where the placement hook will live. Break and interact hooks need to preserve client correction. Damage hooks need a common point before health changes. Item grants will need to go through the existing inventory and drop paths.
- **Vanilla registration.** Block and mob behaviours still use the server's private registrars. Moving those APIs out should follow a mod that needs them.
- **Generation tags ([#93](https://github.com/glowberry-mc/glowberry/issues/93)).** A worker can still be decorating a chunk during a reload. Changing its tags mid-job could mix two sets of rules in the same chunk. Some structure rules also rely on properties shared by all members, such as the facing of stairs. Supporting edits needs a consistent view for the job and validation of those assumptions. The build collects references from world generation JSON and `check_generation_tags` lists direct reads.
- **Missing packets.** No custom payload in either direction (`packets/config.rs:66` and `game.rs:781` drop unknown ids) for plugins. Tier C needs custom channels.
- **Wire ids equal server ids everywhere.** Chunk encoding (`world/palette.rs`), block updates, and the inventory's idea of what the client holds (`inventory.rs:35`) all assume it. Tier B needs the `wire()` boundary. Tier A and tier C mods do not.
- **Derived tables assume the baked counts**, which stays correct with merged data: `GLOBAL_BITS` (`world/palette.rs:19`) and the occlusion table (`glowberry-light/src/occlusion.rs:38`). Only the biome bit width has to follow the overlay's count.
