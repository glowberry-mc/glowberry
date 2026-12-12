# Running Fabric mods on a Glowberry base


Priorities follow Glowberry's own order: low RAM first, then speed, then vanilla parity (never trading parity away silently).

## 1. Verdict

**[reasoned]** Neither single-engine extreme works across the whole Fabric ecosystem.

2. Running every Fabric mod, including heavy content mods, on pure Java look-alikes backed by Glowberry's Rust collapses into reimplementing Mojang's Java class hierarchy. Farmer's Delight alone extends 58 distinct vanilla classes and interfaces and references 2,042 distinct vanilla members across 602 vanilla classes, alongside 25 server mixins, 19 Fabric API modules and Cardinal Components `[measured]`.

**[reasoned]** The right architecture is a **Glowberry-first tiered host**, selected deterministically at build time by a static bytecode verifier:

- **Tier 0 (Pure Rust, 0 MiB Java).** Data-only Fabric jars (21 of 250 non-optimiser mods in the corpus, 8.4%) and verified subsumed substrate optimisers load directly into Glowberry's Rust server with no Java runtime `[measured]`.
- **Tier 1 (Glowberry Host + Thin Look-Alike Isolate).** Glowberry's Rust runs the game loop, world, chunks, light, entities, redstone, networking and persistence. Java runs **only** the installed mods, a compact Look-Alike SDK backed by Glowberry's Rust handles, and native Fabric API event modules, compiled ahead-of-time into a GraalVM Native Image shared library (`libglowberry_mods.so`) loaded on the game thread.
  - On a live Glowberry server serving five protocol 778 clients (`azbot`, flat world, view and simulation distance 10), running an unmodified 26.4 Fabric mod (`joinleavemessages-fabric-26.4-2.1.0.jar`) through woven look-alikes took **27.66 MiB total RSS (11.12 MiB anonymous, 28.05 MiB peak)** against **20.71 MiB (10.18 MiB anonymous, 21.65 MiB peak)** for plain Glowberry, a live delta of **+6.95 MiB RSS (+0.94 MiB anonymous)** `[measured]`.
  - Isolate load inside Glowberry took **1.54 to 1.59 ms** (warm page cache), C-ABI crossings measured **15.28 ns** (entry) and **25.88 ns** (full round-trip), and the AOT build finished in **76.8 s at 1.08 GiB peak builder RSS** (10.50 MiB `.so`) `[measured]`.
  - The exact same woven Look-Alike bytecode also runs in a zero-build instant-start mode on embedded HotSpot 25 JNI at **+39.66 MiB RSS** and **34.39 ms** startup `[measured]`.
  - Tier 1 covers event-driven and small edge-mixin server-side mods (chat, commands, teleportation, simple tweaks), roughly 20 to 33% of all Fabric mods and 40% of strictly server-only mods `[measured]`.
- **Tier 2 (Full Frozen Native Guest over Glowberry Rust Storage, Light, IO and Net).** Automatically selected at build time when any installed mod fails the Tier 1 static verifier (such as extending vanilla block, item, entity, menu or worldgen hierarchies like Farmer's Delight, or injecting dozens of mid-body mixins like Vanish or Carpet). Glowberry prints the exact blocking mod, class and reason at startup so the operator knows what drove the memory jump.
- **Tier 3 (Stock Fabric Loader on HotSpot over Glowberry Rust Storage/Net, 480 to 544 MiB tuned G1 `[measured]`).** Compatibility fallback only for Tier 2 packs that break closed-world analysis (runtime class downloading, scripting engines, uncaptured reflection).

```mermaid
flowchart TD
    Mods["mods/*.jar scanned at startup"] --> Verifier["Static Bytecode Verifier (glowberry-fabric, <2s)"]
    Verifier -->|"Data-only or subsumed optimisers"| T0["Tier 0: Pure Rust Glowberry\n10.8 MiB idle / 20.7 MiB at 5 bots"]
    Verifier -->|"All mods fit Look-Alike SDK + seams"| T1Choice{"GraalVM native-image available?"}
    T1Choice -->|"Yes (cached .so)"| T1AOT["Tier 1 Compact: Glowberry Rust Base\n+ GraalVM --shared isolate\n16.4 MiB idle / 27.7 MiB at 5 bots"]
    T1Choice -->|"No / instant dev mode"| T1JNI["Tier 1 Instant: Glowberry Rust Base\n+ HotSpot JNI (+40 MiB RSS, 34 ms start)"]
    Verifier -->|"Subclasses vanilla hierarchies or deep mid-body mixins"| T2{"Closed-world freeze succeeds?"}
    T2 -->|"Yes"| T2Nat["Tier 2: Frozen Vanilla+Mod Native Guest\nover Rust storage/light/IO/net\n415 MiB today / 150 to 220 MiB target"]
    T2 -->|"No (runtime classloading / scripts)"| T3["Tier 3: HotSpot + Fabric Loader\nover Rust storage/light/IO/net (480 to 544 MiB)"]
```

## 2. Empirical evidence: why the earlier rejection was too broad, and where the cliff sits

An earlier room study (`DESIGN.md` section 3.1) rejected method-level look-alikes after counting 4,098 to 4,464 candidate members for Fabric API alone and 18,784 for a top-100 pack. Auditing `fable/shim/shim.py` and running a descriptor-exact bytecode analysis on real 26.4 Fabric mods inside the room's locked-down no-egress Docker sandbox shows three over-counts in the earlier estimate, alongside the real wall that content and deep-mixin mods hit.

### 2.1 Three over-counts in the earlier analysis

1. **Edge-only mixins do not need vanilla method bodies.** `shim.py` counted every vanilla member referenced inside the body of every hooked method, even when the mixin only injected at `HEAD`, `RETURN` or `TAIL`. On `joinleavemessages`, that inflated 0 required vanilla-body members to 110; on `simple-warp-tpa-home-back`, from 0 to 56; across Fabric API, 181 of 343 hooked methods are edge-only `[measured]`. When Glowberry runs the vanilla action in Rust, an edge-only hook calls only the mod's handler method at entry or exit.
2. **All 46 Fabric API modules were bundled as one block.** Small server-side mods typically use 0 to 5 Fabric API modules (events, commands, chat, interaction, permissions). When `glowberry-fabric` provides native look-alike implementations of those modules directly over Glowberry's Rust seams, Fabric API's own mixins never run in Java `[reasoned]`.
3. **Pure value types were counted alongside live world state.** Roughly half of the vanilla members small server mods touch belong to pure data, text, geometry, NBT, codec or Brigadier command classes (block positions, vectors, chat components, identifiers, command builders). Those run as plain Java value classes inside the guest with zero Rust callbacks during manipulation, crossing the boundary only when passed to or returned from a live world handle `[measured]`.

### 2.2 Descriptor-exact 26.4 mod measurements


| Mod (26.4, licence) | Role | Edge hooks (notify / cancel) | Mid-body / Overwrite | Added fields | Vanilla types extended | Distinct vanilla classes (live state) | Distinct vanilla members: total (live / pure value / reg / cmd) | Vanilla refs in mid-body hooks only (vs all hooks) | Fabric API modules used |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `joinleavemessages` (MIT) | Chat / join | 3 / 1 | 0 / 0 | 1 | 0 | 10 (6) | 13 (8 / 5 / 0 / 0) | 0 (110) | none |
| `rightclickharvest` (MIT) | Crop tweak | 0 / 0 | 0 / 0 | 0 | 0 | 55 (23) | 92 (46 / 34 / 12 / 0) | 0 (0) | base, interaction-v0 |
| `simple-warp-tpa-home-back` (CC0) | Commands | 1 / 0 | 0 / 0 | 0 | 0 | 51 (15) | 94 (31 / 43 / 3 / 17) | 0 (56) | base, command-v2, entity, lifecycle, datagen |
| `clumps` (MIT) | XP tweak | 2 / 4 | 3 / 0 | 2 | 1 | 21 (12) | 29 (16 / 13 / 0 / 0) | 11 (30) | base |
| `cropsloverain` (MIT) | Growth tweak | 0 / 4 | 5 / 0 | 1 | 1 | 15 (8) | 19 (15 / 3 / 1 / 0) | 36 (45) | none |
| `fast-rtp` (MIT, root only) | Command | 0 / 0 | 0 / 0 | 0 | 0 | 67 (n/a) | 130 (488 w/ Jar-in-Jar `placeholder-api`) | 0 (0) | base, command-v2, lifecycle, permission |
| `advanced-chat` (MIT, root + JiJ) | Full chat | 7 / 2 | 8 / 0 | 5 | 4 | 233 (83) | 529 (163 / 288 / 40 / 24) | 118 (286) | base, command-v2, lifecycle, message-v1, permission |
| `vanish` (MIT) | Utility | 12 / 23 | 61 / 1 | 4 | 6 | 245 (101) | 526 (178 / 258 / 37 / 16) | 555 (895) | 7 modules |
| `farmersdelight` (MIT) | Content | 9 / 10 | 16 / 0 | 1 | 58 | 602 (301) | 2,042 (877 / 235 / 631 / 0) | 129 (305) | 19 modules (+ CCA) |
| `cardinal-components` (MIT) | Content lib | 37 / 3 | 13 / 0 | 11 | 7 | 115 (69) | 136 (77 / 32 / 6 / 0) | 243 (1,010) | 5 modules |
| `carpet` (MIT) | Technical | 85 / 48 | 144 / 0 | 44 | 30 | 817 (447) | 2,600 (1,536 / 396 / 272 / 170) | 1,486 (2,467) | none |

`[measured]` All counts are descriptor-exact against the 26.4 server jar (`~/exp/room/neon/work/mod-analysis-summary.json`).

**What these numbers establish:**

1. **Five popular small server-side mods together are compact.** The union of `joinleavemessages`, `simple-warp-tpa-home-back`, `rightclickharvest`, `clumps` and `cropsloverain` uses only **118 distinct vanilla classes** (only **49** live-world-state classes) and **232 distinct vanilla members** across all five mods combined `[measured]`. Three of the five require zero vanilla method bodies compiled in Java.
2. **Jar-in-Jar libraries silently expand a mod's footprint.** `fast-rtp` itself has zero mixins and 130 vanilla members, yet embeds `placeholder-api` (122 classes, 348 vanilla members); `advanced-chat` embeds `placeholder-api`, `player-data-api` and `predicate-api` `[measured]`. The Tier 1 static verifier must inspect the full resolved Jar-in-Jar closure.
3. **Selective vanilla compilation still explodes on content mods.** Measuring static reach on the 26.4 jar without even expanding virtual dispatch (`~/exp/room/neon/work/reach-264.json`):
   - `joinleavemessages`: 13 direct methods pull in 488 vanilla methods with `<clinit>` (0.7%) `[measured]`.
   - `rightclickharvest`: 62 direct methods pull in 2,684 vanilla methods (3.8%) `[measured]`.
   - `clumps`: 25 direct methods pull in 4,492 vanilla methods (6.3%) `[measured]`.
   - `farmersdelight`: 1,138 direct methods plus 58 vanilla superclasses pull in **2,031 vanilla classes / 8,227 concrete methods (11.5%)** before virtual dispatch, and >55,000 methods once GraalVM expands dispatch over block, item, entity and recipe registries (`DESIGN.md` section 11) `[measured]`.

### 2.3 Ecosystem share across the 250-mod corpus

Re-classifying the room's 250 non-optimiser, non-Fabric-API 26.x mods (`~/exp/room/neon/work/corpus-tiers-clean.json`, excluding client-only `net/minecraft/client/*` references) gives:

| Bucket | All 250 mods | Share | Strictly server-only subset (n=37) | Median vanilla members | Examples |
| --- | ---: | ---: | ---: | ---: | --- |
| Tier 0: Data-only or pure library | 21 | 8.4% | 3 (8.1%) | 0 | Dungeons and Taverns, Incendium, Geophilic, Fabric Language Kotlin |
| Tier 1a: Zero vanilla subclasses, zero mid-body hooks | 31 | 12.4% | 6 (16.2%) | 33 | RightClickHarvest, No Chat Reports, Better Than Mending, AttributeFix, Difficulty Lock, Tree Harvester |
| Tier 1b: Tiny tweaks (`<=2` supers, `<=5` mid-body hooks) | 51 | 20.4% | 9 (24.3%) | 77 | Clumps, NetherPortalFix, Double Doors, Forgiving Void, FallingTree |
| Tier 2a: Moderate server mods (`<=5` supers, `<=15` mid-body) | 58 | 23.2% | 8 (21.6%) | 180 | Styled Chat, LuckPerms, WorldEdit, VeinMiner |
| Tier 2b: Heavy content or deep mixin mods | 89 | 35.6% | 11 (29.7%) | 527 | Farmer's Delight, Supplementaries, Carpet, Vanish, Universal Graves |

`[measured]` Almost half of the corpus (121 of 250, 48.4%) extends vanilla block, item, entity, menu or worldgen hierarchies. Only **2 of 250** (0.8%, `macaws-paths-and-pavings` and `macaws-trapdoors`) extend solely plain block/item base classes without richer gameplay hierarchies `[measured]`. A "simple content" middle tier therefore covers less than 1% of mods and is rejected `[reasoned]`.

## 3. Solving the five hard parts

### 3.1 Hard part 1: Look-alike semantics and mapping onto Glowberry's Rust

Every vanilla type reachable by a Tier 1 pack maps onto one of three representations in `glowberry-fabric`:

1. **Pure Java value and command classes (zero FFI while manipulated).**
   Immutable coordinates, vectors, bounding boxes, chat text trees, identifiers, NBT tags, enums and Mojang Brigadier command trees live directly as ordinary Java objects inside the guest isolate. They cross to Rust only at boundary calls: reading a block passes three `i32` scalars instead of a `BlockPos` pointer; sending a chat component serialises the text tree once into Glowberry's `Text` / NBT wire representation `[reasoned]`.
2. **Read-only registry and fact flyweights.**
3. **Stateful Rust-backed look-alikes with stable Java object identity.**
   Live world handles are real Java classes with vanilla's exact names, class-vs-interface flags and method signatures, holding compact Rust handle IDs rather than raw pointers:

**Object identity and Mixin-added fields.**
- Live look-alikes are interned in a per-isolate `LiveHandles` map keyed by their Rust handle (`conn_id`, `entity_id`, `dim_id`).
- Any look-alike class carrying Mixin-added fields (or referenced as a live entity/player/server) stays strongly rooted in `LiveHandles` until Glowberry fires its removal hook (`on_player_leave`, `on_entity_removed`), which evicts the entry so GC reclaims the wrapper.
- Untouched entities, blocks and chunks allocate zero Java objects `[reasoned]`.

**Automated binary-contract verification.**

**Concrete mapping of our five small 26.4 mods onto Glowberry's Rust codebase:**

| Mod | Exact live-state operations called | Glowberry Rust target |
| --- | --- | --- |

### 3.2 Hard part 2: Seams where mods hook Glowberry's Rust


1. **Clean-room domain event and command seams (zero Mixin weaving).**
   Glowberry's MIT core exposes a bitmask-gated event table (the same pattern as `plugin_events` in `crates/glowberry-server/src/game/plugins.rs`). When no guest subscribes to a bit, the hot-path cost is one integer bit test. Initial Tier 1 seams map directly onto existing sites: server lifecycle, tick start/end, command dispatch, player join/leave/death/respawn, chat and system broadcast, block interact, block break, entity spawn/remove, XP orb merge/pickup/mend, and block random tick. Native Fabric API modules in `glowberry-fabric` register directly onto these seams.
2. **Edge-only Mixin weaving onto look-alikes (zero vanilla method bodies).**
   At build time, `glowberry-fabric` uses Java 25's built-in `java.lang.classfile` API (JEP 484, zero external dependencies) to splice any `@Unique` fields and edge-only `@Inject` / `@ModifyReturnValue` / `@WrapMethod` / arg-`@ModifyVariable` handlers (no `@Local`) directly into the corresponding Look-Alike class. Our prototype `EdgeMixinWeaver.java` demonstrated this live on `joinleavemessages`'s unmodified `PlayerListMixin.class`, preserving its `@Shadow server` field, `@Unique previousName` field and cancellable `CallbackInfo` hook with zero Mojang classes on the classpath `[measured]`.
3. **Strictly gated scoped leaf-method delegation (small mid-body mixins only).**
   - **Hard gate:** If that transformed method references any vanilla member absent from the Look-Alike SDK, or if the mod hooks a mid-body site with no Glowberry seam, the verifier refuses Tier 1 at build time and promotes the pack to Tier 2. No silent behavioural drift, and Glowberry's Rust is never bent to imitate Mojang's internal control flow `[reasoned]`.

### 3.3 Hard part 3: Content mods and Java overrides

We tested whether content mods like Farmer's Delight could run on a Glowberry Rust base by compiling only the mod's Java subclasses and their vanilla superclasses in Java while Rust runs the world. Our 26.4 evidence rejects that hybrid:

2. **Transitive pull-in eliminates the RAM win.** Compiling Farmer's Delight's superclasses and callees pulls in 2,031 vanilla classes / 8,227 concrete methods before virtual dispatch `[measured]` and >55,000 methods with dispatch (`DESIGN.md` section 11), dragging in Mojang's ~55 MiB static block, item, shape and registry tables anyway.
3. **Split-brain tick and interaction parity.** A Java `CookingPotBlockEntity` must tick interleaved in insertion order with Rust furnaces and hoppers (`game.rs:2251`), answer Rust hopper push/pull queries (`game/hoppers.rs`), update Rust comparators, open a Java `CookingPotMenu` synced with a Rust player `Inventory`, and spawn items into Rust's entity pool. Maintaining vanilla update order across that split costs far more complexity than running the guest game loop while saving little RAM once Mojang's static tables are already loaded `[reasoned]`.

Content mods therefore promote automatically to **Tier 2 (Full Frozen Native Guest over Glowberry's Rust storage, light, IO and networking)**. Native Rust ports (`docs/extensibility.md` section 3, compiled Rust crates in `mods/`) remain the path for Tier 0 RAM on content mods.

### 3.4 Hard part 4: How the surface grows and automatic tier promotion

The Tier 1 Look-Alike SDK is deliberately **bounded and versioned** (~60 to 100 core live-state classes and ~400 to 600 methods covering players, server, levels, blocks, items, entities, commands, chat, permissions and inventories, plus pure Java value/text/Brigadier types). It does not chase Mojang's 7,941-class long tail.

At startup, when Glowberry finds `.jar` files in `mods/`:

1. **Static verification (<2 seconds, zero execution of mod code).** `glowberry-fabric` parses `fabric.mod.json`, Jar-in-Jar entries, Mixin configs, Access Wideners and every classfile's constant pool and supertype list, comparing them against the shipped Tier 1 `sdk-manifest.json`.
2. **Deterministic tier selection and explicit operator diagnostics:**
   - **All jars pass Tier 0:** Start pure Rust Glowberry immediately (0 MiB Java).
   - **All jars pass Tier 1:** Load cached `libglowberry_mods.so` (or build it once in ~1 to 2 minutes at ~1.1 GiB RAM, or launch immediately in Tier 1 Instant JNI mode if GraalVM is absent). Log: `Fabric mode: Tier 1 (Glowberry Rust base + native look-alike isolate, N mods)`.
   - **Any jar fails Tier 1:** Promote automatically to **Tier 2** and print the exact blocking mod(s) and reasons, for example:
   - **Closed-world freeze fails in Tier 2:** Fall back to **Tier 3** (HotSpot + Fabric Loader over Glowberry storage/net) with a clear memory warning.

Because every failure is caught statically before the server binds its socket, a Tier 1 server never discovers a missing look-alike member as a `NoSuchMethodError` two hours into play `[reasoned]`.

### 3.5 Hard part 5: Java runtime and Rust-to-Java boundary


| Runtime (all running unmodified `joinleavemessages-fabric-26.4-2.1.0.jar`) | Total RSS | Delta RSS vs bare host | Anonymous RSS | Startup + mod init | Entry crossing | Full round-trip | Build cost |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| Bare C host (control) | 1.59 MiB | 0.00 MiB | 0.10 MiB | n/a | n/a | n/a | n/a |
| **GraalVM CE 25 `--shared` (`libglowberry_jlm.so`, 10.50 MiB, Serial GC, `-O2`)** | **8.56 MiB** | **+6.96 MiB** | **0.38 MiB (+0.27 MiB)** | **1.78 ms** | **15.28 ns** | **25.88 ns** | **76.8 s, 1.08 GiB peak RSS** |
| HotSpot 25 JNI (`-Xmx64m -Xms16m -XX:+UseSerialGC`) | 41.25 MiB | +39.66 MiB | 16.51 MiB (+16.40 MiB) | 34.39 ms | 90.92 ns | 120.10 ns | 0 s (no AOT) |
| HotSpot 25 JNI (default G1) | 42.56 MiB | +40.97 MiB | 16.41 MiB (+16.31 MiB) | 37.20 ms | 83.29 ns | 113.94 ns | 0 s (no AOT) |


**Key findings from the runtime benchmark:**

1. **GraalVM Native Image `--shared` is the clear primary runtime for Tier 1.** It adds only **+6.96 MiB total RSS** (of which **5.46 MiB is clean file-backed code/image-heap** and only **+276 KiB is anonymous RAM**), starts in **1.78 ms**, crosses the C-ABI boundary **5.5x to 6.0x faster** than JNI (`15.3 ns` vs `83 to 91 ns`), and avoids Tier 2's massive builder cost: compiling Tier 1 reached only **3,549 types / 16,278 methods** (versus 49,144 types / 107,347+ methods for Tier 2) and peaked at **1.08 GiB** builder RAM in **76.8 s** (small enough to build on a 2 GiB VPS) `[measured]`.
2. **Embedded HotSpot JNI is a useful zero-build Tier 1 option.** Without Mojang's server jar on the classpath, even HotSpot 25 JNI uses only **+39.66 MiB RSS** and starts in **34.39 ms** with zero AOT wait `[measured]`. Operators without GraalVM (or iterating on a modpack) can run Tier 1 immediately on HotSpot JNI at ~50 to 65 MiB total server RSS, then build the `.so` when they want ~16 to 28 MiB.
3. **Why other Java runtimes were not selected `[reasoned]`:**
   - **OpenJ9:** Lower idle footprint than HotSpot, but still carries a full JIT/JVM (~100+ MiB under real packs) and JNI boundary overhead, offering neither GraalVM `--shared`'s +7 MiB / 15 ns floor nor HotSpot's universal pre-installed availability.
   - **Interpreter-only JVMs (Zero, JamVM):** Avoid JIT code cache RAM, but run hot loops 10x to 50x slower and lack mature Java 25 `invokedynamic` / lambda / hidden-class support required by Minecraft 26.4 mods.
   - **JVM-to-WASM compilers (TeaVM, CheerpJ):** Lack Java 25 `invokedynamic`, full reflection and Mixin compatibility, and duplicate a Java GC inside Wasmtime linear memory at higher call cost (~46 ns measured for Wasmtime in `docs/extensibility.md` vs 15.3 ns for GraalVM `--shared`).

**ABI and reentrancy contract (`Rust <-> Java`):**
- One GraalVM isolate is created on Glowberry's single game thread (`crates/glowberry-server/src/game.rs:137`). Every crossing passes the `IsolateThread` pointer directly on the game thread with zero locks and zero thread-attachment overhead `[measured]`.
- Strings cross as `(ptr: *const c_char, len: c_int)` UTF-8 slices; coordinates, block states, entity IDs and flags cross as unboxed scalars (`i32`, `i64`, `f64`), avoiding heap allocations on hot calls `[reasoned]`.

## 4. Repository and licence boundary

Respecting Glowberry's MIT licence and Mojang's EULA (`AGENTS.md` and `DESIGN.md` section 14):

| Component | Repository & Licence | May name Minecraft classes? | Notes |
| --- | --- | --- | --- |
| Core server, world, tick, networking, clean-room domain hooks (`game/guest.rs` C-ABI hook table) | `Glowberry-MC/glowberry` (MIT) | **No** | Exposes clean Glowberry domain operations (join/leave, chat, commands, block interact/break, entity/orb/random-tick seams) using Glowberry's own IDs. Zero Java or GraalVM dependency; completely dormant when no Fabric jars are present. |
| Tier 1 Look-Alike SDK, Java 25 `EdgeMixinWeaver`, native Fabric API modules, static tier verifier, Tier 1/2/3 launcher & freeze tool | `Glowberry-MC/glowberry-fabric` (Apache-2.0) | **Yes** (interoperability names only; zero Mojang implementation code redistributed) | Implements look-alike Java classes and Fabric API contracts (preserving Fabric's NOTICE and Apache-2.0 licence where adapted). Verified against target-version descriptors in CI. |
| Transformed Mojang methods (Tier 1 scoped leaf delegations, Tier 2 full guest) and compiled `.so` / executable caches | Operator's local cache (`cache/fabric/<key>/`) | Operator local only | Built locally on the operator's machine from their downloaded `server.jar` and `mods/`; **never redistributed**. |

## 5. Expected RAM and CPU by tier

| Tier | Mode | Engine running gameplay | Idle RSS | 5-client flat RSS / peak | Startup | Build cost |
| --- | --- | --- | ---: | ---: | ---: | --- |
| Tier 0 | Pure Rust / data-only Fabric jars | Glowberry Rust | 10.82 MiB (1.32 anon) `[measured]` | 20.71 MiB (10.18 anon, 21.65 HWM) `[measured]` | 0.40 s container `[measured]` | 0 s |
| **Tier 1 (Compact)** | **Glowberry Rust + GraalVM `--shared` Look-Alike Isolate** | **Glowberry Rust + Java mod hooks** | **16.36 MiB (1.51 anon) `[measured]`** | **27.66 MiB (11.12 anon, 28.05 HWM) `[measured]`** | **0.40 s (+1.59 ms isolate) `[measured]`** | **76.8 s, 1.08 GiB `[measured]`** |
| Tier 1 (Instant) | Glowberry Rust + HotSpot 25 JNI Look-Alike | Glowberry Rust + Java mod hooks | ~50.5 MiB `[reasoned from +39.7 MiB delta]` | ~60 to 70 MiB `[reasoned]` | ~0.44 s (+34.4 ms JVM `[measured]`) | 0 s |
| Tier 2 | Full Frozen Native Guest + Rust storage/light/IO/net | Frozen Java vanilla + mods | 155 to 212 MiB `[measured vanilla]` | 414.5 to 418.2 MiB peak today (no leaf/O3) `[measured]`; 150 to 220 MiB target `[reasoned]` | 0.6 to 1.45 s `[measured]` | 6 to 17 min, 6.9 to 9.2 GiB `[measured]` |
| Tier 3 | Tuned HotSpot G1 + Fabric Loader + Rust leaves | HotSpot Java vanilla + mods | 334 MiB `[measured vanilla]` | 480 to 544 MiB `[measured]` | ~12 s `[measured]` | 0 s |
| Baseline | Stock Fabric JVM (defaults) | HotSpot Java vanilla + mods | ~651+ MiB `[measured vanilla]` | 921.1 to 931.1 MiB peak `[measured]` | 12.0 to 12.3 s `[measured]` | 0 s |

On CPU, Tier 1 runs Glowberry's native Rust tick for every untouched subsystem and pays 15.28 ns per host-to-Java hook crossing (25.88 ns round-trip) `[measured]`. Event-driven mods (chat, commands, join/leave, block interaction) fire rarely per tick (<1 microsecond total per tick). High-frequency seams (XP orb merge or crop random ticks) stay behind a single integer bitmask test when unhooked and add <50 ns per triggered event when active `[reasoned]`.

## 6. Live Glowberry prototype results

To test the smallest viable Tier 1 slice end-to-end, we added a minimal, opt-in C-ABI hook (`crates/glowberry-server/src/game/guest.rs`, plus 23 lines in `crates/glowberry-server/src/game.rs`, zero Minecraft names, completely dormant unless `GLOWBERRY_GUEST_LIB` is set, passing `cargo clippy -- -D warnings` and `cargo test -p glowberry-server --lib`). All Java Look-Alike classes and `EdgeMixinWeaver.java` live outside the repository in `~/exp/room/neon/proto/`.


| Configuration | 0 bots RSS (PSS / Anon) | 1 bot RSS (PSS / Anon / HWM) | 5 bots RSS (PSS / Anon / HWM) | Container ready |
| --- | ---: | ---: | ---: | ---: |
| Plain Glowberry (control) | 10.82 MiB (8.70 / 1.32) | 16.18 MiB (13.80 / 5.34 / 17.52) | 20.71 MiB (18.40 / 10.18 / 21.65) | 0.402 s |
| **Glowberry + Tier 1 `libglowberry_jlm.so`** | **16.36 MiB (13.96 / 1.51)** | **22.19 MiB (19.55 / 5.66 / 23.33)** | **27.66 MiB (25.01 / 11.12 / 28.05)** | **0.402 to 0.503 s** |
| **Delta (Tier 1 vs plain Glowberry)** | **+5.54 MiB (+0.19 Anon)** | **+6.01 MiB (+0.32 Anon)** | **+6.95 MiB (+0.94 Anon)** | **+1.59 ms isolate** |

`[measured]` Wire-level functional verification on the 1-bot `chatprobe` client confirmed:
- On plain Glowberry, the client received `"chat chatprobe joined the game"`.
- On Glowberry + Tier 1 `libglowberry_jlm.so`, the client received `"chat [JLM-FIRST] Welcome chatprobe!"` and `"chat [JLM-PM] Hello chatprobe!"`, and vanilla's `"chatprobe joined the game"` was suppressed by the mod's woven `CallbackInfo.cancel()` hook.
- In the 5-bot run, all five bots (`bot0` through `bot4`) received custom first-join broadcasts, private welcome messages and custom leave broadcasts on disconnect, while total server RSS stayed at **27.66 MiB** (15x below turn 5's native full-vanilla guest and 33x below stock Fabric JVM).

## 7. Staged implementation plan

1. **Stage 1: Tier 1 Host ABI & Proof Slice (done in this work).**
   Clean-room C-ABI hook (`crates/glowberry-server/src/game/guest.rs`), Java 25 `EdgeMixinWeaver`, Look-Alike SDK for `joinleavemessages`, GraalVM `--shared` vs HotSpot 25 JNI benchmarks, and live 0/1/5-bot Glowberry + `azbot` verification.
2. **Stage 2: Static Tier Verifier & Core Tier 1 Look-Alike SDK.**
3. **Stage 3: Scoped Mid-Body Leaf Seams.**
   Add clean-room XP orb merge/pickup/mend seams (`game/orbs.rs`) and crop random-tick seams (`game/random_ticks.rs`) plus single-method Sponge Mixin delegation for self-contained leaf hooks whose outgoing references stay inside the Look-Alike SDK. Acceptance pack: add `clumps` and `cropsloverain` to Stage 2 and verify gameplay parity and RSS.
4. **Stage 4: Automatic Tier 0 / 1 / 2 / 3 Selection & Operator UX.**
   Wire `glowberry`'s `mods/` discovery to `glowberry-fabric`, print clear startup diagnostics explaining the chosen tier, cache key, expected RAM and any mod that triggered promotion to Tier 2 (such as Farmer's Delight or Vanish), and fall back to Tier 3 on closed-world failures.

## 8. What remains unproven

1. **Multi-mod Tier 1 scaling.** Our live prototype ran one 10-class chat/join mod (`joinleavemessages`). Adding a 5-mod SMP pack (`joinleavemessages` + `simple-warp-tpa-home-back` + `rightclickharvest` + `clumps` + `cropsloverain`, 232 vanilla members + Brigadier + Fabric API event shims) will grow the Tier 1 `.so` and resident set; we expect total 5-client RSS to remain around 35 to 55 MiB, but this is `[reasoned]` until built and measured.
2. **Brigadier command tree synchronisation across the C-ABI.** Converting Java Brigadier command nodes (literals, argument types, permission predicates, custom suggestions) into Glowberry's protocol 778 command tree (`crates/glowberry-server/src/commands/mod.rs`) is designed but not yet prototyped.
3. **Scoped single-method mid-body delegation (`clumps`, `cropsloverain`).** Applying Sponge Mixin to one vanilla method from the operator's server jar and redirecting its outgoing calls to Look-Alike classes under GraalVM AOT has not yet been built end-to-end.
4. **Multi-mod Mixin priority and reflection metadata.** Our Java 25 `EdgeMixinWeaver` handled one mixin cleanly; a production weaver needs priority ordering across multiple mods targeting the same look-alike method, `@ModifyVariable` / `@ModifyReturnValue` / `@Accessor` / `@Invoker` support, and automatic GraalVM reachability registration for mod config/Gson/reflection classes.
5. **Long-running GC behaviour under high entity churn.** Our 5-bot flat-world trial ran for ~10 seconds per configuration with minimal Java heap allocation (+0.94 MiB anonymous). A multi-hour workload with active `LiveHandles` churn (thousands of XP orbs with `clumps`) must verify prompt handle eviction and zero memory leaks.
