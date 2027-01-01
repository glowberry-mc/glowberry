# Memory layout

Glowberry's first goal is low RAM. This document estimates where a vanilla server spends memory, describes what Glowberry stores and explains how to measure the result.

The vanilla size estimates in sections 1 to 3 use the 26.3 source and assume a 64-bit JVM with compressed pointers (12 byte object headers, 16 byte array headers). The [26.4 measurements](fabric-host.md#server-memory-on-264) cover a lighter workload on fresh worlds.

The reference scenario throughout: 5 players, view distance (VD) 10, simulation distance 8, a lived-in survival overworld.

## 1. Where vanilla's memory goes

### The JVM itself

This is the largest term and none of it is world data.

- **GC headroom.** G1 needs free heap to run well, so committed heap sits at roughly 2 to 3 times the live set. A 400 MB live set becomes 1 to 1.5 GB of RSS.
- **Class metadata, JIT code cache, GC bookkeeping, thread stacks, Netty's pooled direct buffers.** Roughly 300 to 500 MB combined.
- **Object headers and pointers.** Every small object pays 12 to 16 bytes before its fields, and every reference is a separate allocation the GC has to trace.

### Static data built at startup

Vanilla builds its registries as object graphs on the heap. The 35,723 block states are each an object with a property map, a neighbour lookup, a cached collision shape and face sturdiness array. At an estimated 300 to 500 bytes each, that is 11 to 18 MB before items, recipes, loot tables, advancements, tags and worldgen data, which add several times more.

### Per loaded chunk

A chunk holds 24 section objects. Each section has a block state container and a biome container, and each container is a chain of objects: container, data record, bit storage, long array, palette, plus a threading detector with its own lock objects.

| Part | Vanilla layout | Estimate |
| --- | --- | --- |
| Block data | Packed longs, entries never span a long. 0 bits for one state, then 4, 5, 6, 7, 8 bits with a local palette, then 16 bits direct | 2,048 B at 4 bits, 2,736 at 5, 3,280 at 6, 3,648 at 7, 4,096 at 8, 8,192 direct. About 10 non-uniform sections, so about 24 KB |
| Container objects | About 450 B per section across both containers | 11 KB |
| Biomes | One per block since 26.4: 0 bits for one biome, then 1 to 7 bits with a local palette | 512 B at 1 bit, 1,024 at 2, 1,568 at 3. About 9 mixed sections at seed 42's spawn, so about 5.4 KB |
| Light | A 2,048 B nibble array per section per light type, or a null array with a default value while untouched. Kept in two maps per type (updating and visible) that share arrays until written | 14 KB, assuming 3 to 4 sky and 2 to 3 block arrays |
| Heightmaps | Four on a full chunk, 256 entries of 9 bits (296 B) plus objects, and a fifth of the same shape for sky light sources | 2 KB |
| Scheduled ticks | Two containers per chunk (blocks, fluids), each a priority queue and a hash set, allocated even when empty. About 90 B per tick | 0.5 KB empty |
| Block entities | Hash map keyed by position objects. A ticking one gets two wrapper objects and a slot in a level-wide list. Inventories hold one object per item stack plus its component map | 0.3 to 3 KB each |
| POI | Per-section record objects in a level-wide map of optionals | About 70 B per record |
| Chunk holders, futures, map entries, structure starts and references | | 2 to 4 KB |

Total: about **55 KB per full chunk** before block entities.

### How many chunks stay loaded

Vanilla's player tickets follow the **server** view distance. With VD 10 a
player can keep a 25 by 25 square of full chunks including two outer rings.
The client receives a rounded view, at most 473 chunks at VD 10. Reducing
the client distance alone does not shrink vanilla's simulation area.

Other ticket types: forced chunks, portal (300 ticks), ender pearl (40 ticks), dragon fight, player spawn search, and a one-tick "unknown" ticket for any chunk game logic touches. An empty server keeps only forced chunks.

With some overlap between 5 players, assume **2,200 full chunks, about 120 MB live**.

### Per entity and per player

Vanilla allocates separate objects for position vectors, bounding boxes and synchronised data, which duplicates some state for the client. Mobs also keep attributes, goals, navigation and brains. An item entity is estimated at 1 KB, a simple mob at 6 to 10 KB and a villager at 20 KB or more. A mix of 2,500 loaded entities is about 15 MB.

A player adds inventory, advancement progress (a map over roughly 1,500 advancements), statistics, recipe book sets, a zlib deflater and inflater per connection, and an unbounded outgoing queue. Chunk tracking is cheap (a centre and a radius), but entity tracking keeps a hash set of watchers per entity. Chunk packets are serialised afresh for every player they are sent to; vanilla does not cache them.

### Vanilla total for the scenario

About 400 to 500 MB live (300 MB static and runtime, 120 MB chunks, 20 MB entities and players), which the JVM turns into **2 to 3 GB of RSS**.

## 2. Glowberry's layouts

The headline: most of the saving comes from not being a JVM and from keeping static data out of the heap. The layouts below are deliberately plain. They remove object overhead and stop there unless a measurement says otherwise.

### Static data and registries

Generated tables live in `.rodata`: file-backed, shared, and only resident where touched.

```rust
#[repr(transparent)]
pub struct BlockState(u16);          // newtype, so widening later is one line

pub struct BlockStateData {          // 16 B, 35,723 entries = 572 KB
    block: BlockId,                  // u16
    flags: u16,                      // air, solid, opaque, random ticks, has block entity...
    light_emission: u8,
    light_block: u8,
    fluid: u16,
    collision_shape: ShapeId,        // u16 into a deduplicated shape table
    occlusion_shape: ShapeId,
    _reserved: u32,
}

pub struct Registry<T: 'static> { entries: &'static [T] }
```

Property reads and writes are mixed-radix arithmetic on the state's offset within its block, so there are no neighbour tables. `entries` points straight into rodata. Mods in `mods/` are compiled into the server. Their tag facts merge into the same static tables at build time, and their baked content joins vanilla's in the first-run content cache. A stock server allocates no mod data. See [`docs/extensibility.md`](extensibility.md).

The suffocation predicate is a separate bitset in rodata. It takes 4,472 bytes for the vanilla states and adds no heap or bytes to each block state record.

Content images hold data that Minecraft ships as files. `glowberry-bake` writes them at run time from the pinned jar or a generated directory. Views read aligned `Pod` records through bounds-checked spans. The server streams the checksum over each file at startup and checks the recorded input hashes for generated data. It reads an image's resident records on first use and verifies the copy it keeps. Images in use cost heap. The terrain and features images keep their generation JSON in deferred sections, about 0.6 MiB together. Each load reads it, parses it and drops the text. Embedded and bare wasm builds hold whole images in memory, so nothing is freed there. The data image keeps loot, crafting, cooking and the recipe book in separate deferred sections. Each section is read once at its first lookup. For the pinned 26.4 jar, loot is 288 KiB, crafting is 144 KiB, cooking is 10 KiB and the recipe book is 353 KiB. Identical loot lists share a span. Breaking a block indexes loot by block id and walks checked spans. A crafting grid searches recipes with the same number of occupied slots in recipe id order. Furnaces keep a pointer to their current recipe record.

Advancements have two deferred sections. The index takes 309,256 bytes and the displays and additional rewards take 32,064 bytes. The first join reads both to send the visible tree. They are shared across players. The index groups location checks by biome and kills by victim type. A single id needs no further check. The server decodes more complex predicates only for matching or generic listeners with outstanding criteria, then drops them.

Enchantment definitions (7.8 KiB), villager trades (27.2 KiB) and biome climates and packs (8.4 KiB) have deferred sections, as do schedules, structure spawn overrides, mob variants, spawn light rules and overworld spawn targets (1.5 KiB combined). Matching lists share spans. An empty server can read the light rules without retaining the resident registry NBT or reading any recipe sections. The server decodes the sections it uses once and keeps indexed tables or slices for simulation. A villager following its schedule can leave the trade section on disk. Enchantability and repair items still come from the generator's item property reports. A flat world with villages enabled reads the structures image. Disabling structures leaves all worldgen images unread. The features image keeps the fossil and sulphur spring template names and dimensions resident. Each template has its own blocks section, read when the feature first places it.

Each structure template has two independent sections. The first holds its jigsaw connectors when it has any. The second holds its palettes, blocks and NBT. The index holds names, dimensions and offsets, so bounds checks need neither section. The reader keeps the checked file open and copies each section into aligned memory only when a start needs its connectors or decoration places its blocks. Each copy has its own checksum and is shared by the world's generation threads. Unused structure and feature template payloads take no process RSS.

Images live in `cache/<version>/<build key>/` (or under `GLOWBERRY_CACHE`). The build key covers the target, format, `Cargo.lock`, JSON encoder and bakers. File names also key on the source identity, including the pinned jar digest for jar content. A warm cache never opens the jar. A bake streams the inner jar to a temporary file and drops it and its ZIP index before opening the world. The server checks each image through its `IMAGE` spec, leaving the baker's code pages cold.

Identifiers are `&'static str` at the edges (NBT, commands, registry sync) and integer newtypes everywhere else. Mod identifiers are baked like vanilla's; only a data pack's new entries are interned on the heap.

Risk to note now: large modpacks can exceed 65,535 block states. The newtype keeps that a contained change, at the price of 16 KB direct sections.

### Chunks and block states

```rust
pub struct Chunk {
    sections: Box<[Section]>,              // 24 in the overworld
    heightmaps: [[u64; 37]; 4],            // 1,184 B inline, wire layout
    light: ChunkLight,                     // see Light
    block_entities: Vec<BlockEntity>,      // sorted by packed position
    ticks: Option<Box<ChunkTicks>>,        // None for most chunks
    poi: Vec<Poi>,                         // 8 B each
    structures: Option<Box<StructureRefs>>,
    inhabited_time: u64,
    dirty: bool,
}

pub struct Section {                       // 32 B
    blocks: Blocks,
    biomes: StoredBiomes,
    non_air: u16,
    random_ticking: u16,
    fluids: u16,
}

enum Blocks {                              // 16 B
    Uniform(BlockState),                   // no heap
    Paletted(Box<Paletted>),
    Direct(Box<[u16; 4096]>),              // 8,192 B
}

struct Paletted { bits: u8, palette: Vec<BlockState>, words: Box<[u64]> }

type Biomes = Container<u16>;

enum StoredBiomes {
    Plain(Biomes),                         // Uniform inline, or packed from 1 bit
    Indexed(Box<Packed<u16>>),             // Word indices and dictionary share one allocation
}
```

`Paletted` uses vanilla's bit widths and vanilla's packing exactly. That makes encoding a chunk packet a copy with a byte swap, makes Anvil save and load equally direct, and costs nothing against vanilla's own data size. The saving here is the 11 KB of objects per chunk, replaced by about 1 KB of inline structs.

Palettes are compacted when a chunk is saved, as vanilla does. A section that drops back to one state becomes `Uniform` at the same point.

Per chunk: about 24 KB of block data plus 1 KB fixed.

The world's chunk map holds `Box<Chunk>`. A chunk is 1,680 B inline, and a hash table always keeps slots spare (781 of 2,048 with 1,267 chunks) and holds two tables while it grows. Chunks stored in the table itself cost 3.46 MB there, where the boxes and a table of pointers cost 2.2 MB. The IO thread already hands chunks over boxed, so loading and unloading move a pointer.

### Biomes and heightmaps

Since 26.4 the server sends and saves a biome for every block. The terrain crate zooms the noise cells of each section and its neighbours during generation. A section with one biome stays inline.

When a finished chunk loads or leaves generation, the IO thread checks sections with one or two bits per block. If it saves space, it replaces the 64 or 128 packed words with a byte per word and a dictionary of 64-bit values. Packet encoding writes the original words straight from the dictionary. Saving expands one section at a time into a temporary buffer.

Across 441 chunks around (0, 0) on seed 42, biome heap usage fell from 5.82 KB to 3.20 KB per chunk on average, saving 1.10 MiB (45%). Flat worlds are unchanged.

A chunk still generating also keeps its 64 cells per section beside its worldgen heightmaps (3 KB), because a saved `terrain` or `features` chunk must carry `noise_biomes`: vanilla zooms the edge of a neighbour it generates later from them. A finished chunk drops them. All four heightmaps stay inline in wire layout: the two the client needs are copied straight into the packet, and deriving the other two lazily would save 600 B per chunk, which is not worth a code path.

### Light

```rust
enum SectionLight {                       // 24 B
    Uniform(u8),
    Nibbles(Box<[u8; 2048]>),
    Sparse(Box<[u8]>),                     // 64 B and 32 B per mixed cube
    Implied,
}
struct ChunkLight {
    layers: [Box<[SectionLight]>; 2],      // sky and block, sections + 2 each
    tops: [u64; 37],                       // open sky height per column, 9 bits
    // section masks: non empty, stored, written, changed
}
```

One copy, owned by the game thread and lit in place by `glowberry-light`. Vanilla needs two views because lighting runs on its own thread.

Vanilla's null-array trick only covers layers that were never written. Glowberry also re-collapses: when the light queue for a chunk drains, any layer whose 2,048 bytes are all equal becomes `Uniform`. That catches sky light above the terrain (all 15), sealed underground sections (all 0) and block light after the last torch is removed. Sky sections vanilla doesn't store read the bottom row of the stored section above; while that holds they are `Implied` and cost nothing.

A layer that is left is mostly one level too. Lava at the bottom of a cave or a patch of glow lichen lights a corner of its section, and the surface cuts a sky layer into open sky above and dark below. When the queue drains, such a layer becomes `Sparse`: a byte for each of the section's 64 cubes of 4x4x4 blocks, which is either the level the whole cube holds or the number of a 32 byte block with the cube's own levels. A layer with more than 48 mixed cubes stays a full array. Reads take one more lookup, the first real write turns the layer back into `Nibbles` until the queue next drains, and the chunk packet and the saved chunk expand it, so the values on the wire and on disk are the same.

With five players on normal terrain (seed 42, 1,267 chunks) there were 4,700 block light arrays and 1,847 sky light arrays, 5.2 per chunk and 13.4 MB together. On average 12.5 of a block light array's 64 cubes were mixed and 36.6 of a sky light array's, so the sparse forms come to about 4.5 MB.

A lit flat chunk holds one sparse layer with no mixed cubes (the section with the surface in it) and about 1.7 KB of slots and masks: 1,728 B against vanilla's 14 KB. A test keeps it under 1,800 B.

Light is not recomputed on load. See the parity traps in section 3.

### Block entities and item stacks

```rust
struct BlockEntity { pos: u32, kind: BlockEntityKind, data: Box<dyn BlockEntityData> }

struct ItemStack {                       // 16 B, an empty slot is item 0
    item: ItemId,                        // u16
    count: u8,
    components: Option<Arc<ComponentPatch>>,
}
```

A sorted `Vec` with binary search replaces the hash map and its position objects. A 27 slot chest is 432 B inline. Component patches are interned by hash, so a chest of identical enchanted books shares one patch; mutation goes through `Arc::make_mut`.

So far (`crates/glowberry-server/src/block_entity.rs`): each chunk holds a sorted `Vec<BlockEntity>` (24 B inline, 0 B heap when empty). Each `BlockEntity` entry is 32 B inline (`LocalPos(u32)` packed as 17 bits plus an enum of either a modelled `StorageBlockEntity` for chests, trapped chests and barrels, or an unmodelled `Box<Compound>` kept for lossless saving). A normal chest, trapped chest or barrel allocates one boxed inventory (440 B, including 432 B of item slots and 8 B for a hopper deadline) and `None` for its `Option<Box<Compound>>` extra keys, for **472 B total** (checked by `block_entity_layout_stays_compact`). Only open inventories have entries in the dimension's map. Each entry holds a generation number, the number of menus and the number of viewers holding the lid open. Replacing a container retires its generation without adding an id to every block entity. A dimension also keeps a position and animation step for each open or moving shulker lid. The 27 ender slots (432 B) are boxed separately on the first successful open. Until then the player keeps only the existing saved NBT and an empty optional pointer.

Ticking block entities are listed in one level-wide `Vec` in insertion order, because that order is observable.

### Scheduled ticks

A chunk with pending ticks allocates one `ChunkTicks` holding a sorted vector
for each tick type. Each entry holds an absolute trigger time, sub-tick order,
packed chunk-local position, registry id and priority in 24 bytes. Empty chunks
use one inline optional pointer and no heap. A chunk drops the vectors when
both queues drain. Small queues check for duplicates by scanning their entries.

The game thread indexes only chunks with pending work. Within a chunk the
trigger time, priority and sub-tick order determine its next entry. Once the
head is due, priority and sub-tick order decide which chunk runs next.
Block ticks run before fluid ticks. On disk each entry stores a delay relative
to the save time, so time spent unloaded does not spend the delay.

### Entities

Each simulated entity type owns a pool of plain structs with a free list. A
four-byte slot packs an eight-bit pool and a 24-bit index. Only the game thread holds slots,
and only for the duration of an operation. The client sees a separate
monotonically increasing network id, indexed in a hash map.

Items, experience orbs, arrows and registered mobs share one insertion-ordered tick
list. New entities begin ticking on the next pass. Per-section lists preserve
arrival order for area queries.

At world startup, the vanilla registration function adds its supported mobs
through `MobRegistry::register`. A small table indexed by the baked
`minecraft:entity_type` id resolves each definition and its dense pool
number. The game and IO threads share that table. Dimensions, health,
movement settings, loot pools, sounds and function pointers live in static
definitions. Each mob holds a reference to its definition and keeps movement
intent, timers and two variant ids inline. Five more inline bytes hold
type-specific state, such as sheep wool flags or a chicken's egg timer and
jockey flag. Common vanilla save fields are reconstructed on save. Unmodelled
NBT allocates a shared compound only where a mob has extra data, such as
equipment or active zombie conversion counters. Hostile goals use five inline
bytes and breeding uses three more, so hoglins can keep their breeding timers
while they fight. Creepers keep the fuse length, current swell and blast
radius in their five type bytes and use the otherwise idle appearance byte
for flags. Skeletons and strays use four type-specific bytes for ranged
goals. Default summoned bows share one saved equipment compound.

Explosions reuse game-thread buffers for the cells reached by rays,
shuffled block positions, affected entities, loot and player impulses.
Those buffers allocate on demand. Block writes, drops and light updates
use the same storage as other edits.

On x86-64, an arrow occupies 256 B in its pool. Of that, 48 B track the
last movement sent to viewers and the update clock. The same inline state
is used for other shots, fishing hooks, flying eyes, orbs and falling blocks.
It stays out of save snapshots. Flight, pickup, ownership and ground
state stay inline. Enchanted weapons and tipped ammunition share item
component patches. Extra save fields and pierced-target lists allocate only
when present. Stuck arrows reuse their support check until a block edit or
chunk change invalidates it.

Villager offers, gossip, remembered places and the brain's timers live in a
464 B box on the mob on x86-64. Each `Mob` is 280 B, including the 16 B
optional trait object pointer. Lists use 80 B per offer, 32 B per gossip
entry and 8 B per door the villager has left open. The farm and gossip
timers add two 64-bit ticks and allocate no lists. Gossip exchange draws at most ten entries into a
stack buffer. A villager looking for a bed, bell or job reads only the
sections within 48 blocks whose palette holds one. The search keeps no
candidate list between ticks.

Loaded villagers own their reservations through their memories. A villager
sleeping in the same chunk as its bed can never unload separately from it.
For each site across a chunk boundary, the dimension saves two packed
coordinates in `data/glowberry/claims.dat`, the block and the owner's
entity chunk. Only unloaded owners need those records in memory. Vanilla
still refused a rival the bed and job after 48,000 ticks with the owner
unloaded. A bell has 32 places. The sorted array uses 16 B per reservation,
at most three per villager (one bed, one bell and one confirmed or pending
job). A village of 20 absent villagers therefore needs at most 960 B of
records, plus vector capacity, and often none. No unclaimed site costs
anything. A save briefly collects the live cross-chunk claims too. For a
passenger the owner chunk is the root vehicle's. A vehicle saved with a
player goes into the player file instead. Its villagers' claims are
unavailable while that player is offline. There is no expiry. If
an external edit deletes that chunk or it stays unreadable, the reservation
can last until the site itself changes.

Named trade sequences use two 64-bit words each, plus the key and NBT
framing, only after the first draw. Villagers share a sequence per trade
set across the level. A pending map trade keeps its own two words, the
remaining choices and the offers drawn so far. Only a completed draw
advances the shared sequence. A villager saved during a level-up keeps a
`glowberry:pending_level` flag so it can retry when a customer returns.

A worker visits successive rings up to the trade's radius (40,401 cells
on a single grid at radius 100). Only one candidate per search is in
flight. The IO thread checks the saved start's `references` count, so a
worker can skip a used village after checking its first piece. Only a
missing chunk needs its starts assembled. The IO thread can save those
starts before terrain exists. There is no growing list of destinations.
The map header cache holds up to 128 entries. Each player remembers the
last map id sent for each hand, eight bytes in total.

The IO thread reads entity regions alongside block chunks. The game thread
installs live entities into their pools in file order. A sparse map keeps
encoded NBT for dormant entities and tracks chunks with saved live entities
that may have moved or despawned. Empty entity chunks allocate no per-chunk
heap storage. Live entities with extra NBT share it with their save snapshot.
Population reads baked biome spawn tables after lighting a newly generated
normal chunk. The chunk's animal placements flow through the same install
path as entity region reads. Worldgen workers hold no animal pools or spawn
buffers, and the live mob layout is unchanged.

Natural spawning keeps the biome packs, category lookup, light settings and
block-state bitsets in rodata. Ground placement uses the last bit in the
existing block state flags. The game thread reuses buffers for player
positions and counts, the union of their cap chunks and the shuffled chunk
candidates. It rebuilds the union when a player changes chunks. Only saved
entity chunks with a dormant mob that counts towards a cap allocate a
seven-counter array. Placement checks allocate no scratch storage, and each
successful spawn joins the existing entity pool and section index.

On the shared test machine, the three-run `cargo xtask ram --glowberry-only --bots 1 --runs 3`
workload loaded 385 flat chunks before and after adding natural spawning.
The main baseline (`16433cc`) measured 17.5 MiB RSS, 17.5 MiB settled and
17.7 MiB peak. With spawning it measured 17.1 MiB RSS, 17.1 MiB settled and
17.1 MiB peak. These are medians on a shared machine.

Autosave and unload group live entities by their current chunk coordinates.
An entity crossing out of loaded terrain stops ticking. The IO thread can
append it to the destination without replacing entities already saved there.
A chunk that has lost its last entity drops its region entry once saved,
unless it has extra chunk NBT to retain.

The 1,000-pig benchmark on the shared test machine measures three interleaved release runs
per build, with a preloaded flat world and no clients. The before column
reruns the build from before the registry alongside it. Heap includes pool capacity,
the network id index and section lists. Tick timings include entity
simulation and tracking bookkeeping. Idle pigs use `NoAI` and still run
living physics. In every trial 959 pigs moved during the wandering phase.

| Phase | Heap before (B/pig) | Heap with registry (B/pig) | Mean tick before (ms) | Mean tick with registry (ms) | p99 before (ms) | p99 with registry (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Idle | 289.4 | 280.7 | 0.329 | 0.327 | 0.542 | 0.563 |
| Wandering | 296.1 | 287.6 | 0.652 | 0.632 | 1.013 | 0.924 |

The mob struct went from 240 B to 232 B. The original benchmark recorded
mean ticks of 0.55 ms idle and 1.01 ms wandering.

```sh
CARGO_BUILD_JOBS=2 cargo test --release -p glowberry-server farm_mob_benchmark \
  -- --ignored --nocapture --test-threads=1
```

Ground navigation kept `Mob` at 232 B when it was introduced; holding the
level-time replan clock and queued destination on the mob adds 16 B inline
(bringing `Mob` to 280 B on x86-64) and shrinks each live `Path` header from
64 B to 56 B (plus 8 B per waypoint, before allocator overhead). The waypoint
store is sized to the route and freed when the path ends. Paths are transient
and are left out of save snapshots.

The game thread reuses one set of search buffers for all mobs. The terrain
cache takes 32 KiB on first use and invalidates incrementally from a bounded
128-entry ring of surface-class edits (2 KiB per open dimension, paired with a
2 KiB ring of collision-shape edits for active path recomputation). Each
dimension's rings stay dormant and unallocated through chunk loads and block
edits until a navigation consumer watches that dimension and a change arrives.
The frontier, visited nodes and route buffer keep their capacity between
searches. A pig with a base follow range of 16 expands at most 255 nodes per
search. Spawn modifiers that increase follow range also increase that limit.

Three interleaved release runs of the same benchmark before and after ground
navigation gave these medians:

| Phase | Heap before (B/pig) | Heap with navigation (B/pig) | Mean tick before (ms) | Mean tick with navigation (ms) | p99 before (ms) | p99 with navigation (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Idle | 280.7 | 280.7 | 0.486 | 0.482 | 0.573 | 0.640 |
| Wandering | 287.6 | 364.2 | 0.750 | 0.825 | 1.376 | 1.411 |

The wandering heap includes the shared search buffers and 213 live routes
at the end of the sample. The slowest tick in those runs was 8.28 ms. The
separate `exhausted_ground_search_benchmark` reached the 255-node limit on a
cold cache and took up to 1.48 ms per search. Wall time varies with load on
the shared machine.

In the one-bot flat-world RAM benchmark, with no mobs in the world, adding
farm animals took settled RSS from 13.5 to 13.6 MiB and peak RSS from 13.5 to
14.2 MiB. Both medians had 385 loaded chunks.

The zombie benchmark uses 1,000 mobs on a preloaded flat world at night.
A synthetic player stays in creative during the two idle phases, then
becomes a survival target and moves across the horde every 50 ticks. The
player receives no chunks. Heap includes the pools, entity indexes and
pathfinding data. These are medians of three release runs on the shared test machine.

| Phase | Heap (B/zombie) | Mean tick (ms) | p99 (ms) |
| --- | ---: | ---: | ---: |
| NoAI | 276.3 | 0.545 | 0.893 |
| Idle with AI | 360.9 | 0.723 | 1.188 |
| Chasing | 704.5 | 1.652 | 15.223 |

958 zombies held a route at the end of each chase. Moving the target all
at once makes many of them request new paths on the same tick. The slowest
tick was 20.38 ms. Run the benchmark with
`CARGO_BUILD_JOBS=2 cargo test --release -p glowberry-server zombie_benchmark -- --ignored --nocapture`.

The same session interleaved three runs of the farm benchmark with
`36fda26` as the baseline. Median heap per pig stayed at 280.7 B idle and
went from 364.3 to 364.5 B wandering. Median mean tick time went from
0.320 to 0.327 ms idle and from 0.676 to 0.677 ms wandering. All six runs
ended with 213 live routes.

### Explosion cost

The release benchmark restores the terrain between 100 timed blasts after
20 warm-up blasts per case. Open ground uses the flat world's grass and
dirt layers. The stone blasts start inside a solid mass. The measurements
include ray tracing, block writes and drops. Lighting is settled outside
the timed interval. There are no clients or targets in these fixtures.

| Terrain | Power 3 median (ms) | Power 6 median (ms) |
| --- | ---: | ---: |
| Open ground | 0.872 | 1.744 |
| Stone | 0.182 | 0.292 |

These are the medians of three runs on the shared test machine, timed on the game thread's CPU
clock to avoid counting time spent waiting for a core. After the open
ground power 6 blasts, the ray set held capacity for 1,792 positions and
the shuffled positions held capacity for about 3,400 entries in the
reused buffers.

Compared with `8be8e30`, the 1,000-mob benchmarks still gave 966 wandering
pigs, 213 live pig routes and 958 chasing zombie routes. Heap per mob
varied by about 1 B or less. Pig idle and wandering mean CPU times were
0.669 and 1.379 ms before, and 0.650 and 1.400 ms after. In four paired
single-core zombie runs, the median chase mean went from 4.619 to 5.472 ms
while p99 went from 28.087 to 27.954 ms. Individual chase means overlapped
on the busy host, so the mean tick regression needs a quieter comparison.

Run the wall-clock benchmark with
`CARGO_BUILD_JOBS=2 cargo test --release -p glowberry-server explosion_benchmark -- --ignored --nocapture`.

The arrow and skeleton figures are medians of three release runs on the shared test machine.
The timed thread used the Linux thread CPU clock because competing jobs
made wall times vary considerably. The harness normally reports wall time.
Heap includes pool capacity, entity indexes and navigation state. The
fighting skeletons track a moving synthetic survival player and stay
invulnerable so friendly fire cannot reduce the workload. The phase
includes their arrow pools and deflections. Each run fired 3,872 arrows.
The flight phase resets the arrows every 20 ticks outside the measurement.

| 1,000 entities | Heap (KiB) | Mean CPU time per tick (ms) | p99 CPU time (ms) |
| --- | ---: | ---: | ---: |
| Idle skeletons | 349.9 | 3.39 | 8.40 |
| Fighting skeletons | 1,234.5 | 7.45 | 35.41 |
| Arrows in flight | 232.9 | 0.863 | 1.02 |
| Stuck arrows | 225.5 | 0.054 | 0.079 |

Run the phases with `cargo test --release -p glowberry-server skeleton_benchmark
-- --ignored --nocapture` and the same command with `arrow_benchmark`.

Four further interleaved runs compared the pig and zombie benchmarks with
`8be8e30`, using the same CPU clock after the other builds had finished.
Each pig run held 213 active routes and each zombie run held 958 during the
chase. Heap differed by at most 240 B across the 1,000 entities in each
phase. The first three runs had larger timing swings. In the quieter
repeats, pig mean tick times were within 0.006 ms of the baseline. The
zombie idle and chase means rose by 0.045 ms and 0.086 ms respectively.

| 1,000 entities | Heap before (KiB) | Heap after (KiB) | Mean CPU before (ms) | Mean CPU after (ms) | p99 CPU before (ms) | p99 CPU after (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Pigs, NoAI | 273.8 | 273.8 | 0.433 | 0.428 | 0.619 | 0.660 |
| Pigs, wandering | 355.4 | 355.3 | 0.851 | 0.847 | 1.397 | 1.389 |
| Zombies, NoAI | 269.3 | 269.3 | 0.716 | 0.720 | 1.130 | 1.023 |
| Zombies, idle with AI | 352.1 | 351.8 | 0.876 | 0.921 | 1.264 | 1.361 |
| Zombies, chasing | 686.9 | 686.6 | 1.883 | 1.969 | 16.433 | 16.886 |

### Structures

A structure costs a loaded chunk nothing unless it starts there or reaches
into it. Those chunks keep vanilla's own `structures` compound in their
retained NBT: the start with its pieces in the chunk it begins in, and a long
per start in each chunk it reaches. That NBT is what gets saved, so there is
no second model of it in memory.

A start is a pure function of the world seed and the terrain's estimate of
the ground, so generation never keeps a map of them. `Structures` holds a
cache per dimension with 64 shards of 32 candidate slots, including empty
ones. Above 8,192 pieces, workers choose a start to evict across all
shards. Normally the oldest goes first. Terrain shaping needs some layouts
before decoration asks for them again, so these get priority for up to
8,192 more pieces. A full shard can still drop its oldest entry. Workers
hold one shard lock at a time, so concurrent inserts can briefly exceed
the limit. At 72 bytes per piece on x86-64 that
is 576 KiB before spare capacity and nested allocations. A piece holds
its box, a template number with rotation and origin, or the direction
and size of a built piece. A jigsaw piece also keeps its junctions.
Strongholds keep 128 candidate centres and seeds per world, with one
cached chunk per candidate once generation approaches it and searches for
a preferred biome. Rooms use the same bounded start cache as jigsaw pieces.
Mineshafts keep their corridor flags in the start's piece records. Chunk IO
tracks a newly placed cave spider spawner until its chunk is saved, so a
corridor spanning several chunks can place only one.
An ocean monument keeps one piece record. Its room graph and layout are
rebuilt in fixed-size arrays during decoration, with no per-monument cache.
Mansions draw their floor plans in fixed-size arrays and save their
ordered templates through the same bounded start cache.

A placed template reads each block's three byte position and palette index
in file order. Block entities and entities carry binary NBT. Shipwrecks
choose one of their eight wood palettes when placed. Ocean ruins, villages,
outposts, Nether fossils and abandoned camps leave air out of their
placement records. Ruined portals, mansions and bastions keep it to clear
the space inside their pieces.
A fortress has no templates: a piece record is its box, the way it faces
and one flag for its chest or spawner.
The jigsaw pools and processors load from the structures image on first use.
A template keeps its decoded connectors alongside the image section that
backs their strings. The first reserved height lookup also allocates one
four-byte atomic per pool element. Both caches are shared by all dimensions
and live until the process exits. With every vanilla template used, the connectors
take about 300 KiB (4,263 connectors across 1,291 templates). Generation keeps
temporary space for the layout, nearby density adjustments and the trail
ruins' archaeology shuffle.

### Players

- Chunk view is a centre and a radius, as in vanilla. The pending send list is a `VecDeque<ChunkPos>` bounded by the view area.
- Each player keeps a set of the entity ids its client knows. The entity stores its last broadcast movement inline and the game thread encodes each broadcast once.
- Advancement progress uses bitsets and a palette of completion dates. Each date holds a second and UTC offset. Revoking the last criterion for a date frees its slot. Unknown pack progress is kept separately.
- The recipe book is two bitsets (about 180 B each). The game reads the crafted total from the click's return value.
- Statistics use a sorted vector. Each eight byte entry holds a family, a changed flag, an id and a signed count. The first request sends all loaded entries. Later requests send only changed values, including resets. Autosaves leave those flags alone. The IO thread merges the snapshot with unknown entries in `players/stats/<uuid>.json`.

On 64-bit Linux the 32 byte statistics store replaces 16 bytes of rest counters. This takes a player from 4,808 to 4,824 bytes inline. A new store allocates nothing until the first award. The first ordinary tick records play time, total world time, time since death and time since rest, using four slots (32 bytes of heap). The [player probe](../tools/velocity-probe/README.md#player-statistics-and-experience) finishes its statistics and experience session with 11 counters in 16 slots, or 128 bytes of heap. That session adds 144 bytes per player including the inline change, excluding allocator overhead and temporary packet and save buffers. A player with 25 counters uses 32 slots, or 256 bytes of heap.

`Counter::change` in `player_data/statistics.rs` is the single point for statistic criteria when the scoreboard arrives in #90. It sees the old and new values for awards and resets. Loading counters and sending packets bypass it.

On 64-bit Linux, a player with no advancement progress uses 1,424 B for the stock tree. With all 1,791 recipe unlocks and one earned criterion per recipe, a few hundred distinct seconds cost about 5 to 10 KB. At 257 dates every criterion index widens from one byte to two. The table includes the bitsets and allocation capacity, and excludes the recipe book, allocator overhead and unknown pack progress.

| Distinct seconds | Progress per player |
| ---: | ---: |
| 1 | 3,223 B |
| 100 | 4,015 B |
| 256 | 5,263 B |
| 257 | 7,062 B |
| 400 | 8,206 B |
| 575 | 9,606 B |
| 1,791 (one per recipe) | 19,334 B |

### Maps

One distinct active map id costs 16,384 bytes of pixels and a 144 byte record on 64 bit Linux. Each viewer adds a 48 byte record including its pending rectangle. Each decoration takes 32 bytes. These sizes exclude vector spare capacity, hash table overhead, the dimension string, labels and saved marker NBT. A hundred players carrying the same map share one pixel array. A hundred distinct maps use 1,638,400 bytes of pixels.

Carried maps, loaded frames and a pending lock preview keep the pixels available. An unreferenced dirty map stays until its save. The overworld IO queue can hold a temporary snapshot while the game continues drawing. The next tick drops unused clean pixels. The separate 128 entry header cache holds no pixels. Surveying uses fixed colour counts and encounter order on the stack, with a single byte per block state in the binary for its colour and top face.

An exploration map uses a temporary 2 KiB bitmap on the worldgen worker's stack to mark water at sea level. The worker sends the finished pixel array back for saving. Drawing the outline keeps no additional pixels resident.

### Chunk residency

The network view follows the client request, clamped to the server view
distance. Terrain also covers a rounded view out to the smaller of the
server view and simulation distances. To cover spawn attempts and nearby
block work, take the union with a square of radius
`min(server view + 2, 8)`. Players share the same loaded chunks.

The client receives the rounded view plus one chunk in every direction.
With both server distances at 10, a client asking for 2 keeps 385 chunks
loaded and one asking for 10 keeps 473. Vanilla's full square with support
rings would hold 625. Glowberry omits the outer corners and requests
neighbours for scheduled ticks on the sent border as needed. A scheduled
tick outside that border can still wait for a missing neighbour.

Each dimension tracks active player and traveller views to decide which
chunks can tick. Losing the last ticket stops work even when the chunk
remains in memory. The regular unload pass runs every 20 ticks and hands
the chunk to the IO thread. Long teleports can retire the old view sooner.
A read that arrives before the write lands is served from the pending write, as vanilla's IO worker does.

**Autosave.** The IO thread needs its own copy of a chunk to write, and the game thread makes it. Copying every changed chunk in one tick held a second copy of most of the world until the IO thread caught up: with 1,267 fresh chunks that took RSS from 78 MiB to 121 MiB, and the allocator never gave it back. So a save only marks the changed chunks at the end of a tick (a flag in the chunk and 8 B in a list), and each tick after it tops the IO thread's backlog up to eight copies, about 350 KB.

A save still shows one tick. Every mutable access to a loaded chunk goes through `Chunks::get_mut` (`world/chunks.rs`), which copies a marked chunk before handing it out. Each chunk therefore reaches the disk as it stood when the save began, which is when the players, the entities and the level's files were taken, and a block that moves between two chunks during the save is saved in exactly one of them. A chunk that unloads before its turn hasn't changed since the save began, so it goes to the IO thread as the save's copy of it, with its pending ticks counted from the save's time. Vanilla has copied the chunk by then and writes nothing when an unchanged chunk unloads, which leaves the same file.

Copies are counted from the moment they are made until they are written, in the request channel as well as in the write queue, by number and by the heap they hold. The pace keeps eight waiting, and it only ever holds copies back: with eight or more waiting it makes none. Early copies come on top, as many as there are chunks that change, and the game thread never waits for the disk to make one. An earlier version made it wait once 64 copies were queued, each for a synced write, and the busy world below lost a tick of 0.4 s to that on one test machine and of 1.2 s on another, which is worse for players than the memory the wait saved. So nothing but the pace bounds the copies of an autosave or a plain `save-all`. A world that changed every marked chunk in the ticks after a save began would hold a second copy of itself for as long as the writes take, which is what every save did before. Past 8 MiB of waiting copies the IO thread writes the next copy before it looks at another request: while chunks generate, their results would otherwise keep it from the copies for seconds. When the last chunk has been handed over, the log gives the most heap the save's copies held at once (`most_waiting_kib`). Building each chunk's NBT churns through small allocations, so the IO thread trims the heap two seconds after a run of 64 or more chunk writes ends; without that an autosave left 4 to 9 MiB resident.

The IO thread can have up to two chunk writes per worldgen worker in
flight, capped at 64. When all slots are busy, it waits on the request
channel. An encoded chunk or a new request wakes it. Copies over the
8 MiB limit still take priority.

An early copy is one the pace can't spread out, so nothing takes a marked chunk to change unless it changes it. Furnaces at rest and spawners with no player near are read, and so is the chunk of a block that asks for a tick it already has waiting. The light engine reads a marked chunk and takes it only for a level that changes, and what it keeps beside the levels (its work area, which layers are stored, which sections to send) is never saved and never copies. The busy world is three players holding 1,155 fresh chunks with 152 furnaces (8 burning), 16 piston clocks carrying glowstone, and falling water and lava, with one player moving two chunks as the save begins. A save of it made 200, 196 and 216 early copies when furnaces and light took every chunk they looked at, and 119 to 123 since, each for a change. Those copies held 4.4 MiB at most while they waited, a little over half the 8 MiB above. The second test machine ran each setup three or four times and ran twice without a save:

| the save's minute | worst tick | RSS before | highest RSS |
| --- | --- | --- | --- |
| every chunk copied in one tick | 52 to 61 ms | 69 MiB | 105 MiB |
| paced, waiting at 64 copies | 367 to 442 ms | 69 MiB | 72 MiB |
| paced, never waiting | 11 to 14 ms | 69 MiB | 73 to 74 MiB |
| no save | 11 ms | 69 MiB | 69 MiB |

The 1 to 2 MiB over the waiting version is the early copies it made the game wait for.

A chunk loaded from disk starts clean (a full chunk served back from the IO thread's pending write queue stays marked changed in case that queued write fails). Checking a shared light face records the face in memory only without marking an otherwise unchanged chunk unsaved, no-op block writes and absent block-entity lookups or removals skip dirtying, and already-due pending ticks on a view border do not dirty their chunk while waiting on an unloaded neighbour. On the second test machine, across three interleaved runs on a settled normal seed 42 world with five creative bots holding 1,356 loaded chunks (random ticks, spawning and weather off):

| idle loaded world (1,356 chunks) | chunks written | save / stop time (median) | peak RSS during save (median) |
| --- | ---: | ---: | ---: |
| Autosave (`save-all`), before | 1,356 | 8,856 ms | 61.5 MiB (+1.7 MiB) |
| Autosave (`save-all`), after | 0 | 0.0 ms | 60.9 MiB (+0.4 MiB) |
| Stop (`SIGTERM`), before | 1,356 | 2,080 ms | 60.6 MiB (+1.0 MiB) |
| Stop (`SIGTERM`), after | 0 | 485 ms | 60.8 MiB (+0.3 MiB) |

`save-all flush` is the one save that waits on purpose. It copies every marked chunk at once, waiting for the IO thread whenever the copies pass 8 MiB, and holds the game thread until each dimension's IO thread has written everything it was sent: chunks, entities, players and the level's files. Everything is synced before it answers, so the answer means the save is on disk. Vanilla's flush holds its server thread the same way.

Vanilla copies each chunk on the server thread as well. Its autosave, every 6,000 ticks, copies every changed chunk in that one tick, so those copies show one tick too, and it writes the players and `level.dat` before the chunks reach the disk. Between autosaves it also saves up to 20 changed chunks a tick, each at most once in ten seconds, so the chunks on its disk come from many different ticks. Neither server commits a save as a whole. Killed part-way through one, each file is whole and is either the old one or the new one, and the level's files can be newer than some of the chunks.

During play the IO thread syncs each chunk twice as it writes it, the chunk's sectors and then the region's header, so a header on disk never points at sectors that aren't. Vanilla does the same unless told otherwise: with `sync-chunk-writes` on, its default, it opens region files with `DSYNC`. A regular autosave waits for neither sync.

During a flush or shutdown the IO thread can share those two syncs across up to eight new chunks in one region: every chunk's sectors are synced before any header entry is written. Their compressed bytes stay in the existing encoder slots until the header is synced. Replacements, external chunks and repairs still go through the individual writer, and a batch that fails is retried one chunk at a time. Only shutdown groups queued positions by region, once no more requests can arrive. The same worldgen workers keep encoding until the queue is empty, including the chunks that offline pregeneration unloads together at shutdown.

**Partial chunks.** A new chunk is only finished once its eight neighbours are decorated, so generation holds a ring of partial chunks around the finished ones (see `world/pipeline.rs`). A partial chunk is kept while some wanted chunk still needs it, and up to 64 more stay cached within two chunks of a player's view, nearest first, so a player walking on doesn't regenerate them. Moving a view cancels queued jobs it no longer needs. When a partial chunk leaves, if decoration advanced its stage or wrote into it, the pipeline saves it at vanilla's `terrain` or `features` status and reads it back when needed. Untouched terrain can be regenerated and unchanged copies of saved partials can be dropped. When the game takes a finished chunk, the pipeline keeps its position until the full save reaches disk. Features read the surface and ocean floor heightmaps as they were when terrain finished, so a partial chunk also keeps those two (592 B, boxed). They are saved as `WORLD_SURFACE_WG` and `OCEAN_FLOOR_WG` with a partial chunk, as vanilla does, and dropped when it is finished.

**Cold tier (deferred).** Chunks loaded only for viewing never tick. They could be held as one LZ4 blob and thawed on first access. With VD 10 and simulation 8 only the parts of the rounded view beyond the ninth ring qualify, so this waits until the simple layout has been measured. At VD 24 it would cover most loaded chunks and should be revisited.

### Dimensions

Each open dimension is one `World` with its own chunk map, chunk IO thread
and worldgen threads. Game time, weather, game rules and difficulty live in
one boxed `LevelState` that moves to whichever dimension the game thread is
working in. Only the overworld is always open. The Nether opens when a
player or a command first needs it and closes 600 ticks after its last
player and chunk have gone, taking its threads, generator and entity pools
with it.

- A Nether chunk has 16 sections against the overworld's 24.
- The portal list holds 12 bytes per portal block, grouped by chunk. A
  dimension with no portals has an empty map and writes no file.
- The lodestone list holds one eight byte packed position per stone, sorted by
  chunk. Its empty vector needs no allocation. A dimension checks at most
  one unknown compass target at a time when importing a vanilla world.
- A player carries two more `u32`s, the time spent in a portal and the
  cooldown. A `Travel` exists only while a player waits for the far side.

`cargo xtask ram --glowberry-only --bots 1` on a flat world, with nobody in
the Nether, gave these medians of three before and after the Nether was
added.

| | RSS (MiB) | Settled RSS (MiB) | Peak RSS (MiB) |
| --- | ---: | ---: | ---: |
| Before (`16433cc`) | 16.6 | 16.5 | 17.1 |
| After | 17.4 | 17.3 | 17.7 |

The heap didn't grow: anonymous memory read 2,284 kB before and 2,272 kB
after at idle, and 6,116 kB against 5,912 kB with the bot's 385 chunks.
The extra 0.8 MiB is file-backed pages of a larger binary, whose code grew
by 134 KiB and whose static data grew by 170 KiB.

One bot on a normal world with seed 1, structures off and 257 loaded
chunks:

| | RSS (MiB) | Anonymous (MiB) |
| --- | ---: | ---: |
| Idle, before the bot joins | 15.6 | 3.3 |
| Bot in the overworld | 30.4 | 17.2 |
| Bot in the Nether, overworld empty | 32.8 | 19.6 |
| Bot gone and the Nether closed | 18.7 | 5.2 |

Pregenerating 625 chunks of seed 42 with two workers took 11.5 s for the
overworld (14.3 s of CPU, 50 MiB peak) and 9.4 s for the Nether (11.0 s of
CPU, 40.5 MiB peak), about 54 and 66 chunks a second.

The Nether's structures left the heap alone. The same benchmark read 16.7,
16.8 and 17.0 MiB before them (`1dc41f0`) and 17.4, 17.4 and 17.5 MiB after.
At idle the binary's own mappings hold 9,828 kB against 9,308 kB: 96 kB of
pool and template tables that the loader relocates at startup, and file
pages of a binary whose static data grew by 2.0 MiB, nearly all of it bastion
templates. Those pages are only read when a bastion is placed. With
structures on, the 625 Nether chunks above include a fortress and take the
same 9.4 s, with a peak 1.2 MiB higher.

The structures content image stores definitions and sets as offset records.
Jigsaw pools, elements and processors share a section that loads on first
use. The template index also loads on first use, and jigsaw elements refer to
its entries by index. Template connectors and blocks have separate sections.
Processor rules resolve their tag keys when a piece is placed.

### Network

- **Chunk packets are encoded on demand.** Caching them would roughly double chunk memory (about 50 MB here) to save a copy that takes tens of microseconds. A small per-tick map shares one `Bytes` when several players need the same chunk in the same tick.
- **Broadcasts are encoded once** and `Bytes::clone`d per recipient. Most are below the compression threshold, so the framed bytes can be shared too.
- **Compression state belongs to the writer thread, not the connection.** Each packet is compressed independently, so nothing needs to persist between packets.
- **Send queues are bounded by bytes** (start at 8 MiB). Vanilla's chunk batch protocol already paces chunks: 9 per tick to start, adjusted by client acknowledgements, at most 10 unacknowledged batches. A client over budget is disconnected. Packets are never dropped silently.

### Allocator

The plan is jemalloc as the global allocator. glibc malloc fragments under many 2 to 4 KB allocations and grows an arena per Tokio worker. jemalloc also supplies the statistics and heap profiling that section 4 relies on. Start with a low arena count, a short `dirty_decay_ms` and the background purge thread enabled at runtime, then tune from measurements.

The server uses the system allocator. On glibc, it caps the allocator at two arenas and sets the mmap threshold to 16 KiB before starting any worker threads. This lets glibc release large allocations separately from the arenas that hold the block palettes. It calls `malloc_trim(0)` at two points where a burst of short-lived allocations ends. Other allocators use their built-in settings.

- **After startup.** Building the terrain generator and finding spawn leave about 4 MB of freed heap in the main thread's arena, which chunks, allocated on worldgen threads in other arenas, never reuse.
- **When a worldgen worker retires.** A worker reuses its terrain lattice, memos, aquifer, column buffers and cleared sections while jobs are queued. It drops the scratch before waiting. After ten seconds idle it releases its slot under the queue lock, trims and exits. The next burst starts workers on demand. The embedded driver drops scratch when its generation queue drains.

### World generation benchmarks

A counting allocator over 25 consecutive seed 42 terrain calls measured 288,692 bytes of warm scratch heap per worker on x86-64, including 200,064 bytes of recycled sections. Dropping scratch released all of it. The shared Overworld biome search retained 260,353 bytes and a seed 42 generator retained another 144,750 bytes. These are live allocations. Process RSS also includes free allocator pages, thread stacks and mapped code.

- `cargo xtask ram` measures a running server with bots. Use normal terrain and a fixed seed to compare settled RSS after workers retire.
- `cargo xtask worldgen-bench` measures fresh chunks in memory. The native runs cover the worker pipeline and a deterministic single-threaded traversal. Settled RSS includes the generated chunks after the workers or single-threaded scratch have gone. The WASI run uses flat arrays, omits promotion, shape updates, population, scheduled ticks and structure entities, and hashes only blocks and light. Its linear memory size cannot be compared directly with RSS.
- [`cargo xtask pregen-bench`](pregen-bench.md) measures a fresh normal world with structures, including lighting and saving. It verifies the saved full chunks after timing. CPU covers the timed square. Directory growth runs from the end of warm-up through shutdown.
- `glowberry pregen-bench --dimension minecraft:the_end` and `--dimension minecraft:the_nether` measure a single dimension with the overworld open for level data. Peak RSS includes chunks queued for writing. Compare `queue_peaks.pending_unload_bytes` alongside it, since a fast generator can get further ahead of the disk.

### Classic flat with villages

With structures on, the worldgen pool decorates flat chunks with their
eight neighbours. With structures off the IO thread builds each chunk
alone. These are medians of three fresh worlds per row from
`cargo xtask ram --glowberry-only --structures --seed 42`, with three
worldgen workers. The five bots' views include the village at chunk
(9, 11). Settled RSS is taken after another 45 seconds. Worker CPU sums
the Linux scheduler's running time across the worldgen threads for the
whole run, including lighting. The measurements use the last reading of
each thread's `schedstat`, sampled every 200 ms until it retired. They
exclude the game and IO threads.

| Bots | Loaded chunks | Peak RSS (MiB) | Settled RSS (MiB) | Worldgen CPU (ms) | CPU range (ms) |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 0 | 0 | 14.4 | 14.4 | 0 | 0 |
| 1 | 385 | 21.9 | 20.9 | 168 | 87 to 305 |
| 5 | 1,267 | 36.2 | 29.2 | 264 | 259 to 585 |

### Population light

A release server on Linux generated a fresh normal world with seed 42,
structures off, one creative player at (0.5, 320, 0.5) and view and
simulation distances of 10. Each run kept 385 chunks loaded and sampled
`/proc/<pid>/smaps_rollup` at least 45 seconds after the last chunk batch.
The table gives medians of three runs in KiB.

| Build | Settled RSS | Anonymous | RSS less anonymous |
| --- | ---: | ---: | ---: |
| Before (`ad1924f8d`) | 55,116 | 30,312 | 24,752 |
| Centre first, skip unreachable neighbours | 56,228 | 30,284 | 25,864 |
| With live diagonals and departing faces (`7ab0835ec`) | 56,092 | 30,248 | 25,752 |

Each column takes its median independently. The last column accounts for
most of the RSS difference. These runs do not show a saving in settled
memory or establish how much the allocator retains for lighting.

A follow-up on `f92284af8` used the same seed and view with a local
protocol client, simulation distance 10, Peaceful difficulty and three
fresh worlds. Each had 385 loaded chunks. The probe sampled anonymous
memory in KiB around the server's existing glibc trims, then requested one
more trim after at least 55 seconds without a chunk batch. The last column
is the change in anonymous memory one second after that request.

| Run | Before first worker trim | After last worker trim | Settled | Extra trim released |
| --- | ---: | ---: | ---: | ---: |
| 1 | 35,004 | 30,212 | 30,140 | 60 |
| 2 | 36,652 | 31,180 | 31,128 | 40 |
| 3 | 35,856 | 30,908 | 30,884 | 20 |

The centre keeps its ordinary light layers. Promotion drops the generation
record, including the 80-byte population mask. The idle pipeline sweep
discards the saved borders and resets lit partial chunks. A departing
face belongs only to an outstanding load. Workers drop their relighters
before trimming and retiring.

At settlement `mallinfo2` reported 8,850, 9,856 and 9,171 KiB free across
the allocator's arenas. These figures include pages already returned to
the OS and space on pages shared with live allocations. They cannot tell
us how much is resident or which subsystem freed it. The old 2 MiB RSS
increase cannot be attributed to a live pre-lighting buffer from these
measurements. Another trim recovered a median of only 40 KiB.

### Earlier allocator measurements

The earlier terrain crate kept a 2.65 MiB scratch warm per worker. The figures that follow were measured with it. On normal terrain with seed 42 (median of three runs) the trims took an idle server from 12.1 to 8.4 MiB and a settled one-bot server with 385 chunks from 29.9 to 20.0 MiB, or from 47.6 to 30.8 KiB per chunk above idle. `cargo xtask ram --level normal --seed 42` reports both the reading as chunks settle and the settled one after the trims.

Carvers and features raised that run from 22.9 to 32.7 MiB, settled from 19.9 to 29.6 MiB and peak from 26.4 to 43.4 MiB. Idle grows by 1.1 MiB, the parsed carver and feature tables. Block storage grows from 15.3 to 20.3 KiB per chunk, since ores and plants widen section palettes. A later heap profile attributed about 4.7 MiB of the increase to live allocations, including about 2.7 MiB of block palettes, and about 4.6 MiB to glibc arena fragmentation. The peak includes the partial chunks a burst holds.

The table shows medians of three fresh-world runs of
`cargo xtask ram --glowberry-only --runs 3 --bots 1 --level normal --seed 42`
on the shared test machine. Each run settled at 385 loaded chunks. The separate timing runs used
the same workload with one worldgen worker. Generation time is the mean
terrain job time plus the mean decoration job time within each trial. Tick
times cover ticks with the bot connected.

| Setup | Settled RSS (MiB) | Peak RSS (MiB) | Generation (ms/chunk) | Mean tick (ms) | p99 tick (ms) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Carvers and features before the fixes | 30.0 | 43.2 | 20.48 | 0.631 | 5.46 |
| Correctness fixes | 34.9 | 43.1 | 19.08 | 0.838 | 33.23 |
| Independent worker idle waits | 34.3 | 42.2 | 19.21 | 0.795 | 30.72 |
| Two arenas | 34.2 | 42.5 | 19.21 | 0.831 | 30.80 |
| 16 KiB mmap threshold | 35.4 | 47.0 | 18.80 | 0.816 | 29.18 |
| Two arenas and 16 KiB mmap threshold | 31.3 | 39.8 | 18.48 | 0.790 | 28.63 |
| Built-in startup policy, confirmation run | 33.4 | 44.3 | | | |

The allocator trials all include the independent idle waits. The combination
cut 3.0 MiB of settled RSS and 2.4 MiB of peak RSS against the idle waits
alone. The confirmation run used the compiled startup settings and started
at a one-minute load average of 8.34, compared with 3.51 for the tunable
combination run. With the two worldgen workers used in that run, mean tick time fell from 1.48 to
1.36 ms and p99 from 70.28 to 56.40 ms in the separate timing runs.
The correctness fixes also cut the median terrain job count from 867 to 569
in the one-worker run. The upper tail of tick times grew after the fixes,
even as the workload finished sooner.

Deferring the two empty light layer arrays saved 832 bytes per unlit
partial chunk. The experiment settled at 31.4 MiB and peaked at 40.0 MiB,
so the server keeps the existing allocation. In a separate paired timing
run, the measured one-worker generation time went from 24.61 to 26.27 ms
per chunk.

Paletted arrays land in the 3,072, 3,584 and 4,096 byte size classes with about 10% slack. A pool per bit width would recover that; only build it if the stats show it matters.

### World generation speed

Build the release server on each revision and keep a copy of each binary.
The benchmark alternates their order across three runs per seed and worker
count. It uses the ticket-based pregenerator in fresh worlds under `/tmp`.

```sh
CARGO_BUILD_JOBS=2 RUSTC_WRAPPER= nice -n 15 cargo build --release -p glowberry-server
python3 tools/worldgen-harness/benchmark.py /tmp/glowberry-before target/release/glowberry --radius 12
```

Each run finishes 625 chunks. Terrain and decoration also generate their
dependency rings. Linux accounts for CPU time across the server's threads,
including lighting, original mobs, and region writes. Wall-clock throughput
includes startup and the final save.

Medians on a shared i7-6700K Linux machine, compared with `fa008db`.

| Seed | Workers | CPU ms/chunk before | CPU ms/chunk after | Chunks/s before | Chunks/s after |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 42 | 1 | 62.82 | 50.12 | 11.15 | 14.82 |
| 42 | 2 | 60.31 | 52.06 | 15.08 | 19.06 |
| 12345 | 1 | 57.54 | 46.55 | 12.20 | 16.29 |
| 12345 | 2 | 59.99 | 48.71 | 18.23 | 20.81 |

Callgrind counted 14.83 billion instructions before and 12.02 billion
after in a seed 42 run with 25 finished chunks, 81 terrain jobs and 49
decoration jobs. The surface pass went from 5.09 to 3.87 billion, density
fill from 2.76 to 1.40 billion, and block storage conversion from 0.45 to
0.35 billion. Building the density lattice still takes 2.92 billion
instructions in that run. Lighting took about 0.16 billion both times.

Surface biome lookups now share a 4,850-byte table within a terrain job.
Interpolating only the requested height spans drops the full column buffer
of 1,536 bytes per lattice. Across the overworld's eight lattices, the net
reduction is about 7.3 KiB of temporary heap per job.
The aquifer reuses one slab lookup while filling a column. Palette writes
use a 512-byte stack table to remap existing indices.

On seed 42, `cargo xtask ram --glowberry-only --level normal --seed 42`
measured 11.9 MiB settled and 15.5 MiB peak at idle. With one bot and
385 loaded chunks, settled RSS went from 32.6 to 32.7 MiB and peak RSS
from 34.2 to 34.3 MiB.

The five-bot run measured 63.8 MiB settled and 68.5 MiB peak with 1,267
loaded chunks. The stock trial lost a bot to the void while terrain was
loading. The repeat used creative bots and teleported them to y 256 so
they could land once their chunks arrived.

`cargo xtask ram` now teleports bots in creative to y 320 on both servers,
on flat and normal terrain alike. A bot sent straight to a flat world's
surface at y -60 can fall through it before the chunk arrives. A death or
disconnect invalidates the trial. Glowberry's status line must also show
the requested player count once the bots' views settle.

### Scenario estimate

With five stationary creative players on fresh normal worlds with structures on, Glowberry held 1,434 chunks and averaged 96.51 MiB of settled RSS. Vanilla with JVM defaults held 1,669 chunks and averaged 1,303 MiB. Each server ran five times with view and simulation distances of 10. The estimate below is for a lived-in survival world.

| | Vanilla | Glowberry |
| --- | --- | --- |
| Loaded chunks | 2,200 x 55 KB = 120 MB | 1,550 x 34 KB = 53 MB |
| Entities and players | 20 MB | 3 MB |
| Static and runtime data | 300 MB heap | 25 MB, mostly rodata |
| Runtime overhead | 1.5 to 2.5 GB | 20 to 40 MB of allocator slack, stacks and buffers |
| **RSS** | **2 to 3 GB** | **100 to 150 MB** |

## 3. Ranked ideas

Savings are against vanilla in the reference scenario.

| # | Idea | Saved | Complexity | Risk |
| --- | --- | --- | --- | --- |
| 1 | Native binary: no GC headroom, metaspace or code cache | 1.5 to 2.5 GB | None, it is the premise | None |
| 2 | Static data in rodata, arithmetic block state properties | 250 MB or more | Medium, lives in the generator | Changing the mod set means building a server |
| 3 | Flat chunk layout with uniform sections and vanilla packing | 24 MB | Low | None |
| 4 | Drop the VD + 1 and VD + 2 rings | 36 MB | Low | Border rule when simulation distance is at or above VD |
| 5 | Pooled entities, dirty mask, static goal tables | 15 MB, and no allocation churn | High, the largest design surface | Tick and lookup order |
| 6 | Light collapsed to uniform layers, single copy | 9 MB | Low | None, values are identical |
| 7 | jemalloc, tuned | 10 to 30 MB against glibc malloc | Low | None |
| 8 | Compact ticks, block entities, item stacks, POI | 5 MB, more in storage-heavy bases | Low | Ordering |
| 9 | Encode chunk packets on demand, share broadcasts | Avoids 50 MB a cache would cost | Low | None |
| 10 | Bounded send queues | Caps the worst case | Low | Slow clients are kicked sooner than vanilla would |
| 11 | Cold tier (LZ4) for view-only chunks | 10 MB here, most of chunk memory at high VD | Medium | Thaw spikes if something sweeps cold chunks |
| 12 | Palettes narrower than 4 bits, size-class pools | 4 to 6 MB | Medium | Slower packet encoding |

Items 1 to 4, 6 and 7 are simple and deliver nearly all of the win. Item 5 is worth doing for speed as much as for memory. Items 11 and 12 wait for measurements.

### Parity traps

- **Entity tick order.** Vanilla ticks entities in the order they joined the level. Ticking pool by pool would change mob interactions. Tick from the insertion-ordered list.
- **Block entity tick order.** Also level-wide insertion order, which hopper chains depend on. Do not iterate chunk by chunk.
- **Scheduled tick order.** The order is global across chunks, with a per-tick cap of 65,536. Sort on the full key rather than draining chunk by chunk.
- **Entity lookup order.** Area queries return entities section by section in insertion order, which decides collision pushes and target choice. Keep per-section lists.
- **Network ids.** Clients see them and vanilla never reuses them. Do not send pool indices.
- **Recomputing light on load.** Tempting, and rejected. Old worlds carry stored lighting that a fresh computation would not reproduce, and mob spawning reads it. Keep what is on disk.
- **Unloaded versus loaded but idle.** Game logic behaves differently at the edge of loaded terrain. Dropping the outer rings moves that edge only for chunks vanilla holds as an accident of ticket levels, so check each neighbour requirement (entity ticking, lighting, generation) before trusting it.
- **Deduplicating identical sections across chunks.** Rejected: real terrain rarely repeats, and copy on write adds a failure mode to every block change.

## 4. Measurement plan

### Scenario

A fixed seed and a saved world copied fresh for every run, with the area around five fixed positions generated in advance so worldgen is not measured. Five scripted bot clients (Azalea) join at those positions at VD 10 with simulation distance 8, then follow a replayed path for 10 minutes: idle, walk, place and break blocks, one long flight to force chunk turnover. Record after a 2 minute warm-up, then every 10 seconds.

Checkpoints: empty server after startup, one player idle, five players idle, five players moving, and five minutes after everyone leaves (to confirm memory is returned).

### What to measure

- **RSS and PSS** from `/proc/<pid>/smaps_rollup`, plus `VmHWM` from `/proc/<pid>/status` for the peak. PSS matters because rodata is file-backed.
- **jemalloc's own counters**, read from Rust after advancing the `epoch`: `stats.allocated`, `stats.active`, `stats.resident`, `stats.mapped`, `stats.metadata`. Active minus allocated is fragmentation; resident minus active is pages not yet purged.
- **Heap by subsystem.** A `/glowberry mem` debug command walks live structures and reports bytes for block data, light, block entities, ticks, entities, players and network queues, with counts (loaded chunks, sections per bit width, uniform against nibble light layers). It is cheap, always available, and its histograms decide items 11 and 12.
- **Allocation sites and churn.** jemalloc heap profiling for live bytes by call stack, and a DHAT-style profiler behind a cargo feature for total allocations per tick. The aim on the game thread is zero steady-state allocations in an idle tick. The exact crates and their current APIs still need checking.
- **Tick time** (mean and 99th percentile), so a memory saving that costs speed shows up in the same run.

### Comparing with vanilla

A fair comparison with vanilla follows these rules:

- Same world copy, same `server.properties` distances, same bot script, same machine.
- Report vanilla twice. Once with a typical configuration (`-Xmx4G`, G1), since that is what people run. Once with the smallest `-Xmx` that completes the script without tick time degrading, found by bisection, since that is vanilla's honest floor.
- For vanilla record RSS, then heap used after a forced full GC (`jcmd <pid> GC.run`, then `GC.heap_info`) and native memory tracking (`-XX:NativeMemoryTracking=summary`, `jcmd <pid> VM.native_memory`). Live heap after GC is the fair comparison for `stats.allocated`; RSS against RSS is what the owner pays for.
- A class histogram (`jcmd <pid> GC.class_histogram`) checks the per-subsystem estimates in section 1 and should replace them once taken.
- Publish both numbers for both servers and the script that produced them.
