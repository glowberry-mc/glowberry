# Extensibility

Two ways to extend PatinaMC, how each works, and what they share. This is a design: none of it is built yet. Section 7 lists what in today's code stands in the way.

- **Plugins** react to events and act through a narrow API. They are untrusted, sandboxed, capped and hot reloadable. Vanilla clients connect unchanged.
- **Mods** add content (blocks, items, entities, worldgen, recipes) and are ports of Java mods. They are trusted Rust, compiled in, and register exactly as vanilla does.

## 1. Recommendations

1. **Plugins run as WASM on Wasmtime, loaded precompiled.** The server links Wasmtime without its compiler; a helper binary compiles `plugins/*.wasm` to a cached `.cwasm` in a child process. Measured cost: about 0.5 MiB of RSS for the runtime and the first plugin, about 20 KiB per further instance, 46 ns per event. Nothing is created when `plugins/` is empty.
2. **The plugin ABI is plain core WASM**: one export per event, scalar arguments, strings as pointer and length. No component model. wasmi can run the same plugins if the helper binary ever becomes a nuisance.
3. **Events fire at fixed points on the game thread, and plugin writes are queued.** A handler reads state at once and may cancel; anything it changes is applied after the triggering action has finished, in handler order. Plugins never run inside a vanilla action.
4. **Mods are Rust crates linked into the binary.** `patinamc-server` becomes a library with `run(mods: &[&Mod])`; the stock binary and any modded distribution are five-line `main`s. No dynamic library ABI, no WASM for mods.
5. **Mod data goes through the same build-time pipeline as vanilla's.** `cargo xtask datagen` merges each mod's data into `data/generated`, with mod blocks and states numbered after vanilla's. The build script then bakes one set of tables into rodata. Vanilla ids never move, lookups stay a static index, and mods cost no heap for static data.
6. **Runtime data packs are an overlay on the baked tables**, built at startup only when the world has packs beyond vanilla's. No packs, no heap.
7. **Three client tiers, one wire view per server.**
   - A, data only: vanilla clients, nothing to map.
   - B, server-side content: real blocks and items on the server, each mapped to a vanilla stand-in on the wire (as Polymer does). Vanilla clients, with an optional resource pack.
   - C, client mod required: a Fabric client with the original Java mod. PatinaMC speaks Fabric's registry sync. A server with any tier C mod refuses clients without it, so every client sees the same bytes and broadcasts are still encoded once.
8. **Shared machinery: one event bus, one command dispatcher, one set of registries.** Mods use them natively; plugins see a narrow, versioned slice.

## 2. Plugins

### Events

Each event is one optional export. Exporting it is the subscription; there is no manifest for it.

| Event | Fires | Cancel means | Site today |
| --- | --- | --- | --- |
| `on_join(player)` | After the player is in the world and others know | The join message is not broadcast | `game.rs:467` |
| `on_leave(player)` | Before the player is removed | The leave message is not broadcast | `game.rs:609` |
| `on_chat(player, text)` | After validation, before relay | Nobody receives it | `game.rs:725` |
| `on_command(player, text)` | Before parsing, for every command | The command is swallowed | `commands/mod.rs:156` |
| `on_block_break(player, pos, state)` | After the reach check, before the write | The block stays; the client is corrected | `game.rs:876` |
| `on_block_place(player, pos, state, hand)` | Once the placed state is chosen, before the write | Nothing is placed; the client is corrected | `block/interact.rs:72` |
| `on_interact(player, pos, face, hand)` | Before the block or item sees a right click | The click does nothing | `game.rs:907`, `game.rs:774` |
| `on_damage(victim, amount, type)` | Before health changes | No damage | Nothing yet: everyone is in creative (`game.rs:79`) |
| `on_tick(tick)` | Start of the tick, before `world.tick()` | Not cancellable | `game.rs:1100` |

Players are named by entity id, which is never reused, so a stale id fails softly. Handlers return 0 to continue or 1 to cancel.

Block events fire for the player's own action only. Neighbour updates, ripples and (later) pistons and fluids fire nothing: a per-update event is the most expensive thing a plugin API can offer and the easiest way to reorder vanilla.

### Ordering and cancellation

- Handlers run in a fixed order: mods in registration order, then plugins by file name. The first cancel stops the dispatch.
- A cancelled action takes the path vanilla already takes when it refuses the action. A cancelled break resends the block (`game.rs:896`), a cancelled place or interact falls through to the resends at `game.rs:965`. No new client-visible behaviour is invented.
- During a handler, reads (block at, player position, held item, registry lookups) answer at once. Writes go to a queue.
- The queue is applied when the triggering action has finished or been cancelled, before the next packet or tick phase. To a player, plugin effects look like packets from an invisible client arriving right after the action. Vanilla's own order within an action is untouched, and the borrow checker agrees: the fire site holds no plugin borrow while the world is being mutated.
- Queued block writes go through `BlockWorld::set_block` with the default flags, so neighbours reshape and clients hear about it exactly as for a player's edit.

### Actions (first set)

`log`, `send_message(player, text, overlay)`, `broadcast(text)`, `kick(player, reason)`, `teleport(player, pos, rot)`, `set_block(pos, state)`, `get_block(pos)`, `player_name/uuid/position/held_item`, `give(player, item, count, components)`, `play_sound`, `run_command(text)` as the console, `register_command`, `has_permission(player, node)`, `storage_get/set` (a small per-plugin key-value file), `block_state(name)` and `item(name)` to resolve ids.

Plugins resolve names to ids when they load and never hard-code ids. Not offered: threads, files, sockets, clocks other than the tick count, or any way to add registry entries. A plugin can still make a custom item out of a vanilla item plus components (`item_model`, `item_name`, `custom_data` as its marker) and react to `on_interact`, which is how Paper plugins do it and needs nothing from the server.

### Zero cost when unused

- `Game` gains one `u32` mask with a bit per event that has any handler, and an `Option<Box<PluginHost>>`. A fire site is `if mask & BIT != 0 { ... }`; the event's arguments are not even gathered otherwise.
- No engine, store or thread exists until a plugin is loaded.
- Wasmtime's runtime adds about 0.9 MB to the binary. Text that never runs is never resident. A `plugins` cargo feature (on by default) removes it entirely.

### Runtime


| Runtime | Binary | RSS, runtime and first plugin | Of which private | Per further instance | Per event |
| --- | --- | --- | --- | --- | --- |
| Wasmtime, runtime only, precompiled plugin | +0.9 MB | +0.54 MiB | 56 KiB | 23 KiB | 46 ns |
| Wasmtime with Cranelift in process | +11.5 MB | +8.6 MiB | 1.4 MiB | 16 KiB | 47 ns |
| wasmi (interpreter) | +2.4 MB | +1.4 MiB | 200 KiB | 94 KiB | 272 ns |
| Luau | +1.9 MB | +0.5 MiB, on a baseline 3 MiB higher from the C++ runtime | 264 KiB | 208 KiB | 273 ns |
| Native `cdylib` | 0 | 0 | 0 | The library | A call |

A second, different plugin also maps its own code: about 0.3 MiB for Wasmtime (a 78 KB `.cwasm`, file backed) and about 0.7 MiB for wasmi. For scale, an idle PatinaMC is 8.4 MiB.

**Recommendation: Wasmtime, runtime only.** It is the smallest and the fastest, compiled code is file backed and shared, and dropping a store frees everything a plugin ever allocated.

- **Compiling.** A `patinamc-plugc` binary (Wasmtime with Cranelift) turns `name.wasm` into `plugins/.cache/<hash>.cwasm`, keyed by the module's hash, the Wasmtime version and the CPU features. The server spawns it for new or changed plugins, so the 7 MiB compiler peak lands in a short-lived child and never in the server's RSS.
- **Trust.** `Module::deserialize_file` is `unsafe`: a `.cwasm` is native code. The cache directory must be writable only by the server, and the plugin host crate needs an `unsafe_code` allowance like the one `malloc_trim` has. The `.wasm` is the sandbox boundary; the `.cwasm` is as trusted as the binary.
- **Memory cap.** `StoreLimits` per plugin, 8 MiB by default, set in server config and never by the plugin. Host-side memory spent on a plugin's behalf is capped too: queue length per handler, string lengths, storage size. Wasmtime reserves about 4 GiB of address space per plugin; that is virtual, not RSS, and `memory_reservation` shrinks it (at 74 ns per event) for hosts that limit address space.
- **CPU cap.** Epoch interruption, with a deadline of a few milliseconds per call. A Tokio timer bumps the epoch. A plugin that overruns or traps is unloaded and logged; its queued actions are dropped.
- **Hot reload.** `/patinamc reload <plugin>`: compile in the child, instantiate, call `patina_init`, then swap at a tick boundary, drop the old store, re-register commands and resend command trees. In-memory state does not survive; `storage_*` does. No file watcher.
- **ABI.** Imports live in a `patina` module and take scalars plus pointer and length pairs. Variable data going in is written to a buffer the guest hands out through `patina_buffer(len)`. A `patina_abi` export carries the version. A `patinamc-plugin` guest crate wraps all of it in a typed Rust API; other languages bind the same dozen imports.

Rejected:

- **Luau.** The friendliest language and no compile step, but one language only, ten times the per-plugin memory, a C++ toolchain in the build, and six times the call cost.
- **wasmi.** The fallback. It loads `.wasm` directly with no helper binary and no `unsafe`, for about 1 MiB more and six times the call cost. The ABI above keeps this door open.
- **Native.** Free to run, but no sandbox, no memory cap and no sound unload. Trusted native code is what mods are for.
- **The component model.** Typed interfaces for free, but it ties the ABI to Wasmtime and adds weight a dozen imports do not need.

### Commands and permissions

Plugin commands join the existing dispatcher, so parsing, suggestions, the client's command tree and vanilla's error messages work unchanged.

- A plugin registers a tree of literals and arguments from the existing `CommandArgument` kinds, with a handler index per executable node. Arguments arrive parsed.
- `Execute` becomes an enum: `Native(fn)` or `Plugin { plugin, handler }`. `Suggest` likewise.
- A node's requirement becomes data: `Level(u8)` or `Permission(node)`. A permission node is a dotted string with a default op level, declared by whoever registers it. `permissions.json` grants or revokes nodes per player UUID on top of `ops.json`. Groups and inheritance are left to a plugin, through `has_permission`.
- Visibility is computed per player rather than per level, and a player's tree is resent when their permissions change or a plugin reloads.
- Vanilla's names win a clash. A plugin command is always reachable as `plugin:name`, as on Bukkit.
- Unloading a plugin removes its nodes. Names are interned so reloads do not leak.

## 3. Mods

### Registration

```rust
pub struct Mod {
    pub id: &'static str,
    pub register: fn(&mut Registrar<'_>),
}

fn main() {
    patinamc_server::run(&[&farmers_delight::MOD]);
}
```

`Registrar` hands out what vanilla itself registers through: block behaviours and item placement (`Rules`), commands, event handlers, and as they come to exist, entity types and their pools, block entity types, recipe and loot function types, worldgen feature and density function types, tier B client views and tier C payload channels. Vanilla is the first `Mod` in the list. The stock binary lists in-tree mods under `mods/` behind cargo features; an out-of-tree distribution writes its own `main`.

Java mods lean on mixins, which have no general equivalent. A port replaces a vanilla block's `Behaviour` with a wrapper, or listens to events, and where neither reaches it adds a hook upstream. Being compiled in is what makes that workable.

### Static content: one pipeline

Today `cargo xtask datagen` writes `data/generated` and the `patinamc-data` build script turns it into rodata. Mods join at the first step:

- A mod ships `data/` in the generator's own formats: a `blocks.json` fragment, registry entries, `patinamc/block_data.json` rows, item components, and its data pack (tags, recipes, loot tables, worldgen).
- `cargo xtask datagen --mod <path>` merges the fragments into `data/generated`. `PATINAMC_DATA_DIR` already lets a distribution point somewhere else.
- The build script bakes one set of tables. `STATES`, `BLOCKS`, tags and property arithmetic need no second code path, and `BlockState::data()` stays a static index.
- The build script emits the list of merged mod ids. `run` checks it against the `Mod`s it was given and stops with the `datagen` command to run if they differ.

Id allocation, fixed by the merge:

1. Vanilla, exactly as Mojang's generator numbers it. Generated consts and tests against vanilla stay valid whatever is installed.
2. Blocks a tier C client knows, in the order the client will be told.
3. Server-only (tier B) blocks.

Each block owns a contiguous run of states, properties sorted by name with the last varying fastest, as vanilla enumerates them. A tier C port must declare the same properties and values as the Java mod or its state ids will not line up with the client's.

Limits: vanilla uses 35,723 of the 65,536 ids a `u16` holds, leaving 29,813. Direct sections already use 16 bits per entry, because 35,723 is past 32,768, so mod states change no bit width and no packing. Overflow fails the build with a clear message; widening `BlockState` is the separate decision `docs/memory.md` already notes.

Worlds store blocks and items by name, so ids may differ between builds. A chunk naming a block that no longer exists fails to load and is therefore shown empty and never saved (the standing rule). That is safe but harsh for a removed mod; see the open questions.

This replaces the plan in `docs/memory.md` to build and leak a combined table at startup. It is cheaper (no heap copy, no startup work) and keeps the "mod registration must run before the freeze" risk out of the picture: the freeze is the compiler.

The cost is real: a server admin cannot drop in a mod. Someone builds a distribution. For ports written in Rust that someone already exists, and the same mod list has to be agreed with clients in tier C anyway.

### Data packs

Vanilla loads its data pack and the world's `datapacks/` at startup. PatinaMC bakes vanilla's (and compiled mods') pack at build time and should keep doing so: the 30 MB of JSON becomes rodata that is resident only where touched.

World data packs are an overlay:

- Built at startup only if the world enables a pack beyond the built-in ones. Otherwise every registry points straight at rodata, as now.
- Per data-driven registry: `base: &'static [T]`, plus `overrides` (sorted by id) and `extra: Vec<T>` on the heap. New entries get ids after the baked ones. JSON is parsed into the same compact form the build script emits, then dropped, then `malloc_trim`, as startup already does.
- Tags are re-flattened for any registry a pack touches, because packs append to and replace vanilla's tags. Code holding `&'static [u32]` tag slices has to read through a tag view instead.
- A pack cannot add blocks, items or entity types; vanilla's cannot either.
- `/reload` rebuilds the overlay for what vanilla reloads (tags, recipes, loot, advancements, functions) and swaps it at a tick boundary. Synced registries and worldgen need a restart, as in vanilla.

RAM: a pack costs roughly its compact size, a few hundred bytes per recipe or loot table. The risk is the transient parse, so parse one file at a time.

Until this exists, a world with packs enabled should log that they are ignored. Silently ignoring them is a parity gap.

### Clients

What the protocol allows is the constraint, so it comes first.

- **Built-in registries are never synced.** Blocks, block states, items, entity types, menus, particles, sounds, block entity types: the vanilla client has them compiled in and no packet teaches it more. A state id it does not know is a decode failure.
- **Data-driven registries are synced in configuration.** Biomes, dimension types, damage types, enchantments, painting, wolf, cat and other variants, trims, banner patterns, jukebox songs, instruments, chat types, dialogs. A vanilla client accepts new entries in all of them. Ids are simply the order sent, so appending keeps vanilla's.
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

**Tier C mechanics.** Fabric's sync is one clientbound payload in configuration: for each modded registry, entry name to raw id. The client remaps to the server's ids, which is why allocation rule 2 is enough. PatinaMC sends it, refuses clients that cannot receive it (as Fabric servers do), and gives ports a way to register their own payload channels. NeoForge has a larger handshake of its own and comes later, when a wanted mod exists only there.

**One wire view.** A server either requires the mod set or it does not, so all clients decode the same bytes. Per-client views would mean encoding broadcasts and chunks twice.

### Why compiled-in crates

| | For the port's author | For the server |
| --- | --- | --- |
| **Rust crate, linked in** (recommended) | The whole typed internal API, generics, the compiler checking ids and hooks. But the API is unstable until 1.0, and every server update means a rebuild | Zero call overhead, static data in rodata, one binary. No drop-in installs, no sandbox, no reload |
| Dynamic library | The same code, plus an ABI to respect. Rust has no stable one, so library and server must share a compiler and every dependency version, which is static linking with more ways to fail | Tables can no longer be baked, so heap copies. Unloading is unsound |
| WASM with a wide API | A sandbox and drop-in installs, but every hook crosses a boundary with marshalled state: six `reshape` calls per block change, AI every tick | The whole world model frozen as a stable ABI. All content on the heap |

A content mod is thousands of hook calls per tick into code that must not reorder anything. That wants direct calls and shared types.

## 4. Shared and separate

Shared:

- **Events.** One bus, one mask, the same fire sites. Mods register `fn` handlers with typed arguments and run first; plugins get the scalar form.
- **Commands and permissions.** One dispatcher, one permission model.
- **Registries.** Plugins read the same tables mods and vanilla fill. Vanilla ids are stable across every build; mod ids are stable for a given build.
- **Client views.** A plugin's custom item is the tier B item trick done by hand.

Different:

| | Plugins | Mods |
| --- | --- | --- |
| Trust | Sandboxed, capped | Full, like a Java mod |
| Lifetime | Loaded and reloaded while running | Fixed at build |
| Adds registry entries | Never | Yes |
| Behaviour hooks | Events at the edges of actions | `Behaviour` tables inside them |
| API | Narrow, versioned, stable | Internal, unstable until 1.0 |
| Clients | Always vanilla | By tier |
| Cost when absent | One mask test per site | Nothing |

The rule of thumb: what a block, item or entity *is* belongs in a mod's tables; reacting to what players *do* belongs in events.

## 5. Open questions

- **Dumping a Java mod's data.** Running the mod under Fabric with our extractor would give exact `blocks.json` and `block_data.json` fragments as a black box, as `datagen` does for vanilla. It probably works and has not been tried. Otherwise a port's author writes the fragments by hand.
- **Fabric's client after a remap.** The design assumes it renumbers block states in server block order. Check with a real Fabric client before building on it.
- **Signed chat.** `on_chat` can cancel freely. Rewriting a message only works while chat is unsigned, as now (`game.rs:667`); with signatures a rewrite has to become a system message.
- **Handlers after a cancel.** Logging plugins want to see cancelled events. A later `observe` flag would do; not in the first cut.
- **Removed mods.** One unknown block empties a whole chunk on screen. A placeholder state that round-trips the saved name would be kinder, at the cost of a side table per chunk.
- **Per-plugin budgets** (8 MiB, a few milliseconds) are guesses until real plugins exist.
- **Windows and macOS.** The numbers are Linux's. Precompiled loading works on all three but was only measured here.
- **Tick timers.** `on_tick` at 46 ns is cheap enough that a wake-me-in-N-ticks import can wait.

## 6. Staged plan

Sizes are rough lines of Rust, tests included.

| # | Build | Unlocks | Size |
| --- | --- | --- | --- |
| 1 | `patinamc-server` as a library with `run(mods)`, `Mod` and `Registrar`; vanilla becomes the first mod | Everything below; in-tree mods | 400, mostly moves |
| 2 | Event bus: mask, native handlers, the fire sites in section 2, cancellation along vanilla's refusal paths | Mods reacting to players; built-in features such as spawn protection | 400 |
| 3 | Dispatcher: `Execute` and requirement as data, a console source, permission nodes, per-player trees | Commands from mods and plugins | 400 |
| 4 | Plugin host: Wasmtime runtime, `patinamc-plugc`, the ABI, the guest crate, action queue, caps, reload, one example plugin | Plugins | 1,800 |
| 5 | Data merge in `datagen`, namespaces in the build scripts, the mod id check | Tier A mods and compiled-in content | 600 |
| 6 | `wire()` views, palette remap, item mapping both ways, resource pack push | Tier B: custom content on vanilla clients | 1,200 |
| 7 | Data pack overlay for tags and synced registries, per-entry known packs, `/reload` | World data packs | 1,000 |
| 8 | Custom payload packets, Fabric registry sync, payload channels for ports | Tier C | 600 |

Steps 1 to 4 deliver plugins and stand alone. Steps 5 to 8 deliver mods, but a content mod has little to plug into until entities, survival, recipes and loot exist. When those are built, build them registry first: types in tables keyed by id that vanilla fills through `Registrar`, data in the compact baked form. The worldgen rewrite (issue #11) should do the same for feature, carver and density function types.

## 7. What blocks this today

- **The server is a binary only** (`crates/patinamc-server/Cargo.toml`). `Behaviour`, `BlockWorld` and `Rules` cannot be named from another crate. Step 1.
- **Commands are closed.** `Execute` and `Suggest` are bare `fn` pointers taking `&mut Game` (`commands/mod.rs:22`), requirements are `fn(u8) -> bool` (`:269`), `Builder` and `Dispatcher` are private (`:289`, `:341`), the source is a player index so there is no console (`:156`), and visibility is per level (`:383`). Node names are `&'static str` in the protocol crate (`packets/commands.rs:48`).
- **No fire sites.** Placement decides its state inside `block::use_item_on` (`block/interact.rs:72`), so `on_block_place` needs a hook there rather than in `game.rs`. `Inventory::add` is private (`inventory.rs:556`), which `give` needs.
- **No damage, no entities but players.** `GAME_MODE` is a creative constant (`game.rs:79`). `on_damage` is reserved until survival lands.
- **Vanilla families are found by name** (`block/vanilla/mod.rs:143`). Fine for vanilla, but `Rules::vanilla()` (`:117`, called at `game.rs:382`) has to become the first `Mod`.
- **Tags are static slices.** `Vanilla` holds `&'static [u32]` (`block/vanilla/mod.rs:32`) and `UpdateTags` takes `&'static [RegistryTags]` (`packets/config.rs:154`). Fine for compiled mods, wrong once a data pack changes a tag.
- **Configuration is all or nothing.** `net.rs:484` sends every synced entry with or without contents depending on one known pack, straight from the statics. Overlays and mod entries need it per entry.
- **Missing packets.** No custom payload in either direction (`packets/config.rs:66` and `game.rs:781` drop unknown ids) and no resource pack push. Tiers B and C need them.
- **Wire ids equal server ids everywhere.** Chunk encoding (`world/palette.rs`), block updates, and the inventory's idea of what the client holds (`inventory.rs:35`) all assume it. Tier B needs the `wire()` boundary. Tier A and compiled mods without stand-ins do not.
- **Derived tables assume the baked counts**, which stays correct with merged data: `GLOBAL_BITS` (`world/palette.rs:19`) and the occlusion table (`patinamc-light/src/occlusion.rs:38`). Only the biome bit width has to follow the overlay's count.
- **`unsafe_code = "deny"`** in the workspace lints. The plugin host needs a scoped allowance for loading precompiled modules.
