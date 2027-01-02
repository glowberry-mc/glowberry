//! World state, owned by the game thread.
//!
//! Chunks live in vanilla's layout under the world folder:
//! `level.dat`, then `dimensions/minecraft/overworld/region/r.<x>.<z>.mca`.
//! Loading and saving happen on the chunk IO thread (`io.rs`); the game
//! thread asks for chunks, installs them once they arrive and hands over
//! chunks to save. Entity regions and player files are read and written
//! there too.
//!
//! The light engine settles block edits each tick and lights new chunks
//! in small batches, before the rest of the game thread can use them.
//!
//! A new world writes `data/minecraft/world_gen_settings.dat` as vanilla
//! does, so vanilla carries on generating the same terrain beyond what
//! Glowberry has saved. Normal chunks are generated in stages (`pipeline.rs`):
//! terrain with its surface, ore veins and carvers, then structures and
//! features. Lighting and population run when the game takes the finished
//! terrain. Finished chunks are saved as full.

#[cfg(not(target_arch = "wasm32"))]
pub mod bench;
pub(crate) mod catalysts;
pub mod chunk;
mod chunks;
pub(crate) mod gateways;
mod powers;
pub(crate) mod springs;
pub(crate) mod timelines;
pub(crate) mod vibrations;
pub use powers::{BeaconTick, ConduitTick};
mod bonus_chest;
mod claims;
pub(crate) mod debug;
pub(crate) mod dimension;
mod dragon_fight;
#[cfg(any(test, feature = "embedded"))]
pub(crate) mod embedded;
pub(crate) mod forced;
pub(crate) use dragon_fight::{Aftermath, Fight, Stage, gateway_at};
pub(crate) mod entity_homes;
pub(crate) mod entity_storage;
pub mod flat;
pub(crate) mod fluid;
#[cfg(test)]
mod fluid_test;
mod generation;
mod io;
mod maps;
pub(crate) use maps::{Maps, Search as MapSearch};
mod command_storage;
pub(crate) mod locate;
mod lodestones;
#[cfg(test)]
pub(crate) mod packet_test;
pub mod palette;
#[cfg(test)]
mod parity_test;
mod pipeline;
pub(crate) mod poi;
mod population;
mod portals;
#[cfg(not(target_arch = "wasm32"))]
pub mod pregen;
mod preset;
pub(crate) mod raids;
#[cfg(test)]
mod save_test;
pub(crate) mod schedule;
pub(crate) mod scheduled;
pub(crate) mod scoreboard;
pub(crate) mod sequences;
mod steps;
mod stopwatches;
pub(crate) mod structures;
#[cfg(test)]
pub(crate) mod wait;
pub(crate) use glowberry_block_updates::sky;
pub(crate) mod border;
#[cfg(test)]
mod monument_tests;
mod spawn;
mod storage;
mod timing;
mod trader;
pub(crate) use storage::{block_entry, block_state};
mod view;

pub use dimension::Dimension;
pub use view::View;

use crate::host::Instant;
use glowberry_data::spawns::{Category, SpawnBounds, SpawnList, Spot, structure_overrides};
use std::{
    collections::{HashMap, HashSet},
    hash::{BuildHasherDefault, Hasher},
    path::Path,
    sync::{Arc, mpsc::Sender},
    time::Duration,
};
#[cfg(not(target_arch = "wasm32"))]
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::PathBuf,
};

use bytes::Bytes;
use chunk::{Chunk, ChunkPos};
use chunks::Chunks;
use entity_homes::Homes;
use entity_storage::{EntityRead, EntityWrite};
use generation::{Overworld, Terrain};
use glowberry_anvil::{
    ClockState, Difficulty, GameRules, LevelData, PlayerData, RuleDef, RuleValue, WeatherData,
    WorldClocks, WorldGenSettings, level::Spawn,
};
use glowberry_data::{
    BlockState, block,
    property::{HAS_RECORD, PLAYLIST_MODE},
};
use glowberry_data::{VERSION_NAME, WORLD_VERSION};
use glowberry_light::{Channel, ChunkLight, Height, LightWorld, LitChunk, Relighter};
use glowberry_nbt::Compound;
use glowberry_protocol::{
    encode,
    packets::{
        block::BlockPos,
        play::{GameMode, LightUpdate},
    },
};
use glowberry_structures::Bounds;
pub use io::PlayerRead;
use io::{Arrival, Io, LevelFile, Request};
use preset::Source;
use tracing::{error, info};

use crate::{
    block_entity::{
        BlockEntityData, LocalPos, StorageBlockEntity, StorageKind, TickerKind,
        command::CommandBlock,
        furnace::{FurnaceKind, Tick as FurnaceTick},
        structure::{self, StructureBlock},
        transfer::{HopperContents, hopper_facing},
    },
    config::Config,
    entity::mob::MobRegistry,
};

/// Chunk positions hash with a rotate and a multiply: the light engine
/// looks chunks up for every voxel it crosses a chunk border into. Entity
/// ids use it too, for the lookups entity tracking makes each tick, and so
/// do the cells of a path search.
#[derive(Default)]
pub struct ChunkHasher(u64);

/// A set keyed by chunk positions or entity ids, hashed cheaply.
pub type FastSet<K> = HashSet<K, BuildHasherDefault<ChunkHasher>>;

impl Hasher for ChunkHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        bytes.iter().for_each(|&b| self.write_u64(u64::from(b)));
    }

    fn write_i32(&mut self, value: i32) {
        self.write_u64(u64::from(value as u32));
    }

    fn write_u64(&mut self, value: u64) {
        self.0 = (self.0.rotate_left(5) ^ value).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

// Share each light pass across nearby arrivals. Check the budget between
// passes so the game thread never takes on the whole IO backlog at once.
const LIGHT_BATCH_SIZE: usize = 4;
const LIGHT_BUDGET: Duration = Duration::from_millis(12);

/// The loaded chunks, as the light engine sees them.
struct Loaded<'a>(&'a mut Chunks);

impl LightWorld for Loaded<'_> {
    type Chunk = Chunk;

    fn chunk(&self, x: i32, z: i32) -> Option<&Chunk> {
        self.0.get(&ChunkPos { x, z })
    }

    fn chunk_mut(&mut self, x: i32, z: i32) -> Option<&mut Chunk> {
        self.0.get_mut(&ChunkPos { x, z })
    }

    fn chunk_mut_ready(&mut self, x: i32, z: i32) -> Option<&mut Chunk> {
        self.0.get_mut_ready(&ChunkPos { x, z })
    }

    fn light_scratch(&mut self, x: i32, z: i32) -> Option<&mut ChunkLight> {
        self.0.light_scratch(&ChunkPos { x, z })
    }
}

/// One step of a block update trace, including writes hidden from players.
#[cfg(test)]
#[derive(Clone, Debug)]
pub(crate) enum Traced {
    Neighbour(BlockPos, glowberry_data::BlockId, Option<u8>),
    Orientation(BlockPos, u8),
    Ticker(BlockPos),
    Set(BlockPos, BlockState),
    // The vanilla probe observes requests, even those that never run.
    Event(scheduled::BlockEvent),
    Queued(usize),
    Eject([f64; 3], [f64; 3], glowberry_data::ItemId, i32),
    Sound(glowberry_protocol::packets::block::Sound),
    NamedNote(BlockPos, Box<str>),
    Level(glowberry_protocol::packets::block::LevelEvent),
    Explosion([f64; 3], f32),
    Scheduled(BlockPos, u16, u32, i8),
    Heard(u16, [f64; 3]),
    /// The same with whoever did it and the block it is about, though only
    /// while something listens.
    Sent(
        u16,
        [f64; 3],
        vibrations::Cause,
        Option<glowberry_data::BlockState>,
    ),
    /// A player did something that an advancement may ask for.
    Criterion(i32, Box<str>),
    /// A command block or cart gives its command.
    Command([f64; 3], Box<str>),
}

/// Changes produced by ticking world time and weather for one game tick.
#[derive(Default)]
pub struct TimeWeatherStep {
    pub raining_changed: Option<bool>,
    pub rain_level: Option<f32>,
    pub thunder_level: Option<f32>,
}

impl TimeWeatherStep {
    fn between(prev_rain: f32, prev_thunder: f32, rain: f32, thunder: f32) -> Self {
        Self {
            raining_changed: ((prev_rain > 0.2) != (rain > 0.2)).then_some(rain > 0.2),
            rain_level: (rain != prev_rain).then_some(rain),
            thunder_level: (thunder != prev_thunder).then_some(thunder),
        }
    }
}

/// Only settings named by the running environment. Immediate file writes
/// and full saves must both see the pre-test values, including in hooks.
#[derive(Default)]
pub(crate) struct TestSettings {
    timelines: Option<(Dimension, std::sync::Arc<[timelines::Timeline]>)>,
    pub clocks: Vec<(u32, ClockState)>,
    pub rules: Vec<(&'static RuleDef, RuleValue)>,
    pub difficulty: Option<Difficulty>,
    pub weather: Option<(WeatherData, f32, f32)>,
}

impl TestSettings {
    fn protect(&self, file: &mut LevelFile) {
        match file {
            LevelFile::Level(level) => {
                if let Some(difficulty) = self.difficulty {
                    level.set_difficulty(difficulty);
                }
            }
            LevelFile::GameRules(rules) => {
                for &(rule, value) in &self.rules {
                    rules.set(rule, value);
                }
            }
            LevelFile::Weather(weather) => {
                if let Some((original, _, _)) = &self.weather {
                    *weather = original.clone();
                }
            }
            LevelFile::Clocks(clocks) => {
                for &(id, state) in &self.clocks {
                    clocks.set_state(glowberry_data::world_clocks()[id as usize], state);
                }
            }
            _ => {}
        }
    }
}

fn monsters_enabled(rules: &GameRules) -> bool {
    rules.get_bool("minecraft:spawn_mobs", true) && rules.get_bool("minecraft:spawn_monsters", true)
}

/// What every dimension of a world shares: `level.dat`, rules, maps,
/// clocks and weather. One game thread works in one dimension at a
/// time, so this travels with the dimension it is in (see
/// [`World::hand_over`]) and the other dimensions go without.
struct LevelState {
    improved_carts: bool,
    level: LevelData,
    packs: crate::packs::Packs,
    /// Where packs for every world are looked for.
    #[cfg(not(target_arch = "wasm32"))]
    mods: std::borrow::Cow<'static, Path>,
    /// Names the registry entries the packs supplied when the world opened.
    #[cfg(not(target_arch = "wasm32"))]
    pack_entries: Option<[u8; 20]>,
    functions: crate::packs::FunctionFiles,
    /// Functions waiting for their game time.
    schedule: schedule::Schedule,
    seed: i64,
    spawn: Spawn,
    flat: bool,
    /// Whether the overworld is the debug world.
    debug: bool,
    /// The chunk that gets a chest of supplies when it is first made.
    bonus_chest: Option<ChunkPos>,
    /// The generators of the Nether and the End if either has another than
    /// vanilla's usual one.
    others: Option<Box<[Source; 2]>>,
    generate_structures: bool,
    #[cfg(not(target_arch = "wasm32"))]
    worldgen_threads: usize,
    game_rules: GameRules,
    // Natural monsters sample spawn_mobs only at startup, on difficulty
    // changes and when spawn_monsters changes. Shared by all dimensions.
    spawn_monsters: bool,
    fluid_sources: fluid::Sources,
    clocks: Box<[ClockState]>,
    clocks_extra: Option<Box<WorldClocks>>,
    test_settings: Option<Box<TestSettings>>,
    overworld_clock_id: usize,
    weather: WeatherData,
    board: scoreboard::Board,
    storage: command_storage::Storage,
    borders: smallvec::SmallVec<[border::Border; 3]>,
    border_time: smallvec::SmallVec<[i64; 3]>,
    trader: trader::TraderClock,
    rain_level: f32,
    thunder_level: f32,
    /// The light levels the sky has lost, fixed as each tick starts.
    sky_darken: u8,
    /// Player files read since the game thread last asked.
    players_read: Vec<PlayerRead>,
    #[cfg(unix)]
    low_disk_space: bool,
    maps: Maps,
    structures: structures::Shelf,
    sequences: glowberry_nbt::Compound,
    sequences_changed: bool,
    save_sequences: bool,
    /// Shared across dimensions. Dropping a command or trade releases its place.
    held_sequences: Vec<sequences::Entry>,
    stopwatches: stopwatches::Stopwatches,
    /// The overworld's IO thread, which also keeps `level.dat` and the
    /// player files, so a save and the read after it stay in order.
    files: Sender<Request>,
    /// Held for as long as the world is open.
    #[cfg(not(target_arch = "wasm32"))]
    _lock: Option<SessionLock>,
}

pub enum InventoryTick {
    Furnace(FurnaceTick),
    Playlist,
    /// A playing jukebox sends a beat every second.
    Beat,
    SongEnded,
    Campfire([glowberry_protocol::item::ItemStack; 4]),
    Brewing,
    CraftEnded,
    Hopper(HopperTick),
    Hive,
    Sensor,
    Sculk,
    Beacon(BeaconTick),
    Conduit(ConduitTick),
    Gateway,
    Idle,
}

pub struct HopperTick {
    pub facing: glowberry_data::property::Direction,
    pub cover: BlockState,
    pub contents: crate::block_entity::transfer::HopperContents,
}

/// Keep a sleeping jukebox in creation order without looking up its chunk.
/// World heights fit in i16, so the status fits in the space of a BlockPos.
struct InventoryTicker {
    x: i32,
    z: i32,
    y: i16,
    status: TickerStatus,
}

#[derive(PartialEq)]
enum TickerStatus {
    Active,
    Sleeping,
    Removed,
}

impl InventoryTicker {
    fn load_chunk(tickers: &mut Vec<Self>, pos: ChunkPos, chunk: &Chunk) {
        let entries = &chunk.block_entities;
        let mut ticking = entries.iter().filter(|entry| entry.data.ticks_in_order());
        let Some(first) = ticking.next() else { return };
        if ticking.next().is_none() {
            tickers.push(Self::for_entity(first.pos.world_pos(pos), &first.data));
            return;
        }
        for local in Self::load_order(pos, chunk) {
            if let Some(entry) = chunk.block_entity(local)
                && entry.data.ticks_in_order()
            {
                tickers.push(Self::for_entity(entry.pos.world_pos(pos), &entry.data));
            }
        }
    }

    /// A loaded chunk registers its block entities in the iteration order of
    /// its fastutil position map. Rebuild only the slot indices, including
    /// non-ticking block entities because they affect collisions and when the
    /// table doubles.
    fn load_order(pos: ChunkPos, chunk: &Chunk) -> impl Iterator<Item = LocalPos> + use<> {
        // Empty containers and decorative blocks can have no stored data here.
        // Check each palette first and unpack only sections with block entities.
        let mut positions = smallvec::SmallVec::<[LocalPos; 32]>::new();
        let base = (chunk.min_y() - chunk::MIN_Y) as u32 * 256;
        for (section, held) in chunk.sections.iter().enumerate() {
            let start = base + section as u32 * 4096;
            held.blocks.for_each_nonzero(
                |state| u8::from(state.block().data().block_entity_type().is_some()),
                |index, _| positions.push(LocalPos::from_index(start + index as u32)),
            );
        }

        let hash = |local: LocalPos| {
            let at = local.world_pos(pos);
            at.z.wrapping_mul(31)
                .wrapping_add(at.y)
                .wrapping_mul(31)
                .wrapping_add(at.x) as u32
        };
        // Vanilla saves in hash set bucket order. Within a bucket, placement
        // history since the last load can break ties differently from our
        // local position order, so a newly edited chunk can still differ.
        let mut buckets = 16;
        while positions.len() > buckets * 3 / 4 {
            buckets *= 2;
        }
        positions.sort_unstable_by_key(|&local| {
            let h = hash(local);
            ((h ^ (h >> 16)) as usize & (buckets - 1), local)
        });

        let insert = |slots: &mut [u32], index: u32| {
            let hash = hash(positions[index as usize]);
            let mixed = hash.wrapping_mul(0x9e37_79b9);
            let mask = slots.len() - 1;
            let mut slot = (mixed ^ (mixed >> 16)) as usize & mask;
            while slots[slot] != u32::MAX {
                slot = (slot + 1) & mask;
            }
            slots[slot] = index;
        };
        // A resize visits the old slots backwards, just like the final traversal.
        let mut slots = smallvec::SmallVec::<[u32; 32]>::from_buf([u32::MAX; 32]);
        for index in 0..positions.len() {
            insert(&mut slots, index as u32);
            if index == slots.len() * 3 / 4 {
                let mut larger = smallvec::smallvec![u32::MAX; slots.len() * 2];
                for &old in slots.iter().rev().filter(|&&i| i != u32::MAX) {
                    insert(&mut larger, old);
                }
                slots = larger;
            }
        }
        let filled = slots.into_iter().rev().filter(|&i| i != u32::MAX);
        filled.map(move |index| positions[index as usize])
    }

    fn for_entity(pos: BlockPos, data: &BlockEntityData) -> Self {
        let mut ticker = Self::new(pos);
        if matches!(data, BlockEntityData::Sensor(sensor) if sensor.flight().is_none()) {
            ticker.status = TickerStatus::Sleeping;
        }
        if let BlockEntityData::Storage(storage) = data
            && matches!(
                &*storage.items,
                crate::block_entity::StorageItems::Crafter { remaining: 0, .. }
            )
        {
            ticker.status = TickerStatus::Sleeping;
        }
        ticker
    }

    fn new(pos: BlockPos) -> Self {
        Self {
            x: pos.x,
            z: pos.z,
            y: pos.y as i16,
            status: TickerStatus::Active,
        }
    }

    fn pos(&self) -> BlockPos {
        BlockPos::new(self.x, i32::from(self.y), self.z)
    }
}

/// An inventory only needs an identity while a menu refers to it. A new
/// inventory at the same position must not inherit clicks or close events.
#[derive(Clone, Copy)]
pub struct MenuBlock {
    pub pos: BlockPos,
    generation: u64,
}

#[derive(Default)]
struct OpenInventory {
    generation: u64,
    menus: u32,
    /// Spectators have a menu but never hold a lid open or power a chest.
    viewers: u32,
}

#[derive(Default)]
pub(crate) struct OpenInventories {
    next: u64,
    blocks: HashMap<BlockPos, OpenInventory>,
}

impl OpenInventories {
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    fn entry(&mut self, pos: BlockPos) -> &mut OpenInventory {
        self.blocks.entry(pos).or_insert_with(|| {
            self.next += 1;
            OpenInventory {
                generation: self.next,
                ..Default::default()
            }
        })
    }

    pub fn open(&mut self, pos: BlockPos) -> MenuBlock {
        let entry = self.entry(pos);
        entry.menus += 1;
        MenuBlock {
            pos,
            generation: entry.generation,
        }
    }

    pub fn contains(&self, block: MenuBlock) -> bool {
        self.blocks
            .get(&block.pos)
            .is_some_and(|entry| entry.generation == block.generation)
    }

    pub fn close(&mut self, block: MenuBlock) -> Option<BlockPos> {
        let entry = self.blocks.get_mut(&block.pos)?;
        if entry.generation != block.generation {
            return None;
        }
        entry.menus -= 1;
        if entry.menus == 0 && entry.viewers == 0 {
            self.blocks.remove(&block.pos);
        }
        Some(block.pos)
    }

    pub fn viewers(&self, pos: BlockPos) -> u32 {
        self.blocks.get(&pos).map_or(0, |entry| entry.viewers)
    }

    /// Update the count one half at a time, just before notifying neighbours.
    pub fn change_viewers(&mut self, pos: BlockPos, opening: bool) -> Option<u32> {
        if opening {
            let entry = self.entry(pos);
            entry.viewers += 1;
            return Some(entry.viewers);
        }
        let entry = self.blocks.get_mut(&pos)?;
        entry.viewers = entry.viewers.checked_sub(1)?;
        let count = entry.viewers;
        if entry.menus == 0 && count == 0 {
            self.blocks.remove(&pos);
        }
        Some(count)
    }
}

/// Loaded heart clocks and the most recent comparator reading.
#[derive(Default)]
pub(crate) struct Heart {
    pub pos: BlockPos,
    pub wait: u8,
    pub missing: u8,
    pub signal: u8,
    pub pulse: u8,
}

/// The body of an entity that everybody else can stand on and walks into. It
/// is filed again after each of its moves.
pub(crate) struct SolidBody {
    pub id: i32,
    filed: i64,
    pub bounds: glowberry_data::Aabb,
}

#[derive(Clone, Copy)]
pub(crate) enum DebugUpdate {
    Wire(glowberry_protocol::packets::play::DebugWire),
    Event(glowberry_protocol::packets::play::DebugEvent),
    Block(glowberry_protocol::packets::play::BlockListener),
    Entity(glowberry_protocol::packets::play::EntityListener),
}

#[derive(Default)]
pub(crate) struct DebugEvents {
    pub subscriptions: glowberry_protocol::packets::play::DebugSubscriptions,
    pub pending: Vec<DebugUpdate>,
}

impl DebugEvents {
    pub(crate) fn block_listener(
        pos: BlockPos,
        state: BlockState,
        data: &BlockEntityData,
    ) -> Option<glowberry_protocol::packets::play::BlockListener> {
        use glowberry_protocol::packets::play::BlockListener;
        let radius = match data {
            BlockEntityData::Sensor(_) => {
                glowberry_block_updates::block::vanilla::redstone::sensor::range(state)
            }
            BlockEntityData::Catalyst(_) => catalysts::REACH,
            _ => return None,
        };
        Some(BlockListener(pos, radius))
    }

    fn listener(&mut self, update: DebugUpdate) {
        if self.subscriptions.listeners && self.pending.len() < 4096 {
            self.pending.push(update);
        }
    }

    pub fn push(&mut self, event: glowberry_protocol::packets::play::DebugEvent) {
        // A fill can cause millions of updates in one tick.
        if self.pending.len() < 4096 && self.subscriptions.accepts(event) {
            self.pending.push(DebugUpdate::Event(event));
        }
    }
}

/// A spawning pass can visit the same start from many different chunks.
/// Borrow the saved starts so the boxes cannot outlive the immutable world.
#[derive(Default)]
pub(crate) struct SpawnBoundsCache<'a> {
    starts: [Option<(&'a Compound, Bounds)>; 4],
    next: usize,
}

impl<'a> SpawnBoundsCache<'a> {
    fn contains(&mut self, start: &'a Compound, rule: &SpawnBounds, point: [i32; 3]) -> bool {
        let Some(pieces) = start.list("Children") else {
            return false;
        };
        let mut boxes = pieces
            .iter()
            .filter_map(|piece| Bounds::from_nbt(piece.as_compound()?));
        let by_piece = matches!(rule, SpawnBounds::Piece);
        let joined = if pieces.len() > 1
            && let Some(&(_, bounds)) = self
                .starts
                .iter()
                .flatten()
                .find(|(saved, _)| std::ptr::eq(*saved, start))
        {
            if by_piece {
                // A point in the enclosing box can still be in a gap.
                return bounds.contains(point) && boxes.any(|piece| piece.contains(point));
            }
            bounds
        } else {
            let mut joined = None::<Bounds>;
            for bounds in boxes {
                if by_piece && bounds.contains(point) {
                    return true;
                }
                joined = Some(joined.map_or(bounds, |previous| previous.joined(bounds)));
            }
            let Some(bounds) = joined else {
                return false;
            };
            if pieces.len() > 1 {
                self.starts[self.next] = Some((start, bounds));
                self.next = (self.next + 1) % self.starts.len();
            }
            bounds
        };
        let SpawnBounds::Full { padding } = *rule else {
            return false;
        };
        (0..3).all(|axis| {
            (joined.min[axis].saturating_sub(padding)..=joined.max[axis].saturating_add(padding))
                .contains(&point[axis])
        })
    }
}

/// One player's send pass. Borrowing the world keeps the snapshots valid
/// until the last request, even when IO runs on the game thread.
pub(crate) struct ChunkBatch<'a> {
    world: &'a mut World,
    load: bool,
    diagonals: [Option<population::Diagonal>; 16],
}

impl ChunkBatch<'_> {
    pub(crate) fn chunk(&mut self, pos: ChunkPos) -> Option<&Chunk> {
        if self.load {
            self.world.chunk_with(pos, &mut self.diagonals)
        } else {
            self.world.loaded(pos)
        }
    }
}

/// One dimension of a world: its chunks, light, pending ticks and IO.
pub struct World {
    dimension: Dimension,
    height: Height,
    sea_level: i32,
    #[cfg(not(target_arch = "wasm32"))]
    dir: PathBuf,
    chunks: Chunks,
    /// Furnaces, brewing stands, hoppers, campfires, jukeboxes and occupied hives share insertion order.
    inventory_tickers: Vec<InventoryTicker>,
    ticking_inventories: bool,
    inventories_pending: bool,
    /// Loaded spawners, which act while a player is near.
    nbt_tickers: Vec<(BlockPos, TickerKind)>,
    /// Blocks pistons are moving, in the order they set off, which is the
    /// order they advance and arrive in.
    pub(crate) moving_blocks: Vec<BlockPos>,
    /// Set from the start of a game tick until its block events have run.
    /// A piston losing power in that window drops the block it is pushing.
    pub(crate) handling_tick: bool,
    /// Open sign editors only. Removing the block revokes the edit even if
    /// another sign takes its place in the same tick.
    pub(crate) sign_editors: HashMap<BlockPos, (i32, bool)>,
    /// Command blocks whose command has yet to finish, each with the number
    /// of its run. Replacing the block takes it off, so the run can't pass
    /// its result to the block that comes after it.
    pub(crate) running_commands: Vec<(BlockPos, u32)>,
    pub(crate) open_inventories: OpenInventories,
    pub(crate) shulker_lids: Vec<(BlockPos, u8)>,
    /// Bodies that other entities stand on.
    pub(crate) solid_bodies: Vec<SolidBody>,
    /// Deactivation sounds for block changes, including plain replacements.
    pub(crate) removed_beacons: Vec<BlockPos>,
    /// Containers whose contents changed, for the comparators reading them.
    pub(crate) container_changes: Vec<BlockPos>,
    /// Strokes whose dust and item preview go out next tick.
    pub(crate) brush_previews: Vec<BlockPos>,
    /// Chance in what blocks do by themselves, such as which slot a
    /// dispenser fires.
    pub(crate) rng: crate::rng::Rng,
    /// Shared by fire, lava and primed TNT, including the delays drawn as new fires appear.
    pub(crate) block_random: glowberry_terrain::random::Legacy,
    light: Relighter,
    /// Requested but still waiting on IO, generation or lighting.
    loading: HashSet<ChunkPos>,
    /// Edges that left the world while an adjacent load was in flight.
    departing: HashMap<ChunkPos, Vec<population::DepartedFace>>,
    /// Chunks that have come back from the IO thread, ever.
    arrived: u64,
    /// Bumped on any block edit or chunk load/unload, used by stuck arrows.
    block_revision: u64,
    /// Recent collision-shape edits and chunk loads/unloads for active paths.
    path_changes: crate::entity::physics::ChangeLog,
    /// Recent surface-class edits and chunk loads/unloads for the path cache.
    surface_changes: crate::entity::physics::ChangeLog,
    io: Io,
    homes: Homes,
    mobs: Arc<MobRegistry>,
    pub block_rules: Arc<crate::block::Rules>,
    overworld: Option<Arc<Overworld>>,
    /// The staged generator, for pregeneration in a recorded order.
    staged: Option<Arc<dyn generation::Staged>>,
    /// Game time in ticks, as `level.dat` stores it. Every open dimension
    /// is ticked to the same time.
    time: i64,
    next_tick_order: i64,
    ticking: HashSet<ChunkPos>,
    tick_run: scheduled::TickRun,
    /// Block events waiting for this tick's block event phase.
    block_events: scheduled::BlockEvents,
    /// When redstone torches last went out, for burnout. Entries leave
    /// after 60 ticks, so it stays small.
    pub(crate) torch_toggles: Vec<(BlockPos, i64)>,
    /// Block changes and block events in the order they happened.
    #[cfg(test)]
    pub(crate) trace: Option<Vec<Traced>>,
    /// Surface animal-light columns seen by population at promotion, before
    /// `finish_generating` drops `GenerationData`.
    #[cfg(test)]
    population_surface_lit: HashMap<ChunkPos, [bool; 256]>,
    step_triggers: steps::Triggers,
    pub(crate) debug_events: Option<Box<DebugEvents>>,
    listeners: vibrations::Listeners,
    catalysts: catalysts::Catalysts,
    springs: springs::Springs,
    /// Whose doing the events of the moment are.
    cause: vibrations::Cause,
    /// Loaded daylight detectors, which look at the sky once a second.
    daylight_detectors: Vec<BlockPos>,
    pub(crate) hearts: Vec<Heart>,
    portals: portals::Portals,
    pub(crate) lodestones: lodestones::Lodestones,
    pub(crate) forced: forced::Forced,
    pub(crate) claims: claims::Claims,
    pub(crate) raids: raids::Raids,
    /// The End's dragon, where there is an End to have one.
    pub(crate) fight: Option<Box<Fight>>,
    /// Only non-empty entity chunks and read errors need a game-thread reply.
    entities_read: Vec<(ChunkPos, Result<Box<EntityRead>, ()>)>,
    /// `None` while the game thread is working in another dimension.
    state: Option<Box<LevelState>>,
}

impl World {
    pub(crate) fn cached_map_extension(&self, id: i32) -> Option<bool> {
        self.state().maps.cached_extension(id)
    }

    pub(crate) fn maps(&mut self) -> &mut Maps {
        &mut self.state_mut().maps
    }

    /// The structures players have saved.
    pub(crate) fn structures(&mut self) -> &mut structures::Shelf {
        &mut self.state_mut().structures
    }

    /// Opens the world folder `config.world`, creating a world of
    /// `config.level_type` if there is none there.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub fn open(config: &Config) -> Result<Self, String> {
        Self::open_with_mobs(config, MobRegistry::vanilla())
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub fn open_with_mobs(config: &Config, mobs: MobRegistry) -> Result<Self, String> {
        Self::open_with_packs(config, mobs, Path::new(crate::packs::MODS_DIR))
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn open_with_packs(config: &Config, mobs: MobRegistry, mods: &Path) -> Result<Self, String> {
        Self::open_with_content(config, mobs, mods, |files| {
            let Some(crate::content::Overlay {
                files: overlay,
                images,
            }) = files
            else {
                return Ok(());
            };
            let dir = std::env::var_os("GLOWBERRY_DATA_DIR")
                .ok_or("registry packs need the server's content loader or GLOWBERRY_DATA_DIR")?;
            let base =
                glowberry_bake::DirSource::new(Path::new(&dir)).map_err(|e| e.to_string())?;
            glowberry_bake::open_memory(images, &glowberry_bake::LayeredSource { base, overlay })
                .map_err(|e| e.to_string())
        })
    }

    /// Select packs under the world lock, before the first content lookup.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn open_with_content(
        config: &Config,
        mobs: MobRegistry,
        mods: &Path,
        open: impl FnOnce(Option<crate::content::Overlay>) -> Result<(), String>,
    ) -> Result<Self, String> {
        let mobs = Arc::new(mobs);
        let dir = &config.world;
        fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
        let lock = lock(dir)?;
        let saved = LevelData::read(dir)
            .map_err(|e| format!("reading level.dat in {}: {e}", dir.display()))?;
        if let Some(level) = &saved {
            let version = level.data_version();
            if version != Some(WORLD_VERSION) {
                return Err(format!(
                    "{} was saved with data version {version:?}, but Glowberry only reads \
                     {WORLD_VERSION} ({VERSION_NAME}). Open it in vanilla {VERSION_NAME} \
                     once to upgrade it",
                    dir.display()
                ));
            }
        }
        // Before a new world is created or any chunk is made: a pack that
        // changes world generation has to stop this here.
        let folders = crate::packs::Folders {
            mods: mods.to_owned(),
            world: dir.clone(),
        };
        let crate::packs::Opened {
            packs,
            lists: pack_lists,
            mut loaded,
            features,
        } = crate::packs::open(&folders, saved.as_ref(), config)?;
        let pack_entries = loaded.registries.id();
        let dimensions = loaded.registries.dimensions(dir)?;
        loaded.registries.open(open)?;
        let markers = dimension::pack::register(dimensions)?;
        let functions = loaded.functions;
        // The commands these can name tags in aren't there to check yet.
        let mut missing = None;
        let (tables, ()) = glowberry_data::reload::prepare(loaded.layers, loaded.below, || {
            missing = glowberry_data::registries::check_tags().err();
            // Opening another world, even unsuccessfully, must not change
            // which components the current game accepts.
            let previous = crate::game::tables::bind_mobs(Arc::downgrade(&mobs));
            let result = crate::game::tables::check();
            crate::game::tables::bind_mobs(previous);
            result
        })
        .map_err(|e| format!("can't load the data packs: {e}"))?;
        if let Some(missing) = missing {
            return Err(loaded.registries.blame(&missing));
        }
        if !tables.is_current() {
            tables.install();
            crate::entity::mob::navigation::reset_surfaces();
            crate::memory::trim();
        }
        let (mut level, made) = match saved {
            Some(mut level) => {
                level.set_game_type(config.game_mode as i32);
                level.set_difficulty(config.difficulty);
                (level, existing_generators(dir)?)
            }
            None => create(dir, config, |level| {
                features.write(level);
                if let Some(lists) = &pack_lists {
                    level.set_data_packs(&lists.enabled, &lists.disabled);
                }
            })?,
        };
        for marker in markers {
            marker.publish()?;
        }
        let Generators {
            terrain,
            sources,
            seed,
            structures: generate_structures,
        } = made;
        if let Some(lists) = pack_lists {
            level.set_data_packs(&lists.enabled, &lists.disabled);
        }
        let overworld = terrain.overworld();
        let sea_level = terrain.sea_level();
        let staged = terrain.staged();
        if let Some(staged) = &staged {
            staged.set_peaceful(level.difficulty() == Difficulty::Peaceful);
        }
        // Only a level.dat edited by hand lacks a spawn.
        let spawn = level.spawn().unwrap_or_else(|| first_spawn(&terrain));
        let mut unreadable = Vec::new();
        let game_rules = match GameRules::read(dir) {
            Ok(Some(rules)) => rules,
            Ok(None) => GameRules::new(WORLD_VERSION),
            Err(e) => {
                unreadable.push("data/minecraft/game_rules.dat");
                tracing::warn!("can't read game_rules.dat ({e}); using defaults");
                GameRules::new(WORLD_VERSION)
            }
        };
        let clocks_saved = match WorldClocks::read(dir) {
            Ok(Some(clocks)) => clocks,
            Ok(None) => WorldClocks::new(WORLD_VERSION),
            Err(e) => {
                unreadable.push("data/minecraft/world_clocks.dat");
                tracing::warn!("can't read world_clocks.dat ({e}); starting at 0");
                WorldClocks::new(WORLD_VERSION)
            }
        };
        let (clocks, clocks_extra) = Self::load_clock_states(clocks_saved);
        let overworld_clock_id = Dimension::Overworld
            .default_clock_id()
            .expect("overworld has default clock") as usize;
        let weather = match WeatherData::read(dir) {
            Ok(Some(weather)) => weather,
            Ok(None) => WeatherData::new(WORLD_VERSION),
            Err(e) => {
                unreadable.push("data/minecraft/weather.dat");
                tracing::warn!("can't read weather.dat ({e}); starting clear");
                WeatherData::new(WORLD_VERSION)
            }
        };
        let rain_level = if weather.raining { 1.0 } else { 0.0 };
        let thunder_level = if weather.thundering { 1.0 } else { 0.0 };
        let sky_darken = sky::darken(
            clocks[overworld_clock_id].total_ticks,
            rain_level,
            thunder_level,
        );
        let dimension = Dimension::Overworld;
        let (sequences, save_sequences) = sequences::load(
            glowberry_anvil::world_state::read_saved_data(&dir.join(sequences::FILE))
                .map(|saved| saved.map(|(data, _)| data)),
        );
        let last_map = maps::last_id(dir).unwrap_or_else(|error| {
            // Exhaust the id space to protect maps whose ids we could not read.
            tracing::warn!(%error, "cannot read map ids, disabling map extension");
            i32::MAX
        });
        let mut homes = Homes::new(dimension);
        homes.regions = glowberry_anvil::RegionOptions {
            compression: config.region_compression,
            sync: config.sync_chunk_writes,
        };
        let io = Io::start(
            dir.to_owned(),
            dimension,
            terrain,
            seed,
            config.worldgen_threads,
            mobs.clone(),
            homes.clone(),
            #[cfg(test)]
            config.inline_io,
        );
        for file in unreadable {
            io.send(Request::Protect(file));
        }
        let state = LevelState {
            improved_carts: crate::packs::improved_carts(&level),
            seed,
            spawn,
            flat: sources[0].is_flat(),
            debug: sources[0] == Source::Debug,
            bonus_chest: bonus_chest::planned(&level),
            others: preset::others(sources),
            generate_structures,
            worldgen_threads: config.worldgen_threads,
            spawn_monsters: monsters_enabled(&game_rules),
            fluid_sources: fluid::Sources::from_rules(&game_rules),
            game_rules,
            clocks,
            clocks_extra,
            test_settings: None,
            overworld_clock_id,
            weather,
            storage: command_storage::Storage::open(dir),
            board: scoreboard::Board::load(|path| {
                glowberry_anvil::world_state::read_saved_data(&dir.join(path))
                    .map(|data| data.map(|(n, _)| n))
            }),
            border_time: smallvec::smallvec![level.time(); Dimension::registered().len()],
            borders: border::Border::load(level.time(), config.max_world_size, |path| {
                glowberry_anvil::world_state::read_saved_data(&dir.join(path))
                    .map(|d| d.map(|(n, _)| n))
            }),
            trader: trader::TraderClock::load(
                glowberry_anvil::world_state::read_saved_data(&dir.join(trader::FILE))
                    .map(|d| d.map(|(n, _)| n)),
            ),
            sky_darken,
            rain_level,
            thunder_level,
            players_read: Vec::new(),
            #[cfg(unix)]
            low_disk_space: false,
            sequences,
            save_sequences,
            sequences_changed: false,
            held_sequences: Default::default(),
            stopwatches: stopwatches::Stopwatches::load(
                glowberry_anvil::world_state::read_saved_data(&dir.join(stopwatches::FILE))
                    .map(|saved| saved.map(|(data, _)| data)),
            ),
            maps: Maps::new(last_map, io.requests()),
            structures: structures::Shelf::new(io.requests()).with_templates(loaded.templates),
            files: io.requests(),
            _lock: Some(lock),
            level,
            packs,
            mods: if mods == Path::new(crate::packs::MODS_DIR) {
                Path::new(crate::packs::MODS_DIR).into()
            } else {
                mods.to_owned().into()
            },
            pack_entries,
            functions,
            schedule: schedule::Schedule::load(
                glowberry_anvil::world_state::read_saved_data(&dir.join(schedule::FILE))
                    .map(|saved| saved.map(|(data, _)| data)),
            ),
        };
        let mut world = Self::empty(
            dimension,
            dir.to_owned(),
            io,
            mobs,
            Arc::new(crate::block::Rules::for_world(features.wires)),
            Default::default(),
            homes,
        );
        world.read_landmarks();
        world.overworld = overworld;
        world.sea_level = sea_level;
        world.staged = staged;
        world.time = state.level.time();
        world.state = Some(Box::new(state));
        Ok(world)
    }

    #[cfg(not(target_arch = "wasm32"))]
    /// An in-memory overworld with no disk IO or worker threads, for
    /// repeatable worldgen benchmarks.
    pub(super) fn in_memory_overworld(
        overworld: Arc<Overworld>,
        seed: i64,
        structures: bool,
    ) -> Self {
        let dimension = Dimension::Overworld;
        let io = Io::noop();
        let spawn = Spawn {
            pos: [0, 64, 0],
            yaw: 0.0,
            pitch: 0.0,
        };
        let level = LevelData::new("bench", VERSION_NAME, WORLD_VERSION, spawn);
        let (clocks, clocks_extra) = Self::load_clock_states(WorldClocks::new(WORLD_VERSION));
        let overworld_clock_id = Dimension::Overworld
            .default_clock_id()
            .expect("overworld has default clock") as usize;
        let weather = WeatherData::new(WORLD_VERSION);
        let game_rules = GameRules::new(WORLD_VERSION);
        let state = LevelState {
            improved_carts: false,
            seed,
            spawn,
            flat: false,
            debug: false,
            bonus_chest: None,
            others: None,
            generate_structures: structures,
            worldgen_threads: 0,
            spawn_monsters: monsters_enabled(&game_rules),
            fluid_sources: fluid::Sources::from_rules(&game_rules),
            game_rules,
            sky_darken: sky::darken(clocks[overworld_clock_id].total_ticks, 0.0, 0.0),
            clocks,
            clocks_extra,
            test_settings: None,
            overworld_clock_id,
            weather,
            board: Default::default(),
            storage: Default::default(),
            borders: smallvec::smallvec![border::Border::default(); Dimension::registered().len()],
            border_time: smallvec::smallvec![0; Dimension::registered().len()],
            trader: Default::default(),
            rain_level: 0.0,
            thunder_level: 0.0,
            players_read: Vec::new(),
            #[cfg(unix)]
            low_disk_space: false,
            sequences: Default::default(),
            save_sequences: true,
            sequences_changed: false,
            held_sequences: Default::default(),
            stopwatches: Default::default(),
            maps: Maps::new(-1, io.requests()),
            structures: structures::Shelf::new(io.requests()),
            files: io.requests(),
            _lock: None,
            level,
            packs: Default::default(),
            mods: Path::new(crate::packs::MODS_DIR).into(),
            pack_entries: None,
            functions: Default::default(),
            schedule: Default::default(),
        };
        let mut world = Self::empty(
            dimension,
            PathBuf::new(),
            io,
            Arc::new(MobRegistry::vanilla()),
            Arc::new(crate::block::Rules::vanilla()),
            portals::Portals::default(),
            Homes::new(dimension),
        );
        world.staged = Some(overworld.clone());
        world.overworld = Some(overworld);
        world.state = Some(Box::new(state));
        world
    }

    /// Opens another dimension of this world, which starts its own IO and
    /// worldgen threads. Call it on the dimension the game thread is in.
    pub fn open_dimension(&self, dimension: Dimension) -> Self {
        let state = self.state();
        let source = match (&state.others, dimension) {
            (_, Dimension::Overworld) => unreachable!("the overworld opens with the world"),
            (None, Dimension::Nether | Dimension::End) => &Source::OWN,
            (Some(others), Dimension::Nether) => &others[0],
            (Some(others), Dimension::End) => &others[1],
            _ => dimension.source(),
        };
        let terrain = source.terrain(dimension, state.seed, state.generate_structures);
        info!(dimension = dimension.id(), "opening a dimension");
        #[cfg(any(test, feature = "embedded"))]
        if let Some(files) = self.io.files() {
            let mut world = Self::in_memory(
                files,
                dimension,
                terrain,
                state.seed,
                self.mobs.clone(),
                self.block_rules.clone(),
                self.homes.in_dimension(dimension),
            );
            world.time = self.time;
            return world;
        }
        #[cfg(target_arch = "wasm32")]
        unreachable!("Wasm dimensions always have in-memory storage");
        #[cfg(not(target_arch = "wasm32"))]
        {
            let staged = terrain.staged();
            let overworld = terrain.overworld();
            let sea_level = terrain.sea_level();
            let io = Io::start(
                self.dir.clone(),
                dimension,
                terrain,
                state.seed,
                state.worldgen_threads,
                self.mobs.clone(),
                self.homes.in_dimension(dimension),
                #[cfg(test)]
                self.io.is_inline(),
            );
            let mut world = Self::empty(
                dimension,
                self.dir.clone(),
                io,
                self.mobs.clone(),
                self.block_rules.clone(),
                Default::default(),
                self.homes.in_dimension(dimension),
            );
            world.read_landmarks();
            if dimension == Dimension::End {
                world.fight = Fight::open(&self.dir, state.seed);
            }
            world.staged = staged;
            world.overworld = overworld;
            world.sea_level = sea_level;
            world.time = self.time;
            world
        }
    }

    fn empty(
        dimension: Dimension,
        #[cfg(not(target_arch = "wasm32"))] dir: PathBuf,
        io: Io,
        mobs: Arc<MobRegistry>,
        block_rules: Arc<crate::block::Rules>,
        portals: portals::Portals,
        homes: Homes,
    ) -> Self {
        Self {
            dimension,
            height: dimension.height(),
            sea_level: 63,
            #[cfg(not(target_arch = "wasm32"))]
            dir,
            chunks: Chunks::new(io.saves()),
            inventory_tickers: Vec::new(),
            ticking_inventories: false,
            inventories_pending: false,
            nbt_tickers: Vec::new(),
            moving_blocks: Vec::new(),
            handling_tick: false,
            open_inventories: OpenInventories::default(),
            shulker_lids: Vec::new(),
            solid_bodies: Vec::new(),
            sign_editors: HashMap::new(),
            running_commands: Vec::new(),
            removed_beacons: Vec::new(),
            container_changes: Vec::new(),
            brush_previews: Vec::new(),
            rng: crate::rng::new(),
            block_random: glowberry_terrain::random::Legacy::new(
                crate::host::entropy().unwrap_or(0) as i64,
            ),
            light: Relighter::new(dimension.height()),
            loading: HashSet::new(),
            departing: HashMap::new(),
            arrived: 0,
            block_revision: 0,
            path_changes: Default::default(),
            surface_changes: Default::default(),
            io,
            homes,
            mobs,
            block_rules,
            overworld: None,
            staged: None,
            time: 0,
            next_tick_order: 0,
            ticking: HashSet::new(),
            tick_run: Default::default(),
            block_events: Default::default(),
            torch_toggles: Vec::new(),
            #[cfg(test)]
            trace: None,
            #[cfg(test)]
            population_surface_lit: HashMap::new(),
            step_triggers: steps::Triggers::default(),
            debug_events: None,
            listeners: vibrations::Listeners::default(),
            catalysts: Default::default(),
            springs: Default::default(),
            cause: vibrations::Cause::default(),
            daylight_detectors: Vec::new(),
            hearts: Vec::new(),
            portals,
            claims: Default::default(),
            raids: Default::default(),
            lodestones: Default::default(),
            forced: Default::default(),
            fight: None,
            entities_read: Vec::new(),
            state: None,
        }
    }

    /// Passes the level's shared state to the dimension the game thread
    /// works in next.
    pub fn hand_over(&mut self, to: &mut Self) {
        to.state = self.state.take();
    }

    fn state(&self) -> &LevelState {
        self.state
            .as_deref()
            .expect("the game thread is working in this dimension")
    }

    fn state_mut(&mut self) -> &mut LevelState {
        self.state
            .as_deref_mut()
            .expect("the game thread is working in this dimension")
    }

    pub fn dimension(&self) -> Dimension {
        self.dimension
    }

    pub fn piglins_zombify(&self) -> bool {
        self.dimension.environment() != Dimension::Nether
    }

    /// The lowest block y.
    pub fn min_y(&self) -> i32 {
        self.height.min_y
    }

    /// The highest block y.
    pub fn max_y(&self) -> i32 {
        self.height.max_y() - 1
    }

    pub(crate) fn weak_mobs(&self) -> std::sync::Weak<MobRegistry> {
        Arc::downgrade(&self.mobs)
    }

    pub fn mob_registry(&self) -> &MobRegistry {
        &self.mobs
    }

    pub fn spawn(&self) -> Spawn {
        self.state().spawn
    }

    pub fn spawn_dimension(&self) -> Dimension {
        self.state()
            .level
            .data
            .compound("spawn")
            .and_then(|spawn| spawn.str("dimension"))
            .and_then(Dimension::from_id)
            .unwrap_or(Dimension::Overworld)
    }

    pub fn set_spawn(&mut self, spawn: Spawn) {
        let dimension = self.dimension();
        let state = self.state_mut();
        state.spawn = spawn;
        state.level.set_spawn_in(spawn, dimension.id());
        self.save_level();
    }

    pub fn seed(&self) -> i64 {
        self.state().seed
    }

    pub(super) fn load_clock_states(
        saved: WorldClocks,
    ) -> (Box<[ClockState]>, Option<Box<WorldClocks>>) {
        let known = glowberry_data::world_clocks();
        let clocks = known.iter().map(|id| saved.state(id)).collect();
        let extra = saved.has_extra(known).then(|| Box::new(saved));
        (clocks, extra)
    }

    pub fn game_time(&self) -> i64 {
        self.time
    }

    pub(crate) fn begin_test(&mut self, mut originals: TestSettings, weather: bool) {
        let state = self.state_mut();
        if weather {
            originals.weather =
                Some((state.weather.clone(), state.rain_level, state.thunder_level));
        }
        state.test_settings = Some(Box::new(originals));
    }

    pub(crate) fn end_test(&mut self) -> Option<(Box<TestSettings>, TimeWeatherStep)> {
        let state = self.state_mut();
        let mut originals = state.test_settings.take()?;
        for &(id, clock) in &originals.clocks {
            state.clocks[id as usize] = clock;
        }
        let mut step = TimeWeatherStep::default();
        if let Some((weather, rain, thunder)) = originals.weather.take() {
            step = TimeWeatherStep::between(state.rain_level, state.thunder_level, rain, thunder);
            state.weather = weather;
            state.rain_level = rain;
            state.thunder_level = thunder;
        }
        self.settle_sky();
        Some((originals, step))
    }

    pub fn clocks(&self) -> &[ClockState] {
        &self.state().clocks
    }

    pub fn clock(&self, id: u32) -> ClockState {
        self.state().clocks[id as usize]
    }

    pub fn set_clock_ticks(&mut self, id: u32, ticks: i64) {
        let clock = &mut self.state_mut().clocks[id as usize];
        clock.total_ticks = ticks.max(0);
        clock.partial_tick = 0.0;
    }

    pub fn add_clock_ticks(&mut self, id: u32, delta: i64) -> i64 {
        let clock = &mut self.state_mut().clocks[id as usize];
        clock.total_ticks = clock.total_ticks.saturating_add(delta).max(0);
        clock.total_ticks
    }

    pub fn set_clock_paused(&mut self, id: u32, paused: bool) -> bool {
        let clock = &mut self.state_mut().clocks[id as usize];
        if clock.paused == paused {
            return false;
        }
        clock.paused = paused;
        true
    }

    pub fn set_clock_rate(&mut self, id: u32, rate: f32) -> bool {
        let clock = &mut self.state_mut().clocks[id as usize];
        if clock.rate == rate {
            return false;
        }
        clock.rate = rate;
        true
    }

    pub fn day_time(&self) -> i64 {
        let state = self.state();
        state.clocks[state.overworld_clock_id].total_ticks
    }

    #[cfg(test)]
    pub fn set_day_time(&mut self, ticks: i64) {
        let id = self.state().overworld_clock_id as u32;
        self.set_clock_ticks(id, ticks);
    }

    #[cfg(test)]
    pub(crate) fn set_cart_experiment(&mut self, enabled: bool) {
        let state = self.state_mut();
        state.improved_carts = enabled;
        let mut features = vec![glowberry_nbt::Tag::string("minecraft:vanilla")];
        if enabled {
            features.push(glowberry_nbt::Tag::string(
                "minecraft:minecart_improvements",
            ));
        }
        state.level.data.insert("enabled_features", features);
    }

    pub fn has_feature(&self, feature: &str) -> bool {
        crate::packs::has_feature(&self.state().level, feature)
    }

    pub fn cart_speed_limit(&self) -> Option<f64> {
        self.state()
            .improved_carts
            .then(|| f64::from(self.game_rules().get_int("minecraft:max_minecart_speed", 8)) / 20.)
    }

    pub fn game_rules(&self) -> &GameRules {
        &self.state().game_rules
    }

    pub(crate) fn spawn_monsters(&self) -> bool {
        self.state().spawn_monsters
    }

    pub fn set_game_rule(&mut self, rule: &RuleDef, value: RuleValue) -> bool {
        let state = self.state_mut();
        if !state.game_rules.set(rule, value) {
            return false;
        }
        if rule.name == "spawn_monsters" {
            state.spawn_monsters = monsters_enabled(&state.game_rules);
        }
        state.fluid_sources = fluid::Sources::from_rules(&state.game_rules);
        self.save_file(LevelFile::GameRules(Box::new(
            self.state().game_rules.clone(),
        )));
        true
    }

    pub fn has_weather(&self) -> bool {
        self.dimension.environment() == Dimension::Overworld
    }

    /// The target weather. The visible levels take time to reach it.
    pub fn is_raining(&self) -> bool {
        self.has_weather() && self.state().weather.raining
    }

    pub fn is_thundering(&self) -> bool {
        self.has_weather() && self.state().weather.thundering
    }

    /// Rain reaches the ground when the client starts drawing it.
    pub fn rain_falling(&self) -> bool {
        self.rain_level() >= 0.2
    }

    pub fn storm_active(&self) -> bool {
        self.rain_level() * self.thunder_level() > 0.9
    }

    /// The packs' function files, once.
    pub(crate) fn take_functions(&mut self) -> crate::packs::FunctionFiles {
        std::mem::take(&mut self.state_mut().functions)
    }

    pub fn packs(&self) -> &crate::packs::Packs {
        &self.state().packs
    }

    /// Where to look for data packs. `None` for a world held in memory.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn pack_folders(&self) -> Option<crate::packs::Folders> {
        (!self.dir.as_os_str().is_empty()).then(|| crate::packs::Folders {
            mods: self.state().mods.clone().into_owned(),
            world: self.dir.clone(),
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn saved_packs(&self) -> crate::packs::Saved {
        crate::packs::saved(&self.state().level)
    }

    /// Takes note of what a look through the folders found.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn set_packs(&mut self, packs: crate::packs::Packs) {
        self.state_mut().packs = packs;
    }

    /// Which packs are on, for the next save of `level.dat`.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn set_pack_lists(&mut self, lists: &crate::packs::Lists) {
        let level = &mut self.state_mut().level;
        level.set_data_packs(&lists.enabled, &lists.disabled);
    }

    /// Names the packs' registry entries in use, which a reload can't replace.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn pack_entries(&self) -> Option<[u8; 20]> {
        self.state().pack_entries
    }

    /// Has the furnaces look their recipes up again after a reload.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn refresh_recipes(&mut self) {
        self.chunks.refresh_recipes();
    }

    /// Ends a storm at once, without the usual fade.
    #[cfg(test)]
    pub fn clear_skies(&mut self) {
        self.set_weather(0, 0, false, false);
        let state = self.state_mut();
        (state.rain_level, state.thunder_level) = (0., 0.);
    }

    #[cfg(test)]
    pub fn set_rain_level(&mut self, level: f32) {
        self.state_mut().rain_level = level;
    }

    pub fn rain_level(&self) -> f32 {
        if self.has_weather() {
            self.state().rain_level
        } else {
            0.0
        }
    }

    pub fn thunder_level(&self) -> f32 {
        if self.has_weather() {
            self.state().thunder_level
        } else {
            0.0
        }
    }

    pub fn set_weather(
        &mut self,
        clear_time: i32,
        rain_time: i32,
        raining: bool,
        thundering: bool,
    ) {
        let weather = &mut self.state_mut().weather;
        weather.clear_weather_time = clear_time;
        weather.rain_time = rain_time;
        weather.thunder_time = rain_time;
        weather.raining = raining;
        weather.thundering = thundering;
        self.save_file(LevelFile::Weather(self.state().weather.clone()));
    }

    /// Darkens the sky for the overworld clock and the current weather.
    pub fn settle_sky(&mut self) {
        let state = self.state();
        let hour = state.clocks[state.overworld_clock_id].total_ticks;
        self.state_mut().sky_darken = if self.tracks().is_empty() {
            sky::darken(hour, state.rain_level, state.thunder_level)
        } else {
            self.live_shade()
        };
    }

    /// Advances the world clocks and overworld weather cycle by one tick.
    pub fn step_time_and_weather(&mut self) -> TimeWeatherStep {
        let state = self.state_mut();
        if state.game_rules.advance_time() {
            for clock in &mut state.clocks {
                clock.advance();
            }
        }
        let weather = &mut state.weather;
        if state.game_rules.advance_weather() {
            if weather.clear_weather_time > 0 {
                weather.clear_weather_time -= 1;
                weather.thunder_time = if weather.thundering { 0 } else { 1 };
                weather.rain_time = if weather.raining { 0 } else { 1 };
                weather.thundering = false;
                weather.raining = false;
            } else {
                if weather.thunder_time > 0 {
                    weather.thunder_time -= 1;
                    if weather.thunder_time == 0 {
                        weather.thundering = !weather.thundering;
                    }
                } else if weather.thundering {
                    weather.thunder_time = random_range(3600, 15_600);
                } else {
                    weather.thunder_time = random_range(12_000, 180_000);
                }

                if weather.rain_time > 0 {
                    weather.rain_time -= 1;
                    if weather.rain_time == 0 {
                        weather.raining = !weather.raining;
                    }
                } else if weather.raining {
                    weather.rain_time = random_range(12_000, 24_000);
                } else {
                    weather.rain_time = random_range(12_000, 180_000);
                }
            }
        }

        let prev_rain = state.rain_level;
        let prev_thunder = state.thunder_level;
        state.rain_level =
            (state.rain_level + if weather.raining { 0.01 } else { -0.01 }).clamp(0.0, 1.0);
        state.thunder_level =
            (state.thunder_level + if weather.thundering { 0.01 } else { -0.01 }).clamp(0.0, 1.0);
        let step = TimeWeatherStep::between(
            prev_rain,
            prev_thunder,
            state.rain_level,
            state.thunder_level,
        );
        // Vanilla settles the sky's light after advancing the world clocks.
        self.settle_sky();
        step
    }

    pub fn difficulty(&self) -> Difficulty {
        self.state().level.difficulty()
    }

    pub fn default_game_mode(&self) -> GameMode {
        GameMode::from_id(self.state().level.game_type()).unwrap_or(GameMode::Survival)
    }

    pub fn set_default_game_mode(&mut self, mode: GameMode) {
        self.state_mut().level.set_game_type(mode as i32);
        self.save_level();
    }

    pub fn hardcore(&self) -> bool {
        self.state().level.hardcore()
    }

    pub fn set_difficulty_locked(&mut self, locked: bool) {
        self.state_mut().level.set_difficulty_locked(locked);
        self.save_level();
    }

    pub fn difficulty_locked(&self) -> bool {
        self.state().level.difficulty_locked()
    }

    /// Sets the level's difficulty. The caller tells the other open
    /// dimensions through [`Self::difficulty_changed`].
    pub fn set_difficulty(&mut self, difficulty: Difficulty) {
        let state = self.state_mut();
        state.level.set_difficulty(difficulty);
        state.spawn_monsters = monsters_enabled(&state.game_rules);
        self.difficulty_changed(self.difficulty());
        self.save_level();
    }

    /// Tells this dimension's generator whether hostile structure mobs spawn.
    pub fn difficulty_changed(&self, difficulty: Difficulty) {
        if let Some(staged) = &self.staged {
            staged.set_peaceful(difficulty == Difficulty::Peaceful);
        }
    }

    /// Whether the client should treat this as a superflat world, which
    /// moves its horizon and void fog. It goes by the overworld, whichever
    /// dimension the player is in.
    pub fn is_flat(&self) -> bool {
        self.state().flat
    }

    pub fn is_debug(&self) -> bool {
        self.state().debug
    }

    pub fn sea_level(&self) -> i32 {
        self.sea_level
    }

    /// Advances game time, installs chunks the IO thread has finished and
    /// settles light.
    pub fn tick(&mut self) {
        self.tick_at(self.time + 1);
    }

    fn begin_tick(&mut self, time: i64) {
        self.time = time;
        self.listeners.begin_tick(time);
        // Commands can enter a parked dimension before its own tick.
        if let Some(state) = self.state.as_mut() {
            state.border_time[self.dimension as usize] = time;
        }
        self.handling_tick = true;
        self.inventories_pending = true;
    }

    /// As [`Self::tick`], at the game time another dimension has reached.
    pub fn tick_at(&mut self, time: i64) {
        self.tick_with(time, io::Io::next_loaded);
    }

    fn tick_with(&mut self, time: i64, next: impl FnMut(&io::Io) -> Option<io::Loaded>) {
        self.begin_tick(time);
        self.install_chunks(next);
    }

    /// The part of a tick a frozen world still needs: the chunks that have
    /// arrived, and light.
    pub fn stand_still(&mut self) {
        self.install_chunks(io::Io::next_loaded);
    }

    #[cfg(test)]
    pub(crate) fn deliver_cancellation(&mut self, pos: ChunkPos) {
        let mut reply = Some(io::Loaded::Cancelled(pos));
        self.install_chunks(|_| reply.take());
    }

    fn install_chunks(&mut self, mut next: impl FnMut(&io::Io) -> Option<io::Loaded>) {
        #[cfg(any(test, feature = "embedded"))]
        self.io.drive();
        let start = Instant::now();
        let budget = LIGHT_BUDGET;
        // Which chunks a test sees on a tick can't depend on how long the
        // ones before them took to light.
        #[cfg(test)]
        let budget = if self.io.is_inline() {
            Duration::MAX
        } else {
            budget
        };
        loop {
            let mut entity_chunks = smallvec::SmallVec::<[_; LIGHT_BATCH_SIZE]>::new();
            let mut count = 0;
            while let Some(loaded) = next(&self.io) {
                let pos = match loaded {
                    io::Loaded::Chunk {
                        pos,
                        mut chunk,
                        entities,
                        arrival,
                    } => {
                        if let Some(mut faces) = self.departing.remove(&pos)
                            && arrival == Arrival::Decorated
                        {
                            // One that came back answers for itself.
                            faces.retain(|face| !self.chunks.contains_key(&face.wall));
                            chunk.apply_departed_faces(pos, &faces);
                        }
                        if arrival != Arrival::Saved || !matches!(entities, Ok(None)) {
                            entity_chunks.push((pos, entities, arrival));
                        }
                        if let Some(ticks) = &mut chunk.ticks {
                            ticks.activate(self.time);
                            self.ticking.insert(pos);
                        }
                        let mut running_clock = false;
                        for entry in &mut chunk.block_entities {
                            if let Some(storage) = entry.as_storage_mut()
                                && storage.kind == StorageKind::Hopper
                            {
                                storage
                                    .last_transfer_tick
                                    .set((self.inventory_clock() as u16).wrapping_sub(1));
                                running_clock |= storage.activate_cooldown(self.inventory_clock());
                            } else if let BlockEntityData::Display(d) = &mut entry.data {
                                d.contents.activate(self.inventory_clock());
                                running_clock |= d.contents.playing();
                            } else if let BlockEntityData::Hive(hive) = &mut entry.data {
                                hive.activate(self.inventory_clock());
                                running_clock |= !hive.occupants().is_empty();
                            }
                        }
                        if running_clock {
                            chunk.save_state =
                                chunk::SaveState::BlockClocks(self.inventory_clock());
                        }
                        let [
                            has_hopper,
                            has_daylight,
                            has_portal,
                            has_lodestone,
                            has_heart,
                        ] = chunk.has_any_blocks([
                            block::HOPPER.block(),
                            block::DAYLIGHT_DETECTOR.block(),
                            block::NETHER_PORTAL.block(),
                            block::LODESTONE.block(),
                            block::CREAKING_HEART.block(),
                        ]);
                        // Older Glowberry worlds could save a hopper block
                        // placed by command without its inventory.
                        if has_hopper {
                            let mut missing = smallvec::SmallVec::<[LocalPos; 4]>::new();
                            chunk.block_positions(pos, block::HOPPER.block(), |at| {
                                let local = LocalPos::from_block(at).expect("hopper inside world");
                                if chunk.block_entity(local).is_none() {
                                    missing.push(local);
                                }
                            });
                            for local in missing {
                                let mut hopper = StorageBlockEntity::new(StorageKind::Hopper);
                                hopper
                                    .last_transfer_tick
                                    .set((self.inventory_clock() as u16).wrapping_sub(1));
                                hopper.activate_cooldown(self.inventory_clock());
                                chunk.set_block_entity(local, BlockEntityData::Storage(hopper));
                            }
                        }
                        InventoryTicker::load_chunk(&mut self.inventory_tickers, pos, &chunk);
                        self.nbt_tickers
                            .extend(chunk.block_entities.iter().filter_map(|entry| {
                                let kind = ticker_kind(&entry.data)?;
                                Some((entry.pos.world_pos(pos), kind))
                            }));
                        if has_heart {
                            chunk.block_positions(pos, block::CREAKING_HEART.block(), |pos| {
                                self.hearts.push(Heart {
                                    pos,
                                    ..Default::default()
                                });
                            });
                        }
                        if arrival != Arrival::Decorated {
                            self.step_triggers.load(&self.block_rules, pos, &chunk);
                        }
                        self.listeners.load(&self.block_rules, pos, &chunk);
                        self.catalysts.load(&self.block_rules, pos, &chunk);
                        self.springs.load(&self.block_rules, pos, &chunk);
                        if has_daylight {
                            chunk.block_positions(pos, block::DAYLIGHT_DETECTOR.block(), |at| {
                                self.daylight_detectors.push(at);
                            });
                        }
                        self.moving_blocks.extend(
                            chunk
                                .block_entities
                                .iter()
                                .filter(|entry| matches!(entry.data, BlockEntityData::Moving(_)))
                                .map(|entry| entry.pos.world_pos(pos)),
                        );
                        self.lodestones.loaded(pos, &chunk, has_lodestone);
                        if has_portal {
                            self.portals.chunk_loaded(pos, &chunk);
                        } else {
                            self.portals.chunk_loaded_without_portals(pos);
                        }
                        if glowberry_data::swaps() != 0 {
                            // It may have been read before the last reload.
                            chunk.refresh_recipes();
                        }
                        self.chunks.insert(pos, chunk);
                        pos
                    }
                    io::Loaded::Failed(pos) => {
                        self.departing.remove(&pos);
                        let empty = Chunk::empty_in(self.height);
                        // Shown empty, so no portal in it can be a way out.
                        self.portals.chunk_loaded(pos, &empty);
                        self.step_triggers.load(&self.block_rules, pos, &empty);
                        self.chunks.insert_failed(pos, Box::new(empty));
                        pos
                    }
                    io::Loaded::Cancelled(pos) => {
                        // A newer view may already have asked for this same in-flight load.
                        self.forced.retry_areas = true;
                        self.departing.remove(&pos);
                        self.loading.remove(&pos);
                        continue;
                    }
                    io::Loaded::Lodestone(pos, found) => {
                        self.lodestones.checked(pos, found);
                        continue;
                    }
                    io::Loaded::Map(id, header) => {
                        self.maps().loaded(id, header);
                        continue;
                    }
                    #[cfg(unix)]
                    io::Loaded::LowDiskSpace => {
                        self.state_mut().low_disk_space = true;
                        continue;
                    }
                    io::Loaded::Player(read) => {
                        if let Some(state) = &mut self.state {
                            state.players_read.push(read);
                        }
                        continue;
                    }
                };
                self.loading.remove(&pos);
                self.arrived += 1;
                self.block_revision = self.block_revision.wrapping_add(1);
                let change = crate::entity::physics::TerrainChange::Chunk(pos);
                self.path_changes.push(change, self.time);
                self.surface_changes.push(change, self.time);
                self.light.chunk_loaded(pos.x, pos.z);
                count += 1;
                if count == LIGHT_BATCH_SIZE {
                    break;
                }
            }
            if self.departing.is_empty() && self.departing.capacity() != 0 {
                self.departing = HashMap::new();
            }
            for &(pos, _, arrival) in &entity_chunks {
                if arrival == Arrival::Decorated {
                    self.finish_generated_shapes(pos);
                    // Shape updates also write directly into this chunk.
                    self.step_triggers
                        .load(&self.block_rules, pos, &self.chunks[&pos]);
                }
            }
            // The first pass also settles any edits from the previous tick.
            timing::LIGHT.measure(|| self.light.drain(&mut Loaded(&mut self.chunks)));
            for (pos, mut entities, arrival) in entity_chunks {
                if arrival != Arrival::Saved {
                    if let Ok(read) = &mut entities {
                        let chunk = self.chunks.get_mut(&pos).unwrap();
                        let spawned = storage::has_spawned(chunk);
                        let (mut entries, counts) = storage::proto_entities(chunk, &self.mobs);
                        if !spawned && self.overworld.is_some() {
                            #[cfg(test)]
                            {
                                let cols = population::surface_animal_light(&self.chunks[&pos]);
                                self.population_surface_lit.insert(pos, cols);
                            }
                            entries.extend(self.generated_mobs(pos));
                        }
                        if !entries.is_empty() {
                            let counted = counts.iter().any(|&count| count != 0);
                            if let Some(read) = read {
                                read.entries.extend(entries);
                                if counted {
                                    let total =
                                        read.raw_counts.get_or_insert_with(Default::default);
                                    for (total, count) in total.iter_mut().zip(counts) {
                                        *total += count;
                                    }
                                }
                            } else {
                                *read = Some(Box::new(EntityRead {
                                    entries,
                                    extra: None,
                                    raw_counts: counted.then(|| Box::new(counts)),
                                }));
                            }
                        }
                    }
                    self.finish_generated_chunk(pos);
                }
                if let Some(entities) = entities.transpose() {
                    self.entities_read.push((pos, entities));
                }
            }
            if count < LIGHT_BATCH_SIZE || start.elapsed() >= budget {
                break;
            }
        }
    }

    #[cfg(test)]
    pub(super) fn population_surface_lit(&self, pos: ChunkPos) -> Option<&[bool; 256]> {
        self.population_surface_lit.get(&pos)
    }

    fn finish_generated_chunk(&mut self, pos: ChunkPos) {
        storage::finish_generating(self.chunks.get_mut(&pos).unwrap());
        if self.dimension == Dimension::Overworld && self.state().bonus_chest == Some(pos) {
            self.place_bonus_chest(pos);
        }
    }

    fn generated_mobs(&self, pos: ChunkPos) -> Vec<crate::entity::saved::StoredEntity> {
        population::populate(
            self.state().seed,
            pos,
            &self.chunks[&pos],
            &self.mobs,
            |at| self.biome(at),
        )
    }

    /// Environment checks in another dimension can reach ungenerated terrain.
    /// Sample a single quart cell there without requesting a chunk.
    pub(crate) fn environment_biome(&self, pos: [i32; 3]) -> u16 {
        let [x, _, z] = pos;
        if self.overworld.is_none()
            && let Some(terrain) = &self.staged
            && !self.chunks.contains_key(&ChunkPos {
                x: x >> 4,
                z: z >> 4,
            })
        {
            let seed = glowberry_terrain::zoom_seed(self.seed());
            let [x, y, z] = glowberry_terrain::zoom(seed, x, pos[1], z);
            let y = y.clamp(self.min_y() >> 2, self.max_y() >> 2);
            return terrain.sampler()([x, y, z]);
        }
        self.biome(pos)
    }

    /// The biome of a block: its chunk's own entry where the chunk is
    /// loaded, otherwise the generator's choice for it.
    pub fn biome(&self, [x, y, z]: [i32; 3]) -> u16 {
        if let Some(chunk) = self.chunks.get(&ChunkPos {
            x: x >> 4,
            z: z >> 4,
        }) {
            return chunk.biome((x & 15) as usize, y, (z & 15) as usize);
        }
        let Some(generator) = self
            .overworld
            .as_ref()
            .map(|overworld| &overworld.generator)
        else {
            return 0;
        };
        let [x, y, z] = generator.biome_cell(x, y, z);
        let y = y.clamp(self.min_y() >> 2, self.max_y() >> 2);
        generator.biome_at_quart(x, y, z)
    }

    pub fn inside_structure(&self, pos: BlockPos, id: &str) -> bool {
        let Some(roots) = self
            .loaded(ChunkPos::of_block(pos))
            .and_then(storage::structure_references)
            .and_then(|refs| refs.long_array(id))
        else {
            return false;
        };
        roots.iter().any(|&key| {
            let root = ChunkPos {
                x: key as i32,
                z: (key >> 32) as i32,
            };
            self.loaded(root)
                .and_then(|chunk| storage::structure_start(chunk, id))
                .and_then(|start| start.list("Children"))
                .is_some_and(|pieces| {
                    pieces
                        .iter()
                        .filter_map(|piece| {
                            glowberry_structures::Bounds::from_nbt(piece.as_compound()?)
                        })
                        .any(|bounds| bounds.contains([pos.x, pos.y, pos.z]))
                })
        })
    }

    #[cfg(test)]
    fn spawn_override(&self, pos: BlockPos, category: Category) -> Option<&'static SpawnList> {
        self.spawn_override_cached(pos, category, &mut SpawnBoundsCache::default())
    }

    pub(crate) fn spawn_override_cached<'a>(
        &'a self,
        pos: BlockPos,
        category: Category,
        cache: &mut SpawnBoundsCache<'a>,
    ) -> Option<&'static SpawnList> {
        let chunk = self.loaded(ChunkPos::of_block(pos))?;
        let references = storage::structure_references(chunk)?;
        let point = [pos.x, pos.y, pos.z];
        for entry in structure_overrides(category) {
            let Some(roots) = references.long_array(entry.id) else {
                continue;
            };
            for &root in roots {
                let root = ChunkPos {
                    x: root as i32,
                    z: (root >> 32) as i32,
                };
                let Some(start) = self
                    .loaded(root)
                    .and_then(|chunk| storage::structure_start(chunk, entry.id))
                else {
                    continue;
                };
                if cache.contains(start, &entry.bounds, point) {
                    return Some(&entry.list);
                }
            }
        }
        None
    }

    /// Asks for a player's file on the IO thread. It arrives through
    /// `players_read` once a tick has passed.
    pub fn load_player(&self, conn: u64, uuid: u128) {
        self.send_file_request(Request::LoadPlayer { conn, uuid });
    }

    /// The level's files and player files go through the overworld's IO
    /// thread.
    fn send_file_request(&self, request: Request) {
        if self.state().files.send(request).is_err() {
            error!("the overworld's IO thread has stopped; a request was lost");
        }
    }

    /// Queues one of the level's files to be written as it stands now. The
    /// IO thread writes them in the order they are queued, so a later
    /// change is never written over by an earlier one.
    fn save_file(&self, mut file: LevelFile) {
        if let Some(test) = &self.state().test_settings {
            test.protect(&mut file);
        }
        self.send_file_request(Request::File(file));
    }

    #[cfg(unix)]
    pub fn take_disk_warning(&mut self) -> bool {
        std::mem::take(&mut self.state_mut().low_disk_space)
    }

    /// Player files read since the last call.
    pub fn players_read(&mut self) -> Vec<PlayerRead> {
        std::mem::take(&mut self.state_mut().players_read)
    }

    pub fn deferred_players(&self) -> impl Iterator<Item = &PlayerData> {
        self.state()
            .players_read
            .iter()
            .filter_map(|read| read.data.as_ref().ok()?.as_ref())
    }

    /// Retry the join next tick without reading the file again.
    pub fn defer_join(&mut self, read: PlayerRead) {
        self.state_mut().players_read.push(read);
    }

    /// Queues a player's file to be written on the IO thread.
    pub(crate) fn save_player(
        &self,
        uuid: u128,
        data: entity_storage::PlayerWrite,
        statistics: crate::player_data::Statistics,
        advancements: Box<crate::advancements::Saved>,
    ) {
        self.send_file_request(Request::SavePlayer {
            uuid,
            statistics,
            advancements,
            data: Box::new(data),
        });
    }

    #[cfg(test)]
    pub fn settle_test_light(&mut self) {
        self.light.drain(&mut Loaded(&mut self.chunks));
        self.light_updates(|_| false);
    }

    #[cfg(test)]
    pub fn set_test_inhabited(&mut self, pos: ChunkPos, time: i64) {
        self.chunks.get_mut(&pos).unwrap().inhabited_time = time;
    }

    #[cfg(test)]
    pub fn fill_test_biome(&mut self, pos: ChunkPos, biome: u16) {
        self.chunks.get_mut(&pos).unwrap().fill_biome(biome);
    }

    #[cfg(test)]
    pub fn add_test_chunk(&mut self, pos: ChunkPos, biome: u16) {
        let mut chunk = Chunk::empty_in(self.height);
        chunk.fill_biome(biome);
        self.step_triggers.load(&self.block_rules, pos, &chunk);
        self.chunks.insert(pos, Box::new(chunk));
        self.light.chunk_loaded(pos.x, pos.z);
    }

    /// A chunk that is already loaded, without asking for it to load.
    pub fn loaded(&self, pos: ChunkPos) -> Option<&Chunk> {
        self.chunks.get(&pos)
    }

    pub fn entity_reads(&mut self) -> Vec<(ChunkPos, Result<Box<EntityRead>, ()>)> {
        std::mem::take(&mut self.entities_read)
    }

    /// Hands the IO thread a pass of entity writes. `live` has the UUID of
    /// everything that is still about, in any dimension: the IO thread keeps
    /// the last stored copy of those, whatever the writes leave out.
    pub fn save_entities(&self, writes: Vec<(ChunkPos, EntityWrite)>, live: Vec<u128>) -> u64 {
        let pass = self.homes.sent();
        self.io.send(Request::BeginEntities(live, pass));
        for (pos, write) in writes {
            self.io.send(Request::SaveEntities(pos, Box::new(write)));
        }
        let files = (self.dimension() != Dimension::Overworld).then(|| self.state().files.clone());
        self.io.send(Request::EndEntities(files));
        pass
    }

    /// Tells the IO thread it has every write of full save `save`.
    pub fn entities_saved(&self, save: u64) {
        self.io.send(Request::EntitiesSaved(save));
    }

    /// What the IO threads of every dimension know about stored entities.
    pub fn homes(&self) -> &Homes {
        &self.homes
    }

    pub fn probe_entities(&self, pos: ChunkPos) -> std::sync::mpsc::Receiver<bool> {
        let (reply, result) = std::sync::mpsc::channel();
        self.io.send(Request::ProbeEntities(pos, reply));
        result
    }

    #[cfg(test)]
    pub fn crash_io(&self) {
        self.io.send(Request::Crash);
    }

    /// Holds the IO thread up until the returned sender is dropped.
    #[cfg(test)]
    pub fn pause_io(&self) -> std::sync::mpsc::Sender<()> {
        self.io.pause()
    }

    pub fn is_loading(&self, pos: ChunkPos) -> bool {
        self.loading.contains(&pos)
    }

    pub fn has_entity_chunk(&self, pos: ChunkPos) -> bool {
        self.chunks.contains_key(&pos) && !self.chunks.is_failed(&pos)
    }

    /// Whether the chunk at `pos` is an empty stand-in for a stored one that
    /// can't be read. Nothing put there is ever saved.
    pub fn failed_to_load(&self, pos: ChunkPos) -> bool {
        self.chunks.is_failed(&pos)
    }

    pub fn block_revision(&self) -> u64 {
        self.block_revision
    }

    pub fn path_revision(&self) -> u64 {
        self.path_changes.watch();
        self.path_changes.revision()
    }

    pub fn path_changes_since(&self, since: u64) -> crate::entity::physics::TerrainChanges<'_> {
        self.path_changes.since(since)
    }

    pub fn surface_revision(&self) -> u64 {
        self.surface_changes.watch();
        self.surface_changes.revision()
    }

    pub fn surface_changes_since(&self, since: u64) -> crate::entity::physics::TerrainChanges<'_> {
        self.surface_changes.since(since)
    }

    #[cfg(test)]
    pub fn path_log_allocated(&self) -> bool {
        self.path_changes.is_allocated()
    }

    #[cfg(test)]
    pub fn surface_log_allocated(&self) -> bool {
        self.surface_changes.is_allocated()
    }

    pub fn sees_sky(&self, pos: BlockPos) -> bool {
        self.sky_light(pos) == 15
    }

    /// The sky light at `pos`, before the hour and the weather dim it.
    pub fn sky_light(&self, pos: BlockPos) -> u8 {
        self.chunks
            .get(&ChunkPos::of_block(pos))
            .map_or(0, |chunk| {
                chunk.light.level(
                    glowberry_light::Channel::Sky,
                    (pos.x & 15) as usize,
                    pos.y,
                    (pos.z & 15) as usize,
                )
            })
    }

    /// The sun stays still in dimensions whose time is fixed.
    pub fn sun_angle(&self) -> f32 {
        if self.dimension.has_fixed_time() {
            0.0
        } else {
            sky::sun_angle(self.day_time())
        }
    }

    /// How many light levels the sky has lost to the hour and the weather.
    pub fn sky_darken(&self) -> u8 {
        if self.dimension.has_fixed_time() {
            0
        } else {
            self.state().sky_darken
        }
    }

    /// A detector newly set down joins the ones that look at the sky.
    pub fn watch_daylight_detector(&mut self, pos: BlockPos) {
        if !self.daylight_detectors.contains(&pos) {
            self.daylight_detectors.push(pos);
        }
    }

    /// Hands over the loaded daylight detectors for their look at the sky.
    /// The caller gives back the ones still there with
    /// [`Self::keep_daylight_detectors`].
    pub fn take_daylight_detectors(&mut self) -> Vec<BlockPos> {
        std::mem::take(&mut self.daylight_detectors)
    }

    pub fn keep_daylight_detectors(&mut self, mut detectors: Vec<BlockPos>) {
        // Any set down meanwhile follow the ones that were there.
        detectors.append(&mut self.daylight_detectors);
        self.daylight_detectors = detectors;
    }

    /// The precipitation at the surface, based on the biome above the block
    /// and its temperature at the block being rained or snowed on.
    pub fn precipitation_at_surface(&self, pos: BlockPos) -> Option<crate::block::Precipitation> {
        self.precipitation_in(pos, self.biome([pos.x, pos.y + 1, pos.z]))
    }

    pub fn precipitation_at(&self, pos: BlockPos) -> Option<crate::block::Precipitation> {
        self.precipitation_in(pos, self.biome([pos.x, pos.y, pos.z]))
    }

    /// Whether a biome is cold enough for snow at a height.
    pub(crate) fn is_cold(&self, biome: u16, at: [i32; 3]) -> bool {
        match &self.overworld {
            Some(overworld) => overworld.generator.is_cold(biome, at),
            None => is_cold(biome, at, self.sea_level),
        }
    }

    fn precipitation_in(&self, pos: BlockPos, biome: u16) -> Option<crate::block::Precipitation> {
        use crate::block::Precipitation;
        let at = [pos.x, pos.y, pos.z];
        let climate = glowberry_data::BiomeClimate::get(biome)?;
        if !climate.precipitation {
            return None;
        }
        Some(if self.is_cold(biome, at) {
            Precipitation::Snow
        } else {
            Precipitation::Rain
        })
    }

    pub fn rains_at(&self, pos: BlockPos) -> bool {
        if !self.rain_falling() {
            return false;
        }
        let Some(chunk) = self.chunks.get(&ChunkPos::of_block(pos)) else {
            return false;
        };
        let (x, z) = ((pos.x & 15) as usize, (pos.z & 15) as usize);
        pos.y >= chunk.height(2, x, z)
            && chunk
                .light
                .level(glowberry_light::Channel::Sky, x, pos.y, z)
                == 15
            && self.precipitation_in(pos, chunk.biome(x, pos.y, z))
                == Some(crate::block::Precipitation::Rain)
    }

    /// The block at a world position. Outside the world, or in a chunk that
    /// isn't loaded, that is void air.
    pub fn block(&self, pos: BlockPos) -> BlockState {
        if !(self.height.min_y..self.height.max_y()).contains(&pos.y) {
            return block::VOID_AIR;
        }
        let Some(chunk) = self.chunks.get(&ChunkPos::of_block(pos)) else {
            return block::VOID_AIR;
        };
        chunk.block((pos.x & 15) as usize, pos.y, (pos.z & 15) as usize)
    }

    pub fn brightness(&self, pos: BlockPos) -> u8 {
        self.local_brightness(pos, 0)
    }

    pub fn block_light(&self, pos: BlockPos) -> u8 {
        self.chunks
            .get(&ChunkPos::of_block(pos))
            .map_or(0, |chunk| {
                chunk.light().level(
                    Channel::Block,
                    (pos.x & 15) as usize,
                    pos.y,
                    (pos.z & 15) as usize,
                )
            })
    }

    /// Regional difficulty's equipment and loot-pickup factor.
    pub(crate) fn spawn_equipment_factor(&self, pos: ChunkPos) -> f32 {
        ((self.regional_difficulty(pos) - 2.0) * 0.5).clamp(0.0, 1.0)
    }

    /// How much of the moon is lit.
    fn moon(&self) -> f32 {
        let phase = self.day_time().div_euclid(24_000).rem_euclid(8) as usize;
        [1.0, 0.75, 0.5, 0.25, 0.0, 0.25, 0.5, 0.75][phase]
    }

    /// Looks over the spot an animal turns up at, for the look it takes on.
    pub(crate) fn with_spot(&self, pos: [i32; 3], look: impl FnOnce(&Spot<'_>)) {
        let [x, y, z] = pos;
        look(&Spot {
            biome: self.biome(pos),
            moon: self.moon(),
            inside: &|id| self.inside_structure(BlockPos { x, y, z }, id),
        });
    }

    pub(crate) fn regional_difficulty(&self, pos: ChunkPos) -> f32 {
        let difficulty = self.difficulty();
        let days = self.day_time();
        let age_bonus = ((days as f32 - 72_000.0) / 1_440_000.0).clamp(0.0, 1.0) * 0.25;
        let moon = self.moon();
        let inhabited = self.loaded(pos).map_or(0, |chunk| chunk.inhabited_time);
        let local = (inhabited as f32 / 3_600_000.0).clamp(0.0, 1.0);
        let local = match difficulty {
            glowberry_anvil::Difficulty::Hard => local,
            _ => 0.75 * local,
        } + (moon * 0.25).min(age_bonus);
        let local = if difficulty == glowberry_anvil::Difficulty::Easy {
            local * 0.5
        } else {
            local
        };
        f32::from(difficulty as u8) * (0.75 + age_bonus + local)
    }

    pub fn local_brightness(&self, pos: BlockPos, sky_darken: u8) -> u8 {
        self.chunks.get(&ChunkPos::of_block(pos)).map_or(
            15_u8.saturating_sub(sky_darken),
            |chunk| {
                let x = (pos.x & 15) as usize;
                let z = (pos.z & 15) as usize;
                let light = chunk.light();
                light
                    .level(Channel::Sky, x, pos.y, z)
                    .saturating_sub(sky_darken)
                    .max(light.level(Channel::Block, x, pos.y, z))
            },
        )
    }

    /// Raw fixture edits discard any drops.
    #[cfg(test)]
    pub fn set_block(&mut self, pos: BlockPos, state: BlockState) -> Option<BlockState> {
        self.set_block_with_drops(pos, state, false, |_| {})
    }

    /// Changes the biome of every block of the chunk `at` between two corners
    /// that has one `takes` accepts. Returns how many changed. A section where
    /// none do isn't touched.
    pub(crate) fn fill_biomes(
        &mut self,
        at: ChunkPos,
        min: BlockPos,
        max: BlockPos,
        biome: u16,
        takes: impl Fn(u16) -> bool,
    ) -> usize {
        let bottom = self.min_y();
        let within = |low: i32, high: i32, start: i32| {
            (low - start).clamp(0, 16) as usize..(high + 1 - start).clamp(0, 16) as usize
        };
        let mut count = 0;
        for section in 0..self.loaded(at).map_or(0, |chunk| chunk.sections.len()) {
            let cells = || {
                let zs = within(min.z, max.z, at.z * 16);
                let xs = within(min.x, max.x, at.x * 16);
                within(min.y, max.y, bottom + section as i32 * 16).flat_map(move |y| {
                    let xs = xs.clone();
                    zs.clone()
                        .flat_map(move |z| xs.clone().map(move |x| palette::section_index(x, y, z)))
                })
            };
            let changes = |old: u16| old != biome && takes(old);
            let biomes = &self.chunks.get(&at).expect("a loaded chunk").sections[section].biomes;
            let changed = cells().filter(|&cell| changes(biomes.get(cell))).count();
            if changed == 0 {
                continue;
            }
            count += changed;
            let mut entries = std::array::from_fn(|cell| biomes.get(cell));
            for cell in cells() {
                if changes(entries[cell]) {
                    entries[cell] = biome;
                }
            }
            let chunk = self.chunks.get_mut(&at).expect("a loaded chunk");
            storage::replace_biomes(chunk, section, palette::Biomes::from_entries(&entries));
        }
        count
    }

    /// Sets a block and queues its light, which settles on the next tick.
    /// Returns the block that was there, or `None` if the chunk isn't loaded
    /// or the position is outside the world.
    ///
    /// Every block change in the world goes through here. A block entity
    /// survives property and copper finish changes. Anything else
    /// removes it, contents and all. Callers that should drop the contents,
    /// as a player breaking a chest does, take the block entity first.
    pub(crate) fn set_block_with_drops(
        &mut self,
        pos: BlockPos,
        state: BlockState,
        quiet: bool,
        mut drop_item: impl FnMut(glowberry_protocol::item::ItemStack),
    ) -> Option<BlockState> {
        if !(self.height.min_y..self.height.max_y()).contains(&pos.y) {
            return None;
        }
        let at = ChunkPos::of_block(pos);
        let (x, z) = ((pos.x & 15) as usize, (pos.z & 15) as usize);
        // Writing the same state changes nothing: avoid dirtying the chunk or
        // forcing an early copy during a save.
        let current = self.chunks.get(&at)?.block(x, pos.y, z);
        if current == state {
            return Some(current);
        }
        let chunk = self.chunks.get_mut(&at)?;
        let old = chunk.set_block(x, pos.y, z, state);
        if old == block::BEACON {
            self.removed_beacons.push(pos);
        }
        #[cfg(test)]
        if old != state
            && let Some(trace) = &mut self.trace
        {
            trace.push(Traced::Set(pos, state));
        }
        if old != state {
            // Most changes, a wire's level say, leave the light as it was.
            if !glowberry_light::lights_alike(old, state) {
                self.light.block_changed(pos.x, pos.y, pos.z);
            }
            if self.springs.changed(&self.block_rules, pos, old, state) {
                springs::hold(chunk, pos, self.time);
            }
            self.block_revision = self.block_revision.wrapping_add(1);
            // Vanilla only notifies navigating mobs when the collision shape changes.
            if self.path_changes.is_watching() && old.data().collision != state.data().collision {
                self.path_changes
                    .push(crate::entity::physics::TerrainChange::Block(pos), self.time);
            }
            if self.surface_changes.is_watching()
                && crate::entity::mob::navigation::surface_changed(old, state)
            {
                self.surface_changes
                    .push(crate::entity::physics::TerrainChange::Block(pos), self.time);
            }
        }
        if old.block() != state.block() {
            self.step_triggers
                .changed(&self.block_rules, at, old, state);
            self.listeners.changed(&self.block_rules, pos, old, state);
            self.catalysts
                .changed(&self.block_rules, pos, old.block(), state.block());
            if state.block() == block::CREAKING_HEART.block() {
                self.hearts.push(Heart {
                    pos,
                    ..Default::default()
                });
            } else if old.block() == block::CREAKING_HEART.block() {
                self.hearts.retain(|h| h.pos != pos);
            }
            let keeps_data = |tag: glowberry_data::TagKey| {
                tag.contains(old.block().0) && tag.contains(state.block().0)
            };
            let finish_change = old.block().data().block_entity_type().is_some()
                && (keeps_data(glowberry_data::tags::block::COPPER_CHESTS)
                    || keeps_data(glowberry_data::tags::block::COPPER_GOLEM_STATUES));
            if !finish_change && let Some(local) = crate::block_entity::LocalPos::from_block(pos) {
                let removed = chunk.remove_block_entity(local);
                if let Some(kind) = state.block().data().block_entity_type() {
                    match kind.name() {
                        "minecraft:sculk_sensor"
                        | "minecraft:calibrated_sculk_sensor"
                        | "minecraft:sculk_shrieker" => chunk.set_block_entity(
                            local,
                            BlockEntityData::Sensor(vibrations::Sensor::new(state)),
                        ),
                        catalysts::ID => chunk
                            .set_block_entity(local, BlockEntityData::Catalyst(Default::default())),
                        springs::ID => chunk
                            .set_block_entity(local, BlockEntityData::Spring(Default::default())),
                        "minecraft:decorated_pot"
                        | "minecraft:shelf"
                        | "minecraft:chiseled_bookshelf"
                        | "minecraft:jukebox"
                        | "minecraft:sign"
                        | "minecraft:hanging_sign" => {
                            let data = glowberry_nbt::Compound::new().with("id", kind.name());
                            chunk
                                .set_block_entity(local, BlockEntityData::from_nbt(Box::new(data)));
                        }
                        "minecraft:command_block" => chunk.set_block_entity(
                            local,
                            BlockEntityData::Command(Box::new(CommandBlock::new(state.block()))),
                        ),
                        structure::STRUCTURE => {
                            let mode = structure::mode(state);
                            chunk.set_block_entity(
                                local,
                                BlockEntityData::Structure(Box::new(StructureBlock::new(mode))),
                            );
                        }
                        structure::INSTANCE => chunk
                            .set_block_entity(local, BlockEntityData::Instance(Default::default())),
                        structure::TEST => chunk.set_block_entity(
                            local,
                            BlockEntityData::Test(Box::new(structure::TestBlock::new(state))),
                        ),
                        structure::JIGSAW => chunk.set_block_entity(
                            local,
                            BlockEntityData::Jigsaw(Box::new(structure::Jigsaw::new())),
                        ),
                        "minecraft:brushable_block"
                        | "minecraft:beacon"
                        | "minecraft:conduit"
                        | gateways::ID => {
                            let data = glowberry_nbt::Compound::new()
                                .with("id", kind.name())
                                .with("x", pos.x)
                                .with("y", pos.y)
                                .with("z", pos.z);
                            chunk
                                .set_block_entity(local, BlockEntityData::from_nbt(Box::new(data)));
                        }
                        "minecraft:trial_spawner" | "minecraft:vault" => {
                            let data = glowberry_nbt::Compound::new().with("id", kind.name());
                            chunk.set_block_entity(
                                local,
                                BlockEntityData::Unmodelled(Box::new(data)),
                            );
                            let ticker = if kind.name() == "minecraft:vault" {
                                TickerKind::Vault
                            } else {
                                TickerKind::TrialSpawner
                            };
                            let entry = (pos, ticker);
                            if !self.nbt_tickers.contains(&entry) {
                                self.nbt_tickers.push(entry);
                            }
                        }
                        "minecraft:lectern" => {
                            chunk.set_block_entity(local, BlockEntityData::Lectern(Box::default()))
                        }
                        _ => {}
                    }
                }
                if let Some(queue) = &mut self.debug_events
                    && queue.subscriptions.listeners
                    && let Some(entry) = chunk.block_entity(local)
                    && let Some(listener) = DebugEvents::block_listener(pos, state, &entry.data)
                {
                    queue.listener(DebugUpdate::Block(listener));
                }
                if !self.open_inventories.is_empty() {
                    self.open_inventories.blocks.remove(&pos);
                }
                self.shulker_lids.retain(|(at, _)| *at != pos);
                if !self.sign_editors.is_empty() {
                    self.sign_editors.remove(&pos);
                }
                self.running_commands.retain(|(at, _)| *at != pos);
                if state == block::END_PORTAL {
                    chunk.set_block_entity(local, BlockEntityData::EndPortal);
                }
                if removed
                    .as_ref()
                    .is_some_and(BlockEntityData::ticks_in_order)
                    || (old.block().data().block_entity_type().is_some()
                        && (old.block() == block::HOPPER.block()
                            || old.block() == block::JUKEBOX.block()
                            || old == block::BEACON
                            || old.block() == block::CONDUIT.block()
                            || glowberry_data::tags::block::CAMPFIRES.contains(old.block().0)
                            || glowberry_data::tags::block::BEEHIVES.contains(old.block().0)
                            || FurnaceKind::from_id(old.block().name()).is_some()))
                {
                    self.remove_inventory_ticker(pos);
                }
                if state
                    .get(glowberry_data::property::SCULK_SENSOR_PHASE)
                    .is_some()
                    || state.block() == block::SCULK_SHRIEKER.block()
                {
                    let mut ticker = InventoryTicker::new(pos);
                    ticker.status = TickerStatus::Sleeping;
                    self.inventory_tickers.push(ticker);
                } else if state == block::BEACON
                    || state.block() == block::CONDUIT.block()
                    || state == block::END_GATEWAY
                    || (state.block() == block::JUKEBOX.block()
                        && state.get(HAS_RECORD) == Some(true))
                {
                    self.inventory_tickers.push(InventoryTicker::new(pos));
                }
                // Player breaks and explosions take their contents before
                // this point. A plain replacement still returns the food.
                if let Some(BlockEntityData::Display(d)) = removed {
                    for stack in d.into_items(pos, self) {
                        drop_item(stack);
                    }
                } else if let Some(BlockEntityData::Campfire(fire)) = removed {
                    for stack in fire.items.into_iter().filter(|s| !s.is_empty()) {
                        drop_item(stack);
                    }
                }
            }
            self.portals.block_changed(pos, old, state);
            if old == block::LODESTONE || state == block::LODESTONE {
                self.lodestones.set(pos, state == block::LODESTONE);
            }
        } else if state.block() == block::JUKEBOX.block()
            && state.get(HAS_RECORD) == Some(false)
            && state.get(PLAYLIST_MODE) == Some(false)
        {
            // A natural stop keeps the slot. Ejecting the disc releases it.
            self.remove_inventory_ticker(pos);
        }
        if old != state {
            self.claims.block_changed(pos, old, state);
            if !quiet {
                self.fluid_block_changed(pos, old, state);
            }
        }
        Some(old)
    }

    /// The portal block nearest `to` within `radius` blocks along x and z,
    /// loaded or not.
    pub fn nearest_portal(&self, to: BlockPos, radius: i32) -> Option<BlockPos> {
        self.portals.nearest_inside(to, radius, self.border())
    }

    pub fn nearest_stronghold(&self, from: BlockPos) -> Option<BlockPos> {
        self.staged.as_ref()?.nearest_stronghold(from)
    }

    pub fn block_entity(&self, pos: BlockPos) -> Option<&crate::block_entity::BlockEntity> {
        let local = crate::block_entity::LocalPos::from_block(pos)?;
        self.chunks
            .get(&ChunkPos::of_block(pos))?
            .block_entity(local)
    }

    pub fn block_entity_mut(
        &mut self,
        pos: BlockPos,
    ) -> Option<&mut crate::block_entity::BlockEntity> {
        let local = crate::block_entity::LocalPos::from_block(pos)?;
        let at = ChunkPos::of_block(pos);
        self.chunks.get(&at)?.block_entity(local)?;
        self.chunks.get_mut(&at)?.block_entity_mut(local)
    }

    pub fn set_block_entity(&mut self, pos: BlockPos, mut data: BlockEntityData) {
        if !(self.height.min_y..self.height.max_y()).contains(&pos.y) {
            return;
        }
        let Some(local) = crate::block_entity::LocalPos::from_block(pos) else {
            return;
        };
        if let BlockEntityData::Hive(hive) = &mut data {
            hive.activate(self.inventory_clock());
        } else if let BlockEntityData::Display(d) = &mut data {
            d.contents.activate(self.inventory_clock());
        } else if let BlockEntityData::Jigsaw(jigsaw) = &mut data {
            jigsaw.settle(self.block(pos));
        }
        if let Some(chunk) = self.chunks.get_mut(&ChunkPos::of_block(pos)) {
            if data.ticks_in_order() {
                Self::register_inventory(
                    &mut self.inventory_tickers,
                    InventoryTicker::for_entity(pos, &data),
                );
            }
            if let BlockEntityData::Storage(storage) = &mut data
                && storage.kind == StorageKind::Hopper
            {
                storage.last_transfer_tick.set(
                    chunk
                        .block_entity(local)
                        .and_then(|entity| entity.as_storage())
                        .filter(|previous| previous.kind == StorageKind::Hopper)
                        .map_or((self.time as u16).wrapping_sub(2), |previous| {
                            previous.last_transfer_tick.get()
                        }),
                );
                let still_to_tick = self.inventories_pending
                    && storage.last_transfer_tick.get() != self.time as u16;
                storage.activate_cooldown(self.time.saturating_sub(i64::from(still_to_tick)));
            }
            if matches!(&data, BlockEntityData::Moving(_)) {
                self.moving_blocks.push(pos);
            }
            if let Some(kind) = ticker_kind(&data)
                && !self.nbt_tickers.contains(&(pos, kind))
            {
                self.nbt_tickers.push((pos, kind));
            }
            self.sign_editors.remove(&pos);
            if !self.open_inventories.is_empty()
                && chunk.block_entity(local).is_some()
                && self.open_inventories.blocks.remove(&pos).is_some()
            {
                self.shulker_lids.retain(|(at, _)| *at != pos);
            }
            chunk.set_block_entity(local, data);
        }
    }

    /// Has a block entity take on other data. Whoever has it open goes on
    /// looking at it.
    pub fn rewrite_block_entity(&mut self, pos: BlockPos, data: BlockEntityData) {
        let open = self.open_inventories.blocks.remove(&pos);
        let editor = self.sign_editors.remove(&pos);
        let moving = self.moving_blocks.len();
        self.set_block_entity(pos, data);
        // One already on its way keeps its turn.
        if self.moving_blocks[..moving].contains(&pos) {
            self.moving_blocks.truncate(moving);
        }
        if let Some(open) = open {
            self.open_inventories.blocks.insert(pos, open);
        }
        if let Some(editor) = editor {
            self.sign_editors.insert(pos, editor);
        }
    }

    /// The block a piston is moving into `pos`, if any.
    pub fn moving_block(&self, pos: BlockPos) -> Option<crate::block_entity::MovingBlock> {
        match self.block_entity(pos)?.data {
            BlockEntityData::Moving(moving) => Some(moving),
            _ => None,
        }
    }

    pub fn remove_block_entity(
        &mut self,
        pos: BlockPos,
    ) -> Option<crate::block_entity::BlockEntityData> {
        let local = crate::block_entity::LocalPos::from_block(pos)?;
        let at = ChunkPos::of_block(pos);
        self.chunks.get(&at)?.block_entity(local)?;
        self.sign_editors.remove(&pos);
        let mut data = self.chunks.get_mut(&at)?.remove_block_entity(local)?;
        if let BlockEntityData::Hive(hive) = &mut data {
            hive.freeze(self.inventory_clock());
        } else if let BlockEntityData::Display(d) = &mut data {
            d.contents.freeze(self.inventory_clock());
        }
        Some(data)
    }

    /// Entry and eviction before the block entity phase use the previous
    /// tick's clock. A bee entering this tick counts it as its first.
    pub(crate) fn inventory_clock(&self) -> i64 {
        self.time
            .saturating_sub(i64::from(self.inventories_pending))
    }

    /// The loaded spawners and vaults, dropping any that were broken or whose chunk has
    /// gone.
    pub fn nbt_ticker_positions(&mut self) -> Vec<(BlockPos, TickerKind)> {
        // Only looking: a chunk handed out to change is copied first if a
        // save is waiting for it.
        let chunks = &self.chunks;
        self.nbt_tickers.retain(|&(pos, kind)| {
            LocalPos::from_block(pos)
                .zip(chunks.get(&ChunkPos::of_block(pos)))
                .is_some_and(|(local, chunk)| chunk.ticker_nbt(local, kind).is_some())
        });
        self.nbt_tickers.clone()
    }

    /// The saved NBT of a spawner or vault, to read.
    pub fn ticker_nbt(&self, pos: BlockPos, kind: TickerKind) -> Option<&glowberry_nbt::Compound> {
        let local = LocalPos::from_block(pos)?;
        self.chunks
            .get(&ChunkPos::of_block(pos))?
            .ticker_nbt(local, kind)
    }

    /// The saved NBT of a spawner or vault, to change, marking its chunk
    /// for saving.
    pub fn ticker_nbt_mut(
        &mut self,
        pos: BlockPos,
        kind: TickerKind,
    ) -> Option<&mut glowberry_nbt::Compound> {
        let local = LocalPos::from_block(pos)?;
        let at = ChunkPos::of_block(pos);
        self.chunks.get(&at)?.ticker_nbt(local, kind)?;
        self.chunks.get_mut(&at)?.ticker_nbt_mut(local, kind)
    }

    /// The same NBT for something not worth saving a chunk over, or nothing
    /// if the save under way has yet to copy the chunk. What's written here
    /// reaches the disk when a real change next takes the chunk there.
    pub fn ticker_nbt_quietly(
        &mut self,
        pos: BlockPos,
        kind: TickerKind,
    ) -> Option<&mut glowberry_nbt::Compound> {
        let local = LocalPos::from_block(pos)?;
        self.chunks
            .get_mut_ready(&ChunkPos::of_block(pos))?
            .ticker_nbt_quietly(local, kind)
    }

    pub(crate) fn wake_inventory_at(&mut self, pos: BlockPos) {
        Self::register_inventory(&mut self.inventory_tickers, InventoryTicker::new(pos));
    }

    /// A catalyst takes its turn after the charged ones that were there first.
    fn wake_catalyst(&mut self, pos: BlockPos) {
        let turn = self.catalysts.turn(pos);
        let waiting = |ticker: &InventoryTicker| ticker.status != TickerStatus::Removed;
        let tickers = &self.inventory_tickers;
        // Indices have to stay put during a pass.
        let place = (!self.ticking_inventories && tickers.iter().all(|t| t.pos() != pos))
            .then(|| {
                tickers
                    .iter()
                    .position(|t| waiting(t) && self.catalysts.turn(t.pos()) > turn)
            })
            .flatten();
        match place {
            Some(index) => self
                .inventory_tickers
                .insert(index, InventoryTicker::new(pos)),
            None => self.wake_inventory_at(pos),
        }
    }

    fn register_inventory(tickers: &mut Vec<InventoryTicker>, entry: InventoryTicker) {
        let pos = entry.pos();
        if let Some(ticker) = tickers
            .iter_mut()
            .find(|t| t.status != TickerStatus::Removed && t.pos() == pos)
        {
            ticker.status = entry.status;
        } else {
            tickers.push(entry);
        }
    }

    pub fn has_inventory_tickers(&self) -> bool {
        !self.inventory_tickers.is_empty()
    }

    pub fn begin_inventory_ticks(&mut self) -> usize {
        self.ticking_inventories = true;
        self.inventory_tickers.len()
    }

    pub fn inventory_ticker(&self, index: usize) -> BlockPos {
        self.inventory_tickers[index].pos()
    }

    pub fn inventory_active(&self, index: usize) -> bool {
        let ticker = &self.inventory_tickers[index];
        ticker.status == TickerStatus::Active
            && !self.forced.still(ChunkPos::of_block(ticker.pos()))
    }

    pub fn sleep_inventory(&mut self, index: usize) {
        if self.inventory_active(index) {
            self.inventory_tickers[index].status = TickerStatus::Sleeping;
        }
    }

    pub fn skip_inventory_ticker(&mut self, index: usize) {
        self.inventory_tickers[index].status = TickerStatus::Removed;
    }

    pub fn finish_inventory_ticks(&mut self) {
        self.ticking_inventories = false;
        self.inventories_pending = false;
        self.inventory_tickers
            .retain(|t| t.status != TickerStatus::Removed);
    }

    pub(crate) fn remove_inventory_ticker(&mut self, pos: BlockPos) {
        if self.ticking_inventories {
            // Keep the indices stable. Replacements join after this pass's last ticker.
            if let Some(ticker) = self
                .inventory_tickers
                .iter_mut()
                .find(|t| t.status != TickerStatus::Removed && t.pos() == pos)
            {
                ticker.status = TickerStatus::Removed;
            }
        } else {
            self.inventory_tickers.retain(|t| t.pos() != pos);
        }
    }

    /// Before a hopper's turn, its countdown still measures from the last tick.
    pub fn hopper_clock(&self, storage: &StorageBlockEntity) -> i64 {
        let still_to_tick =
            self.inventories_pending && storage.last_transfer_tick.get() != self.time as u16;
        self.time.saturating_sub(i64::from(still_to_tick))
    }

    pub fn tick_inventory(
        &mut self,
        pos: BlockPos,
        rng: &mut crate::rng::Rng,
    ) -> Option<InventoryTick> {
        let local = LocalPos::from_block(pos)?;
        let at = ChunkPos::of_block(pos);
        let chunk = self.chunks.get(&at)?;
        let entry = chunk.block_entity(local)?;
        #[cfg(test)]
        if let Some(trace) = &mut self.trace {
            trace.push(Traced::Ticker(pos));
        }
        let hopper = match &entry.data {
            BlockEntityData::Sensor(_) => return Some(InventoryTick::Sensor),
            BlockEntityData::Catalyst(_) => return Some(InventoryTick::Sculk),
            BlockEntityData::Gateway(gateway) => {
                return Some(if gateway.tick() {
                    InventoryTick::Gateway
                } else {
                    InventoryTick::Idle
                });
            }
            BlockEntityData::Display(d) if d.contents.playing() => {
                use crate::block_entity::display::Contents;
                let Contents::Disc {
                    clock: Some(clock),
                    song: Some(song),
                    ..
                } = &d.contents
                else {
                    unreachable!()
                };
                // The first beat comes on the turn after the disc goes in.
                let elapsed = clock.elapsed(self.inventory_clock());
                if elapsed < song.duration {
                    return Some(if elapsed % 20 == 0 {
                        InventoryTick::Beat
                    } else {
                        InventoryTick::Idle
                    });
                }
                let BlockEntityData::Display(d) =
                    &mut self.chunks.get_mut(&at)?.block_entity_mut(local)?.data
                else {
                    unreachable!()
                };
                if let Contents::Disc { clock, .. } = &mut d.contents {
                    *clock = None;
                }
                return Some(InventoryTick::SongEnded);
            }
            BlockEntityData::Display(_) => {
                return Some(InventoryTick::Playlist);
            }
            BlockEntityData::Beacon(data) => {
                let tick = powers::beacon(self, chunk, pos, data);
                if let InventoryTick::Beacon(change) = &tick
                    && change.level != i32::from(data.saved_level)
                {
                    let BlockEntityData::Beacon(data) =
                        &mut self.chunks.get_mut(&at)?.block_entity_mut(local)?.data
                    else {
                        unreachable!()
                    };
                    data.saved_level = change.level as u8;
                }
                return Some(tick);
            }
            BlockEntityData::Conduit(data, clock) => {
                return Some(powers::conduit(self, pos, data, clock, rng));
            }
            BlockEntityData::Furnace(furnace) => {
                return if furnace.is_at_rest() {
                    Some(InventoryTick::Furnace(FurnaceTick::default()))
                } else {
                    self.chunks
                        .get_mut(&at)?
                        .tick_furnace(local)
                        .map(InventoryTick::Furnace)
                };
            }
            BlockEntityData::Campfire(fire) => {
                let lit = chunk
                    .block(local.x(), pos.y, local.z())
                    .get(glowberry_data::property::LIT)
                    == Some(true);
                if !fire.active(lit) {
                    return Some(InventoryTick::Idle);
                }
                let BlockEntityData::Campfire(fire) =
                    &mut self.chunks.get_mut(&at)?.block_entity_mut(local)?.data
                else {
                    unreachable!()
                };
                return Some(InventoryTick::Campfire(fire.tick(lit)));
            }
            BlockEntityData::Storage(storage) if storage.kind == StorageKind::Crafter => {
                use crate::block_entity::StorageItems;
                if !matches!(
                    &*storage.items,
                    StorageItems::Crafter { remaining: 1.., .. }
                ) {
                    return None;
                }
                let storage = self.block_entity_mut(pos)?.as_storage_mut()?;
                let StorageItems::Crafter { remaining, .. } = &mut *storage.items else {
                    unreachable!()
                };
                *remaining -= 1;
                return Some(if *remaining == 0 {
                    InventoryTick::CraftEnded
                } else {
                    InventoryTick::Idle
                });
            }
            BlockEntityData::Storage(stand) if stand.kind == StorageKind::BrewingStand => {
                return Some(InventoryTick::Brewing);
            }
            BlockEntityData::Hive(hive) => {
                return Some(if hive.ready_at()? <= self.inventory_clock() {
                    InventoryTick::Hive
                } else {
                    InventoryTick::Idle
                });
            }
            BlockEntityData::Storage(hopper) if hopper.kind == StorageKind::Hopper => hopper,
            _ => return None,
        };
        hopper.last_transfer_tick.set(self.time as u16);
        if hopper.cooldown_running(self.time) {
            return Some(InventoryTick::Idle);
        }
        let min_y = chunk.min_y();
        let get = |y| {
            let y = (y - min_y) as usize;
            chunk
                .sections
                .get(y >> 4)
                .map_or(block::VOID_AIR, |section| {
                    section
                        .blocks
                        .get(palette::section_index(local.x(), y & 15, local.z()))
                })
        };
        let Some(facing) = hopper_facing(get(pos.y)) else {
            return Some(InventoryTick::Idle);
        };
        Some(InventoryTick::Hopper(HopperTick {
            facing,
            cover: get(pos.y + 1),
            contents: HopperContents::read(hopper),
        }))
    }

    /// `light_update` packets for chunks whose light changed since the last
    /// call, for those `wanted` asks for. Each is encoded once, to be sent to
    /// every player that needs it.
    pub fn light_updates(
        &mut self,
        mut wanted: impl FnMut(ChunkPos) -> bool,
    ) -> Vec<(ChunkPos, Bytes)> {
        let mut updates = Vec::new();
        for [x, z] in self.light.changed_chunks() {
            let pos = ChunkPos { x, z };
            // Which sections are still to be sent isn't saved.
            let Some(light) = self.chunks.light_scratch(&pos) else {
                continue;
            };
            let changed = light.take_changed();
            if changed != [0, 0] && wanted(pos) {
                let light = light.packet_data(changed);
                updates.push((
                    pos,
                    encode(&LightUpdate {
                        x,
                        z,
                        light: &light,
                    }),
                ));
            }
        }
        updates
    }

    /// Updates generation priorities before requesting chunks for the new views.
    pub fn set_views(&self, views: Vec<View>) {
        self.io.send(Request::Views(views));
    }

    /// The chunk if it is loaded. If not, starts loading it.
    pub fn chunk(&mut self, pos: ChunkPos) -> Option<&Chunk> {
        self.chunk_with(pos, &mut [])
    }

    pub(crate) fn chunk_batch(&mut self, load: bool) -> ChunkBatch<'_> {
        ChunkBatch {
            world: self,
            load,
            diagonals: Default::default(),
        }
    }

    fn chunk_with(
        &mut self,
        pos: ChunkPos,
        diagonals: &mut [Option<population::Diagonal>],
    ) -> Option<&Chunk> {
        let chunk = self.chunks.get(&pos);
        if chunk.is_none() && self.loading.insert(pos) {
            let faces = self.live_diagonals(pos, diagonals);
            self.io.send(Request::Load(pos, faces));
        }
        chunk
    }

    pub fn loaded_chunks(&self) -> usize {
        self.chunks.len()
    }

    /// Chunks asked for that are still being read, generated or lit.
    pub fn waiting_chunks(&self) -> usize {
        self.loading.len()
    }

    /// Blocks until every requested chunk has been installed, without
    /// advancing game time.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn wait_for_chunks(&mut self) {
        let mut wait = wait::Wait::new("the chunks asked for");
        while self.waiting_chunks() != 0 {
            if self.io.is_inline() {
                wait.on_world(self);
                self.tick_at(self.time);
                continue;
            }
            let mut first = self.io.wait_loaded();
            assert!(
                first.is_some(),
                "IO thread closed with {} chunk(s) still loading",
                self.waiting_chunks()
            );
            self.tick_with(self.time, |io| first.take().or_else(|| io.next_loaded()));
        }
    }

    /// How many chunks have been installed since the world opened.
    pub fn arrived_chunks(&self) -> u64 {
        self.arrived
    }

    /// Let the last views release their generation margins before sleeping.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn partial_wake(&self) -> Option<Duration> {
        if !self.chunks.is_empty() || !self.forced.chunks().is_empty() || !self.io.owns_chunks() {
            return None;
        }
        self.set_views(Vec::new());
        Some(if self.io.retrying() {
            Duration::from_secs(10)
        } else {
            Duration::ZERO
        })
    }

    /// A large fill can leave megabytes of scratch until the next restart.
    /// Only release it on pause, after the tick sent light updates. Queued
    /// edits and loads are separate from the changed masks on live chunks.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn release_idle_light(&mut self) {
        if self.chunks.is_empty() && !self.light.has_work() {
            self.light = Relighter::new(self.height);
        }
    }

    /// Unloads every chunk `keep` says no one needs, saving those that
    /// changed.
    pub fn unload_unless(&mut self, mut keep: impl FnMut(ChunkPos) -> bool) {
        let unload: Vec<_> = self.chunks.keys().filter(|&p| !keep(p)).collect();
        for &pos in &unload {
            self.ticking.remove(&pos);
            self.step_triggers.unload(pos);
            self.listeners.unload(pos);
            self.catalysts.unload(pos);
            self.keep_departing_faces(pos);
            self.chunks.unload(pos, self.time);
            self.block_revision = self.block_revision.wrapping_add(1);
            let change = crate::entity::physics::TerrainChange::Chunk(pos);
            self.path_changes.push(change, self.time);
            self.surface_changes.push(change, self.time);
        }
        if !unload.is_empty() && self.staged.is_some() {
            self.io.send(Request::Unloaded(unload));
        }
        self.inventory_tickers
            .retain(|t| self.chunks.contains_key(&ChunkPos::of_block(t.pos())));
        self.springs.unload(|at| self.chunks.contains_key(&at));
        // A chunk back before the next tick lists its own again.
        self.nbt_tickers
            .retain(|&(pos, _)| self.chunks.contains_key(&ChunkPos::of_block(pos)));
        self.hearts
            .retain(|h| self.chunks.contains_key(&ChunkPos::of_block(h.pos)));
        self.daylight_detectors
            .retain(|&pos| self.chunks.contains_key(&ChunkPos::of_block(pos)));
        self.moving_blocks
            .retain(|&pos| self.chunks.contains_key(&ChunkPos::of_block(pos)));
        self.open_inventories
            .blocks
            .retain(|&pos, _| self.chunks.contains_key(&ChunkPos::of_block(pos)));
        self.shulker_lids
            .retain(|(pos, _)| self.chunks.contains_key(&ChunkPos::of_block(*pos)));
    }

    /// Makes an entity's body solid until its next turn, or lets it go.
    pub(crate) fn set_solid(&mut self, id: i32, bounds: Option<glowberry_data::Aabb>) {
        if bounds.is_some() || !self.solid_bodies.is_empty() {
            self.solid_bodies.retain(|body| body.id != id);
        }
        let filed = self.game_time();
        let body = bounds.map(|bounds| SolidBody { id, filed, bounds });
        self.solid_bodies.extend(body);
    }

    /// Forgets the bodies of entities that have gone.
    pub(crate) fn sweep_solid_bodies(&mut self) {
        if self.solid_bodies.is_empty() {
            return;
        }
        let now = self.game_time();
        self.solid_bodies.retain(|body| body.filed == now);
        if self.solid_bodies.is_empty() {
            self.solid_bodies = Vec::new();
        }
    }

    /// Begins a save of this dimension as it stands, as vanilla's autosave
    /// and `save-all` do: every changed chunk will be written as it is now,
    /// whatever happens to it next. Nothing is copied yet. That is
    /// [`Self::continue_save`]'s work over the ticks that follow, since
    /// copying every chunk at once would hold a second copy of the world
    /// and stall the tick.
    pub fn begin_save(&mut self) {
        let chunks = self.chunks.begin_save(self.time);
        self.save_landmarks();
        info!(dimension = self.dimension.id(), chunks, "saving the world");
    }

    /// Whether the save under way still has chunks to hand over.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn is_saving(&self) -> bool {
        self.chunks.is_saving()
    }

    /// Hands the IO thread the next few chunks of the save under way. The
    /// game thread only copies them; building the NBT and writing happen on
    /// the IO thread.
    pub fn continue_save(&mut self) {
        let progress = self.chunks.continue_save();
        self.log_save(progress);
    }

    /// Hands the IO thread every chunk the save under way has left, then
    /// asks it to write all it has been sent. The returned channel hears
    /// from it, or closes, once the save is on disk: this dimension's
    /// chunks and entities, and from the overworld the players and the
    /// level's files too. Until then the game stands still, as vanilla's
    /// does for `save-all flush`.
    pub fn flush_save(&mut self) -> std::sync::mpsc::Receiver<()> {
        #[cfg(any(test, feature = "embedded"))]
        if self.io.is_inline() {
            while self.chunks.is_saving() {
                self.continue_save();
                self.io.flush();
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let progress = self.chunks.finish_save();
            self.log_save(progress);
        }
        self.io.flush()
    }

    /// Notes that the save under way has handed over its last chunk.
    /// `early` counts the chunks copied before their turn because
    /// something was about to change them, on top of the save's pace, and
    /// `most_waiting_kib` is the most heap the copies held at once.
    fn log_save(&self, progress: Option<chunks::Progress>) {
        if let Some(progress) = progress {
            info!(
                dimension = self.dimension.id(),
                chunks = progress.copied,
                early = progress.early,
                most_waiting_kib = progress.most_waiting / 1024,
                "handed the save's chunks to the IO thread"
            );
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn read_landmarks(&mut self) {
        let protect = |file| self.io.send(Request::Protect(file));
        self.portals = portals::Portals::read(&self.dir, self.dimension, protect);
        self.claims = claims::Claims::read(&self.dir, self.dimension, protect);
        self.lodestones = lodestones::Lodestones::read(&self.dir, self.dimension, protect);
        self.raids = raids::Raids::read(&self.dir, self.dimension, protect);
        self.forced = forced::Forced::read(&self.dir, self.dimension, protect);
    }

    /// Queue the dimension's changed landmark files in save order. The
    /// End's fight state travels with its own chunks, even on shutdown.
    fn save_landmarks(&mut self) {
        self.save_fight();
        if let Some(data) = self.lodestones.snapshot() {
            self.io
                .send(Request::SaveDimensionData(lodestones::FILE, data));
        }
        if let Some(data) = self.forced.snapshot() {
            self.io.send(Request::SaveDimensionData(forced::FILE, data));
        }
        if let Some(data) = self.raids.snapshot() {
            self.io.send(Request::SaveDimensionData(raids::FILE, data));
        }
        if let Some(blocks) = self.portals.take_unsaved() {
            self.io.send(Request::SavePortals(blocks));
        }
    }

    /// Saves `level.dat` and the files beside it as they stand now.
    pub fn save_level_files(&mut self) {
        self.maps().save();
        self.save_level();
        self.save_borders();
        self.save_command_storage();
        if self.state().save_sequences && std::mem::take(&mut self.state_mut().sequences_changed) {
            self.save_file(LevelFile::Sequences(self.state().sequences.clone()));
        }
        if let Some(data) = self.state_mut().schedule.unsaved() {
            self.save_file(LevelFile::SavedData(schedule::FILE, data));
        }
        if let Some(data) = self.state_mut().stopwatches.unsaved() {
            self.save_file(LevelFile::SavedData(stopwatches::FILE, data));
        }
        let state = self.state();
        self.save_file(LevelFile::GameRules(Box::new(state.game_rules.clone())));
        let mut clocks = state
            .clocks_extra
            .as_deref()
            .cloned()
            .unwrap_or_else(|| WorldClocks {
                data: glowberry_nbt::Compound::new(),
                data_version: WORLD_VERSION,
            });
        clocks.sync_from(
            glowberry_data::world_clocks()
                .iter()
                .copied()
                .zip(state.clocks.iter().copied()),
        );
        self.save_file(LevelFile::Clocks(Box::new(clocks)));
        self.save_file(LevelFile::Weather(state.weather.clone()));
        state
            .board
            .save(|path, data| self.save_file(LevelFile::SavedData(path, data)));
        if let Some(data) = state.trader.snapshot() {
            self.save_file(LevelFile::Trader(data));
        }
        let board = self.board_mut();
        board.changed = false;
        board.bars_changed = false;
        #[cfg(unix)]
        self.send_file_request(Request::CheckDiskSpace);
    }

    fn save_level(&mut self) {
        let time = self.time;
        let state = self.state_mut();
        state
            .level
            .mark_saved_at(time, BRAND, crate::host::system_time());
        let level = Box::new(state.level.clone());
        self.save_file(LevelFile::Level(level));
    }

    /// Whether `dimension`, which is closed, was saved with forced chunks.
    pub fn has_forced_chunks(&self, dimension: Dimension) -> bool {
        #[cfg(any(test, feature = "embedded"))]
        if let Some(files) = self.io.files() {
            return !Self::embedded_forced(&files, dimension).chunks().is_empty();
        }
        #[cfg(not(target_arch = "wasm32"))]
        // A closed dimension can't save. Opening it reads the file again
        // and registers any failure with its own IO thread.
        return !forced::Forced::read(&self.dir, dimension, |_| {})
            .chunks()
            .is_empty();
        #[cfg(target_arch = "wasm32")]
        unreachable!("this build only has embedded worlds")
    }

    /// Whether nothing here is loaded, on its way or forced to stay, so the
    /// dimension can be closed.
    pub fn is_idle(&self) -> bool {
        #[cfg(any(test, feature = "embedded"))]
        if self.io.has_loans() {
            return false;
        }
        self.chunks.is_empty()
            && self.loading.is_empty()
            && self.forced.chunks().is_empty()
            && !self.io.owns_chunks()
    }

    /// Saves everything and waits for it to reach the disk.
    pub fn shutdown(self) {
        self.shutdown_checked();
    }

    /// A marked chunk still holds the previous snapshot. The first edit
    /// copies it to IO and clears its mark. Leave all other live state alone.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn finish_pending_save(mut self) {
        self.chunks.finish_save();
        self.io.finish(self.time);
    }

    /// Offline generation needs to know about errors even after unload
    /// has removed the failed positions from the live chunk set.
    fn shutdown_checked(mut self) -> bool {
        let saved = self.chunks.unload_all(self.time);
        self.save_claims(Vec::new());
        self.save_landmarks();
        // The dimension holding the level's state stops last, and saves it.
        // The files join the queue behind any an autosave or a command
        // left there, and the IO thread writes them all before it stops.
        if self.state.is_some() {
            self.save_level_files();
        }
        info!(
            dimension = self.dimension.id(),
            chunks = saved,
            "saving the world before stopping"
        );
        let saved_ok = self.io.finish(self.time);
        let failed = self.chunks.failed();
        if failed > 0 {
            error!(
                chunks = failed,
                "some chunks failed to load this session and were left as they were on disk"
            );
        }
        saved_ok && failed == 0
    }
}

/// Noted in `level.dat`'s `ServerBrands`, as vanilla does for modded servers.
const BRAND: &str = "glowberry";

fn random_range(min: i32, max: i32) -> i32 {
    let span = (max - min + 1) as u64;
    let rand = crate::host::entropy().unwrap_or(0) % span;
    min + rand as i32
}

#[cfg(not(target_arch = "wasm32"))]
struct SessionLock(File);

#[cfg(not(target_arch = "wasm32"))]
impl Drop for SessionLock {
    fn drop(&mut self) {
        // A forked child may still have the same open file until exec.
        if let Err(error) = self.0.unlock() {
            tracing::warn!(%error,"could not release session.lock");
        }
    }
}

/// Takes `session.lock` so a second Glowberry can't open the same world.
///
/// This doesn't keep vanilla out: Java takes POSIX record locks and std takes
/// `flock` locks, which Linux keeps apart.
#[cfg(not(target_arch = "wasm32"))]
fn lock(dir: &Path) -> Result<SessionLock, String> {
    let path = dir.join("session.lock");
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| format!("opening {}: {e}", path.display()))?;
    file.try_lock()
        .map_err(|_| format!("{} is in use by another server", dir.display()))?;
    // Vanilla's lock file holds a snowman.
    file.write_all("\u{2603}".as_bytes())
        .and_then(|()| file.set_len(3))
        .map_err(|e| format!("writing {}: {e}", path.display()))?;
    Ok(SessionLock(file))
}

/// Creates a world in `dir`: its generator settings first, so a world with a
/// `level.dat` always has them, then `level.dat` with the spawn. `packs` notes
/// the new world's packs and features before it is first saved.
#[cfg(not(target_arch = "wasm32"))]
fn create(
    dir: &Path,
    config: &Config,
    packs: impl FnOnce(&mut LevelData),
) -> Result<(LevelData, Generators), String> {
    let saved = read_settings(dir)?;
    let resumed = saved.is_some();
    let (generators, settings) = match saved {
        // A start that was cut short. The world is already settled on these.
        Some(saved) => saved,
        None => {
            // Vanilla chooses a seed across the full signed 64-bit range.
            let seed = config.seed.unwrap_or_else(|| {
                crate::host::entropy().expect("the OS has no random numbers") as i64
            });
            let (generators, settings) = new_generators(config, seed)?;
            settings
                .write(dir)
                .map_err(|e| format!("writing world_gen_settings.dat: {e}"))?;
            (generators, settings)
        }
    };
    let name = dir
        .file_name()
        .map_or("world".into(), |n| n.to_string_lossy());
    let mut level = generators.new_level(&name, config, &settings);
    if generators.is_debug() {
        let mut rules = GameRules::new(WORLD_VERSION);
        let mut clocks = WorldClocks::new(WORLD_VERSION);
        debug::stand_still(&mut rules, &mut clocks);
        rules
            .write(dir)
            .and_then(|()| clocks.write(dir))
            .map_err(|e| format!("writing the debug world's rules: {e}"))?;
    }
    packs(&mut level);
    level.mark_saved(0, BRAND);
    level
        .write(dir)
        .map_err(|e| format!("writing level.dat: {e}"))?;
    let seed = generators.seed;
    if resumed {
        tracing::warn!(
            path = %dir.display(),
            seed,
            "finished creating a world with the generator settings it already had"
        );
    } else {
        info!(path = %dir.display(), kind = ?config.level_type, seed, "created a new world");
    }
    Ok((level, generators))
}

/// Whether water freezes at a block of this biome, in a world without noise
/// terrain to ask.
fn is_cold(biome: u16, at: [i32; 3], sea_level: i32) -> bool {
    use glowberry_terrain::Temperature;
    static TEMPERATURE: std::sync::LazyLock<Temperature> =
        std::sync::LazyLock::new(Temperature::new);
    glowberry_data::BiomeClimate::get(biome).is_some_and(|climate| {
        Temperature::cold(TEMPERATURE.at(climate.temperature, climate.frozen, at, sea_level))
    })
}

/// How a world makes its chunks, with the overworld's generator ready.
struct Generators {
    terrain: Terrain,
    sources: preset::Sources,
    seed: i64,
    structures: bool,
}

impl Generators {
    fn new(sources: preset::Sources, seed: i64, structures: bool) -> Self {
        Self {
            terrain: sources[0].terrain(Dimension::Overworld, seed, structures),
            sources,
            seed,
            structures,
        }
    }

    fn is_debug(&self) -> bool {
        self.sources[0] == Source::Debug
    }

    fn new_level(&self, name: &str, config: &Config, settings: &WorldGenSettings) -> LevelData {
        let spawn = first_spawn(&self.terrain);
        let mut level = LevelData::new(name, VERSION_NAME, WORLD_VERSION, spawn);
        level.set_hardcore(config.hardcore);
        level.set_game_type(config.game_mode as i32);
        level.set_difficulty(config.difficulty);
        if self.is_debug() {
            level.set_difficulty_locked(true);
        } else if settings.data.bool("bonus_chest") == Some(true) {
            bonus_chest::plan(&mut level, spawn);
        }
        level
    }

    /// The generators an existing world was made with. Settings that ask for
    /// others are for new worlds only.
    fn saved(settings: &WorldGenSettings) -> Result<Self, String> {
        let seed = settings
            .seed()
            .ok_or("world_gen_settings.dat has no seed")?;
        let sources = preset::saved(settings)?;
        Ok(Self::new(sources, seed, settings.generates_structures()))
    }
}

fn first_spawn(terrain: &Terrain) -> Spawn {
    Spawn {
        pos: spawn::of(terrain),
        yaw: 0.0,
        pitch: 0.0,
    }
}

/// The generators and settings the config asks for in a new world.
fn new_generators(config: &Config, seed: i64) -> Result<(Generators, WorldGenSettings), String> {
    let sources = preset::chosen(config)?;
    let mut settings = preset::settings(&sources, seed, config.generate_structures);
    settings.data.insert("bonus_chest", config.bonus_chest);
    Ok((
        Generators::new(sources, seed, config.generate_structures),
        settings,
    ))
}

/// The generators and settings saved in `dir`, if it has any.
#[cfg(not(target_arch = "wasm32"))]
fn read_settings(dir: &Path) -> Result<Option<(Generators, WorldGenSettings)>, String> {
    WorldGenSettings::read(dir)
        .map_err(|e| format!("reading world_gen_settings.dat: {e}"))?
        .map(|settings| {
            let generators = Generators::saved(&settings)
                .map_err(|e| format!("can't open {}: {e}", dir.display()))?;
            Ok((generators, settings))
        })
        .transpose()
}

/// The generators of the world in `dir`. One without
/// `world_gen_settings.dat` is one Glowberry made before it wrote one, which
/// is classic flat.
#[cfg(not(target_arch = "wasm32"))]
fn existing_generators(dir: &Path) -> Result<Generators, String> {
    if let Some((generators, _)) = read_settings(dir)? {
        return Ok(generators);
    }
    let flat = flat::FlatGenerator::classic();
    Ok(Generators {
        terrain: Terrain::Quick(generation::Quick::Flat(flat.clone())),
        sources: [Source::Flat(flat), Source::OWN, Source::OWN],
        seed: 0,
        structures: true,
    })
}

/// Generate the portal room containing the spawner, without loading the
/// entire stronghold and its generation halo into a running test world.
#[cfg(test)]
pub(crate) fn portal_room(seed: i64) -> (ChunkPos, Box<Chunk>, BlockPos) {
    use generation::Staged;

    let generator = Overworld::new(seed, true);
    let origin = ChunkPos::of_block(
        generator
            .nearest_stronghold(BlockPos::new(0, 0, 0))
            .unwrap(),
    );
    let mut start = Chunk::empty();
    generator.begin_structures(origin, &mut start);
    let id = "minecraft:stronghold";
    let structure =
        glowberry_structures::Start::from_nbt(id, storage::structure_start(&start, id).unwrap())
            .unwrap();
    let (_, _, _, (x, z)) = structure
        .pending_flags()
        .find(|(_, key, _, _)| *key == "Mob")
        .unwrap();
    let centre = ChunkPos { x, z };
    let mut scratch = glowberry_terrain::Scratch::default();
    let mut region = std::array::from_fn(|i| {
        Some(Box::new(generator.terrain(
            &mut scratch,
            ChunkPos {
                x: x + i as i32 % 3 - 1,
                z: z + i as i32 / 3 - 1,
            },
        )))
    });
    generator.decorate(centre, &mut region, &|_, _| false);
    let chunk = region[4].take().unwrap();
    let spawner = chunk
        .block_entities
        .iter()
        .find(|be| {
            be.metadata()
                .and_then(|n| n.compound("SpawnData")?.compound("entity")?.str("id"))
                == Some("minecraft:silverfish")
        })
        .unwrap()
        .pos
        .world_pos(centre);
    (centre, chunk, spawner)
}

fn ticker_kind(data: &BlockEntityData) -> Option<TickerKind> {
    match data {
        BlockEntityData::Unmodelled(nbt) => TickerKind::of(nbt),
        _ => None,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::PathBuf;

    use glowberry_data::block;
    use glowberry_light::Channel;

    use super::*;
    use crate::config::LevelType;

    pub(crate) fn scratch_world(name: &str, run: impl FnOnce(&mut World)) {
        let dir = std::env::temp_dir().join(format!("glowberry-{name}-{}", std::process::id()));
        let config = Config {
            world: dir.clone(),
            level_type: LevelType::Flat,
            generate_structures: false,
            inline_io: true,
            ..Config::default()
        };
        let mut world = World::open(&config).unwrap();
        for z in -1..=1 {
            for x in -1..=1 {
                world
                    .chunks
                    .insert(ChunkPos { x, z }, Box::new(Chunk::empty()));
            }
        }
        run(&mut world);
        drop(world);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn weather_intervals_include_both_endpoints() {
        // The first host draw for each seed selects one end of the interval.
        use std::fmt::Write;
        let mut observed = String::new();
        scratch_world("weather-intervals", |world| {
            for thunder in [false, true] {
                for active in [false, true] {
                    let seeds = if active {
                        [15011, 4368]
                    } else {
                        [20956, 133966]
                    };
                    let [low, high] = seeds.map(|seed| {
                        let weather = &mut world.state_mut().weather;
                        weather.clear_weather_time = 0;
                        weather.raining = active;
                        weather.thundering = active;
                        weather.rain_time = if thunder { 2 } else { 0 };
                        weather.thunder_time = if thunder { 0 } else { 2 };
                        crate::host::Host::new(Box::new(Default::default), seed)
                            .run(|| world.step_time_and_weather());
                        let weather = &world.state().weather;
                        if thunder {
                            weather.thunder_time
                        } else {
                            weather.rain_time
                        }
                    });
                    let kind = if thunder { "thunder" } else { "rain" };
                    writeln!(observed, "{kind} {active} {low} {high}").unwrap();
                }
            }
        });
        let expected = std::env::var_os("GLOWBERRY_WEATHER_TRACE")
            .map(|path| fs::read_to_string(path).unwrap())
            .unwrap_or_else(|| "rain false 12000 180000\nrain true 12000 24000\nthunder false 12000 180000\nthunder true 3600 15600\n".into());
        assert_eq!(observed, expected);
    }

    #[test]
    fn local_rain_matches_vanilla() {
        let Some(path) = std::env::var_os("GLOWBERRY_LOCAL_RAIN") else {
            return;
        };
        let trace = std::fs::read_to_string(path).unwrap();
        assert_eq!(trace.lines().count(), 30);
        scratch_world("local-rain", |world| {
            let biomes = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
            let chunk = ChunkPos { x: 0, z: 0 };
            world.light.chunk_loaded(0, 0);
            for line in trace.lines() {
                let fields = line.split_whitespace().collect::<Vec<_>>();
                let [
                    plot,
                    x,
                    y,
                    level,
                    biome,
                    above,
                    wet,
                    higher,
                    player,
                    pig,
                    arrow,
                    spin,
                    hp,
                    damp,
                    soil,
                    basin,
                    target,
                    strike,
                    shade,
                    bite,
                    sea,
                ] = fields[..]
                else {
                    panic!("{line}")
                };
                let x = x.parse().unwrap();
                let y = y.parse().unwrap();
                world.sea_level = sea.parse().unwrap();
                world.set_rain_level(level.parse().unwrap());
                let p = BlockPos::new(x, y, 8);
                let roof = BlockPos::new(x, y + 5, 8);
                world.set_block(
                    roof,
                    match plot {
                        "glass" => block::GLASS,
                        "leaves" => block::OAK_LEAVES,
                        _ => block::AIR,
                    },
                );
                world.tick();
                let id = |name| biomes.id_of(name).unwrap() as u16;
                world.fill_test_biome(chunk, id(biome));
                world.fill_biomes(
                    chunk,
                    BlockPos::new(x, y + 1, 8),
                    BlockPos::new(x, y + 3, 8),
                    id(above),
                    |_| true,
                );
                let rain = world.rains_at(p);
                assert_eq!(rain, wet == "true", "{line}");
                let eyes = world.rains_at(BlockPos::new(x, y + 1, 8));
                assert_eq!(eyes, higher == "true", "{line}");
                for effect in [player == "false", spin == "true", hp == "39.0"] {
                    assert_eq!(rain || eyes, effect, "{line}");
                }
                for effect in [
                    pig == "false",
                    arrow == "false",
                    damp == "2400",
                    soil == "7",
                    shade != "1.0",
                    bite == "469",
                ] {
                    assert_eq!(rain, effect, "{line}");
                }
                let [tx, ty, tz] = target
                    .split(',')
                    .map(|s| s.parse().unwrap())
                    .collect::<Vec<_>>()
                    .try_into()
                    .unwrap();
                assert_eq!(
                    world.rains_at(BlockPos::new(tx, ty, tz)),
                    strike == "true",
                    "{line}"
                );
                if plot == "snowline" {
                    assert_eq!(basin, "minecraft:water_cauldron");
                    assert!(
                        world.precipitation_at_surface(BlockPos::new(x, y - 1, 8))
                            == Some(crate::block::Precipitation::Rain)
                    );
                }
                if matches!(plot, "snow" | "high") {
                    assert_eq!(basin, "minecraft:powder_snow_cauldron");
                    assert!(
                        world.precipitation_at_surface(BlockPos::new(x, y - 1, 8))
                            == Some(crate::block::Precipitation::Snow)
                    );
                }
            }
        });
    }

    #[test]
    fn farmland_needs_rain_in_the_local_biome() {
        use crate::block::{BlockWorld, Changes, Rules};
        use glowberry_data::{SyncedRegistry, property::MOISTURE};

        scratch_world("farmland-rain", |world| {
            let pos = BlockPos::new(8, 80, 8);
            let soil = block::FARMLAND.with(MOISTURE, 1).unwrap();
            world.set_weather(0, 1200, true, false);
            for _ in 0..20 {
                world.step_time_and_weather();
            }
            world.set_block(pos, soil);
            world.light.chunk_loaded(0, 0);
            world.tick();
            let biomes = SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
            let rules = Rules::vanilla();
            let mut changes = Changes::default();
            let mut rng = crate::rng::Rng::seeded(43);
            for (biome, expected) in [
                ("minecraft:plains", 7),
                ("minecraft:desert", 0),
                ("minecraft:snowy_plains", 0),
            ] {
                world
                    .chunks
                    .get_mut(&ChunkPos::of_block(pos))
                    .unwrap()
                    .fill_biome(biomes.id_of(biome).unwrap() as u16);
                world.set_block(pos, soil);
                assert_eq!(
                    world.rains_at(BlockPos::new(8, 81, 8)),
                    expected == 7,
                    "{biome}"
                );
                let mut level = BlockWorld::new(world, &rules, &mut changes);
                (rules.behaviour(soil).random_tick)(&mut level, pos, soil, &mut rng);
                assert_eq!(world.block(pos).get(MOISTURE), Some(expected), "{biome}");
            }
        });
    }

    #[test]
    fn structure_spawns_use_saved_piece_and_full_bounds() {
        use glowberry_data::spawns::Category;
        use glowberry_nbt::{Compound, Tag};

        scratch_world("structure-spawns", |world| {
            let origin = ChunkPos { x: 0, z: 0 };
            let destination = ChunkPos { x: 1, z: 0 };
            let inside = BlockPos::new(17, -60, 4);
            let outside_piece = BlockPos::new(20, -60, 4);
            let start = Compound::new().with(
                "Children",
                vec![Tag::compound(
                    Compound::new().with("BB", Tag::int_array(vec![16, -61, 3, 18, -59, 5])),
                )],
            );
            for (id, spawn, padded) in [
                ("minecraft:trial_chambers", None, false),
                ("minecraft:swamp_hut", Some("minecraft:witch"), false),
                (
                    "minecraft:pillager_outpost",
                    Some("minecraft:pillager"),
                    true,
                ),
            ] {
                storage::set_structure_start(
                    world.chunks.get_mut(&origin).unwrap(),
                    id,
                    start.clone(),
                );
                storage::set_structure_references(
                    world.chunks.get_mut(&destination).unwrap(),
                    id,
                    &[(0, 0)],
                );
                let list = world.spawn_override(inside, Category::Monster).unwrap();
                assert_eq!(list.entries.first().map(|entry| entry.entity.name()), spawn);
                assert_eq!(
                    world
                        .spawn_override(outside_piece, Category::Monster)
                        .is_some(),
                    padded
                );
                storage::set_structure_references(
                    world.chunks.get_mut(&destination).unwrap(),
                    id,
                    &[],
                );
            }
        });
    }

    #[test]
    fn structure_spawn_bounds_match_piece_and_full_ranges_across_starts() {
        use glowberry_nbt::Tag;

        // More starts than slots, each with two pieces separated by a gap.
        let starts = [0, 1, 2, 3, 4, 5].map(|offset| {
            let piece = |lo, hi| {
                Tag::compound(Compound::new().with(
                    "BB",
                    Tag::int_array([lo + offset, -61, 3, hi + offset, -59, 5]),
                ))
            };
            Compound::new().with(
                "Children",
                vec![piece(16, 18), piece(90, 80), piece(24, 26)],
            )
        });
        crate::checks::compare(
            0..16,
            |rng| {
                (0..32)
                    .map(|_| rng.below(starts.len() as u32) as usize)
                    .collect()
            },
            |_| Vec::new(),
            |visits| {
                let mut cache = SpawnBoundsCache::default();
                for &index in visits {
                    let start = &starts[index];
                    // Start some scans inside the first piece before asking for the whole box.
                    for x in std::iter::once(18).chain(3..=44) {
                        let local = x - index as i32;
                        let expected = [
                            matches!(local, 16..=18 | 24..=26),
                            (16..=26).contains(&local),
                            (4..=38).contains(&local),
                        ];
                        let actual = [
                            SpawnBounds::Piece,
                            SpawnBounds::Full { padding: 0 },
                            SpawnBounds::Full { padding: 12 },
                        ]
                        .map(|rule| cache.contains(start, &rule, [x, -60, 4]));
                        if actual != expected {
                            return Err(format!(
                                "start {index} at x={x}, got {actual:?}, expected {expected:?}"
                            ));
                        }
                    }
                }
                Ok(())
            },
        );
    }

    /// A new world lights its chunks before they can be sent, a placed torch
    /// lights up on the next tick, and the change becomes a light update.
    /// A chest keeps its contents through a change of state but not a
    /// change of block, as `/setblock` over a chest leaves nothing behind.
    #[test]
    fn replacing_a_block_removes_its_block_entity() {
        use crate::block_entity::{BlockEntityData, StorageBlockEntity, StorageKind};
        use glowberry_data::BlockId;

        let dir = std::env::temp_dir().join(format!("glowberry-be-world-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let config = Config {
            world: dir.clone(),
            level_type: LevelType::Flat,
            generate_structures: false,
            inline_io: true,
            ..Config::default()
        };
        let mut world = World::open(&config).unwrap();
        load_all(&mut world, &[ChunkPos { x: 0, z: 0 }]);
        let pos = BlockPos { x: 1, y: -60, z: 1 };
        let chest = BlockId::from_name("minecraft:chest")
            .unwrap()
            .default_state();
        world.set_block(pos, chest);
        world.set_block_entity(
            pos,
            BlockEntityData::Storage(StorageBlockEntity::new(StorageKind::Chest)),
        );
        let turned = BlockState(chest.0 + 1);
        assert_eq!(turned.block(), chest.block());
        world.set_block(pos, turned);
        assert!(world.block_entity(pos).is_some());
        let stone = BlockId::from_name("minecraft:stone")
            .unwrap()
            .default_state();
        world.set_block(pos, stone);
        assert!(world.block_entity(pos).is_none());
        drop(world);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn chunks_are_lit_and_edits_relight() {
        let dir =
            std::env::temp_dir().join(format!("glowberry-light-world-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let config = Config {
            world: dir.clone(),
            level_type: LevelType::Flat,
            generate_structures: false,
            inline_io: true,
            ..Config::default()
        };
        let mut world = World::open(&config).unwrap();
        let positions: Vec<_> = (-1..=1)
            .flat_map(|x| (-1..=1).map(move |z| ChunkPos { x, z }))
            .collect();
        load_all(&mut world, &positions);
        let center = world.chunk(ChunkPos { x: 0, z: 0 }).unwrap();
        assert!(center.light.is_lit());
        // One sparse layer for the section holding the surface, with no
        // mixed cubes; every other layer is uniform. Within the budget in
        // docs/memory.md.
        let bytes = size_of::<glowberry_light::ChunkLight>() + center.light.heap_bytes();
        assert!(bytes <= 1800, "{bytes} bytes of light in a flat chunk");
        // Classic flat: grass at y -61, open sky from -60 up.
        assert_eq!(center.light.level(Channel::Sky, 3, -60, 3), 15);
        assert_eq!(center.light.level(Channel::Sky, 3, -61, 3), 0);
        // Chunks that arrived on different ticks lit into each other.
        world.light_updates(|_| true);

        assert_eq!(
            world.set_block(BlockPos::new(5, -60, 5), block::TORCH),
            Some(block::AIR)
        );
        // A held chunk keeps both edits before the tick and unsent masks
        // afterwards, even though only the former count as lighting work.
        world.release_idle_light();
        world.tick();
        world.release_idle_light();
        let center = world.chunk(ChunkPos { x: 0, z: 0 }).unwrap();
        assert_eq!(center.light.level(Channel::Block, 5, -60, 5), 14);
        assert_eq!(center.light.level(Channel::Block, 5, -59, 7), 11);
        // Torch light reaches 13 blocks: into the four chunks beside this one
        // and the one north-west, which is 12 steps from the torch.
        let mut updated: Vec<_> = world
            .light_updates(|_| true)
            .into_iter()
            .map(|(pos, _)| (pos.x, pos.z))
            .collect();
        updated.sort_unstable();
        assert_eq!(
            updated,
            [(-1, -1), (-1, 0), (0, -1), (0, 0), (0, 1), (1, 0)]
        );

        // Saving preserves the light; settled face bits stay in memory only.
        let center = world.chunk(ChunkPos { x: 0, z: 0 }).unwrap();
        assert_eq!(center.light.settled_faces(), 0b1111);
        let data = storage::save(ChunkPos { x: 0, z: 0 }, center, 0);
        assert!(data.light_on);
        let loaded = storage::load(data, Height::OVERWORLD).unwrap();
        assert!(loaded.light.is_lit());
        assert_eq!(loaded.light.settled_faces(), 0);
        for y in [-62, -61, -60, -59, -50, 0, 319] {
            for channel in Channel::BOTH {
                assert_eq!(
                    loaded.light.level(channel, 5, y, 7),
                    center.light.level(channel, 5, y, 7),
                    "{channel:?} at y {y}"
                );
            }
        }

        world.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    pub(super) fn temp_world(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("glowberry-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    /// Ticks until every chunk in `positions` has arrived.
    #[track_caller]
    pub(super) fn load_all(world: &mut World, positions: &[ChunkPos]) {
        let mut wait = wait::Wait::new("the chunks");
        // Ask for all of them before the first tick, not up to the first gap.
        while positions
            .iter()
            .filter(|&&p| world.chunk(p).is_none())
            .count()
            > 0
        {
            wait.on_world(world);
            world.tick();
        }
    }

    /// A chunk vanilla dumped, as `GLOWBERRY_WORLDGEN_REF` holds them (see the
    /// terrain crate's README). Only its biomes are read: carvers have
    /// changed the blocks since.
    struct Reference {
        seed: i64,
        pos: ChunkPos,
        values: Vec<u16>,
    }

    impl Reference {
        fn all(dir: &Path) -> Vec<Self> {
            let index = fs::read_to_string(dir.join("chunks.txt")).unwrap();
            index
                .lines()
                .map(|line| {
                    let fields: Vec<&str> = line.split(' ').collect();
                    let [_, seed, x, z, _, _, file] = fields[..] else {
                        panic!("bad line: {line}");
                    };
                    let bytes = fs::read(dir.join(file)).unwrap();
                    let values = bytes
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|pair| u16::from_be_bytes(*pair))
                        .collect();
                    Self {
                        seed: seed.parse().unwrap(),
                        pos: ChunkPos {
                            x: x.parse().unwrap(),
                            z: z.parse().unwrap(),
                        },
                        values,
                    }
                })
                .collect()
        }

        /// An index into `biomes.txt`, by quart cell from the bottom.
        fn biome(&self, x: usize, y: usize, z: usize) -> u16 {
            self.values[(y * 4 + z) * 4 + x]
        }
    }

    /// Chunks generated through the server, on the worldgen threads and
    /// packed into its storage, hold the terrain stage's chunk with its
    /// decoration, and vanilla's biomes where `GLOWBERRY_WORLDGEN_REF` has
    /// its dumps. Which blocks decoration changes depends on the order
    /// neighbours were decorated in, so of the blocks only bedrock, which
    /// nothing replaces, must match exactly. The biomes check that each
    /// chunk and section is where it should be.
    #[test]
    fn generated_chunks_match_worldgen_and_vanilla() {
        const SEED: i64 = 0;
        let dir = temp_world("generated");
        let config = Config {
            world: dir.clone(),
            level_type: LevelType::Normal,
            seed: Some(SEED),
            worldgen_threads: 2,
            ..Config::default()
        };
        let mut world = World::open(&config).unwrap();
        let references: Vec<_> = std::env::var_os("GLOWBERRY_WORLDGEN_REF")
            .map(|dir| Reference::all(Path::new(&dir)))
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.seed == SEED)
            .collect();
        let biome_ids: Vec<u16> = std::env::var_os("GLOWBERRY_WORLDGEN_REF")
            .map(|dir| {
                let names = fs::read_to_string(Path::new(&dir).join("biomes.txt")).unwrap();
                let registry = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome");
                let registry = registry.unwrap();
                names
                    .lines()
                    .map(|name| registry.id_of(name).unwrap() as u16)
                    .collect()
            })
            .unwrap_or_default();
        let mut positions = vec![ChunkPos { x: 0, z: 0 }, ChunkPos { x: -3, z: 5 }];
        positions.extend(references.iter().map(|r| r.pos));
        load_all(&mut world, &positions);

        let overworld = Overworld::new(SEED, true);
        let mut scratch = glowberry_terrain::Scratch::default();
        for &pos in &positions {
            let expected = overworld.terrain(&mut scratch, pos);
            let chunk = world.chunk(pos).unwrap();
            assert!(chunk.light.is_lit());
            for (index, (section, ours)) in
                expected.sections.iter().zip(&chunk.sections).enumerate()
            {
                for i in 0..4096 {
                    let (ours, terrain) = (ours.blocks.get(i), section.blocks.get(i));
                    if terrain == block::BEDROCK {
                        assert_eq!(ours, terrain, "{pos:?} section {index}");
                    }
                }
                for i in 0..4096 {
                    assert_eq!(
                        ours.biomes.get(i),
                        section.biomes.get(i),
                        "{pos:?} section {index}"
                    );
                }
            }
        }
        // Carvers change the blocks vanilla dumped, but not the biomes. Each
        // block whose zoom picks a cell of its own chunk has that cell's biome.
        let generator = glowberry_terrain::Generator::new(SEED);
        let min_y = chunk::MIN_Y;
        for reference in &references {
            let chunk = world.chunk(reference.pos).unwrap();
            for i in 0..16 * 16 * 384 {
                let (x, z, y) = (i & 15, i >> 4 & 15, min_y + (i >> 8) as i32);
                let at = [
                    reference.pos.x * 16 + x as i32,
                    y,
                    reference.pos.z * 16 + z as i32,
                ];
                let [qx, qy, qz] = generator.biome_cell(at[0], at[1], at[2]);
                if qx >> 2 != reference.pos.x || qz >> 2 != reference.pos.z {
                    continue;
                }
                let qy = (qy - (min_y >> 2)).clamp(0, 95) as usize;
                let theirs =
                    biome_ids[usize::from(reference.biome(qx as usize & 3, qy, qz as usize & 3))];
                assert_eq!(chunk.biome(x, y, z), theirs, "{:?}", reference.pos);
            }
        }
        if references.is_empty() {
            eprintln!("GLOWBERRY_WORLDGEN_REF unset: checked against glowberry-terrain only");
        }
        world.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    /// A new world writes its generator and seed as vanilla does, and opening
    /// it again goes by them, not by the settings.
    #[test]
    fn worlds_keep_their_generator() {
        let dir = temp_world("keeps-generator");
        let normal = Config {
            world: dir.clone(),
            level_type: LevelType::Normal,
            seed: Some(42),
            ..Config::default()
        };
        let world = World::open(&normal).unwrap();
        assert!(!world.is_flat());
        // Vanilla's spawn for seed 42.
        assert_eq!(world.spawn().pos, [-32, 71, 0]);
        world.shutdown();
        let settings = WorldGenSettings::read(&dir).unwrap().unwrap();
        assert_eq!(settings.seed(), Some(42));

        let flat = Config {
            level_type: LevelType::Flat,
            seed: Some(7),
            ..normal.clone()
        };
        let world = World::open(&flat).unwrap();
        assert!(!world.is_flat(), "the world was made normal");
        world.shutdown();

        // A world from before Glowberry wrote the file is flat.
        fs::remove_file(dir.join("data/minecraft/world_gen_settings.dat")).unwrap();
        let world = World::open(&normal).unwrap();
        assert!(world.is_flat());
        world.shutdown();
        fs::remove_dir_all(&dir).unwrap();

        let world = World::open(&flat).unwrap();
        assert!(world.is_flat());
        assert_eq!(world.spawn().pos, [0, -60, 0]);
        world.shutdown();
        let settings = WorldGenSettings::read(&dir).unwrap().unwrap();
        assert_eq!(settings.seed(), Some(7));
        let generator = settings.overworld().unwrap();
        assert_eq!(generator.str("type"), Some("minecraft:flat"));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A server killed between writing the generator settings and `level.dat`
    /// goes on with the world it began.
    #[test]
    fn a_cut_short_creation_keeps_its_generator() {
        let dir = temp_world("cut-short");
        let config = |level_type, seed| Config {
            world: dir.clone(),
            level_type,
            seed: Some(seed),
            inline_io: true,
            ..Config::default()
        };
        World::open(&config(LevelType::Debug, 901))
            .unwrap()
            .shutdown();
        for file in ["level.dat", "level.dat_old"] {
            let _ = fs::remove_file(dir.join(file));
        }
        let world = World::open(&config(LevelType::Flat, 777)).unwrap();
        assert!(world.is_debug());
        assert_eq!(world.state().seed, 901);
        world.shutdown();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn generated_world_light_matches_fresh_relight() {
        use glowberry_light::{Channel, ChunkLight, LightWorld, Relighter};

        struct Fresh(HashMap<ChunkPos, Chunk>);

        impl LightWorld for Fresh {
            type Chunk = Chunk;
            fn chunk(&self, x: i32, z: i32) -> Option<&Chunk> {
                self.0.get(&ChunkPos { x, z })
            }
            fn chunk_mut(&mut self, x: i32, z: i32) -> Option<&mut Chunk> {
                self.0.get_mut(&ChunkPos { x, z })
            }
        }

        fn positions(radius: i32, spiral: bool) -> Vec<ChunkPos> {
            let mut out: Vec<_> = (-radius..=radius)
                .flat_map(|z| (-radius..=radius).map(move |x| ChunkPos { x, z }))
                .collect();
            if spiral {
                out.sort_by_key(|p| p.x.abs().max(p.z.abs()));
            }
            out
        }

        // Check several seeds, worker counts, load orders and structure settings
        // against a fresh Relighter over the exact same finished blocks.
        // Seeds 1, 7 and 31337 cover promotion-time darkening (unsupported glow
        // lichen removed by `finish_generated_shapes` in neighbours); diagonal
        // `BorderFaces` seeding for population is checked by the real-worldgen
        // replay in `world::population::tests`.
        let radius = std::env::var("GLOWBERRY_FRESH_LIGHT_RADIUS")
            .ok()
            .and_then(|v| v.parse::<i32>().ok())
            .unwrap_or(5);
        let compare = radius - 2;
        let cases = [
            (1i64, 1usize, false, false),
            (1, 2, false, false),
            (7, 1, false, false),
            (7, 2, false, false),
            (31337, 1, false, false),
            (31337, 2, false, false),
            (42, 1, false, false),
            (42, 2, false, true),
            (2024, 3, true, false),
            (12345, 2, true, false),
        ];
        for (seed, threads, spiral, structures) in cases {
            let dir = temp_world(&format!(
                "fresh-light-{seed}-{threads}-{spiral}-{structures}"
            ));
            let mut world = World::open(&Config {
                world: dir.clone(),
                level_type: LevelType::Normal,
                generate_structures: structures,
                worldgen_threads: threads,
                seed: Some(seed),
                ..Config::default()
            })
            .unwrap();
            for pos in positions(radius, spiral) {
                world.chunk(pos);
            }
            world.wait_for_chunks();
            for _ in 0..5 {
                world.tick();
            }

            let height = world.chunk(ChunkPos { x: 0, z: 0 }).unwrap().light.height();
            let mut fresh = Fresh(HashMap::new());
            let mut engine = Relighter::new(height);
            for pos in positions(radius, false) {
                let mut chunk = world.chunk(pos).unwrap().clone();
                chunk.light = ChunkLight::new(height);
                fresh.0.insert(pos, chunk);
                engine.chunk_loaded(pos.x, pos.z);
            }
            engine.drain(&mut fresh);

            let (min_y, max_y) = (
                height.min_light_y(),
                height.min_light_y() + 16 * height.light_sections() as i32,
            );
            let mut diffs = 0usize;
            let mut first = None;
            for pos in positions(compare, false) {
                let actual = &world.chunk(pos).unwrap().light;
                let expected = &fresh.0[&pos].light;
                for y in min_y..max_y {
                    for z in 0..16 {
                        for x in 0..16 {
                            for channel in Channel::BOTH {
                                let got = actual.level(channel, x, y, z);
                                let want = expected.level(channel, x, y, z);
                                if got != want {
                                    diffs += 1;
                                    if first.is_none() {
                                        first = Some(format!(
                                            "{channel:?} at {} {y} {}: world={got} fresh={want}",
                                            pos.x * 16 + x as i32,
                                            pos.z * 16 + z as i32
                                        ));
                                    }
                                }
                            }
                        }
                    }
                }
            }
            world.shutdown();
            let _ = fs::remove_dir_all(&dir);
            assert_eq!(
                diffs, 0,
                "seed={seed} threads={threads} spiral={spiral} structures={structures} radius={radius}: {diffs} voxel diffs (first: {first:?})"
            );
        }
    }
}
