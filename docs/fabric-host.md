# Running Fabric mods on a Glowberry base


Priorities follow Glowberry's own order: low RAM first, then speed, then vanilla parity (never trading parity away silently).

## 1. Verdict

**[reasoned]** Neither extreme works across the whole Fabric ecosystem.

1. Running vanilla's Java server inside a GraalVM native image with Rust underneath (the room's turn 5 "guest engine") handles full content packs like Farmer's Delight, but Glowberry's own Rust gameplay never runs and the baseline sits at 414 to 418 MiB peak RSS today (projected 150 to 220 MiB after compact section leaves and workload profiles) `[measured for 415 MiB, reasoned for projection]`.
2. Trying to run every Fabric mod, including heavy content mods, on pure Java look-alikes backed by Glowberry's Rust collapses into reimplementing Mojang's Java class hierarchy. Farmer's Delight alone extends 58 distinct vanilla classes and interfaces and references 2,042 distinct vanilla members across 602 vanilla classes, on top of 25 server mixins, 20 Fabric API modules and Cardinal Components `[measured]`.

**[reasoned]** The right architecture is a **three-tier Glowberry-first host**, chosen automatically and deterministically at build time by a static bytecode verifier:

- **Tier 0 (Pure Rust, 0 MiB Java).** Data-only Fabric jars (21 of 250 non-optimiser mods in the corpus, 8.4%) and subsumed substrate optimisers load directly into Glowberry's Rust server with no Java runtime at all `[measured]`.
- **Tier 1 (Glowberry Host + Thin Look-Alike Isolate, target ~20 to 50 MiB total RSS).** Glowberry's Rust runs the entire game loop, world, chunks, light, entities, redstone, networking and persistence. Java compiles **only** the installed mods, a compact Look-Alike SDK backed by Glowberry's Rust handles, and native Fabric API shims into a small GraalVM Native Image shared library (`libglowberry_mods.so`) loaded on the game thread. Zero Mojang server gameplay classes are compiled unless a mod uses a tiny, self-contained mid-body mixin whose body stays inside the Look-Alike SDK. Covers event-driven and edge-mixin server-side mods (chat, commands, teleportation, simple gameplay tweaks), roughly 20 to 33% of all Fabric mods and 40% of strictly server-only mods `[measured for corpus share; prototype RSS pending in Section 8]`.
- **Tier 2 (Full Frozen Native Guest over Glowberry Rust Storage/Net, ~150 to 220 MiB target RSS; 415 MiB measured today without compact leaf/O3).** Automatically selected at build time when any installed mod fails the Tier 1 static verifier (for example, extending vanilla block/item/entity/menu hierarchies like Farmer's Delight, or injecting dozens of mid-body mixins like Vanish or Carpet). Glowberry prints the exact mod, class and reason that triggered promotion so the operator knows what cost the extra RAM.
- **Tier 3 (Stock Fabric Loader on HotSpot over Glowberry Rust Storage/Net, ~480 to 544 MiB tuned G1 `[measured]`).** Compatibility fallback only for Tier 2 packs that break closed-world analysis (runtime class downloading, scripting engines, uncaptured reflection).

## 2. Empirical evidence: why the earlier rejection was too broad, and where the real cliff sits

An earlier room study (`DESIGN.md` section 3.1) rejected method-level look-alikes after measuring 4,098 to 4,464 candidate members for Fabric API alone and 18,784 for a top-100 pack. Re-auditing that script (`fable/shim/shim.py`) and measuring real 26.4 Fabric mods inside the room's locked-down no-egress Docker sandbox reveals three over-counts in the earlier estimate, alongside the exact boundary where look-alikes genuinely hit a wall.

### 2.1 Three over-counts in the earlier analysis

1. **Edge-only mixins do not need vanilla method bodies.** `shim.py` counted every vanilla member referenced inside the body of every hooked method, even when the mixin only injected at `HEAD`, `RETURN` or `TAIL`. On `joinleavemessages`, that inflated 0 needed vanilla-body members to 110; on `simple-warp-tpa-home-back`, from 0 to 56; across Fabric API, 181 of 343 hooked methods are edge-only `[measured]`. When Glowberry runs the vanilla action in Rust, an edge-only hook only calls the mod's handler method at entry or exit.
2. **All 46 Fabric API modules were bundled together.** A small server-side mod typically references 0 to 5 Fabric API modules (events, commands, chat messages, permissions). When `glowberry-fabric` provides native look-alike implementations of those event modules directly over Glowberry's Rust hooks, Fabric API's own mixins never run in Java at all `[reasoned]`.
3. **Pure value types were lumped with live world state.** Roughly half of the vanilla members small server mods touch belong to pure data, text, geometry, NBT, codec or Brigadier command classes (such as block positions, vectors, chat components, identifiers and command builders). Those can live as plain Java value classes with zero Rust callbacks during normal manipulation, crossing the boundary only when passed to or returned from a live world handle `[measured]`.

### 2.2 Descriptor-exact 26.4 mod measurements


| Mod (26.4, licence) | Role | Edge hooks (notify / cancel) | Mid-body / Overwrite | Added fields | Vanilla types extended | Distinct vanilla classes (live state) | Distinct vanilla members: total (live / pure value / reg / cmd) | Vanilla refs in mid-body hooks only (vs all hooks) | Fabric API modules used |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `joinleavemessages` (MIT) | Chat / join | 3 / 1 | 0 / 0 | 1 | 0 | 10 (6) | 13 (8 / 5 / 0 / 0) | 0 (110) | none |
| `rightclickharvest` (MIT) | Crop tweak | 0 / 0 | 0 / 0 | 0 | 0 | 55 (23) | 92 (46 / 34 / 12 / 0) | 0 (0) | base, interaction-v0 |
| `simple-warp-tpa-home-back` (CC0) | Commands | 1 / 0 | 0 / 0 | 0 | 0 | 51 (15) | 94 (31 / 43 / 3 / 17) | 0 (56) | base, command-v2, entity, lifecycle, datagen |
| `clumps` (MIT) | XP tweak | 2 / 4 | 3 / 0 | 2 | 1 | 21 (12) | 29 (16 / 13 / 0 / 0) | 11 (30) | base |
| `cropsloverain` (MIT) | Growth tweak | 0 / 4 | 5 / 0 | 1 | 1 | 15 (8) | 19 (15 / 3 / 1 / 0) | 36 (45) | none |
| `fast-rtp` (MIT, root only) | Command | 0 / 0 | 0 / 0 | 0 | 0 | 67 (n/a) | 130 (incl. 488 w/ Jar-in-Jar `placeholder-api`) | 0 (0) | base, command-v2, lifecycle, permission |
| `advanced-chat` (MIT, root + JiJ) | Full chat | 7 / 2 | 8 / 0 | 5 | 4 | 233 (83) | 529 (163 / 288 / 40 / 24) | 118 (286) | base, command-v2, lifecycle, message-v1, permission |
| `vanish` (MIT) | Utility | 12 / 23 | 61 / 1 | 4 | 6 | 245 (101) | 526 (178 / 258 / 37 / 16) | 555 (895) | 7 modules |
| `farmersdelight` (MIT) | Content | 9 / 10 | 16 / 0 | 1 | 58 | 602 (301) | 2,042 (877 / 235 / 631 / 0) | 129 (305) | 19 modules (+ CCA) |
| `cardinal-components` (MIT) | Content lib | 37 / 3 | 13 / 0 | 11 | 7 | 115 (69) | 136 (77 / 32 / 6 / 0) | 243 (1,010) | 5 modules |
| `carpet` (MIT) | Technical | 85 / 48 | 144 / 0 | 44 | 30 | 817 (447) | 2,600 (1,536 / 396 / 272 / 170) | 1,486 (2,467) | none |

`[measured]` Every count above is descriptor-exact against the 26.4 server jar (`~/exp/room/neon/work/mod-analysis-summary.json`).

**What the table proves:**

1. **Five real small server-side mods combined are tiny.** Taking the union of `joinleavemessages`, `simple-warp-tpa-home-back`, `rightclickharvest`, `clumps` and `cropsloverain` gives only **118 distinct vanilla classes** (only **49** live-world-state classes) and **232 distinct vanilla members** across all five mods together `[measured]`. Three of the five (`joinleavemessages`, `rightclickharvest`, `simple-warp-tpa-home-back`) need **zero** vanilla method bodies compiled in Java.
2. **Jar-in-Jar utility libraries are a hidden multiplier.** `fast-rtp` itself has zero mixins and 130 vanilla members, yet bundles `placeholder-api` (122 classes, 348 vanilla members) inside its jar; `advanced-chat` bundles `placeholder-api`, `player-data-api` and `predicate-api` `[measured]`. Tier 1 must analyse the resolved closure including Jar-in-Jar dependencies, not just the outer mod jar.
3. **Selective vanilla compilation still explodes on content mods.** If instead of look-alikes we compile vanilla superclasses and callees selectively on the 26.4 jar (`~/exp/room/neon/work/reach-264.json`), even a strict static lower bound without virtual dispatch pulls in:
   - `joinleavemessages`: 13 direct methods -> 488 vanilla methods with `<clinit>` (0.7%) `[measured]`.
   - `rightclickharvest`: 62 direct methods -> 2,684 vanilla methods with `<clinit>` (3.8%) `[measured]`.
   - `clumps`: 25 direct methods -> 4,492 vanilla methods with `<clinit>` (6.3%) `[measured]`.
   - `farmersdelight`: 1,138 direct methods + 58 vanilla superclasses -> **2,031 vanilla classes / 8,227 concrete methods (11.5%)** even before virtual dispatch over block/item/entity/recipe registries, which expands into >55,000 methods under closed-world analysis (`DESIGN.md` section 11) `[measured]`.

### 2.3 Ecosystem share across the 250-mod corpus

Re-classifying the room's 250 non-optimiser, non-Fabric-API 26.x mods (`~/exp/room/neon/work/corpus-tiers-clean.json`, filtering out client-only `net/minecraft/client/*` references) gives:

| Bucket | All 250 mods | Share | Strictly server-only subset (n=37) | Median vanilla members | Examples |
| --- | ---: | ---: | ---: | ---: | --- |
| Tier 0: Data-only or pure library | 21 | 8.4% | 3 (8.1%) | 0 | Dungeons and Taverns, Incendium, Geophilic, Fabric Language Kotlin |
| Tier 1a: Zero vanilla subclasses, zero mid-body hooks | 31 | 12.4% | 6 (16.2%) | 33 | RightClickHarvest, No Chat Reports, Better Than Mending, AttributeFix, Difficulty Lock, Tree Harvester |
| Tier 1b: Tiny tweaks (`<=2` supers, `<=5` mid-body hooks) | 51 | 20.4% | 9 (24.3%) | 77 | Clumps, NetherPortalFix, Double Doors, Forgiving Void, FallingTree |
| Tier 2a: Moderate server mods (`<=5` supers, `<=15` mid-body) | 58 | 23.2% | 8 (21.6%) | 180 | Styled Chat, LuckPerms, WorldEdit, VeinMiner |
| Tier 2b: Heavy content or deep mixin mods | 89 | 35.6% | 11 (29.7%) | 527 | Farmer's Delight, Supplementaries, Carpet, Vanish, Universal Graves |


## 3. Solving the five hard parts

### 3.1 Hard part 1: Look-alike semantics and mapping onto Glowberry's Rust

In Tier 1, every vanilla type reachable by the pack is backed by one of three clean representations in `glowberry-fabric`:

1. **Pure Java value and command classes (zero FFI while manipulated).**
2. **Read-only registry and fact flyweights.**
3. **Stateful Rust-backed look-alikes with stable Java object identity.**

**Object identity and Mixin-added fields.**
- Look-alikes are interned in a per-isolate `LiveHandles` table keyed by their Rust handle (`conn_id`, `entity_id`, `dim_id`).
- Any handle class that carries Mixin-added fields (or is retained by a mod) stays strongly rooted in `LiveHandles` until Glowberry fires its lifecycle removal hook (`on_player_leave`, `on_entity_removed`), at which point the table entry is dropped so GC reclaims the Java wrapper.
- Handles for classes with zero Mixin-added fields and transient identity (such as `BlockState` flyweights) are created lazily or cached by numeric ID, costing zero bytes for untouched entities and chunks `[reasoned]`.

### 3.2 Hard part 2: Seams where mods hook Glowberry's Rust

We handle hooks in three ordered layers, strictly keeping Mojang names out of Glowberry's MIT core:

1. **Fabric API event and command seams (zero Mixin weaving).**
   Glowberry's MIT core exposes a small, game-domain event hook table (extending the bitmask pattern already used for WASM plugins in `crates/glowberry-server/src/game/plugins.rs` and compiled mods in `crates/glowberry-server/src/compiled_mods.rs`). When no Java mod subscribes to a bit, the cost on the Rust hot path is one integer bit test. The initial Tier 1 seam set maps directly onto existing Glowberry sites:
   - Server startup, tick start/end, shutdown (`game.rs::run`, `game.rs::tick`)
   - Command registration and execution (`commands/mod.rs` integrating Brigadier trees from Java)
   - Player join (before/after), leave, respawn, death (`game.rs::join`, leave handler, `game/respawn.rs`)
   - Player chat and system message broadcast (`game.rs::relay_chat`, broadcast helper)
   - Block interaction (`game.rs::use_item_on`), block break before/after (`game/survival.rs`)
   - Entity spawn/remove, XP orb merge/pickup (`game/orbs.rs`), crop random tick (`game/random_ticks.rs`)
2. **Edge-only Mixin binding (zero vanilla method bodies).**
   At freeze time (`glowberry-fabric`), the build tool inspects every Mixin in the pack. If a Mixin targets a known Tier 1 seam with an edge-only injector (`@Inject` at `HEAD`/`RETURN`/`TAIL`, `@ModifyReturnValue`, `@WrapMethod`, or `@ModifyVariable` on arguments, without `@Local`), the build tool generates a tiny static trampoline that invokes the Mixin handler directly from the corresponding Rust seam. The vanilla method body is never compiled or loaded `[reasoned]`.
3. **Scoped method-body delegation for small mid-body mixins (strictly gated).**
   - **Hard gate:** If that transformed method references *any* vanilla member not present in the Look-Alike SDK, or if the mod hooks a mid-body site with no Rust seam, the verifier refuses Tier 1 at build time and promotes the pack to Tier 2. No partial emulation, no silent behavioural drift `[reasoned]`.

### 3.3 Hard part 3: Content mods and Java overrides

We explicitly evaluated running content mods (like Farmer's Delight) on a Glowberry Rust base by compiling only the mod's Java subclasses and their vanilla superclasses in Java while Rust runs the world. Our 26.4 measurements reject that hybrid for three concrete reasons:

2. **Transitive pull-in:** Compiling Farmer's Delight's superclasses and callees reaches 2,031 vanilla classes / 8,227 concrete methods before virtual dispatch `[measured]`, and >55,000 methods with dispatch (`DESIGN.md` section 11), dragging in Mojang's ~55 MiB static block/item/registry tables anyway.
3. **Split-brain tick and interaction parity:** A Java `CookingPotBlockEntity` must tick in insertion order alongside Rust furnaces and hoppers (`game.rs:2251`), answer Rust hopper push/pull queries (`game/hoppers.rs`), notify Rust comparators, open a Java `CookingPotMenu` synced with a Rust player `Inventory`, and spawn items into Rust's entity pool. Maintaining vanilla update order across that split costs more complexity than running the guest game loop while saving little RAM once Mojang's static tables are already loaded `[reasoned]`.

Therefore, **content mods run in Tier 2 (Full Frozen Native Guest over Glowberry's Rust storage, light, IO and networking)**. Glowberry's native Rust mod path (`docs/extensibility.md` section 3, compiled Rust crates in `mods/`) remains the way to get Tier 0 (~15 to 30 MiB) RAM for content mods through native ports.

### 3.4 Hard part 4: How the surface grows and automatic tier promotion

The Tier 1 Look-Alike SDK is deliberately **bounded and versioned** (aiming at roughly 60 to 100 core live-state classes and ~400 to 600 methods covering players, server, levels, blocks, items, entities, commands, chat, permissions and inventories, plus pure Java value/text/Brigadier types). It does **not** chase an unbounded long tail of Mojang internals.

When the operator drops jars into `mods/` and starts Glowberry:

1. **Static verification pass (runs in <2 seconds inside the local build tool):**
   - Resolves `fabric.mod.json` manifests, Jar-in-Jar dependencies and Mixin configs.
   - Drops subsumed substrate optimisers (only where verified safe) and identifies pure data-pack jars (Tier 0).
   - Checks every remaining executable class's constant pool, supertypes, Mixin annotations and Access Wideners against the Tier 1 Look-Alike Manifest (`sdk-manifest.json`).
2. **Deterministic verdict with explicit diagnostics:**
   - **All jars pass Tier 0:** Start pure Rust Glowberry immediately. Zero build, zero Java.
   - **All jars pass Tier 1:** Build (or load cached) tiny Tier 1 native library (`libglowberry_mods.so`), keyed by jar hashes + SDK version + Glowberry version. Startup log prints: `Fabric host mode: Tier 1 (Glowberry Rust base + native look-alike isolate, N mods)`.
   - **Any jar fails Tier 1:** Promote automatically to **Tier 2** (Full Frozen Native Guest over Rust storage/IO/net) and log the exact reason per blocking mod, for example:
   - **Closed-world native build fails in Tier 2:** Offer **Tier 3** (HotSpot + Fabric Loader over Glowberry Rust storage/IO/net) with a clear warning about memory usage.

This gives operators a crisp "pay for what you install" ladder with zero hidden runtime crashes: a vanilla+ SMP pack with chat, TPA/homes, RightClickHarvest and Clumps stays on Glowberry's Rust engine at Tier 1 RAM, while dropping Farmer's Delight cleanly upgrades to Tier 2 and explains why.

### 3.5 Hard part 5: Java runtime and Rust-to-Java boundary


- **GraalVM Native Image shared library (`--shared`, `@CEntryPoint`, Serial GC, compressed references) [Recommended for Tier 1]:**
  - Loaded directly into Glowberry's process via `dlopen` (or linked in the cached build). One isolate created on the game thread at startup.
  - Zero JVM warmup, zero JIT/compiler threads, zero 240 MiB HotSpot fixed overhead (`DESIGN.md` section 12).
- **Embedded HotSpot JVM via JNI (`libjvm.so`) [Dev / fast-iteration / Tier 3 fallback]:**
  - Instant startup without an AOT build step, supports dynamic classloading and arbitrary reflection.
- **Smaller / alternative runtimes (evaluated by citation & trade-offs):**
  - **OpenJ9:** Lower idle footprint than HotSpot, still carries full JIT/VM overhead (>100 MiB) and JNI boundary cost.
  - **Zero / JamVM / custom JVM interpreter:** Tiny binary and no JIT RAM, but 10x to 50x slower execution on hot tick/loop callbacks and incomplete Java 25 / `invokedynamic` / lambda support (Minecraft 26.4 targets Java 25).
  - **JVM-to-WASM (TeaVM / CheerpJ):** Runs on Wasmtime, but lacks Java 25 `invokedynamic`/reflection/Mixin ecosystem compatibility and duplicates GC inside WASM linear memory.

## 4. Repository and licence boundary

Respecting Glowberry's MIT licence and Mojang's EULA (`AGENTS.md` and `DESIGN.md` section 14):

| Component | Repository & Licence | May name Minecraft classes? | Notes |
| --- | --- | --- | --- |
| Core server, world, tick, networking, clean-room domain hooks (`HostHooks` trait / C-ABI plugin-style seam table) | `Glowberry-MC/glowberry` (MIT) | **No** | Exposes clean Glowberry domain operations (chat, join/leave, commands, blocks, entities, items, ticks) using Glowberry's own IDs and types. Zero Java or GraalVM dependency when no Fabric jars are present. |
| Tier 1 Look-Alike SDK, Fabric API native modules, static tier verifier, Mixin-to-seam binder, Tier 1/2/3 launcher & freeze tool | `Glowberry-MC/glowberry-fabric` (Apache-2.0) | **Yes** (interoperability names only; zero Mojang implementation code redistributed) | Implements look-alike Java classes and Fabric API contracts (keeping Fabric's NOTICE/copyright where adapted). Compiles on the operator's machine. |
| Transformed Mojang methods (Tier 1 scoped mid-body leaves, Tier 2 full guest) and compiled native binaries | Operator's local cache (`cache/fabric/<key>/`) | Operator local only | Built locally from the operator's downloaded `server.jar` and `mods/`; **never redistributed**. |

## 5. Expected RAM and CPU by tier

*Initial table from existing room measurements; Tier 1 rows will be updated with `[measured]` live prototype figures after Steps 4 and 5.*

| Tier | Mode | Engine running gameplay | Idle RSS | 5-client flat RSS / cgroup | Startup | Status |
| --- | --- | --- | ---: | ---: | ---: | --- |
| Tier 0 | Pure Rust / data-only Fabric jars | Glowberry Rust | ~6 to 13 MiB `[measured]` | ~26 MiB `[measured]` | <0.1 s `[measured]` | Shipping |
| Tier 1 | Glowberry Host + Look-Alike Native Isolate (`libglowberry_mods.so`) | Glowberry Rust + Java mod hooks | *Pending measurement (Step 5)* | *Pending measurement (Step 5)* | *Pending measurement (Step 5)* | Prototyping |
| Tier 2 | Full Frozen Native Guest + Rust storage/IO/net | Frozen Java vanilla + mods | ~155 to 212 MiB `[measured vanilla]` | 415 MiB today (no leaf/O3) `[measured]`; ~150 to 220 MiB target `[reasoned]` | ~0.6 to 1.4 s `[measured]` | Active in turn 6 |
| Tier 3 | Tuned HotSpot G1 + Fabric Loader + Rust leaves | HotSpot Java vanilla + mods | ~334 MiB `[measured vanilla]` | 480 to 544 MiB `[measured]` | ~12 s `[measured]` | Fallback |
| Baseline | Stock Fabric JVM (defaults) | HotSpot Java vanilla + mods | ~651+ MiB | 921 to 931 MiB `[measured]` | ~12 s `[measured]` | Control |

## 6. Staged implementation plan

1. **Stage 1: Tier 1 Host ABI & Proof Slice (in progress in this work).**
   Define a minimal, clean-room C-ABI host callback table in Glowberry (`join`, `leave`, `broadcast_system_message`, `chat`, `send_message`, `player_info`) and run an unmodified 26.4 Fabric mod (`joinleavemessages-fabric-26.4-2.1.0.jar`) inside a GraalVM Native Image `--shared` look-alike isolate against a live Glowberry server, verified with `azbot`. Measure exact RSS, build time, startup time and FFI crossing cost.
2. **Stage 2: Static Tier Verifier & Core Tier 1 Look-Alike SDK (Chat, Commands, Basic Tweaks).**
3. **Stage 3: Scoped Mid-Body Seams & Tweak Support.**
   Add Mixin-to-seam binding for curated clean-room seams (XP orb merge/pickup, crop random ticks) and scoped single-method delegation for small leaf hooks. Acceptance pack: add `clumps` and `cropsloverain` to the Stage 2 pack and verify gameplay parity and RAM budget.
4. **Stage 4: Automatic Tier 0 / 1 / 2 / 3 Selection & Operator Diagnostics.**
   Wire `glowberry`'s `mods/` scanner to hand Fabric jars to `glowberry-fabric`, run the verifier, print clear startup diagnostics naming which tier was chosen and why, and automatically promote content/deep-mixin packs (like Farmer's Delight or Vanish) to Tier 2 (or Tier 3 on closed-world failure).

## 7. Prototype and runtime benchmark results

