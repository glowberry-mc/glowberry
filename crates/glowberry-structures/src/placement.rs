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
    collections::HashMap,
    sync::{Arc, Mutex},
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
    fn sea_level(&self) -> i32;
    fn min_y(&self) -> i32 {
        glowberry_features::value::OVERWORLD.min_y
    }
    /// The highest block the terrain's generator fills.
    fn top_y(&self) -> i32 {
        glowberry_features::value::OVERWORLD.max_y
    }
    /// The terrain's estimate of a whole column, from the bottom of the
    /// world up.
    fn column(&self, x: i32, z: i32) -> Box<[Estimate]>;
    /// Whether a biome is cold enough at a block for water to freeze.
    fn is_cold(&self, biome: u16, block: [i32; 3]) -> bool;
}

/// How many cached starts to keep before starting again: a few hundred
/// kilobytes at most.
const CACHE: usize = 2048;
/// Large pool structures need a separate limit from empty candidates.
const CACHED_PIECES: usize = 4096;

/// Vanilla keeps a structure's pieces within this many chunks of its start.
const REACH: i32 = 8;

#[derive(Default)]
struct Cache {
    entries: HashMap<(u16, i32, i32), Option<Arc<Start>>>,
    pieces: usize,
}

/// One dimension's structures for one world seed.
pub struct Structures {
    seed: i64,
    /// For each structure, the tag of the biomes it may start in:
    /// none for a structure of another dimension.
    biomes: Box<[Option<TagKey>]>,
    /// Registry indices of the sets with something this crate builds.
    sets: Vec<u16>,
    rings: Vec<(u16, Rings)>,
    has_adapted: bool,
    /// Whether structures start whose pieces place nothing yet.
    unbuilt: bool,
    cache: Mutex<Cache>,
}

impl Structures {
    /// The structures this crate places block for block. A world never
    /// gets a start it can't build: vanilla would take the saved start as
    /// done and leave the structure out for good.
    pub fn overworld(seed: i64) -> Self {
        Self::new(seed, false, false)
    }

    /// The Nether's structures, under the same rule.
    pub fn nether(seed: i64) -> Self {
        Self::new(seed, false, true)
    }

    /// Every overworld structure whose start is worked out, placed or not,
    /// for checking starts against vanilla.
    pub fn with_unbuilt(seed: i64) -> Self {
        Self::new(seed, true, false)
    }

    /// As [`Self::with_unbuilt`], for the Nether.
    pub fn nether_with_unbuilt(seed: i64) -> Self {
        Self::new(seed, true, true)
    }

    fn new(seed: i64, unbuilt: bool, nether: bool) -> Self {
        let nether_biomes = tags::worldgen_biome::IS_NETHER;
        // A structure belongs to the dimension its biomes are in. One of
        // another dimension could never pass its biome check here, so it
        // is left with no biomes and never worked out.
        let biomes: Box<[Option<TagKey>]> = bake::structures()
            .map(|structure| match (structure.kind(), structure.biomes()) {
                (Kind::Unsupported, _) => None,
                (_, Biomes::Tag(tag)) => {
                    let biomes = tag.ids();
                    let of_nether = biomes.iter().any(|&biome| nether_biomes.contains(biome));
                    (!biomes.is_empty() && of_nether == nether).then_some(tag)
                }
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
        let sets = bake::sets()
            .enumerate()
            .filter(|(_, set)| set.spread.is_some() && enabled(set))
            .map(|(index, _)| index as u16)
            .collect::<Vec<_>>();
        let rings = bake::sets()
            .enumerate()
            .filter(|(_, set)| set.rings.is_some() && enabled(set))
            .map(|(index, set)| (index as u16, Rings::new(seed, set.rings.unwrap())))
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
            cache: Mutex::default(),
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
        self.sets.retain(|&set| wanted(set));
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
        if self.candidate(spread, chunk) != chunk {
            return false;
        }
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

    /// The structure of `set` that starts in `chunk`, if one does.
    fn start_of(
        &self,
        terrain: &impl Terrain,
        set_index: u16,
        chunk: (i32, i32),
    ) -> Option<Arc<Start>> {
        let set = bake::set(usize::from(set_index));
        let spread = set.spread.as_ref()?;
        if !self.is_candidate(spread, chunk) {
            return None;
        }
        self.start_at(terrain, set_index, chunk)
    }

    fn start_at(
        &self,
        terrain: &impl Terrain,
        set_index: u16,
        chunk: (i32, i32),
    ) -> Option<Arc<Start>> {
        let set = bake::set(usize::from(set_index));
        let key = (set_index, chunk.0, chunk.1);
        if let Some(known) = self
            .cache
            .lock()
            .expect("no panics hold it")
            .entries
            .get(&key)
        {
            return known.clone();
        }
        // An unbuilt structure still takes its square, as it does in
        // vanilla: no other member of the set starts in its place.
        let start = self
            .choose(terrain, &set, chunk)
            .filter(|start| {
                self.unbuilt
                    || bake::structure(usize::from(start.structure))
                        .kind()
                        .is_placed()
            })
            .map(Arc::new);
        let mut cache = self.cache.lock().expect("no panics hold it");
        if let Some(known) = cache.entries.get(&key) {
            return known.clone();
        }
        let pieces = start.as_ref().map_or(0, |start| start.pieces.len());
        if cache.entries.len() >= CACHE || cache.pieces + pieces > CACHED_PIECES {
            cache.entries.clear();
            cache.pieces = 0;
        }
        cache.pieces += pieces;
        cache.entries.insert(key, start.clone());
        start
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
        let begun = pieces::begin(
            &definition.kind(),
            terrain,
            &mut random,
            chunk,
            self.seed,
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

    /// Block coordinates of the closest stronghold in this dimension.
    pub fn nearest_stronghold(&self, terrain: &impl Terrain, from: [i32; 2]) -> Option<[i32; 2]> {
        self.rings
            .iter()
            .find(|(set, _)| bake::set(usize::from(*set)).id == "minecraft:strongholds")?
            .1
            .nearest(from, |pos, last| terrain.biome_with_previous(pos, last))
    }

    /// Every structure that starts in `chunk`, in the registry's order.
    pub fn starts_in(&self, terrain: &impl Terrain, chunk: (i32, i32)) -> Vec<Arc<Start>> {
        let mut starts: Vec<Arc<Start>> = self
            .sets
            .iter()
            .filter_map(|&set| self.start_of(terrain, set, chunk))
            .collect();
        for (set, rings) in &self.rings {
            starts.extend(
                rings
                    .near(terrain, chunk, 0)
                    .filter_map(|candidate| self.start_at(terrain, *set, candidate)),
            );
        }
        starts.sort_by_key(|start| start.structure);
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
        for &set_index in &self.sets {
            let set = bake::set(usize::from(set_index));
            if adapted
                && !set.structures.iter().any(|member| {
                    bake::structure(usize::from(member.structure))
                        .kind()
                        .adjusts_terrain()
                })
            {
                continue;
            }
            let spread = set.spread.as_ref().expect("kept sets have one");
            let reach = if reaches_out(&set) { REACH } else { 0 };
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
                    if let Some(start) = self.start_of(terrain, set_index, candidate)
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
        starts.sort_by_key(|start| (start.step(), start.structure));
        starts
    }

    /// The pieces and junctions that change the terrain before decoration.
    pub fn density(&self, terrain: &impl Terrain, chunk: (i32, i32)) -> Option<StructureDensity> {
        if !self.has_adapted {
            return None;
        }
        let column = Bounds::of_chunk(chunk);
        let mut density = StructureDensity::default();
        for start in self.find_touching(terrain, chunk, true) {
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
