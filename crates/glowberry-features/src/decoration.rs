//! Decorating a chunk: running each placed feature its biomes list, step by
//! step, in vanilla's order and with vanilla's seeds.
//!
//! What the probe showed (`decorate`, `order` and `place`):
//!
//! - Features run step by step. Within a step the order is a depth-first
//!   topological sort of every overworld biome's list for that step,
//!   biomes taken in the biome source's order and each feature's
//!   successors in the order they were first met.
//! - A feature runs if a biome near the chunk lists it. Every overworld
//!   placed feature ends its placement with a biome filter, so which
//!   nearby biomes count only saves work; the filter decides.
//! - Each feature is seeded from the chunk's decoration seed, its index in
//!   the step and the step, and starts at the chunk's lowest corner at the
//!   bottom of the world.

use std::collections::HashMap;

use glowberry_data::{BlockId, BlockState, FluidId, SyncedRegistry};
use glowberry_nbt::Compound;
use glowberry_terrain::random::Rng;
use serde_json::Value;

pub use crate::tree::TreeFootprint;
use crate::{
    Worldgen,
    feature::{Feature, Placed},
    random::FeatureRandom,
    value::{Bounds, OVERWORLD},
};

/// The heightmaps placements and features read. The worldgen variants
/// count the same blocks as the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heightmap {
    /// One above the highest block that isn't air.
    WorldSurface,
    WorldSurfaceWg,
    /// One above the highest block that blocks motion.
    OceanFloor,
    OceanFloorWg,
    /// One above the highest block that blocks motion or holds fluid.
    MotionBlocking,
    /// As [`Self::MotionBlocking`], ignoring leaves.
    MotionBlockingNoLeaves,
}

impl Heightmap {
    pub fn parse(json: &Value) -> Self {
        match json.as_str().expect("a heightmap name") {
            "WORLD_SURFACE" => Self::WorldSurface,
            "WORLD_SURFACE_WG" => Self::WorldSurfaceWg,
            "OCEAN_FLOOR" => Self::OceanFloor,
            "OCEAN_FLOOR_WG" => Self::OceanFloorWg,
            "MOTION_BLOCKING" => Self::MotionBlocking,
            "MOTION_BLOCKING_NO_LEAVES" => Self::MotionBlockingNoLeaves,
            other => panic!("unknown heightmap {other}"),
        }
    }

    /// The heightmap a chunk keeps that counts the same blocks.
    pub fn kept(self) -> Self {
        match self {
            Self::WorldSurfaceWg => Self::WorldSurface,
            Self::OceanFloorWg => Self::OceanFloor,
            other => other,
        }
    }
}

/// The chunks a decoration may read and write: the chunk being decorated
/// and its eight neighbours. Coordinates are world coordinates.
pub trait FeatureWorld {
    /// The block at a position, or air outside the region and the world.
    fn block(&self, x: i32, y: i32, z: i32) -> BlockState;
    /// Sets a block, doing nothing outside the region and the world.
    fn set_block(&mut self, x: i32, y: i32, z: i32, state: BlockState);
    /// Attaches save data to a block already placed at this position.
    fn set_block_entity(&mut self, pos: [i32; 3], id: &str, data: Compound);
    /// Says how the blocks a feature is about to set reach a running world.
    /// Decoration tells nobody.
    fn stir(&mut self, _: Stir) {}
    /// Some plants draw from the level independently of feature placement.
    fn with_level_random<T>(&mut self, draw: impl FnOnce(&mut dyn Rng) -> T) -> T
    where
        Self: Sized;

    /// Decoration can leave entities in a partially generated chunk.
    /// Live growth and other worlds without entity storage ignore them.
    fn spawn_crystal(&mut self, _at: [f64; 3], _yaw: f32) {}
    /// Schedules a tick to run when the chunk begins ticking. Neither has a
    /// default, so a level wrapping another can't drop them unnoticed.
    fn schedule_block_tick(&mut self, x: i32, y: i32, z: i32, id: BlockId);
    fn schedule_fluid_tick(&mut self, x: i32, y: i32, z: i32, id: FluidId);
    /// Refresh the block's shape after all neighbouring features have run.
    fn mark_post_processing(&mut self, x: i32, y: i32, z: i32);
    /// One above the highest block of the column that counts for `heightmap`.
    fn height(&self, heightmap: Heightmap, x: i32, z: i32) -> i32;
    /// The light level a block sees while the feature runs, sky or block
    /// light, whichever is brighter.
    fn light_level(&self, pos: [i32; 3]) -> u8;
    /// The biome at a block, after vanilla's zoom from 4 by 4 by 4 cells, as
    /// a network id of the biome registry.
    fn biome(&self, x: i32, y: i32, z: i32) -> u16;
    /// Whether water can freeze at this position before lighting.
    fn is_cold(&self, biome: u16, pos: [i32; 3]) -> bool;
    fn sea_level(&self) -> i32;
    /// Every biome of the chunk at `chunk` and its neighbours, in any order,
    /// possibly repeated.
    fn biomes_near(&self, chunk: (i32, i32)) -> Vec<u16>;
    /// The world seed, for features whose noise depends on it.
    fn seed(&self) -> i64 {
        42
    }
    /// The lowest and highest block y of the dimension.
    fn bounds(&self) -> Bounds {
        OVERWORLD
    }
    /// A live tree keeps the footprint until the whole feature succeeds.
    /// Decoration refreshes both sides of each exposed face immediately.
    fn tree_edges(&mut self, shape: TreeFootprint)
    where
        Self: Sized,
    {
        shape.refresh(self);
    }
    /// The heights the dimension's generator fills, which vertical anchors
    /// such as `below_top` measure from. The Nether's stop half way up.
    fn generation(&self) -> Bounds {
        self.bounds()
    }
    /// Whether any column in `x0..x1` by `z0..z1` has `OceanFloorWg >= min_y`.
    fn any_ocean_floor_at_least(&self, x0: i32, x1: i32, z0: i32, z1: i32, min_y: i32) -> bool {
        (x0..x1).any(|bx| (z0..z1).any(|bz| min_y <= self.height(Heightmap::OceanFloorWg, bx, bz)))
    }
    /// Replaces matching blocks in column `(x, z)` at `base_y + bit` for each
    /// set bit in `mask` (ascending `y`), returning whether any matched.
    fn replace_column(
        &mut self,
        x: i32,
        z: i32,
        base_y: i32,
        mut mask: u16,
        height_independent: bool,
        mut pick: impl FnMut(BlockState, i32) -> Option<BlockState>,
    ) -> bool
    where
        Self: Sized,
    {
        let _ = height_independent;
        let mut placed = false;
        while mask != 0 {
            let ly = mask.trailing_zeros() as i32;
            mask &= mask - 1;
            let wy = base_y + ly;
            if let Some(next) = pick(self.block(x, wy, z), wy) {
                self.set_block(x, wy, z, next);
                placed = true;
            }
        }
        placed
    }
    /// Reads the block states at `base_y + bit` for each set bit in `mask`
    /// into `out[bit]`.
    fn read_column(&self, x: i32, z: i32, base_y: i32, mut mask: u16, out: &mut [BlockState; 16]) {
        while mask != 0 {
            let ly = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            out[ly] = self.block(x, base_y + ly as i32, z);
        }
    }
    /// Whether any of the six face-adjacent neighbours of `(x, y, z)` is air.
    fn touches_air(&self, x: i32, y: i32, z: i32) -> bool {
        crate::block::Direction::ALL.iter().any(|d| {
            let [dx, dy, dz] = d.offset();
            self.block(x + dx, y + dy, z + dz).data().is_air()
        })
    }
}

/// Who hears of a feature's blocks in a world that is running, as
/// `/place feature` beside lamps and observers showed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stir {
    /// Nobody. Ore is swapped in unseen.
    Nothing,
    /// Nobody, but each block settles in: a jigsaw piece knows its shape.
    Pieces,
    /// The blocks around each one, which take their shape from it.
    Shapes,
    /// Those blocks are also told that a neighbour changed.
    Neighbours,
    /// As `Neighbours`, but shapes wait for [`FeatureWorld::tree_edges`].
    Tree,
    /// As `Shapes`, with whatever stood there broken first.
    Breaks,
}

struct Seeded<'a, L>(&'a mut L, i64);

impl<L: FeatureWorld> FeatureWorld for Seeded<'_, L> {
    fn block(&self, x: i32, y: i32, z: i32) -> BlockState {
        self.0.block(x, y, z)
    }
    fn set_block(&mut self, x: i32, y: i32, z: i32, state: BlockState) {
        self.0.set_block(x, y, z, state)
    }
    fn set_block_entity(&mut self, pos: [i32; 3], id: &str, data: Compound) {
        self.0.set_block_entity(pos, id, data);
    }
    fn with_level_random<T>(&mut self, draw: impl FnOnce(&mut dyn Rng) -> T) -> T {
        self.0.with_level_random(draw)
    }
    fn spawn_crystal(&mut self, at: [f64; 3], yaw: f32) {
        self.0.spawn_crystal(at, yaw);
    }
    fn schedule_block_tick(&mut self, x: i32, y: i32, z: i32, id: BlockId) {
        self.0.schedule_block_tick(x, y, z, id);
    }
    fn schedule_fluid_tick(&mut self, x: i32, y: i32, z: i32, id: FluidId) {
        self.0.schedule_fluid_tick(x, y, z, id);
    }
    fn mark_post_processing(&mut self, x: i32, y: i32, z: i32) {
        self.0.mark_post_processing(x, y, z);
    }
    fn height(&self, heightmap: Heightmap, x: i32, z: i32) -> i32 {
        self.0.height(heightmap, x, z)
    }
    fn light_level(&self, pos: [i32; 3]) -> u8 {
        self.0.light_level(pos)
    }
    fn biome(&self, x: i32, y: i32, z: i32) -> u16 {
        self.0.biome(x, y, z)
    }
    fn is_cold(&self, biome: u16, pos: [i32; 3]) -> bool {
        self.0.is_cold(biome, pos)
    }
    fn sea_level(&self) -> i32 {
        self.0.sea_level()
    }
    fn biomes_near(&self, chunk: (i32, i32)) -> Vec<u16> {
        self.0.biomes_near(chunk)
    }
    fn seed(&self) -> i64 {
        self.1
    }
    fn bounds(&self) -> Bounds {
        self.0.bounds()
    }
    fn generation(&self) -> Bounds {
        self.0.generation()
    }
    fn any_ocean_floor_at_least(&self, x0: i32, x1: i32, z0: i32, z1: i32, min_y: i32) -> bool {
        self.0.any_ocean_floor_at_least(x0, x1, z0, z1, min_y)
    }
    fn replace_column(
        &mut self,
        x: i32,
        z: i32,
        base_y: i32,
        mask: u16,
        height_independent: bool,
        pick: impl FnMut(BlockState, i32) -> Option<BlockState>,
    ) -> bool {
        self.0
            .replace_column(x, z, base_y, mask, height_independent, pick)
    }
    fn read_column(&self, x: i32, z: i32, base_y: i32, mask: u16, out: &mut [BlockState; 16]) {
        self.0.read_column(x, z, base_y, mask, out);
    }
    fn touches_air(&self, x: i32, y: i32, z: i32) -> bool {
        self.0.touches_air(x, y, z)
    }
}

/// A dimension's features, ready to decorate chunks of one world.
pub struct Features {
    seed: i64,
    /// Placed feature ids, by our index.
    #[cfg(test)]
    names: Box<[Box<str>]>,
    /// Placed features by id, in no particular order.
    placed: Box<[Placed]>,
    /// Per step, the placed features in the order they run.
    steps: Box<[Box<[usize]>]>,
    /// Per biome network id, which placed features it lists.
    listed: Box<[Box<[bool]>]>,
}

/// The steps vanilla decorates in.
const STEPS: usize = 11;

pub(crate) fn biome_name(biome: u16) -> &'static str {
    SyncedRegistry::get("minecraft:worldgen/biome")
        .expect("the biome registry")
        .entries[usize::from(biome)]
}

impl Worldgen {
    pub fn overworld_features(&self, seed: i64) -> Features {
        self.features(seed, "overworld_biomes")
    }

    pub fn nether_features(&self, seed: i64) -> Features {
        self.features(seed, "nether_biomes")
    }

    /// The features of the biomes a dimension's biome source lists under
    /// `biomes` in the baked data.
    fn features(&self, seed: i64, biomes: &str) -> Features {
        let biomes = self.0[biomes]
            .as_array()
            .expect("the dimension's biomes")
            .iter()
            .map(|b| b.as_str().unwrap())
            .map(|biome| (biome, self.biome_steps(biome)))
            .collect::<Vec<_>>();
        self.sorted_features(seed, &biomes)
    }

    /// A pack source lists possible biomes in first occurrence order.
    pub fn listed_features(&self, seed: i64, ids: &[u16]) -> Features {
        let mut biomes = Vec::new();
        for &id in ids {
            let name = biome_name(id);
            if !biomes.iter().any(|(b, _)| *b == name) {
                biomes.push((name, self.biome_steps(name)));
            }
        }
        self.sorted_features(seed, &biomes)
    }

    /// The features of a world with one biome everywhere, by registry id.
    pub fn single_biome_features(&self, seed: i64, biome: u16) -> Features {
        let biome = biome_name(biome);
        self.sorted_features(seed, &[(biome, self.biome_steps(biome))])
    }

    /// A flat world's features. `decorated` worlds get what their biome
    /// lists for each step but the structure ones, which hold dungeons and
    /// the like. `lakes` stand in for the biome's own lakes step.
    ///
    /// `plants` are layers that don't block motion, by height above the
    /// bottom of the world. They are laid after everything else.
    pub fn flat_features(
        &self,
        seed: i64,
        biome: u16,
        decorated: bool,
        lakes: bool,
        plants: impl IntoIterator<Item = (i32, BlockState)>,
    ) -> Features {
        const LAKES: usize = 1;
        const STRUCTURES: [usize; 2] = [3, 4];
        const LAST: usize = STEPS - 1;
        let name = biome_name(biome);
        let mut steps = if decorated {
            self.biome_steps(name)
        } else {
            Vec::new()
        };
        steps.resize(steps.len().max(STEPS), Vec::new());
        for step in STRUCTURES {
            steps[step].clear();
        }
        if lakes {
            steps[LAKES] = vec![
                "minecraft:lake_lava_underground",
                "minecraft:lake_lava_surface",
            ];
        }
        let mut features = self.sorted_features(seed, &[(name, steps)]);
        let plants: Vec<Placed> = plants
            .into_iter()
            .map(|(height, state)| Placed::unfiltered(Feature::Layer { height, state }))
            .collect();
        let first = features.placed.len();
        let mut last = std::mem::take(&mut features.steps[LAST]).into_vec();
        last.extend(first..first + plants.len());
        features.steps[LAST] = last.into();
        let mut listed = std::mem::take(&mut features.listed[usize::from(biome)]).into_vec();
        listed.resize(first + plants.len(), true);
        features.listed[usize::from(biome)] = listed.into();
        let mut placed = std::mem::take(&mut features.placed).into_vec();
        placed.extend(plants);
        features.placed = placed.into();
        features
    }

    fn biome_steps(&self, biome: &str) -> Vec<Vec<&str>> {
        self.0["biome"][biome]["features"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|step| {
                step.as_array()
                    .unwrap()
                    .iter()
                    .map(|f| f.as_str().unwrap())
                    .collect()
            })
            .collect()
    }

    fn sorted_features(&self, seed: i64, biomes: &[(&str, Vec<Vec<&str>>)]) -> Features {
        let registries = self.registries();
        // Structures need every step even where the biomes list nothing.
        let step_count = biomes.iter().map(|(_, steps)| steps.len()).max();
        let step_count = step_count.unwrap_or(0).max(STEPS);
        let mut ids: HashMap<&str, usize> = HashMap::new();
        let mut names = Vec::new();
        let steps = (0..step_count)
            .map(|step| {
                let per_biome: Vec<Vec<&str>> = biomes
                    .iter()
                    .map(|(_, steps)| steps.get(step).cloned().unwrap_or_default())
                    .collect();
                sort_step(&per_biome)
                    .into_iter()
                    .map(|name| {
                        *ids.entry(name).or_insert_with(|| {
                            names.push(name);
                            names.len() - 1
                        })
                    })
                    .collect()
            })
            .collect();
        let placed = names
            .iter()
            .map(|name| Placed::parse(&Value::String((*name).into()), &registries))
            .collect();
        let registry = SyncedRegistry::get("minecraft:worldgen/biome").expect("the biome registry");
        let listed = registry
            .entries
            .iter()
            .map(|biome| {
                let mut listed = vec![false; names.len()].into_boxed_slice();
                // A biome from elsewhere still keeps the features it lists.
                let steps = match biomes.iter().find(|(name, _)| name == biome) {
                    Some((_, steps)) => steps.clone(),
                    None => self.biome_steps(biome),
                };
                for feature in steps.iter().flatten() {
                    if let Some(&id) = ids.get(feature) {
                        listed[id] = true;
                    }
                }
                listed
            })
            .collect();
        Features {
            seed,
            #[cfg(test)]
            names: names.iter().map(|&n| n.into()).collect(),
            placed,
            steps,
            listed,
        }
    }
}

impl Features {
    /// Loads overworld decoration for `seed`.
    /// To share definitions, use [`Worldgen::overworld_features`].
    pub fn overworld(seed: i64) -> Self {
        Worldgen::load().overworld_features(seed)
    }

    /// Loads Nether decoration for `seed`.
    /// To share definitions, use [`Worldgen::nether_features`].
    pub fn nether(seed: i64) -> Self {
        Worldgen::load().nether_features(seed)
    }

    /// Nothing but the steps structures are placed in.
    pub fn none(seed: i64) -> Self {
        Self {
            seed,
            #[cfg(test)]
            names: Box::default(),
            placed: Box::default(),
            steps: vec![Box::default(); STEPS].into(),
            listed: Box::default(),
        }
    }

    pub fn end(seed: i64) -> Self {
        Worldgen::load().features(seed, "end_biomes")
    }

    fn lists(&self, biome: u16, feature: usize) -> bool {
        self.listed
            .get(usize::from(biome))
            .is_some_and(|listed| listed[feature])
    }

    /// Decorates the chunk at `chunk`, writing into it and its neighbours.
    pub fn decorate(&self, chunk: (i32, i32), level: &mut impl FeatureWorld) {
        self.decorate_with(chunk, level, |_, _, _| {});
    }

    /// As [`Self::decorate`], calling `before` as each step begins with the
    /// step, the level and the chunk's decoration seed. Vanilla places a
    /// step's structures there, ahead of its features.
    pub fn decorate_with<L: FeatureWorld>(
        &self,
        chunk: (i32, i32),
        level: &mut L,
        mut before: impl FnMut(usize, &mut L, i64),
    ) {
        let mut level = Seeded(level, self.seed);
        let origin = [chunk.0 * 16, level.bounds().min_y, chunk.1 * 16];
        let mut nearby = level.biomes_near(chunk);
        nearby.sort_unstable();
        nearby.dedup();
        let mut random = FeatureRandom::default();
        let decoration = random.decoration_seed(self.seed, origin[0], origin[2]);
        for (step, features) in self.steps.iter().enumerate() {
            before(step, level.0, decoration);
            for (index, &feature) in features.iter().enumerate() {
                if !nearby.iter().any(|&b| self.lists(b, feature)) {
                    continue;
                }
                random.feature_seed(decoration, index, step);
                let in_biome = |level: &_, [x, y, z]: [i32; 3]| {
                    self.lists(FeatureWorld::biome(level, x, y, z), feature)
                };
                self.placed[feature].place(&mut level, &mut random, origin, &in_biome);
            }
        }
    }
}

/// The order features of one step run in, from every biome's list for it.
fn sort_step<'a>(lists: &[Vec<&'a str>]) -> Vec<&'a str> {
    let mut nodes: Vec<&str> = Vec::new();
    let mut after: HashMap<&str, Vec<&str>> = HashMap::new();
    for list in lists {
        for &feature in list {
            if !nodes.contains(&feature) {
                nodes.push(feature);
            }
        }
        for pair in list.windows(2) {
            let next = after.entry(pair[0]).or_default();
            if !next.contains(&pair[1]) {
                next.push(pair[1]);
            }
        }
    }
    let first_met = |f: &&str| nodes.iter().position(|n| n == f);
    for successors in after.values_mut() {
        successors.sort_by_key(first_met);
    }
    // Reverse postorder of a depth-first walk from each feature in turn.
    let mut done: Vec<&str> = Vec::new();
    fn visit<'a>(node: &'a str, after: &HashMap<&'a str, Vec<&'a str>>, done: &mut Vec<&'a str>) {
        if done.contains(&node) {
            return;
        }
        // Mark before descending so a cycle can't loop forever.
        done.push(node);
        let index = done.len() - 1;
        for &next in after.get(node).map_or(&[][..], Vec::as_slice) {
            visit(next, after, done);
        }
        let node = done.remove(index);
        done.push(node);
    }
    for &node in &nodes {
        visit(node, &after, &mut done);
    }
    done.reverse();
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The order of every step against the probe's `order` dump.
    #[test]
    fn order_matches_vanilla() {
        let Ok(dir) = std::env::var("GLOWBERRY_FEATURE_PROBE") else {
            return;
        };
        let text = std::fs::read_to_string(format!("{dir}/order.txt")).unwrap();
        check_order(&text, Features::overworld(0));
    }

    #[test]
    fn end_order_matches_vanilla() {
        let Some(path) = std::env::var_os("GLOWBERRY_END_ORDER") else {
            return;
        };
        check_order(&std::fs::read_to_string(path).unwrap(), Features::end(0));
    }

    fn check_order(text: &str, features: Features) {
        let mut lines = 0;
        for line in text.lines() {
            let line = line
                .rsplit_once("[STDOUT]: ")
                .map_or(line, |(_, line)| line);
            let fields: Vec<&str> = line.split(' ').collect();
            let [step, index, name] = fields[..] else {
                continue;
            };
            let (Ok(step), Ok(index)) = (step.parse::<usize>(), index.parse::<usize>()) else {
                continue;
            };
            let ours = features.steps[step][index];
            assert_eq!(&*features.names[ours], name, "step {step} index {index}");
            lines += 1;
        }
        let names: usize = features.steps.iter().map(|s| s.len()).sum();
        assert_eq!(lines, names);
    }

    /// The features of flat worlds recorded by `tools/preset-probe settings`.
    #[test]
    fn flat_features_match_vanilla() {
        let Some(directory) = std::env::var_os("GLOWBERRY_PRESET_PROBE") else {
            return;
        };
        let biomes = SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
        let mut worlds = 0;
        for case in std::fs::read_dir(directory).unwrap() {
            let case = case.unwrap().path();
            let (Ok(dump), Ok(properties)) = (
                std::fs::read_to_string(case.join("generators.txt")),
                std::fs::read_to_string(case.join("server.properties")),
            ) else {
                continue;
            };
            let settings = properties
                .lines()
                .find_map(|line| line.strip_prefix("generator-settings="))
                .unwrap()
                .replace('\\', "");
            let settings: serde_json::Value = match serde_json::Deserializer::from_str(&settings)
                .into_iter()
                .next()
            {
                Some(Ok(settings)) => settings,
                _ => continue,
            };
            if !properties
                .to_lowercase()
                .contains("level-type=minecraft\\:flat")
            {
                continue;
            }
            let on = |key: &str| settings[key] == true;
            // Vanilla refuses to start with some settings.
            let Some(overworld) = dump
                .split("dimension ")
                .find(|part| part.starts_with("minecraft:overworld"))
            else {
                continue;
            };
            let mut expected: Vec<Vec<&str>> = vec![Vec::new(); STEPS];
            for line in overworld.lines() {
                if let Some((step, name)) = line
                    .strip_prefix("feature ")
                    .and_then(|rest| rest.split_once(' '))
                    // Layers that are features have no names.
                    && !name.starts_with('{')
                {
                    expected[step.parse::<usize>().unwrap()].push(name);
                }
            }
            if !(on("features") || on("lakes")) {
                assert!(expected.iter().all(Vec::is_empty), "{}", case.display());
                continue;
            }
            let biome = overworld
                .lines()
                .find_map(|line| line.strip_prefix("biome "))
                .unwrap();
            let biome = biomes.id_of(biome).unwrap() as u16;
            let features = Worldgen::load().flat_features(
                42,
                biome,
                on("features"),
                on("lakes"),
                std::iter::empty(),
            );
            let actual: Vec<Vec<&str>> = features
                .steps
                .iter()
                .map(|step| step.iter().map(|&id| &*features.names[id]).collect())
                .collect();
            assert_eq!(actual, expected, "{}", case.display());
            worlds += 1;
        }
        assert!(worlds > 0);
    }
}
