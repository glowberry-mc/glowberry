//! Where structures start: which chunks, and which structure of a set.
//!
//! Everything here was fitted to `tools/structure-probe starts` dumps of
//! several seeds, 512 chunks square each:
//!
//! - A random spread set cuts the world into squares of `spacing` chunks
//!   and puts one possible start in each, seeded from the square, the world
//!   seed and the set's salt.
//! - Buried treasure has a square per chunk and keeps one start in a
//!   hundred, on a roll seeded from the chunk and a fixed salt.
//! - A structure then starts if the biome at its own reference point is in
//!   its biome tag, and if its own checks on the ground pass.
//!
//! A start is a pure function of the world seed and the terrain's estimate,
//! so nothing is stored to find it again: a small cache saves working the
//! same one out for every chunk near it.

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use glowberry_data::{TagKey, tags};
use glowberry_features::{decoration::Heightmap, random::CarverRandom};
use glowberry_terrain::{Estimate, StructureDensity};

use crate::{
    bake,
    definition::{Biomes, Kind, Reduction, Set, Spread},
    pieces,
    rings::Rings,
    start::{Bounds, Start},
};

/// About as far out as vanilla looks at a chunk, well past the edge of the
/// world. A command can search from the last integer.
const FURTHEST: i32 = 2_097_000;

/// What a start may ask about ground that hasn't been generated yet.
pub trait Terrain {
    /// One above the highest block the terrain's estimate of a column has
    /// for a worldgen heightmap.
    fn height(&self, heightmap: Heightmap, x: i32, z: i32) -> i32;
    /// The biome source's biome for a 4 by 4 by 4 cell, as a network id.
    fn biome(&self, cell: [i32; 3]) -> u16;
    /// Within a scan, the previous climate entry settles exact ties.
    fn biome_with_previous(&self, cell: [i32; 3], _last: &mut Option<u16>) -> u16 {
        self.biome(cell)
    }
    /// The only biome of a world with one, such as a flat world.
    fn single_biome(&self) -> Option<u16> {
        None
    }
    fn sea_level(&self) -> i32;
    fn min_y(&self) -> i32 {
        glowberry_features::value::OVERWORLD.min_y
    }
    /// Underground layouts use the generator's own floor before clipping
    /// its range to the dimension.
    fn generator_min_y(&self) -> i32 {
        self.min_y()
    }
    /// The highest block the terrain's generator fills.
    fn top_y(&self) -> i32 {
        glowberry_features::value::OVERWORLD.max_y
    }
    /// A flat world's layers can start below its generation range.
    fn column_bottom(&self) -> i32 {
        self.min_y()
    }
    /// The terrain's estimate of a whole column, from the bottom of the
    /// world up.
    fn column(&self, x: i32, z: i32) -> Box<[Estimate]>;
    /// Whether a biome is cold enough at a block for water to freeze.
    fn is_cold(&self, biome: u16, block: [i32; 3]) -> bool;
    /// Conservative check of whether any height in quart column `(qx, qz)` can
    /// produce a biome in `allowed`. Returning `true` falls back to exact checks.
    fn column_may_have_biome(&self, _qx: i32, _qz: i32, _allowed: TagKey) -> bool {
        true
    }
    /// Whether every quart cell in `[min[0]..=max[0]] x [min[1]..=max[1]] x
    /// [min[2]..=max[2]]` lies in `allowed`, checked in `(qz, qy, qx)` order.
    fn all_biomes_in_box(&self, min: [i32; 3], max: [i32; 3], allowed: TagKey) -> bool {
        let mut last = None;
        for qz in min[2]..=max[2] {
            for qy in min[1]..=max[1] {
                for qx in min[0]..=max[0] {
                    if !allowed.contains(self.biome_with_previous([qx, qy, qz], &mut last)) {
                        return false;
                    }
                }
            }
        }
        true
    }
}

/// Candidate slots across all shards, including rejected starts.
const CACHE: usize = 2048;
/// Soft per-dimension limit while workers publish starts concurrently.
const CACHED_PIECES: usize = 8192;
/// Shards for the start cache, keeping concurrent worker lookups uncontended.
const SHARDS: usize = 64;
const SHARD_ENTRIES: usize = CACHE / SHARDS;

/// Vanilla keeps a structure's pieces within this many chunks of its start.
const REACH: i32 = 8;

type CacheKey = (u16, i32, i32);

fn shard_of((set, x, z): CacheKey) -> usize {
    let mix = u64::from(set).wrapping_mul(0x9e37_79b9_7f4a_7c15)
        ^ u64::from(x as u32).wrapping_mul(0x517c_c1b7_2722_0a95)
        ^ u64::from(z as u32).wrapping_mul(0x85eb_ca6b_c2b2_ae35);
    ((mix ^ (mix >> 32)) as usize) & (SHARDS - 1)
}

/// Coordinates concurrent workers that miss on the same structure candidate so
/// only one thread computes the start while others wait for its result.
struct InFlight {
    result: Mutex<Option<Option<Arc<Start>>>>,
    ready: Condvar,
}

impl InFlight {
    fn new() -> Self {
        Self {
            result: Mutex::new(None),
            ready: Condvar::new(),
        }
    }

    fn wait(&self) -> Option<Arc<Start>> {
        let mut guard = self.result.lock().expect("no panics hold it");
        while guard.is_none() {
            guard = self.ready.wait(guard).expect("no panics hold it");
        }
        guard.as_ref().expect("resolved above").clone()
    }

    fn resolve(&self, value: Option<Arc<Start>>) {
        let mut guard = self.result.lock().expect("no panics hold it");
        *guard = Some(value);
        self.ready.notify_all();
    }
}

enum Slot {
    Pending(Arc<InFlight>),
    Ready(Option<Arc<Start>>),
}

#[derive(Default)]
struct Shard {
    slots: Mutex<Slots>,
    /// Lowest eviction ticket, or zero. A hint checked again under the lock.
    first_ticket: AtomicUsize,
}

#[derive(Default)]
struct Slots {
    entries: HashMap<CacheKey, Slot>,
    /// Ready entries in insertion order. Only starts with pieces get a ticket.
    order: VecDeque<(CacheKey, usize)>,
}

impl Slots {
    fn first_ticket(&self) -> usize {
        self.order
            .iter()
            .map(|&(_, ticket)| ticket)
            .filter(|&ticket| ticket != 0)
            .min()
            .unwrap_or(0)
    }

    fn evict(&mut self, index: usize, total: &AtomicUsize) {
        let (key, _) = self.order.remove(index).expect("ready entry");
        if let Some(Slot::Ready(Some(start))) = self.entries.remove(&key) {
            total.fetch_sub(start.pieces.len(), Ordering::Relaxed);
        }
    }
}

struct SpreadSet {
    index: u16,
    spread: Spread,
    reach: i32,
    adapted: bool,
}

/// One dimension's structures for one world seed.
pub struct Structures {
    seed: i64,
    /// For each structure, the tag of the biomes it may start in:
    /// none for a structure of another dimension.
    biomes: Box<[Option<TagKey>]>,
    /// Enabled spread sets with precomputed reach and terrain-adaptation flags.
    sets: Vec<SpreadSet>,
    rings: Vec<(u16, Rings)>,
    has_adapted: bool,
    /// Whether structures start whose pieces place nothing yet.
    unbuilt: bool,
    shards: Box<[Shard; SHARDS]>,
    next_piece: AtomicUsize,
    total_pieces: AtomicUsize,
}

/// The cells `ring` steps from the middle one, in X then Z order.
fn perimeter(ring: i32) -> impl Iterator<Item = (i32, i32)> {
    (-ring..=ring).flat_map(move |x| {
        let step = if x.abs() == ring { 1 } else { 2 * ring };
        (-ring..=ring)
            .step_by(step.max(1) as usize)
            .map(move |z| (x, z))
    })
}

fn in_nether(tag: TagKey) -> bool {
    let nether = tags::worldgen_biome::IS_NETHER;
    tag.ids().iter().any(|&biome| nether.contains(biome))
}

impl Terrain for glowberry_terrain::End {
    fn height(&self, _: Heightmap, x: i32, z: i32) -> i32 {
        self.base_column(x, z)
            .iter()
            .rposition(|b| matches!(b, Estimate::Solid))
            .map_or(0, |y| y as i32 + 1)
    }
    fn biome(&self, [x, _, z]: [i32; 3]) -> u16 {
        self.biome_at_quart(x, z)
    }
    fn column_may_have_biome(&self, x: i32, z: i32, tag: TagKey) -> bool {
        tag.contains(self.biome_at_quart(x, z))
    }
    fn sea_level(&self) -> i32 {
        0
    }
    fn min_y(&self) -> i32 {
        0
    }
    fn top_y(&self) -> i32 {
        127
    }
    fn column(&self, x: i32, z: i32) -> Box<[Estimate]> {
        Box::new(self.base_column(x, z))
    }
    fn is_cold(&self, _: u16, _: [i32; 3]) -> bool {
        false
    }
}

fn in_end(tag: TagKey) -> bool {
    tag.ids()
        .iter()
        .any(|&biome| tags::worldgen_biome::IS_END.contains(biome))
}

fn in_overworld(tag: TagKey) -> bool {
    !tag.ids().is_empty() && !in_nether(tag) && !in_end(tag)
}

impl Structures {
    /// The structures this crate places block for block. A world never
    /// gets a start it can't build: vanilla would take the saved start as
    /// done and leave the structure out for good.
    pub fn overworld(seed: i64) -> Self {
        Self::new(seed, seed, false, in_overworld)
    }

    pub fn listed_biomes(seed: i64, ids: &[u16]) -> Self {
        Self::new(seed, seed, false, |tag| {
            ids.iter().any(|&id| tag.contains(id))
        })
    }

    /// The structures of a world with one biome everywhere.
    pub fn single_biome(seed: i64, biome: u16) -> Self {
        Self::new(seed, seed, false, |tag| tag.contains(biome))
    }

    /// The structures of a flat world: every set `biome` allows, or only
    /// those also named in `sets`. Flat worlds place their strongholds the
    /// same whatever the seed.
    pub fn flat(seed: i64, biome: u16, sets: Option<&[Box<str>]>) -> Self {
        let mut structures = Self::new(seed, 0, false, |tag| tag.contains(biome));
        if let Some(sets) = sets {
            let named = |set: u16| {
                let id = bake::set(usize::from(set)).id;
                sets.iter().any(|name| **name == *id)
            };
            structures.sets.retain(|set| named(set.index));
            structures.rings.retain(|(set, _)| named(*set));
        }
        structures
    }

    /// Whether nothing can ever start.
    pub fn is_empty(&self) -> bool {
        self.sets.is_empty() && self.rings.is_empty()
    }

    /// The ids of the sets that can start something here.
    pub fn sets(&self) -> impl Iterator<Item = &'static str> {
        let rings = self.rings.iter().map(|(index, _)| *index);
        self.sets
            .iter()
            .map(|set| set.index)
            .chain(rings)
            .map(|index| bake::set(usize::from(index)).id)
    }

    /// Only sets with biomes on the End islands.
    pub fn end(seed: i64) -> Self {
        Self::new(seed, seed, false, in_end)
    }

    /// The Nether's structures, under the same rule.
    pub fn nether(seed: i64) -> Self {
        Self::new(seed, seed, false, in_nether)
    }

    /// Every overworld structure whose start is worked out, placed or not,
    /// for checking starts against vanilla.
    pub fn with_unbuilt(seed: i64) -> Self {
        Self::new(seed, seed, true, in_overworld)
    }

    /// As [`Self::with_unbuilt`], for the Nether.
    pub fn nether_with_unbuilt(seed: i64) -> Self {
        Self::new(seed, seed, true, in_nether)
    }

    /// `has_any` says whether the dimension has any of a tag's biomes. A
    /// structure without one could never pass its biome check here, so it
    /// is left with no biomes and never worked out.
    fn new(seed: i64, ring_seed: i64, unbuilt: bool, has_any: impl Fn(TagKey) -> bool) -> Self {
        let biomes: Box<[Option<TagKey>]> = bake::structures()
            .map(|structure| match (structure.kind(), structure.biomes()) {
                (Kind::Unsupported, _) => None,
                (_, Biomes::Tag(tag)) => has_any(tag).then_some(tag),
                (_, Biomes::List(_)) => panic!("{} lists its biomes", structure.id()),
            })
            .collect();
        let enabled = |set: &Set| {
            set.structures.iter().any(|member| {
                let structure = member.structure;
                let kind = bake::structure(usize::from(structure)).kind();
                biomes[usize::from(structure)].is_some() && (unbuilt || kind.is_placed())
            })
        };
        let mut sets = bake::sets()
            .enumerate()
            .filter_map(|(index, set)| {
                let spread = set.spread?;
                if !enabled(&set) {
                    return None;
                }
                let reach = if reaches_out(&set) { REACH } else { 0 };
                let adapted = set.structures.iter().any(|member| {
                    bake::structure(usize::from(member.structure))
                        .kind()
                        .adjusts_terrain()
                });
                Some(SpreadSet {
                    index: index as u16,
                    spread,
                    reach,
                    adapted,
                })
            })
            .collect::<Vec<_>>();
        sets.sort_unstable_by_key(|set| crate::registry_key(bake::set(usize::from(set.index)).id));
        let rings = bake::sets()
            .enumerate()
            .filter(|(_, set)| set.rings.is_some() && enabled(set))
            .map(|(index, set)| (index as u16, Rings::new(ring_seed, set.rings.unwrap())))
            .collect();
        let has_adapted = bake::sets().filter(|set| enabled(set)).any(|set| {
            set.structures.iter().any(|member| {
                let structure = member.structure;
                let kind = bake::structure(usize::from(structure)).kind();
                kind.is_placed()
                    && kind.adjusts_terrain()
                    && biomes[usize::from(structure)].is_some()
            })
        });
        Self {
            seed,
            biomes,
            sets,
            rings,
            has_adapted,
            unbuilt,
            shards: Box::new(std::array::from_fn(|_| Shard::default())),
            next_piece: AtomicUsize::new(1),
            total_pieces: AtomicUsize::new(0),
        }
    }

    /// Drops every set none of whose structures `keep` wants by id, so a
    /// check of a few structures doesn't work out the rest.
    pub fn keeping(mut self, keep: impl Fn(&str) -> bool) -> Self {
        let wanted = |set: u16| {
            bake::set(usize::from(set))
                .structures
                .iter()
                .any(|member| keep(bake::structure(usize::from(member.structure)).id()))
        };
        self.sets.retain(|set| wanted(set.index));
        self.rings.retain(|(set, _)| wanted(*set));
        self
    }

    /// The chunk `set` may start a structure in, within the grid square
    /// holding `chunk`.
    fn candidate(&self, spread: &Spread, chunk: (i32, i32)) -> (i32, i32) {
        let square = (
            chunk.0.div_euclid(spread.spacing),
            chunk.1.div_euclid(spread.spacing),
        );
        if spread.spacing == 1 {
            return square;
        }
        let mut random = CarverRandom::new(
            i64::from(square.0)
                .wrapping_mul(341_873_128_712)
                .wrapping_add(i64::from(square.1).wrapping_mul(132_897_987_541))
                .wrapping_add(self.seed)
                .wrapping_add(i64::from(spread.salt)),
        );
        let range = spread.spacing - spread.separation;
        let mut offset = || {
            if spread.triangular {
                (random.below(range) + random.below(range)) / 2
            } else {
                random.below(range)
            }
        };
        let (x, z) = (offset(), offset());
        (square.0 * spread.spacing + x, square.1 * spread.spacing + z)
    }

    /// Whether `chunk` is one a set may start in.
    fn is_candidate(&self, spread: &Spread, chunk: (i32, i32)) -> bool {
        self.candidate(spread, chunk) == chunk && self.passes_frequency_and_exclusion(spread, chunk)
    }

    /// Frequency and exclusion checks for a chunk already known to be its grid
    /// square's candidate.
    fn passes_frequency_and_exclusion(&self, spread: &Spread, chunk: (i32, i32)) -> bool {
        let passes_frequency = match spread.reduction {
            Reduction::Default => true,
            Reduction::Regional => {
                let region = (chunk.0 >> 4) ^ (chunk.1 >> 4).wrapping_shl(4);
                let mut random = CarverRandom::new(i64::from(region) ^ self.seed);
                random.next_i32();
                random.below(spread.frequency.recip() as i32) == 0
            }
            Reduction::Salted => {
                let mut random = CarverRandom::new(
                    i64::from(chunk.0)
                        .wrapping_mul(341_873_128_712)
                        .wrapping_add(i64::from(chunk.1).wrapping_mul(132_897_987_541))
                        .wrapping_add(self.seed)
                        .wrapping_add(10_387_320),
                );
                random.next_f32() < spread.frequency
            }
            Reduction::ChunkSeed => {
                let mut random = CarverRandom::default();
                random.chunk_seed(self.seed, chunk.0, chunk.1);
                random.next_f64() < f64::from(spread.frequency)
            }
        };
        passes_frequency
            && spread
                .exclusion
                .is_none_or(|(set, distance)| !self.candidate_near(set, chunk, distance))
    }

    fn candidate_near(&self, set: u16, (x, z): (i32, i32), distance: i32) -> bool {
        let spread = bake::set(usize::from(set))
            .spread
            .expect("baked exclusion grid");
        let start = |coord: i32| (coord - distance).div_euclid(spread.spacing);
        let end = |coord: i32| (coord + distance).div_euclid(spread.spacing);
        for cz in start(z)..=end(z) {
            for cx in start(x)..=end(x) {
                let chunk = self.candidate(&spread, (cx * spread.spacing, cz * spread.spacing));
                if (chunk.0 - x).abs() <= distance
                    && (chunk.1 - z).abs() <= distance
                    && self.is_candidate(&spread, chunk)
                {
                    return true;
                }
            }
        }
        false
    }

    fn start_at(
        &self,
        terrain: &impl Terrain,
        set_index: u16,
        chunk: (i32, i32),
    ) -> Option<Arc<Start>> {
        self.cached_start((set_index, chunk.0, chunk.1), || {
            let set = bake::set(usize::from(set_index));
            // An unbuilt structure still takes its square, as it does in
            // vanilla: no other member of the set starts in its place.
            self.choose(terrain, &set, chunk).filter(|start| {
                self.unbuilt
                    || bake::structure(usize::from(start.structure))
                        .kind()
                        .is_placed()
            })
        })
    }

    fn cached_start(
        &self,
        key: CacheKey,
        compute: impl FnOnce() -> Option<Start>,
    ) -> Option<Arc<Start>> {
        let shard_lock = &self.shards[shard_of(key)].slots;
        let in_flight = {
            let mut slots = shard_lock.lock().expect("no panics hold it");
            match slots.entries.get(&key) {
                Some(Slot::Ready(known)) => return known.clone(),
                Some(Slot::Pending(waiting)) => {
                    let waiting = Arc::clone(waiting);
                    drop(slots);
                    return waiting.wait();
                }
                None => {
                    let pending = Arc::new(InFlight::new());
                    slots
                        .entries
                        .insert(key, Slot::Pending(Arc::clone(&pending)));
                    pending
                }
            }
        };

        // Ensure waiters are always woken and the pending slot removed if computing panics.
        struct Cleanup<'a> {
            shard_lock: &'a Mutex<Slots>,
            key: CacheKey,
            in_flight: Option<Arc<InFlight>>,
        }
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                if let Some(in_flight) = self.in_flight.take() {
                    if let Ok(mut slots) = self.shard_lock.lock() {
                        slots.entries.remove(&self.key);
                    }
                    in_flight.resolve(None);
                }
            }
        }
        let mut cleanup = Cleanup {
            shard_lock,
            key,
            in_flight: Some(in_flight),
        };

        let start = compute().map(Arc::new);
        let over = self.insert_ready(key, start.clone());
        let in_flight = cleanup.in_flight.take().expect("pending slot");
        in_flight.resolve(start.clone());
        if over {
            self.trim_pieces();
        }
        start
    }

    /// Returns whether the dimension needs trimming after releasing the shard.
    fn insert_ready(&self, key: CacheKey, start: Option<Arc<Start>>) -> bool {
        let pieces = start.as_ref().map_or(0, |s| s.pieces.len());
        let adapted = start.as_ref().is_some_and(|s| {
            bake::structure(usize::from(s.structure))
                .kind()
                .adjusts_terrain()
        });
        let shard = &self.shards[shard_of(key)];
        let mut slots = shard.slots.lock().expect("no panics hold it");
        while slots.entries.len() >= SHARD_ENTRIES && !slots.order.is_empty() {
            slots.evict(0, &self.total_pieces);
        }
        let ticket = if pieces == 0 {
            0
        } else {
            // Normally evict in order of the last piece admitted. Terrain
            // shaping needs a layout before decoration asks for it again,
            // so let its ticket span one piece budget instead. After that
            // even a new single piece has a later ticket.
            let first = self.next_piece.fetch_add(pieces, Ordering::Relaxed);
            first.saturating_add(if adapted { CACHED_PIECES } else { pieces })
        };
        slots.entries.insert(key, Slot::Ready(start));
        slots.order.push_back((key, ticket));
        shard
            .first_ticket
            .store(slots.first_ticket(), Ordering::Release);
        pieces > 0
            && self.total_pieces.fetch_add(pieces, Ordering::Relaxed) + pieces > CACHED_PIECES
    }

    /// Two large starts in one shard can otherwise keep evicting each other
    /// while older starts elsewhere hold most of the dimension's budget.
    fn trim_pieces(&self) {
        // Bound retries even if another worker keeps taking the first ticket.
        for _ in 0..CACHE {
            if self.total_pieces.load(Ordering::Relaxed) <= CACHED_PIECES {
                break;
            }
            // Seeing a newer hint must also expose the pieces already evicted
            // from that shard when we recheck the total under another lock.
            let Some((ticket, shard)) = self
                .shards
                .iter()
                .map(|shard| (shard.first_ticket.load(Ordering::Acquire), shard))
                .filter(|&(ticket, _)| ticket != 0)
                .min_by_key(|&(ticket, _)| ticket)
            else {
                break;
            };
            let mut slots = shard.slots.lock().expect("no panics hold it");
            if self.total_pieces.load(Ordering::Relaxed) <= CACHED_PIECES {
                break;
            }
            if shard.first_ticket.load(Ordering::Relaxed) == ticket
                && let Some(index) = slots.order.iter().position(|&(_, t)| t == ticket)
            {
                slots.evict(index, &self.total_pieces);
                shard
                    .first_ticket
                    .store(slots.first_ticket(), Ordering::Release);
            }
        }
    }

    /// Tries a set's structures until one starts: the only one, or by
    /// weighted draws without replacement.
    fn choose(&self, terrain: &impl Terrain, set: &Set, chunk: (i32, i32)) -> Option<Start> {
        if let [member] = set.structures {
            return self.begin(terrain, member.structure, chunk);
        }
        let mut random = CarverRandom::default();
        random.chunk_seed(self.seed, chunk.0, chunk.1);
        let mut left = set.structures.to_vec();
        while !left.is_empty() {
            let total: i32 = left.iter().map(|member| member.weight).sum();
            let mut roll = random.below(total);
            let index = left
                .iter()
                .position(|member| {
                    roll -= member.weight;
                    roll < 0
                })
                .expect("the roll is below the total");
            let structure = left.remove(index).structure;
            if let Some(start) = self.begin(terrain, structure, chunk) {
                return Some(start);
            }
        }
        None
    }

    /// Starts one structure in `chunk` if its biome and ground allow.
    fn begin(&self, terrain: &impl Terrain, structure: u16, chunk: (i32, i32)) -> Option<Start> {
        let definition = bake::structure(usize::from(structure));
        let biomes = self.biomes[usize::from(structure)]?;
        let mut random = CarverRandom::default();
        random.chunk_seed(self.seed, chunk.0, chunk.1);
        let begun = pieces::begin_for_biomes(
            &definition.kind(),
            terrain,
            &mut random,
            chunk,
            self.seed,
            Some(biomes),
            |reference| {
                let cell = reference.map(|block| block >> 2);
                biomes.contains(terrain.biome(cell))
            },
        )?;
        Some(Start {
            structure,
            chunk,
            pieces: begun.pieces,
        })
    }

    /// A map searches successive squares of the placement grid. Within
    /// each perimeter it takes the first usable start in X then Z order.
    /// A tag can span several grids, as `#minecraft:dolphin_located` does.
    /// Each grid then offers one start per ring and the nearest is taken.
    ///
    /// Resume after a spent start. For jigsaws only check the root here.
    /// The caller checks saved starts before assembling a new village,
    /// then verifies that the chosen member of the set matches the tag.
    /// Resuming across several grids passes over the cells before the
    /// spent start in all of them.
    pub fn exploration_candidate(
        &self,
        terrain: &impl Terrain,
        from: (i32, i32),
        target: glowberry_data::villagers::MapTarget,
        checked: &mut usize,
    ) -> Option<(i32, i32)> {
        let sets: Vec<_> = self
            .sets
            .iter()
            .filter(|set| self.may_start(usize::from(set.index), target.structures))
            .collect();
        let skip = *checked;
        let mut index = 0;
        for ring in 0..=target.radius {
            let mut best: Option<(i64, (i32, i32), usize)> = None;
            for set in &sets {
                let cells = (8 * ring).max(1) as usize;
                let first = index;
                index += cells;
                if index <= skip {
                    continue;
                }
                let spacing = set.spread.spacing;
                let found = perimeter(ring)
                    .zip(first + 1..)
                    .filter(|&(_, index)| index > skip)
                    .find_map(|((x, z), index)| {
                        let cell = (from.0 + x * spacing, from.1 + z * spacing);
                        let chunk = self.candidate(&set.spread, cell);
                        let near = [chunk.0, chunk.1].map(|n| (-FURTHEST..=FURTHEST).contains(&n));
                        (near == [true; 2] && self.fits(terrain, set, chunk, target.structures))
                            .then_some((chunk, index))
                    });
                let Some((chunk, index)) = found else {
                    continue;
                };
                let (dx, dz) = (i64::from(chunk.0 - from.0), i64::from(chunk.1 - from.1));
                let distance = dx * dx + dz * dz;
                if best.is_none_or(|(least, ..)| distance < least) {
                    best = Some((distance, chunk, index));
                }
            }
            if let Some((_, chunk, index)) = best {
                *checked = index;
                return Some(chunk);
            }
        }
        *checked = index;
        None
    }

    /// Whether set `index` has one of `structures` that can start here.
    fn may_start(&self, index: usize, structures: &[&str]) -> bool {
        bake::set(index).structures.iter().any(|member| {
            self.biomes[usize::from(member.structure)].is_some()
                && structures.contains(&bake::structure(usize::from(member.structure)).id())
        })
    }

    fn fits(
        &self,
        terrain: &impl Terrain,
        set: &SpreadSet,
        chunk: (i32, i32),
        structures: &[&str],
    ) -> bool {
        if !self.passes_frequency_and_exclusion(&set.spread, chunk) {
            return false;
        }
        bake::set(usize::from(set.index))
            .structures
            .iter()
            .any(|member| {
                let i = usize::from(member.structure);
                let Some(tag) = self.biomes[i] else {
                    return false;
                };
                let definition = bake::structure(i);
                if !structures.contains(&definition.id()) {
                    return false;
                }
                match definition.kind() {
                    Kind::Jigsaw(settings) => {
                        pieces::jigsaw::fits(terrain, chunk, self.seed, settings, tag)
                    }
                    _ => self
                        .start_at(terrain, set.index, chunk)
                        .is_some_and(|start| structures.contains(&start.id())),
                }
            })
    }

    /// The chunk of the closest of `structures` that is placed in
    /// concentric rings around the origin, as strongholds are.
    pub fn nearest_in_rings(
        &self,
        terrain: &impl Terrain,
        from: [i32; 2],
        structures: &[&str],
    ) -> Option<(i32, i32)> {
        let (_, rings) = self
            .rings
            .iter()
            .find(|(set, _)| self.may_start(usize::from(*set), structures))?;
        let [x, z] = rings.nearest(from, terrain.single_biome(), |pos, last| {
            terrain.biome_with_previous(pos, last)
        })?;
        Some((x >> 4, z >> 4))
    }

    /// Block coordinates of the closest stronghold in this dimension.
    pub fn nearest_stronghold(&self, terrain: &impl Terrain, from: [i32; 2]) -> Option<[i32; 2]> {
        let (x, z) = self.nearest_in_rings(terrain, from, &["minecraft:stronghold"])?;
        Some([x * 16, z * 16])
    }

    /// Every structure that starts in `chunk`, in the registry's order.
    pub fn starts_in(&self, terrain: &impl Terrain, chunk: (i32, i32)) -> Vec<Arc<Start>> {
        let mut starts: Vec<Arc<Start>> = self
            .sets
            .iter()
            .filter_map(|set| {
                self.is_candidate(&set.spread, chunk)
                    .then(|| self.start_at(terrain, set.index, chunk))
                    .flatten()
            })
            .collect();
        for (set, rings) in &self.rings {
            starts.extend(
                rings
                    .near(terrain, chunk, 0)
                    .filter_map(|candidate| self.start_at(terrain, *set, candidate)),
            );
        }
        starts.sort_by_key(|start| start.rank());
        starts
    }

    /// Every structure whose box reaches into `chunk`, in the order vanilla
    /// places them: by step, then by registry order. These are the chunk's
    /// structure references.
    pub fn touching(&self, terrain: &impl Terrain, chunk: (i32, i32)) -> Vec<Arc<Start>> {
        self.find_touching(terrain, chunk, false)
    }

    fn find_touching(
        &self,
        terrain: &impl Terrain,
        chunk: (i32, i32),
        adapted: bool,
    ) -> Vec<Arc<Start>> {
        let column = Bounds::of_chunk(chunk);
        let mut starts = Vec::new();
        for set in &self.sets {
            if adapted && !set.adapted {
                continue;
            }
            let spread = &set.spread;
            let reach = set.reach;
            // One possible start for each grid square in reach.
            let squares = |from: i32| {
                (from - reach).div_euclid(spread.spacing)
                    ..=(from + reach).div_euclid(spread.spacing)
            };
            for square_z in squares(chunk.1) {
                for square_x in squares(chunk.0) {
                    let candidate = self.candidate(
                        spread,
                        (square_x * spread.spacing, square_z * spread.spacing),
                    );
                    if (candidate.0 - chunk.0).abs() > reach
                        || (candidate.1 - chunk.1).abs() > reach
                    {
                        continue;
                    }
                    if self.passes_frequency_and_exclusion(spread, candidate)
                        && let Some(start) = self.start_at(terrain, set.index, candidate)
                        && start.bounds().touches(&column)
                    {
                        starts.push(start);
                    }
                }
            }
        }
        for (set, rings) in &self.rings {
            for candidate in rings.near(terrain, chunk, REACH) {
                if let Some(start) = self.start_at(terrain, *set, candidate)
                    && start.bounds().touches(&column)
                {
                    starts.push(start);
                }
            }
        }
        starts.sort_by_key(|start| (start.step(), start.rank()));
        starts
    }

    /// The pieces and junctions that change the terrain before decoration.
    pub fn density(&self, terrain: &impl Terrain, chunk: (i32, i32)) -> Option<StructureDensity> {
        if !self.has_adapted {
            return None;
        }
        let starts = self.find_touching(terrain, chunk, true);
        if starts.is_empty() {
            return None;
        }
        let column = Bounds::of_chunk(chunk);
        let mut density = StructureDensity::default();
        for start in starts {
            start.add_density(column, &mut density);
        }
        Some(density)
    }
}

/// Whether any structure of a set can leave the chunk it starts in.
fn reaches_out(set: &Set) -> bool {
    set.structures.iter().any(|member| {
        !matches!(
            bake::structure(usize::from(member.structure)).kind(),
            Kind::BuriedTreasure
        )
    })
}

#[cfg(test)]
#[test]
fn spread_candidates_match_vanilla() {
    let Some(dir) = std::env::var_os("GLOWBERRY_STRUCTURE_PROBE") else {
        return;
    };
    let path = std::path::Path::new(&dir).join("candidates.txt");
    if !path.exists() {
        return;
    }
    let dump = std::fs::read_to_string(path).unwrap();
    let mut active = None;
    let mut tested = 0;
    for line in dump.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        let ["candidate", seed, name, x, z, passes] = fields.as_slice() else {
            continue;
        };
        let seed = seed.parse().unwrap();
        let active = active.get_or_insert_with(|| Structures::overworld(seed));
        if active.seed != seed {
            *active = Structures::overworld(seed);
        }
        let spread = bake::sets()
            .find(|set| set.id == *name)
            .unwrap()
            .spread
            .unwrap();
        let chunk = (x.parse().unwrap(), z.parse().unwrap());
        assert_eq!(active.candidate(&spread, chunk), chunk, "{name} {seed}");
        assert_eq!(
            active.is_candidate(&spread, chunk),
            passes.parse::<bool>().unwrap(),
            "{name} {seed} {chunk:?}"
        );
        tested += 1;
    }
    assert!(tested > 0, "no candidate samples");
    eprintln!("{tested} candidate placements checked");
}

#[cfg(test)]
#[test]
fn piece_pressure_keeps_recent_starts_in_the_same_shard() {
    use crate::{Piece, PieceKind};

    // Two trial chamber locations that repeatedly displaced each other.
    let recent = [(0, 17, 7), (0, 3, 136)];
    let shard = shard_of(recent[0]);
    assert_eq!(shard_of(recent[1]), shard);

    let structures = Structures::overworld(42);
    const PIECES: usize = 313;
    let insert = |key: CacheKey| {
        let chunk = (key.1, key.2);
        let _ = structures.cached_start(key, || {
            let piece = Piece {
                bounds: Bounds::of_chunk(chunk),
                kind: PieceKind::BuriedTreasure,
            };
            Some(Start {
                structure: 0,
                chunk,
                pieces: vec![piece; PIECES],
            })
        });
    };
    let capacity = CACHED_PIECES / PIECES;
    for key in (0..SHARDS as i32)
        .map(|x| (0, x, 0))
        .filter(|&key| shard_of(key) != shard)
        .take(capacity - 1)
    {
        insert(key);
    }
    for key in recent {
        insert(key);
    }
    assert_eq!(
        structures.total_pieces.load(Ordering::Relaxed),
        capacity * PIECES
    );
    for key in recent {
        structures
            .cached_start(key, || panic!("rebuilt {key:?}"))
            .unwrap();
    }
}

#[cfg(test)]
fn retained_pieces(structures: &Structures) -> usize {
    let mut retained = 0;
    for shard in &*structures.shards {
        let slots = shard.slots.lock().unwrap();
        for slot in slots.entries.values() {
            let Slot::Ready(Some(start)) = slot else {
                panic!("unresolved start");
            };
            retained += start.pieces.len();
        }
    }
    retained
}

#[cfg(test)]
#[test]
fn concurrent_pressure_preserves_terrain_layouts_temporarily() {
    use crate::{Piece, PieceKind};
    use std::sync::Barrier;

    let structures = Structures::overworld(42);
    let kind = |adapted| {
        bake::structures()
            .position(|s| s.kind().adjusts_terrain() == adapted)
            .unwrap() as u16
    };
    let ordinary = kind(false);
    let insert = |x, structure, barrier: Option<&Barrier>| {
        structures
            .cached_start((0, x, 0), || {
                let chunk = (x, 0);
                let piece = Piece {
                    bounds: Bounds::of_chunk(chunk),
                    kind: PieceKind::BuriedTreasure,
                };
                let pieces = vec![piece; CACHED_PIECES / 8];
                if let Some(barrier) = barrier {
                    barrier.wait();
                }
                Some(Start {
                    structure,
                    chunk,
                    pieces,
                })
            })
            .unwrap()
    };

    // Fill the cache, then publish four pending starts together.
    let terrain = Arc::downgrade(&insert(0, kind(true), None));
    for x in 1..8 {
        insert(x, ordinary, None);
    }
    let barrier = Barrier::new(4);
    std::thread::scope(|scope| {
        for x in 8..12 {
            let barrier = &barrier;
            scope.spawn(move || insert(x, ordinary, Some(barrier)));
        }
    });
    assert!(terrain.upgrade().is_some());
    let retained = retained_pieces(&structures);
    assert_eq!(retained, structures.total_pieces.load(Ordering::Relaxed));
    assert!(retained <= CACHED_PIECES);

    for x in 12..20 {
        insert(x, ordinary, None);
    }
    assert!(terrain.upgrade().is_none());
}

#[cfg(test)]
#[test]
fn concurrent_trims_across_shards_agree_on_the_piece_total() {
    use crate::{Piece, PieceKind};
    use std::sync::Barrier;

    // Any two starts exceed the budget. Hold both workers after publication
    // so each sees pressure before either can evict the oldest start.
    const PIECES: usize = CACHED_PIECES / 2 + 1;
    let structures = Structures::overworld(42);
    let insert = |x| {
        let chunk = (x, 0);
        let piece = Piece {
            bounds: Bounds::of_chunk(chunk),
            kind: PieceKind::BuriedTreasure,
        };
        let start = Start {
            structure: 0,
            chunk,
            pieces: vec![piece; PIECES],
        };
        structures.insert_ready((0, x, 0), Some(Arc::new(start)))
    };
    assert!(!insert(0));
    assert_ne!(shard_of((0, 1, 0)), shard_of((0, 2, 0)));
    let barrier = Barrier::new(2);
    let publish_and_trim = |x| {
        barrier.wait();
        let over = insert(x);
        barrier.wait();
        assert!(over);
        structures.trim_pieces();
    };
    std::thread::scope(|scope| {
        scope.spawn(|| publish_and_trim(1));
        publish_and_trim(2);
    });

    let retained = retained_pieces(&structures);
    assert_eq!(retained, PIECES);
    assert_eq!(structures.total_pieces.load(Ordering::Relaxed), retained);
}

#[cfg(test)]
#[test]
fn concurrent_start_lookups_compute_once() {
    use std::sync::{
        Barrier,
        atomic::{AtomicUsize, Ordering},
    };

    struct CountingTerrain {
        calls: AtomicUsize,
        barrier: Barrier,
    }

    impl Terrain for CountingTerrain {
        fn height(&self, _: Heightmap, _: i32, _: i32) -> i32 {
            64
        }
        fn biome(&self, _: [i32; 3]) -> u16 {
            self.calls.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(20));
            0
        }
        fn sea_level(&self) -> i32 {
            63
        }
        fn column(&self, _: i32, _: i32) -> Box<[Estimate]> {
            vec![Estimate::Air; 384].into_boxed_slice()
        }
        fn is_cold(&self, _: u16, _: [i32; 3]) -> bool {
            false
        }
    }

    let structures = Structures::overworld(42);
    let set_index = structures.sets[0].index;
    let terrain = CountingTerrain {
        calls: AtomicUsize::new(0),
        barrier: Barrier::new(8),
    };
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                terrain.barrier.wait();
                let _ = structures.start_at(&terrain, set_index, (0, 0));
            });
        }
    });
    assert!(
        terrain.calls.load(Ordering::SeqCst) > 0,
        "expected at least one biome check"
    );
    let single = CountingTerrain {
        calls: AtomicUsize::new(0),
        barrier: Barrier::new(1),
    };
    let fresh = Structures::overworld(42);
    let _ = fresh.start_at(&single, set_index, (0, 0));
    assert_eq!(
        terrain.calls.load(Ordering::SeqCst),
        single.calls.load(Ordering::SeqCst),
        "concurrent lookups should compute the candidate only once"
    );
}

#[cfg(test)]
#[test]
fn searches_past_the_last_chunk_find_nothing() {
    struct Plains(u16);

    impl Terrain for Plains {
        fn height(&self, _: Heightmap, _: i32, _: i32) -> i32 {
            64
        }
        fn biome(&self, _: [i32; 3]) -> u16 {
            self.0
        }
        fn sea_level(&self) -> i32 {
            63
        }
        fn column(&self, _: i32, _: i32) -> Box<[Estimate]> {
            vec![Estimate::Air; 384].into_boxed_slice()
        }
        fn is_cold(&self, _: u16, _: [i32; 3]) -> bool {
            false
        }
    }

    let tag = TagKey::lookup(
        "minecraft:worldgen/biome",
        "minecraft:has_structure/village_plains",
    );
    let plains = Plains(tag.unwrap().ids()[0]);
    let structures = Structures::overworld(42);
    let target = glowberry_data::villagers::MapTarget {
        structures: &["minecraft:village_plains"],
        decoration: "",
        radius: 3,
        zoom: 0,
        skip_known: false,
    };
    let search = |x: i32, z: i32| {
        structures.exploration_candidate(&plains, (x >> 4, z >> 4), target, &mut 0)
    };
    // The second is past the edge of the world, where vanilla still looks.
    assert!(search(0, 0).is_some());
    assert!(search(-30_000_100, -30_000_100).is_some());
    for (x, z) in [
        (1 << 30, 0),
        (2_147_480_000, 0),
        (i32::MAX, i32::MAX),
        (i32::MIN, 0),
        (i32::MIN, i32::MAX),
    ] {
        assert_eq!(search(x, z), None, "{x} {z}");
    }
}
