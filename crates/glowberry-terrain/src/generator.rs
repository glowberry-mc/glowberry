//! Putting the pieces together into chunks.

use std::sync::{Arc, Mutex};

use serde_json::Value;

use crate::{
    Worldgen,
    aquifer::{AquiferCache, AquiferFunctions, AquiferSampler, AquiferScratch, Substance},
    biome::{self, ChunkBiomes, zoom_seed},
    climate::{self, BiomeSearch, ClimatePoint, ColumnClimate},
    column,
    density::{
        AXIS_Y, Axis, Binary, BorderLatticeCache, Builder, Gradient, Graph, LatticePlan, Lattices,
        Memo, Mode, Node, NodeId, Unary, weighted,
    },
    material::{
        BandKind, BandRule, BiomeSet, Column, Here, Rule, RuleBuilder, State, World, clay_bands,
    },
    pillars::{ColumnBlocks, PillarBlocks, PillarNoises},
    random::{PositionSeeder, Rng, WorldRandom, Xoroshiro, XoroshiroSeeder},
    temperature::Temperature,
};

/// The overworld's height: 384 blocks from y -64.
pub const MIN_Y: i32 = -64;
pub const HEIGHT: i32 = 384;
pub const SECTIONS: usize = (HEIGHT / 16) as usize;

/// One 16 by 16 by 16 section of a generated chunk.
#[derive(Clone)]
#[cfg_attr(test, derive(PartialEq))]
pub struct Section {
    /// Block state ids, indexed `(y * 16 + z) * 16 + x`.
    pub blocks: [u16; 4096],
    /// Biome registry ids per 4 by 4 by 4 cell, indexed `(y * 4 + z) * 4 + x`.
    pub biomes: [u16; 64],
    /// The biome of each block, which the zoom picks from the cells.
    pub block_biomes: BlockBiomes,
}

/// A section's block biomes, indexed as its blocks are.
#[derive(Clone)]
#[cfg_attr(test, derive(PartialEq))]
pub enum BlockBiomes {
    /// Every cell the zoom can reach has this biome.
    Uniform(u16),
    Mixed(Box<[u16; 4096]>),
}

/// A generated chunk, sections from the bottom.
#[derive(Clone)]
#[cfg_attr(test, derive(PartialEq))]
pub struct Chunk {
    pub sections: Vec<Section>,
    /// Aquifer positions to update after decoration, in generation order.
    /// Each entry indexes one of the 4,096 blocks per section.
    pub fluid_updates: Vec<u32>,
    /// The y of the lowest block: -64 in the overworld, 0 in the Nether.
    min_y: i32,
}

impl Chunk {
    fn new(sections: Vec<Section>, fluid_updates: Vec<u32>) -> Self {
        Self::from_bottom(MIN_Y, sections, fluid_updates)
    }

    /// A chunk whose lowest block is at `min_y`.
    pub(crate) fn from_bottom(min_y: i32, sections: Vec<Section>, fluid_updates: Vec<u32>) -> Self {
        Self {
            sections,
            fluid_updates,
            min_y,
        }
    }

    /// The y of the chunk's lowest block.
    pub fn min_y(&self) -> i32 {
        self.min_y
    }

    /// The y of the chunk's highest block.
    pub fn max_y(&self) -> i32 {
        self.min_y + self.sections.len() as i32 * 16 - 1
    }

    pub fn mark_fluid_update(&mut self, x: i32, y: i32, z: i32) {
        self.fluid_updates
            .push(((y - self.min_y) as u32) << 8 | (z as u32 & 15) << 4 | (x as u32 & 15));
    }

    /// The block state at chunk-local `x` and `z` and absolute `y`.
    pub fn block(&self, x: i32, y: i32, z: i32) -> u16 {
        let y = y - self.min_y;
        self.sections[(y >> 4) as usize].blocks[(((y & 15) * 16 + z) * 16 + x) as usize]
    }

    /// Sets the block at chunk-local `x` and `z` and absolute `y`.
    pub fn set_block(&mut self, x: i32, y: i32, z: i32, state: u16) {
        let i = y - self.min_y;
        self.sections[(i >> 4) as usize].blocks[(((i & 15) * 16 + z) * 16 + x) as usize] = state;
    }
}

/// Whether the ground rises four or more blocks across the column at
/// chunk-local `x`, `z` southward or westward: north and east facing slopes.
/// `heights` are per column, `z * 16 + x`; columns beyond the chunk count as
/// the nearest inside it.
fn steep(heights: &[i32; 256], x: i32, z: i32) -> bool {
    let height = |x: i32, z: i32| heights[(z.clamp(0, 15) * 16 + x.clamp(0, 15)) as usize];
    height(x, z + 1) - height(x, z - 1) >= 4 || height(x - 1, z) - height(x + 1, z) >= 4
}

/// Recognised `right = RangeChoice { input: Upscale, min, max, inside: Constant(c) }`
/// where `c >= max(left)`, so a 4x8x4 cell whose 8 corners lie strictly inside
/// `[min, max)` guarantees `min(left, right) == left` across all 16 columns.
#[derive(Clone, Copy)]
struct NoodleGate {
    input: NodeId,
    min: f32,
    max: f32,
}

/// Recognised `final_density = min(left, right)` shape (ignoring `+ 0.0`
/// beardifier) so open-sky and uniform-aquifer passes can skip `right`
/// (`caves/noodle`) and sky layers above ground without changing a single block.
struct FinalDensityPlan {
    left: NodeId,
    right: NodeId,
    sky: Option<SkyPlan>,
    noodle_gate: Option<NoodleGate>,
}

/// Recognised `left = squeeze(upscale(scale * lerp(bot, _, lerp(top, <=0, rc))))`
/// where `rc` selects `min(sloped_cheese, _)` whenever `sloped_cheese in [rc_min, rc_max)`.
struct SkyPlan {
    /// Lowest lattice layer at or above which the bottom-fade lerp is 1.0.
    min_layer: usize,
    /// Lowest lattice layer at or above which the top-fade lerp is 0.0.
    top_layer: usize,
    /// `sloped_cheese` node (`sloped_base + blended`).
    sloped_cheese: NodeId,
    sloped_base: NodeId,
    /// Strict upper bound on `|blended|`.
    blended_max: f32,
    /// Inclusive lower bound of the `RangeChoice` on `sloped_cheese`.
    rc_min: f32,
}

impl FinalDensityPlan {
    fn strip_cache(graph: &Graph, mut id: NodeId) -> NodeId {
        while let Node::Cache(inner) = graph.nodes[id as usize] {
            id = inner;
        }
        id
    }

    fn detect(graph: &Graph, final_density: NodeId) -> Option<Self> {
        let mut root = Self::strip_cache(graph, final_density);
        if let Node::Binary(Binary::Add, a, b) = graph.nodes[root as usize] {
            if matches!(graph.nodes[b as usize], Node::Constant(c) if c == 0.0) {
                root = Self::strip_cache(graph, a);
            } else if matches!(graph.nodes[a as usize], Node::Constant(c) if c == 0.0) {
                root = Self::strip_cache(graph, b);
            }
        }
        let Node::Binary(Binary::Min, left, right) = graph.nodes[root as usize] else {
            return None;
        };
        let sky = Self::detect_sky(graph, left);
        let noodle_gate = match graph.nodes[right as usize] {
            Node::RangeChoice {
                input,
                min,
                max,
                inside,
                ..
            } if matches!(graph.nodes[inside as usize], Node::Constant(c) if c >= graph.bounds[left as usize].1)
                && matches!(
                    graph.nodes[input as usize],
                    Node::Upscale {
                        cells: [4, 8, 4],
                        ..
                    }
                ) =>
            {
                Some(NoodleGate { input, min, max })
            }
            _ => None,
        };
        Some(Self {
            left,
            right,
            sky,
            noodle_gate,
        })
    }

    fn detect_sky(graph: &Graph, left: NodeId) -> Option<SkyPlan> {
        let Node::Unary(Unary::Squeeze, upscale) =
            graph.nodes[Self::strip_cache(graph, left) as usize]
        else {
            return None;
        };
        let Node::Upscale {
            input: main,
            cells: [4, 8, 4],
        } = graph.nodes[Self::strip_cache(graph, upscale) as usize]
        else {
            return None;
        };
        let main = Self::strip_cache(graph, main);
        let inner1 = match graph.nodes[main as usize] {
            Node::Binary(Binary::Mul, a, b) if matches!(graph.nodes[b as usize], Node::Constant(c) if c > 0.0) => {
                a
            }
            Node::Binary(Binary::Mul, a, b) if matches!(graph.nodes[a as usize], Node::Constant(c) if c > 0.0) => {
                b
            }
            Node::MulConst(a, c) if c > 0.0 => a,
            _ => return None,
        };
        let Node::Lerp {
            alpha: bot_alpha,
            second: inner2,
            ..
        } = graph.nodes[Self::strip_cache(graph, inner1) as usize]
        else {
            return None;
        };
        let Node::Gradient(bot_grad) = graph.nodes[Self::strip_cache(graph, bot_alpha) as usize]
        else {
            return None;
        };
        if bot_grad.axis != Axis::Y {
            return None;
        }
        let Node::Lerp {
            alpha: top_alpha,
            first: top_first,
            second: rc_node,
        } = graph.nodes[Self::strip_cache(graph, inner2) as usize]
        else {
            return None;
        };
        let Node::Constant(top_const) = graph.nodes[Self::strip_cache(graph, top_first) as usize]
        else {
            return None;
        };
        if top_const > 0.0 {
            return None;
        }
        let Node::Gradient(top_grad) = graph.nodes[Self::strip_cache(graph, top_alpha) as usize]
        else {
            return None;
        };
        if top_grad.axis != Axis::Y {
            return None;
        }
        let Node::RangeChoice {
            input: sc,
            min: rc_min,
            max: rc_max,
            inside,
            ..
        } = graph.nodes[Self::strip_cache(graph, rc_node) as usize]
        else {
            return None;
        };
        if rc_min >= -100.0 || rc_max <= 0.0 {
            return None;
        }
        let sc_stripped = Self::strip_cache(graph, sc);
        let Node::Binary(Binary::Min, min_a, min_b) =
            graph.nodes[Self::strip_cache(graph, inside) as usize]
        else {
            return None;
        };
        if Self::strip_cache(graph, min_a) != sc_stripped
            && Self::strip_cache(graph, min_b) != sc_stripped
        {
            return None;
        }
        let Node::Binary(Binary::Add, sc_a, sc_b) = graph.nodes[sc_stripped as usize] else {
            return None;
        };
        let (sloped_base, blended_node) = if matches!(
            graph.nodes[Self::strip_cache(graph, sc_b) as usize],
            Node::Blended(_)
        ) {
            (sc_a, sc_b)
        } else if matches!(
            graph.nodes[Self::strip_cache(graph, sc_a) as usize],
            Node::Blended(_)
        ) {
            (sc_b, sc_a)
        } else {
            return None;
        };
        let (lo, hi) = graph.bounds[blended_node as usize];
        if !lo.is_finite() || !hi.is_finite() {
            return None;
        }
        let blended_max = (-lo).max(hi);

        let layers = (HEIGHT / 8 + 1) as usize;
        let mut min_layer = layers;
        let mut top_layer = layers;
        for l in (0..layers).rev() {
            let y = MIN_Y + l as i32 * 8;
            let b = bot_grad.at(y);
            let t = top_grad.at(y);
            if b == 1.0 && (0.0..=1.0).contains(&t) {
                min_layer = l;
            } else {
                break;
            }
            if t == 0.0 {
                top_layer = l;
            }
        }
        if min_layer >= top_layer {
            return None;
        }
        Some(SkyPlan {
            min_layer,
            top_layer,
            sloped_cheese: sc,
            sloped_base,
            blended_max,
            rc_min,
        })
    }
}

/// The router functions the climate comes from, in climate order.
struct Router {
    climate: [NodeId; 6],
    /// When the five horizontal climate functions are Y-independent and `depth`
    /// is `Gradient(Y) + offset(x, z)`, holds the gradient and offset node so
    /// an entire `(qx, qz)` column evaluates climate once.
    depth_column: Option<(Gradient, NodeId)>,
    final_density: NodeId,
    final_plan: Option<FinalDensityPlan>,
    chunk_surface: NodeId,
    /// Input of `chunk_surface` when it is an `Upscale` with `[16, 1, 16]`
    /// cells, so the surface pass evaluates its four chunk corners once.
    chunk_surface_input: Option<NodeId>,
    aquifer: AquiferFunctions,
}

/// Pre-evaluated 2D climate and depth-band biome solver for one `(qx, qz)` quart column.
#[derive(Clone, Copy)]
pub(crate) struct ColumnClimateData {
    c5: [i64; 5],
    depth_gradient: Gradient,
    depth_offset: f32,
    solver: ColumnClimate,
}

impl ColumnClimateData {
    #[inline(always)]
    fn depth(&self, qyi: i32) -> i64 {
        let y = (qyi - 16) * 4;
        climate::quantise(self.depth_gradient.at(y) + self.depth_offset)
    }

    #[inline(always)]
    pub(crate) fn nearest_entry(
        &self,
        biomes: &BiomeSearch,
        qyi: i32,
        last: &mut Option<u16>,
    ) -> u16 {
        let d = self.depth(qyi);
        let climate = [
            self.c5[0], self.c5[1], self.c5[2], self.c5[3], d, self.c5[4],
        ];
        self.solver.nearest_entry(biomes, &climate, last) as u16
    }

    #[inline(always)]
    pub(crate) fn nearest_alone(&self, qyi: i32) -> (u16, bool) {
        self.solver.nearest_alone(self.depth(qyi))
    }
}

/// Block state ids the fill places.
struct FillStates {
    default_block: u16,
    default_fluid: u16,
    lava: u16,
    pillars: PillarBlocks,
}

impl FillStates {
    fn of(settings: &Value, default_block: State) -> Self {
        let state = |name: &str| {
            glowberry_data::BlockId::from_name(name)
                .unwrap_or_else(|| panic!("unknown block {name}"))
                .default_state()
                .id()
        };
        Self {
            default_block,
            default_fluid: state(settings["default_fluid"].as_str().unwrap()),
            lava: state("minecraft:lava"),
            pillars: PillarBlocks {
                stone: default_block,
                water: state("minecraft:water"),
                packed_ice: state("minecraft:packed_ice"),
                snow: state("minecraft:snow_block"),
            },
        }
    }
}

/// Shared cross-chunk cache of border quart columns' 2D climate parameters and
/// depth-band biome solvers. Each chunk's 6 by 6 biome ring overlaps 20 outer
/// columns with adjacent chunks; caching shared border quarts via `try_lock`
/// avoids recomputing 2D climate noises and 6D tree searches without blocking.
struct ClimateCache {
    shards: Box<[Mutex<Option<Box<ClimateShard>>>]>,
}

struct ClimateShard {
    ways: [[Option<ClimateCacheEntry>; 2]; ClimateCache::SETS],
    lru: [u8; ClimateCache::SETS],
}

#[derive(Clone, Copy)]
struct ClimateCacheEntry {
    qx: i32,
    qz: i32,
    c5: [i64; 5],
    depth_offset: f32,
    solver: ColumnClimate,
}

impl ClimateCache {
    const SHARDS: usize = 64;
    const SETS: usize = 16;

    fn new() -> Self {
        let shards = (0..Self::SHARDS).map(|_| Mutex::new(None)).collect();
        Self { shards }
    }

    #[inline]
    fn hash(qx: i32, qz: i32) -> usize {
        let mut h = (qx as u32 as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
            ^ (qz as u32 as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        h ^= h >> 33;
        h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
        h ^= h >> 33;
        h as usize
    }

    fn get(&self, qx: i32, qz: i32, depth_gradient: Gradient) -> Option<ColumnClimateData> {
        let h = Self::hash(qx, qz);
        let shard_idx = h & (Self::SHARDS - 1);
        let set_idx = (h >> 6) & (Self::SETS - 1);
        let mut guard = self.shards[shard_idx].try_lock().ok()?;
        let shard = guard.as_deref_mut()?;
        for w in 0..2 {
            if let Some(e) = &shard.ways[set_idx][w]
                && e.qx == qx
                && e.qz == qz
            {
                let res = ColumnClimateData {
                    c5: e.c5,
                    depth_gradient,
                    depth_offset: e.depth_offset,
                    solver: e.solver,
                };
                shard.lru[set_idx] = w as u8;
                return Some(res);
            }
        }
        None
    }

    fn insert(&self, qx: i32, qz: i32, data: &ColumnClimateData) {
        let h = Self::hash(qx, qz);
        let shard_idx = h & (Self::SHARDS - 1);
        let set_idx = (h >> 6) & (Self::SETS - 1);
        let Ok(mut guard) = self.shards[shard_idx].try_lock() else {
            return;
        };
        let shard = guard.get_or_insert_with(|| {
            Box::new(ClimateShard {
                ways: [[None; 2]; Self::SETS],
                lru: [0; Self::SETS],
            })
        });
        for w in 0..2 {
            if let Some(e) = &shard.ways[set_idx][w]
                && e.qx == qx
                && e.qz == qz
            {
                shard.lru[set_idx] = w as u8;
                return;
            }
        }
        let victim = usize::from(shard.lru[set_idx] ^ 1);
        shard.ways[set_idx][victim] = Some(ClimateCacheEntry {
            qx,
            qz,
            c5: data.c5,
            depth_offset: data.depth_offset,
            solver: data.solver,
        });
        shard.lru[set_idx] = victim as u8;
    }
}

/// Generates vanilla overworld terrain for one seed. Immutable once built,
/// so threads can share it.
pub struct Generator {
    graph: Graph,
    router: Router,
    lattice_plan: Arc<LatticePlan>,
    border_lattices: Arc<BorderLatticeCache>,
    aquifer_cache: AquiferCache,
    climate_cache: ClimateCache,
    blocks: FillStates,
    sea_level: i32,
    /// The world's positional random.
    random: XoroshiroSeeder,
    /// Where each aquifer cell's centre comes from.
    aquifer_random: XoroshiroSeeder,
    ore_random: XoroshiroSeeder,
    pub(crate) zoom_seed: i64,
    biomes: &'static BiomeSearch,
    /// Biome registry ids by index into [`climate::NAMES`].
    biome_ids: Box<[u16]>,
    /// Per biome registry id, its base temperature and whether it has the
    /// frozen temperature modifier.
    climates: Box<[(f32, bool)]>,
    temperature: Temperature,
    pillars: PillarNoises,
    /// Registry ids of the biomes that grow pillars and icebergs.
    eroded_badlands: u16,
    frozen_oceans: [u16; 2],
    material: Rule,
    surface_noise: u32,
    secondary_noise: u32,
    bands: [State; 192],
    band_offset_noise: u32,
}

/// What the generator's estimate holds at a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Estimate {
    Air,
    Water,
    Lava,
    Solid,
}

/// Per-thread working memory for generating chunks.
#[derive(Default)]
pub struct Scratch {
    density: Option<Lattices>,
    buffers: column::Buffers,
    aquifer: AquiferScratch,
    biomes: Option<ChunkBiomes>,
    sections: Option<Vec<Section>>,
}

impl Scratch {
    fn density_for<'a>(
        slot: &'a mut Option<Lattices>,
        graph: &Graph,
        plan: &Arc<LatticePlan>,
        border_cache: &Arc<BorderLatticeCache>,
        x: i32,
        z: i32,
    ) -> &'a Lattices {
        // Lattice inputs and the shared memo layout belong to the same graph.
        if let Some(lattices) = slot
            && lattices.matches(plan, MIN_Y, HEIGHT)
        {
            if !lattices.is_at(x, z) {
                lattices.reset(x, z);
            }
        } else {
            *slot = Some(Lattices::from_plan_cached(
                graph,
                plan,
                Some(border_cache.clone()),
                x,
                z,
                MIN_Y,
                HEIGHT,
            ));
        }
        slot.as_ref().unwrap()
    }

    /// Returns the shared 2D density memo without resetting chunk lattices.
    fn memo_for<'a>(
        slot: &'a mut Option<Lattices>,
        graph: &Graph,
        plan: &Arc<LatticePlan>,
        border_cache: &Arc<BorderLatticeCache>,
    ) -> &'a Memo {
        if !slot
            .as_ref()
            .is_some_and(|lattices| lattices.matches(plan, MIN_Y, HEIGHT))
        {
            *slot = Some(Lattices::from_plan_cached(
                graph,
                plan,
                Some(border_cache.clone()),
                0,
                0,
                MIN_Y,
                HEIGHT,
            ));
        }
        slot.as_ref().unwrap().memo()
    }

    /// Returns a generated chunk's section buffer to `self` so the next chunk
    /// reuses the ~200 KiB allocation instead of triggering an `mmap`/`munmap`
    /// cycle per chunk.
    pub fn recycle(&mut self, mut chunk: Chunk) {
        if chunk.sections.len() == SECTIONS {
            for section in &mut chunk.sections {
                section.blocks.fill(0);
                section.block_biomes = BlockBiomes::Uniform(0);
            }
            self.sections = Some(chunk.sections);
        }
    }
}

/// How far [`Generator::generate_until`] goes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    #[cfg(test)]
    Filled,
    Surface,
}

impl Generator {
    pub fn new(seed: i64) -> Self {
        Self::with_worldgen(seed, &Worldgen::load())
    }

    /// Builds the seed's overworld from already parsed definitions.
    pub fn with_worldgen(seed: i64, worldgen: &Worldgen) -> Self {
        let blob = &worldgen.0;
        let settings = &blob["noise_settings"];
        let random = Xoroshiro::from_seed(seed).draw_position_seeder();
        let mut builder = Builder::new(
            blob["density_function"].as_object().unwrap(),
            blob["noise"].as_object().unwrap(),
            WorldRandom::Xoroshiro(random),
        );
        let router = &settings["noise_router"];
        let mut function = |name: &str| {
            builder
                .build(&router[name])
                .unwrap_or_else(|e| panic!("noise router {name}: {e}"))
        };
        let climate = [
            "temperature",
            "vegetation",
            "continents",
            "erosion",
            "depth",
            "ridges",
        ]
        .map(&mut function);
        let final_density = function("final_density");
        let chunk_surface = function("chunk_surface_level");
        let aquifers = &settings["aquifers"];
        let mut aquifer_function = |name: &str| {
            builder
                .build(&aquifers[name])
                .unwrap_or_else(|e| panic!("aquifer {name}: {e}"))
        };
        let aquifer = AquiferFunctions {
            barrier: aquifer_function("barrier"),
            floodedness: aquifer_function("fluid_level_floodedness"),
            spread: aquifer_function("fluid_level_spread"),
            lava: aquifer_function("lava"),
            exclusion: aquifer_function("exclusion"),
            surface: aquifer_function("surface_level"),
        };
        let material = RuleBuilder {
            rules: blob["material_rule"].as_object().unwrap(),
            conditions: blob["material_condition"].as_object().unwrap(),
            density: &mut builder,
            random: PositionSeeder::Xoroshiro(random),
            min_y: MIN_Y,
            height: HEIGHT,
        }
        .rule(&settings["material_rule"])
        .unwrap_or_else(|e| panic!("material rule: {e}"));
        let surface_noise = builder.noise("minecraft:surface").unwrap();
        let secondary_noise = builder.noise("minecraft:surface_secondary").unwrap();
        let band_offset_noise = builder.noise("minecraft:clay_bands_offset").unwrap();
        let registry = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome")
            .expect("the biome registry");
        let biome_ids = climate::NAMES
            .iter()
            .map(|name| registry.id_of(name).expect("a known biome") as u16)
            .collect();
        let climates = registry
            .entries
            .iter()
            .map(|name| {
                let biome = &blob["biome"][*name];
                (
                    biome["temperature"].as_f64().unwrap_or(0.5) as f32,
                    biome["temperature_modifier"] == "frozen",
                )
            })
            .collect();
        let biome = |name: &str| registry.id_of(name).expect("a known biome") as u16;
        let pillars = PillarNoises::new(&mut builder);
        let graph = builder.finish();
        let horiz_2d = [0, 1, 2, 3, 5]
            .into_iter()
            .all(|i| graph.axes[climate[i] as usize] & AXIS_Y == 0);
        let depth_column = horiz_2d
            .then(|| {
                let Node::Binary(Binary::Add, left, right) = graph.nodes[climate[4] as usize]
                else {
                    return None;
                };
                let Node::Gradient(g) = graph.nodes[left as usize] else {
                    return None;
                };
                (g.axis == Axis::Y && graph.axes[right as usize] & AXIS_Y == 0)
                    .then_some((g, right))
            })
            .flatten();
        let mut lattice_roots = vec![final_density];
        material.for_each_function(&mut |f| lattice_roots.push(f));
        let lattice_plan = Arc::new(LatticePlan::new(&graph, &lattice_roots));
        let final_plan = FinalDensityPlan::detect(&graph, final_density);
        let chunk_surface_input = match graph.nodes[chunk_surface as usize] {
            Node::Upscale {
                input,
                cells: [16, 1, 16],
            } => Some(input),
            _ => None,
        };
        Self {
            graph,
            router: Router {
                climate,
                depth_column,
                final_density,
                final_plan,
                chunk_surface,
                chunk_surface_input,
                aquifer,
            },
            lattice_plan,
            border_lattices: Arc::new(BorderLatticeCache::new()),
            aquifer_cache: AquiferCache::new(),
            climate_cache: ClimateCache::new(),
            blocks: FillStates::of(settings, material.fallback()),
            sea_level: settings["sea_level"].as_i64().unwrap() as i32,
            random,
            aquifer_random: random.from_name("minecraft:aquifer").draw_position_seeder(),
            ore_random: random.from_name("minecraft:ore").draw_position_seeder(),
            zoom_seed: zoom_seed(seed),
            biomes: BiomeSearch::get(),
            biome_ids,
            climates,
            temperature: Temperature::new(),
            pillars,
            eroded_badlands: biome("minecraft:eroded_badlands"),
            frozen_oceans: [
                biome("minecraft:frozen_ocean"),
                biome("minecraft:deep_frozen_ocean"),
            ],
            material,
            surface_noise,
            secondary_noise,
            bands: clay_bands(&mut random.from_name("minecraft:clay_bands")),
            band_offset_noise,
        }
    }

    /// The quantised climate at a block: temperature, humidity,
    /// continentalness, erosion, depth and weirdness.
    pub fn climate(&self, x: i32, y: i32, z: i32) -> [i64; 6] {
        self.router
            .climate
            .map(|f| climate::quantise(self.graph.sample(f, [x, y, z], Mode::Point)))
    }

    /// As [`Self::climate`], remembering column values in a memo kept for
    /// one-block sampling.
    fn climate_with(&self, [x, y, z]: [i32; 3], memo: &Memo) -> ClimatePoint {
        self.router
            .climate
            .map(|f| climate::quantise(self.graph.sample_with(f, [x, y, z], Mode::Point, memo)))
    }

    /// The parameter list entry for a quart cell, `qyi` counted from the
    /// bottom. `last` carries the previous answer between lookups.
    pub(crate) fn biome_entry(
        &self,
        [qx, qyi, qz]: [i32; 3],
        last: &mut Option<u16>,
        memo: &Memo,
    ) -> u16 {
        let climate = self.climate_with([qx * 4, (qyi - 16) * 4, qz * 4], memo);
        self.biomes.nearest_entry(&climate, last) as u16
    }

    /// The entry for a cell looked up afresh, and whether a previous answer
    /// could have changed it.
    pub(crate) fn biome_entry_alone(
        &self,
        [qx, qyi, qz]: [i32; 3],
        hint: u16,
        memo: &Memo,
    ) -> (u16, bool) {
        let climate = self.climate_with([qx * 4, (qyi - 16) * 4, qz * 4], memo);
        self.biomes.nearest_alone(&climate, hint)
    }

    pub(crate) fn biomes(&self) -> &BiomeSearch {
        self.biomes
    }

    /// Whether this generator supports per-column 2D climate pre-solving.
    #[inline]
    pub(crate) fn has_column_climate(&self) -> bool {
        self.router.depth_column.is_some()
    }

    /// Whether quart `(qx, qz)` lies on a chunk border and is therefore read
    /// by at least two adjacent chunks' 6 by 6 biome rings.
    #[inline]
    pub(crate) fn is_shared_quart(qx: i32, qz: i32) -> bool {
        let rx = qx & 3;
        let rz = qz & 3;
        rx == 0 || rx == 3 || rz == 0 || rz == 3
    }

    #[inline]
    pub(crate) fn cached_column_climate(&self, qx: i32, qz: i32) -> Option<ColumnClimateData> {
        let (depth_gradient, _) = self.router.depth_column?;
        self.climate_cache.get(qx, qz, depth_gradient)
    }

    #[inline]
    pub(crate) fn store_column_climate(&self, qx: i32, qz: i32, data: &ColumnClimateData) {
        self.climate_cache.insert(qx, qz, data);
    }

    /// Pre-evaluates the 2D climate noises for a list of `(x, z)` block columns
    /// in 8-wide AVX2 batches into `memo`.
    pub(crate) fn prefill_biome_coords(&self, coords: &[(i32, i32)], memo: &Memo) {
        let roots = [
            self.router.climate[0],
            self.router.climate[1],
            self.router.climate[2],
            self.router.climate[3],
            self.router.climate[5],
        ];
        self.graph.prefill_2d_noises(&roots, coords, memo);
    }

    /// Pre-evaluates the 6 by 6 biome ring's 2D climate noises in 8-wide AVX2
    /// batches into `memo`, skipping quart columns already warm from adjacent chunks.
    pub(crate) fn prefill_biome_ring(&self, origin_qx: i32, origin_qz: i32, memo: &Memo) {
        let mut coords = [(0i32, 0i32); 36];
        let mut i = 0;
        for dz in 0..6 {
            let z = (origin_qz + dz) * 4;
            for dx in 0..6 {
                coords[i] = ((origin_qx + dx) * 4, z);
                i += 1;
            }
        }
        self.prefill_biome_coords(&coords, memo);
    }

    /// Pre-evaluates the 2D climate parameters and depth-band biome solver for
    /// one `(qx, qz)` quart column.
    pub(crate) fn column_climate(
        &self,
        qx: i32,
        qz: i32,
        box_hint: &mut Option<u16>,
        memo: &Memo,
    ) -> Option<ColumnClimateData> {
        let (depth_gradient, offset_node) = self.router.depth_column?;
        let p = [qx * 4, 0, qz * 4];
        let c5 = [0, 1, 2, 3, 5].map(|i| {
            climate::quantise(
                self.graph
                    .sample_with(self.router.climate[i], p, Mode::Point, memo),
            )
        });
        let depth_offset = self.graph.sample_with(offset_node, p, Mode::Point, memo);
        let solver = self.biomes.column(c5, box_hint)?;
        Some(ColumnClimateData {
            c5,
            depth_gradient,
            depth_offset,
            solver,
        })
    }

    /// Whether this biome is cold enough to freeze water at the given position.
    #[inline]
    pub fn is_cold(&self, biome: u16, pos: [i32; 3]) -> bool {
        let (base, frozen) = self.climates[usize::from(biome)];
        self.temperature.is_cold(base, frozen, pos, self.sea_level)
    }

    pub fn sea_level(&self) -> i32 {
        self.sea_level
    }

    /// A biome's temperature at a block, by registry id.
    fn temperature_of(&self, biome: u16, p: [i32; 3]) -> f32 {
        let (base, frozen) = self.climates[usize::from(biome)];
        self.temperature.at(base, frozen, p, self.sea_level)
    }

    pub fn generate(&self, chunk_x: i32, chunk_z: i32) -> Chunk {
        self.generate_with(&mut Scratch::default(), chunk_x, chunk_z)
    }

    pub fn generate_with(&self, scratch: &mut Scratch, chunk_x: i32, chunk_z: i32) -> Chunk {
        self.generate_carved(scratch, chunk_x, chunk_z, |_, _| {})
    }

    /// As [`Self::generate_with`], then hands the finished terrain to
    /// `carve` along with what carvers need to know of it.
    pub fn generate_carved(
        &self,
        scratch: &mut Scratch,
        chunk_x: i32,
        chunk_z: i32,
        carve: impl FnOnce(&mut Chunk, &mut Carving<'_>),
    ) -> Chunk {
        self.generate_carved_with_density(scratch, chunk_x, chunk_z, None, carve)
    }

    /// Adds nearby structure density before aquifers, surface rules and carvers.
    pub fn generate_carved_with_density(
        &self,
        scratch: &mut Scratch,
        chunk_x: i32,
        chunk_z: i32,
        density: Option<&crate::StructureDensity>,
        carve: impl FnOnce(&mut Chunk, &mut Carving<'_>),
    ) -> Chunk {
        self.build(scratch, chunk_x, chunk_z, Stage::Surface, density, carve)
    }

    /// The quart cell whose biome the block at `x`, `y`, `z` takes, with
    /// `y` in quarts from zero.
    pub fn biome_cell(&self, x: i32, y: i32, z: i32) -> [i32; 3] {
        biome::zoom(self.zoom_seed, x, y, z)
    }

    /// Samples a quart cell when the chunk that owns its stored biome is absent.
    pub fn biome_at_quart(&self, x: i32, y: i32, z: i32) -> u16 {
        self.biome_at_quart_with_previous([x, y, z], &mut None)
    }

    /// Preserves the previous parameter entry within a scan, so it wins ties.
    pub fn biome_at_quart_with_previous(&self, [x, y, z]: [i32; 3], last: &mut Option<u16>) -> u16 {
        let climate = self.climate(x * 4, y * 4, z * 4);
        self.biome_ids[self.biomes.biome_index(&climate, last)]
    }

    /// As [`Self::biome_at_quart_with_previous`], reusing `scratch`'s 2D
    /// climate memo without disturbing cached chunk lattices.
    pub fn biome_at_quart_with(
        &self,
        scratch: &mut Scratch,
        [x, y, z]: [i32; 3],
        last: &mut Option<u16>,
    ) -> u16 {
        let memo = Scratch::memo_for(
            &mut scratch.density,
            &self.graph,
            &self.lattice_plan,
            &self.border_lattices,
        );
        let climate = self.climate_with([x * 4, y * 4, z * 4], memo);
        self.biome_ids[self.biomes.biome_index(&climate, last)]
    }

    /// Conservative check of whether any `qy` in the quart column `(qx, qz)`
    /// could produce a biome matching `allowed` (with no tie-breaking history).
    /// Returns `true` if the depth function cannot be pre-solved by column.
    pub fn column_may_have_biome(
        &self,
        scratch: &mut Scratch,
        qx: i32,
        qz: i32,
        allowed: impl Fn(u16) -> bool,
    ) -> bool {
        if let Some(col) = self.cached_column_climate(qx, qz) {
            return col
                .solver
                .any_possible_biome(|biome| allowed(self.biome_ids[biome]));
        }
        let memo = Scratch::memo_for(
            &mut scratch.density,
            &self.graph,
            &self.lattice_plan,
            &self.border_lattices,
        );
        let mut box_hint = None;
        let Some(col) = self.column_climate(qx, qz, &mut box_hint, memo) else {
            return true;
        };
        col.solver
            .any_possible_biome(|biome| allowed(self.biome_ids[biome]))
    }

    /// Checks whether every quart cell in `[min[0]..=max[0]] x [min[1]..=max[1]]
    /// x [min[2]..=max[2]]` passes `allowed` in exact `(qz, qy, qx)` scan order
    /// with tie-breaking `last`, batching 2D climate noises per `qz` row.
    pub fn all_biomes_in_quart_box(
        &self,
        scratch: &mut Scratch,
        min: [i32; 3],
        max: [i32; 3],
        allowed: impl Fn(u16) -> bool,
    ) -> bool {
        let memo = Scratch::memo_for(
            &mut scratch.density,
            &self.graph,
            &self.lattice_plan,
            &self.border_lattices,
        );
        let width = (max[0] - min[0] + 1).max(0) as usize;
        if width == 0 || min[1] > max[1] || min[2] > max[2] {
            return true;
        }
        let roots = [
            self.router.climate[0],
            self.router.climate[1],
            self.router.climate[2],
            self.router.climate[3],
            self.router.climate[5],
        ];
        let mut last = None;
        let mut box_hint = None;
        let mut cols = Vec::with_capacity(width);
        for qz in min[2]..=max[2] {
            cols.clear();
            let bz = qz * 4;
            // Prefill and resolve at most 8 columns at a time so consecutive
            // `qx` values never collide in the 8-wide direct-mapped 2D memo.
            let mut qx = min[0];
            while qx <= max[0] {
                let end = (qx + 8).min(max[0] + 1);
                let mut cached = [None; 8];
                let mut batch = [(0i32, 0i32); 8];
                let mut miss_count = 0usize;
                for (i, x) in (qx..end).enumerate() {
                    if Self::is_shared_quart(x, qz)
                        && let Some(col) = self.cached_column_climate(x, qz)
                    {
                        cached[i] = Some(col);
                    } else {
                        batch[miss_count] = (x * 4, bz);
                        miss_count += 1;
                    }
                }
                if miss_count > 0 {
                    self.graph
                        .prefill_2d_noises(&roots, &batch[..miss_count], memo);
                }
                for (i, x) in (qx..end).enumerate() {
                    cols.push(
                        cached[i].or_else(|| self.column_climate(x, qz, &mut box_hint, memo)),
                    );
                }
                qx = end;
            }
            for qy in min[1]..=max[1] {
                for (ix, col) in cols.iter().enumerate() {
                    let id = if let Some(col) = col {
                        let entry = col.nearest_entry(self.biomes, qy + 16, &mut last);
                        self.biome_ids[BiomeSearch::biome_of(entry)]
                    } else {
                        let qx = min[0] + ix as i32;
                        let climate = self.climate_with([qx * 4, qy * 4, bz], memo);
                        self.biome_ids[self.biomes.biome_index(&climate, &mut last)]
                    };
                    if !allowed(id) {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// The generator's estimate of the column at `x`, `z` from the bottom
    /// of the world up, as structures see the ground before any chunk is
    /// made: the terrain's density and the aquifers, without surface rules
    /// or carvers. `tools/structure-probe heights` showed the aquifers
    /// count: land below sea level can be dry, and the walls between
    /// aquifers are solid.
    pub fn base_column(&self, x: i32, z: i32) -> Box<[Estimate]> {
        self.base_column_with(&mut Scratch::default(), x, z)
    }

    /// As [`Self::base_column`], reusing `scratch` to avoid per-column heap
    /// allocations and keep lattice corners warm across columns in one chunk.
    pub fn base_column_with(&self, scratch: &mut Scratch, x: i32, z: i32) -> Box<[Estimate]> {
        let (chunk_x, chunk_z) = (x >> 4, z >> 4);
        let lattices = Scratch::density_for(
            &mut scratch.density,
            &self.graph,
            &self.lattice_plan,
            &self.border_lattices,
            chunk_x,
            chunk_z,
        );
        let memo = lattices.memo();
        let pass = column::Column {
            graph: &self.graph,
            lattices,
            memo,
            x,
            z,
        };
        let mut aquifer = AquiferSampler::with_scratch(
            &self.graph,
            memo,
            &self.router.aquifer,
            Some(&self.aquifer_cache),
            self.aquifer_random,
            self.sea_level,
            chunk_x,
            chunk_z,
            std::mem::take(&mut scratch.aquifer),
        );
        let mut densities = [0.0; column::LEN];
        let y_sky = if let Some(plan) = &self.router.final_plan {
            let y_sky = plan.sky.as_ref().map_or(MIN_Y + HEIGHT, |sky| {
                let clear = self.find_column_clear_y(sky, x, z, lattices);
                aquifer.column_sky_y(x, z, clear)
            });
            let len = (y_sky - MIN_Y) as usize;
            if len > 0 {
                self.eval_column_for_aquifer(
                    plan,
                    &pass,
                    &mut aquifer,
                    x,
                    z,
                    MIN_Y,
                    &mut densities[..len],
                    &mut scratch.buffers,
                );
            }
            y_sky
        } else {
            pass.eval(
                self.router.final_density,
                &mut densities,
                &mut scratch.buffers,
            );
            MIN_Y + HEIGHT
        };
        let len = (y_sky - MIN_Y) as usize;
        let mut estimates = vec![Estimate::Air; column::LEN].into_boxed_slice();
        let mut lookup = aquifer.column(x, z);
        for (i, &density) in densities[..len].iter().enumerate() {
            let y = MIN_Y + i as i32;
            estimates[i] = match lookup(y, density).0 {
                Substance::Solid => Estimate::Solid,
                Substance::Air => Estimate::Air,
                Substance::Fluid => Estimate::Water,
                Substance::Lava => Estimate::Lava,
            };
        }
        drop(lookup);
        scratch.aquifer = aquifer.into_scratch();
        estimates
    }

    /// One above the highest block of [`Self::base_column`] that is solid,
    /// or with `fluid` that isn't air: vanilla's `OCEAN_FLOOR_WG` and
    /// `WORLD_SURFACE_WG` heights of the estimate.
    pub fn base_height(&self, x: i32, z: i32, fluid: bool) -> i32 {
        self.base_height_with(&mut Scratch::default(), x, z, fluid)
    }

    /// As [`Self::base_height`], reusing `scratch` and scanning top-down in
    /// 32-block bands so underground density lattices and aquifer cells below
    /// the surface are never evaluated.
    pub fn base_height_with(&self, scratch: &mut Scratch, x: i32, z: i32, fluid: bool) -> i32 {
        let (chunk_x, chunk_z) = (x >> 4, z >> 4);
        let lattices = Scratch::density_for(
            &mut scratch.density,
            &self.graph,
            &self.lattice_plan,
            &self.border_lattices,
            chunk_x,
            chunk_z,
        );
        let memo = lattices.memo();
        let pass = column::Column {
            graph: &self.graph,
            lattices,
            memo,
            x,
            z,
        };
        let mut aquifer = AquiferSampler::with_scratch(
            &self.graph,
            memo,
            &self.router.aquifer,
            Some(&self.aquifer_cache),
            self.aquifer_random,
            self.sea_level,
            chunk_x,
            chunk_z,
            std::mem::take(&mut scratch.aquifer),
        );
        const BAND: usize = 32;
        let mut densities = [0.0f32; BAND];
        let mut result = MIN_Y;
        let mut band_top = if let Some(plan) = &self.router.final_plan
            && let Some(sky) = &plan.sky
        {
            let clear = self.find_column_clear_y(sky, x, z, lattices);
            aquifer.column_sky_y(x, z, clear)
        } else {
            MIN_Y + HEIGHT
        };
        'bands: while band_top > MIN_Y {
            let band_bottom = (band_top - BAND as i32).max(MIN_Y);
            let len = (band_top - band_bottom) as usize;
            if let Some(plan) = &self.router.final_plan {
                self.eval_column_for_aquifer(
                    plan,
                    &pass,
                    &mut aquifer,
                    x,
                    z,
                    band_bottom,
                    &mut densities[..len],
                    &mut scratch.buffers,
                );
            } else {
                pass.eval_from(
                    self.router.final_density,
                    band_bottom,
                    &mut densities[..len],
                    &mut scratch.buffers,
                );
            }
            let mut lookup = aquifer.column(x, z);
            for (offset, &density) in densities[..len].iter().enumerate().rev() {
                let y = band_bottom + offset as i32;
                let substance = lookup(y, density).0;
                if substance == Substance::Solid || (fluid && substance != Substance::Air) {
                    result = y + 1;
                    break 'bands;
                }
            }
            band_top = band_bottom;
        }
        scratch.aquifer = aquifer.into_scratch();
        result
    }

    /// Finds the lowest lattice height above which all 25 corners of the chunk
    /// are guaranteed to have `main <= 0.0` without evaluating cave entrances.
    fn find_chunk_clear_y(
        &self,
        sky: &SkyPlan,
        chunk_x: i32,
        chunk_z: i32,
        lattices: &Lattices,
    ) -> i32 {
        let ox = chunk_x * 16;
        let oz = chunk_z * 16;
        let memo = lattices.memo();
        let neg_thresh = -sky.blended_max;
        let low_thresh = sky.rc_min + sky.blended_max;
        for layer in (sky.min_layer..sky.top_layer).rev() {
            let y = MIN_Y + layer as i32 * 8;
            for cz in 0..5 {
                let z = oz + cz * 4;
                for cx in 0..5 {
                    let x = ox + cx * 4;
                    let base = self.graph.sample_volume(sky.sloped_base, [x, y, z], memo);
                    if base <= neg_thresh && base >= low_thresh {
                        continue;
                    }
                    let sc = self.graph.sample_volume(sky.sloped_cheese, [x, y, z], memo);
                    if !(sc <= 0.0 && sc >= sky.rc_min) {
                        return (MIN_Y + (layer + 1) as i32 * 8).min(MIN_Y + HEIGHT);
                    }
                }
            }
        }
        (MIN_Y + sky.min_layer as i32 * 8).min(MIN_Y + HEIGHT)
    }

    /// Single-column version of [`Self::find_chunk_clear_y`], checking only the
    /// four lattice corners surrounding `(x, z)`.
    fn find_column_clear_y(&self, sky: &SkyPlan, x: i32, z: i32, lattices: &Lattices) -> i32 {
        let bx = x.div_euclid(4) * 4;
        let bz = z.div_euclid(4) * 4;
        let corners = [(bx, bz), (bx + 4, bz), (bx, bz + 4), (bx + 4, bz + 4)];
        let memo = lattices.memo();
        let neg_thresh = -sky.blended_max;
        let low_thresh = sky.rc_min + sky.blended_max;
        for layer in (sky.min_layer..sky.top_layer).rev() {
            let y = MIN_Y + layer as i32 * 8;
            for (cx, cz) in corners {
                let base = self.graph.sample_volume(sky.sloped_base, [cx, y, cz], memo);
                if base <= neg_thresh && base >= low_thresh {
                    continue;
                }
                let sc = self
                    .graph
                    .sample_volume(sky.sloped_cheese, [cx, y, cz], memo);
                if !(sc <= 0.0 && sc >= sky.rc_min) {
                    return (MIN_Y + (layer + 1) as i32 * 8).min(MIN_Y + HEIGHT);
                }
            }
        }
        (MIN_Y + sky.min_layer as i32 * 8).min(MIN_Y + HEIGHT)
    }

    /// Evaluates `final_density = min(left, right)` over `[bottom, bottom + out.len())`,
    /// skipping `right` (`caves/noodle`) wherever `left <= 0.0` and the aquifer
    /// never inspects the negative density magnitude.
    #[allow(clippy::too_many_arguments)]
    fn eval_column_for_aquifer(
        &self,
        plan: &FinalDensityPlan,
        pass: &column::Column<'_>,
        aquifer: &mut AquiferSampler<'_>,
        x: i32,
        z: i32,
        bottom: i32,
        out: &mut [f32],
        buffers: &mut column::Buffers,
    ) {
        pass.eval_from(plan.left, bottom, out, buffers);
        let mut mask = [false; column::LEN];
        let mask = &mut mask[..out.len()];
        let mut check_neg = aquifer.needs_negative_density(x, z);
        for (i, (m, &v)) in mask.iter_mut().zip(out.iter()).enumerate() {
            *m = v > 0.0 || check_neg(bottom + i as i32);
        }
        drop(check_neg);
        pass.eval_min_right(plan.left, plan.right, bottom, out, mask, buffers);
    }

    #[cfg(test)]
    fn generate_until(&self, chunk_x: i32, chunk_z: i32, stage: Stage) -> Chunk {
        self.build(
            &mut Scratch::default(),
            chunk_x,
            chunk_z,
            stage,
            None,
            |_, _| {},
        )
    }

    fn build(
        &self,
        scratch: &mut Scratch,
        chunk_x: i32,
        chunk_z: i32,
        stage: Stage,
        density: Option<&crate::StructureDensity>,
        carve: impl FnOnce(&mut Chunk, &mut Carving<'_>),
    ) -> Chunk {
        let lattices = Scratch::density_for(
            &mut scratch.density,
            &self.graph,
            &self.lattice_plan,
            &self.border_lattices,
            chunk_x,
            chunk_z,
        );
        let memo = lattices.memo();
        let mut biomes = match scratch.biomes.take() {
            Some(mut cached) => {
                cached.reset(self, chunk_x, chunk_z, memo);
                cached
            }
            None => ChunkBiomes::new(self, chunk_x, chunk_z, memo),
        };
        let mut sections = scratch.sections.take().unwrap_or_else(|| {
            vec![
                Section {
                    blocks: [0; 4096],
                    biomes: [0; 64],
                    block_biomes: BlockBiomes::Uniform(0),
                };
                SECTIONS
            ]
        });
        let mut chunk_biomes = BiomeSet::default();
        for (index, section) in sections.iter_mut().enumerate() {
            for (i, biome) in section.biomes.iter_mut().enumerate() {
                let (x, z, y) = (i & 3, (i >> 2) & 3, i >> 4);
                let q = [
                    chunk_x * 4 + x as i32,
                    (index * 4 + y) as i32,
                    chunk_z * 4 + z as i32,
                ];
                let id = self.biome_ids[BiomeSearch::biome_of(biomes.entry(self, q, memo))];
                *biome = id;
                chunk_biomes.insert(id);
            }
        }
        for (index, section) in sections.iter_mut().enumerate() {
            let origin = [chunk_x * 16, MIN_Y + index as i32 * 16, chunk_z * 16];
            section.block_biomes = biome::zoom_section(self.zoom_seed, origin, |[qx, qy, qz]| {
                let qyi = (qy - (MIN_Y >> 2)).clamp(0, HEIGHT / 4 - 1);
                let id =
                    self.biome_ids[BiomeSearch::biome_of(biomes.entry(self, [qx, qyi, qz], memo))];
                chunk_biomes.insert(id);
                id
            });
        }
        let mut aquifer = AquiferSampler::with_scratch(
            &self.graph,
            memo,
            &self.router.aquifer,
            Some(&self.aquifer_cache),
            self.aquifer_random,
            self.sea_level,
            chunk_x,
            chunk_z,
            std::mem::take(&mut scratch.aquifer),
        );
        let (fluid_updates, heights) = self.fill(
            &mut sections,
            [chunk_x, chunk_z],
            lattices,
            &mut scratch.buffers,
            &mut aquifer,
            density.filter(|density| !density.is_empty()),
        );
        if stage != Stage::Surface {
            scratch.aquifer = aquifer.into_scratch();
            scratch.biomes = Some(biomes);
            return Chunk::new(sections, fluid_updates);
        }
        self.surface(
            &mut sections,
            &heights,
            &mut biomes,
            &chunk_biomes,
            [chunk_x, chunk_z],
            lattices,
        );
        let mut chunk = Chunk::new(sections, fluid_updates);
        let mut carving = Carving {
            heights,
            surface: Surface::new(
                self,
                &mut biomes,
                &chunk_biomes,
                None,
                [chunk_x, chunk_z],
                lattices,
                memo,
            ),
            aquifer,
        };
        carve(&mut chunk, &mut carving);
        scratch.aquifer = carving.aquifer.into_scratch();
        scratch.biomes = Some(biomes);
        chunk
    }

    /// Fills the chunk with stone, air, water and lava from the terrain's
    /// density and the aquifers. Also records each column's top height (one
    /// above its highest non-air block, or `MIN_Y`).
    #[allow(clippy::too_many_arguments)]
    fn fill(
        &self,
        sections: &mut [Section],
        [chunk_x, chunk_z]: [i32; 2],
        lattices: &Lattices,
        buffers: &mut column::Buffers,
        aquifer: &mut AquiferSampler<'_>,
        density: Option<&crate::StructureDensity>,
    ) -> (Vec<u32>, [i32; 256]) {
        // Marked fluids run in terrain order: X, then Z, then down the column.
        // A flow can create a source for the next marked block.
        let mut densities = [0.0; column::LEN];
        let mut beard = density.map(|_| [0.0f32; column::LEN]);
        let mut fluid_updates = Vec::new();
        let mut heights = [MIN_Y; 256];
        let fast_plan = self.router.final_plan.as_ref();
        let y_sky = match fast_plan.and_then(|p| p.sky.as_ref()) {
            Some(sky) => {
                let mut clear = self.find_chunk_clear_y(sky, chunk_x, chunk_z, lattices);
                if let Some(d) = density {
                    clear = clear.max(d.max_y().saturating_add(1));
                }
                aquifer.chunk_sky_y(clear)
            }
            None => MIN_Y + HEIGHT,
        };
        let fill_len = (y_sky - MIN_Y) as usize;
        let fill_cells = fill_len.div_ceil(8);
        let all_cells = if fill_cells >= 64 {
            u64::MAX
        } else {
            (1u64 << fill_cells) - 1
        };
        let memo = lattices.memo();
        let mut noodle_checked = [0u64; 16];
        let mut noodle_active = [0u64; 16];
        let default_block = self.blocks.default_block;
        let default_fluid = self.blocks.default_fluid;
        let lava = self.blocks.lava;
        let lava_floor = aquifer.lava_floor();
        // Iterate `lz` outer and `lx` inner so consecutive columns write into
        // adjacent `u16` slots of the same 32-byte cache line in `sec_blocks`.
        // `fluid_updates` is sorted back into `(lx, lz, y desc)` order below.
        for lz in 0..16 {
            let cz = lz >> 2;
            for lx in 0..16 {
                let cx = lx >> 2;
                let column = (lz << 4) | lx;
                let (x, z) = (chunk_x * 16 + lx as i32, chunk_z * 16 + lz as i32);
                let pass = column::Column {
                    graph: &self.graph,
                    lattices,
                    memo,
                    x,
                    z,
                };
                if let Some(plan) = fast_plan {
                    if fill_len > 0 {
                        pass.eval_from(plan.left, MIN_Y, &mut densities[..fill_len], buffers);
                        let beard_span = match (density, beard.as_mut()) {
                            (Some(d), Some(buf)) => {
                                d.sample_column_into(x, z, MIN_Y, &mut buf[..fill_len])
                            }
                            _ => None,
                        };
                        if let Some(gate) = plan.noodle_gate {
                            let sub = (cz << 2) | cx;
                            let skip_cells = noodle_checked[sub] & !noodle_active[sub];
                            let mut candidates = all_cells & !skip_cells;
                            if candidates != 0 {
                                let mut need_cells = 0u64;
                                let mut check_neg = aquifer.needs_negative_density(x, z);
                                while candidates != 0 {
                                    let cell = candidates.trailing_zeros() as usize;
                                    candidates &= candidates - 1;
                                    let lo = cell * 8;
                                    let hi = (lo + 8).min(fill_len);
                                    let mut needed = beard_span
                                        .is_some_and(|(bl, bh)| bl < hi && bh >= lo)
                                        || densities[lo..hi].iter().any(|&v| v > 0.0);
                                    if !needed {
                                        let y_lo = MIN_Y + lo as i32;
                                        let y_hi = MIN_Y + hi as i32 - 1;
                                        if y_hi >= lava_floor {
                                            if y_lo <= lava_floor {
                                                needed = true;
                                            } else {
                                                // Aquifer slab height is 12 >= 8, so an 8-block
                                                // cell overlaps at most two slabs (its ends).
                                                needed = check_neg(y_lo) || check_neg(y_hi);
                                            }
                                        }
                                    }
                                    if needed {
                                        need_cells |= 1u64 << cell;
                                    }
                                }
                                drop(check_neg);
                                let unchecked = need_cells & !noodle_checked[sub];
                                if unchecked != 0
                                    && let Some(found) = lattices.active_range_choice_cells(
                                        &self.graph,
                                        gate.input,
                                        cx,
                                        lz >> 2,
                                        unchecked,
                                        gate.min,
                                        gate.max,
                                    )
                                {
                                    noodle_checked[sub] |= unchecked;
                                    noodle_active[sub] |= found;
                                }
                                let active_need = need_cells & noodle_active[sub];
                                if active_need != 0 {
                                    let mut mask = [false; column::LEN];
                                    let mask = &mut mask[..fill_len];
                                    let mut check_neg = aquifer.needs_negative_density(x, z);
                                    let mut rem = active_need;
                                    while rem != 0 {
                                        let cell = rem.trailing_zeros() as usize;
                                        rem &= rem - 1;
                                        let lo = cell * 8;
                                        let hi = (lo + 8).min(fill_len);
                                        for i in lo..hi {
                                            let v = densities[i];
                                            let has_beard = beard_span
                                                .is_some_and(|(bl, bh)| i >= bl && i <= bh)
                                                && beard.as_ref().is_some_and(|b| b[i] != 0.0);
                                            mask[i] =
                                                v > 0.0 || has_beard || check_neg(MIN_Y + i as i32);
                                        }
                                    }
                                    drop(check_neg);
                                    pass.eval_min_right(
                                        plan.left,
                                        plan.right,
                                        MIN_Y,
                                        &mut densities[..fill_len],
                                        mask,
                                        buffers,
                                    );
                                }
                            }
                        } else {
                            let mut mask = [false; column::LEN];
                            let mask = &mut mask[..fill_len];
                            let mut check_neg = aquifer.needs_negative_density(x, z);
                            for (i, (m, &v)) in mask
                                .iter_mut()
                                .zip(densities[..fill_len].iter())
                                .enumerate()
                            {
                                let has_beard = beard_span
                                    .is_some_and(|(bl, bh)| i >= bl && i <= bh)
                                    && beard.as_ref().is_some_and(|b| b[i] != 0.0);
                                *m = v > 0.0 || has_beard || check_neg(MIN_Y + i as i32);
                            }
                            drop(check_neg);
                            pass.eval_min_right(
                                plan.left,
                                plan.right,
                                MIN_Y,
                                &mut densities[..fill_len],
                                mask,
                                buffers,
                            );
                        }
                        if let (Some((lo, hi)), Some(buf)) = (beard_span, beard.as_mut()) {
                            for (d, b) in densities[lo..=hi].iter_mut().zip(&mut buf[lo..=hi]) {
                                *d += *b;
                                *b = 0.0;
                            }
                        }
                    }
                } else {
                    pass.eval(self.router.final_density, &mut densities, buffers);
                    if let Some(density) = density {
                        density.add_column(x, z, MIN_Y, &mut densities);
                    }
                }
                let mut lookup = aquifer.column(x, z);
                let mut top = MIN_Y;
                if fill_len > 0 {
                    let top_section = (fill_len - 1) >> 4;
                    for s in (0..=top_section).rev() {
                        let base_idx = s << 4;
                        let count = (fill_len - base_idx).min(16);
                        let sec_blocks = &mut sections[s].blocks;
                        if count == 16
                            && densities[base_idx..base_idx + 16].iter().all(|&d| d > 0.0)
                        {
                            if top == MIN_Y {
                                top = MIN_Y + base_idx as i32 + 16;
                            }
                            for ly in 0..16 {
                                sec_blocks[(ly << 8) | column] = default_block;
                            }
                            continue;
                        }
                        for ly in (0..count).rev() {
                            let idx = base_idx | ly;
                            let y = MIN_Y + idx as i32;
                            let d = densities[idx];
                            if d > 0.0 {
                                if top == MIN_Y {
                                    top = y + 1;
                                }
                                sec_blocks[(ly << 8) | column] = default_block;
                                continue;
                            }
                            if y < lava_floor {
                                if top == MIN_Y {
                                    top = y + 1;
                                }
                                sec_blocks[(ly << 8) | column] = lava;
                                continue;
                            }
                            let (substance, update) = lookup(y, d);
                            let state = match substance {
                                Substance::Solid => default_block,
                                Substance::Air => continue,
                                Substance::Fluid => default_fluid,
                                Substance::Lava => lava,
                            };
                            if top == MIN_Y {
                                top = y + 1;
                            }
                            sec_blocks[(ly << 8) | column] = state;
                            if update && matches!(substance, Substance::Fluid | Substance::Lava) {
                                fluid_updates.push(((idx as u32) << 8) | column as u32);
                            }
                        }
                    }
                }
                heights[column] = top;
            }
        }
        if fluid_updates.len() > 1 {
            fluid_updates.sort_unstable_by_key(|&entry| {
                (
                    entry & 0xF,
                    (entry >> 4) & 0xF,
                    std::cmp::Reverse(entry >> 8),
                )
            });
        }
        (fluid_updates, heights)
    }

    /// Runs the material rules down each column, turning stone into
    /// bedrock, deepslate, ores and each biome's surface, and raises
    /// badlands pillars and icebergs.
    fn surface(
        &self,
        sections: &mut [Section],
        heights: &[i32; 256],
        biomes: &mut ChunkBiomes,
        chunk_biomes: &BiomeSet,
        [chunk_x, chunk_z]: [i32; 2],
        lattices: &Lattices,
    ) {
        let block_biomes: [BlockBiomes; SECTIONS] = std::array::from_fn(|i| {
            std::mem::replace(&mut sections[i].block_biomes, BlockBiomes::Uniform(0))
        });
        let default_block = self.blocks.default_block;
        let above_rule = self
            .material
            .specialise(chunk_biomes, Some(true))
            .and_then(|r| r.prune_ore_veins(&self.graph, lattices))
            .and_then(|r| r.strip_default_fallback(default_block));
        let below_rule = self
            .material
            .specialise(chunk_biomes, Some(false))
            .and_then(|r| r.prune_ore_veins(&self.graph, lattices))
            .and_then(|r| r.strip_default_fallback(default_block));
        let above_deep = above_rule.as_ref().and_then(|r| {
            let bound = r.floor_depth_bound()?;
            let deep = r
                .specialise_deep()
                .and_then(|d| d.strip_default_fallback(default_block));
            let deep_max_y = deep.as_ref().and_then(Rule::max_y_exclusive);
            let deep_max_sb = deep.as_ref().map_or(Some(0), Rule::max_stone_below);
            Some((bound, deep, deep_max_y, deep_max_sb))
        });
        let below_bands = match &below_rule {
            None => Some(Vec::new()),
            Some(r) if !r.uses_column_context() => {
                Some(r.compile_y_bands(MIN_Y, MIN_Y + HEIGHT, default_block))
            }
            Some(_) => None,
        };
        let blocks = RuleBlocks {
            default_block,
            fluids: [self.blocks.default_fluid, self.blocks.lava],
        };
        let needs_secondary = above_rule.as_ref().is_some_and(Rule::uses_secondary)
            || below_rule.as_ref().is_some_and(Rule::uses_secondary);
        let memo = lattices.memo();
        let surface_corners = self.router.chunk_surface_input.map(|input| {
            let (ox, oz) = (chunk_x * 16, chunk_z * 16);
            [
                self.graph
                    .sample_with(input, [ox, 0, oz], Mode::Point, memo),
                self.graph
                    .sample_with(input, [ox + 16, 0, oz], Mode::Point, memo),
                self.graph
                    .sample_with(input, [ox, 0, oz + 16], Mode::Point, memo),
                self.graph
                    .sample_with(input, [ox + 16, 0, oz + 16], Mode::Point, memo),
            ]
        });
        let noises = &self.graph.noises;
        {
            let mut world = Surface::new(
                self,
                biomes,
                chunk_biomes,
                Some(&block_biomes),
                [chunk_x, chunk_z],
                lattices,
                memo,
            );
            for lz in 0..16 {
                let tz = lz as f32 * 0.0625;
                let z = chunk_z * 16 + lz as i32;
                let z_f = f64::from(z);
                let base_x = chunk_x * 16;
                let xs_lo = std::array::from_fn(|k| f64::from(base_x + k as i32));
                let xs_hi = std::array::from_fn(|k| f64::from(base_x + 8 + k as i32));
                let zs = [z_f; 8];
                let surf_lo = noises[self.surface_noise as usize].sample_xz_8(xs_lo, zs);
                let surf_hi = noises[self.surface_noise as usize].sample_xz_8(xs_hi, zs);
                let (sec_lo, sec_hi) = if needs_secondary {
                    (
                        noises[self.secondary_noise as usize].sample_xz_8(xs_lo, zs),
                        noises[self.secondary_noise as usize].sample_xz_8(xs_hi, zs),
                    )
                } else {
                    ([0.0; 8], [0.0; 8])
                };
                for lx in 0..16 {
                    let x = base_x + lx as i32;
                    let index = lz * 16 + lx;
                    let mut column = SectionColumn::new(sections, lx, lz, default_block);
                    world.start_column(x, z);
                    let mut height = heights[index];
                    let biome = world.biome(x, height, z);
                    if biome == self.eroded_badlands {
                        height = self.pillars.badlands(
                            noises,
                            &self.blocks.pillars,
                            &mut column,
                            x,
                            z,
                            height,
                        );
                    }
                    let steep = steep(heights, lx as i32, lz as i32);
                    let preliminary = match surface_corners {
                        Some([c00, c10, c01, c11]) => {
                            let tx = lx as f32 * 0.0625;
                            weighted(tz, weighted(tx, c00, c10), weighted(tx, c01, c11))
                        }
                        None => self.graph.sample_with(
                            self.router.chunk_surface,
                            [x, 0, z],
                            Mode::Point,
                            memo,
                        ),
                    };
                    let surface_sample = if lx < 8 { surf_lo[lx] } else { surf_hi[lx - 8] };
                    let secondary_sample = if lx < 8 { sec_lo[lx] } else { sec_hi[lx - 8] };
                    let info = self.column_info_from_samples(
                        x,
                        z,
                        steep,
                        preliminary,
                        surface_sample,
                        secondary_sample,
                    );
                    let range = MIN_Y..height.min(MIN_Y + HEIGHT);
                    run_rules_split(
                        above_rule.as_ref(),
                        above_deep
                            .as_ref()
                            .map(|(bound, rule, max_y, max_sb)| DeepAbove {
                                bound: *bound,
                                rule: rule.as_ref(),
                                max_y: *max_y,
                                max_sb: *max_sb,
                            }),
                        below_rule.as_ref(),
                        below_bands.as_deref(),
                        &mut world,
                        &mut column,
                        &info,
                        range,
                        &blocks,
                    );
                    if self.frozen_oceans.contains(&biome) {
                        let melts =
                            Temperature::melts(self.temperature_of(biome, [x, self.sea_level, z]));
                        self.pillars.iceberg(
                            noises,
                            &self.blocks.pillars,
                            self.random,
                            &mut column,
                            [x, z],
                            info.min_surface,
                            self.sea_level,
                            melts,
                        );
                    }
                }
            }
        }
        for (section, biomes) in sections.iter_mut().zip(block_biomes) {
            section.block_biomes = biomes;
        }
    }

    /// What the material rules know of the column at `x`, `z`.
    fn column_info(&self, x: i32, z: i32, steep: bool, memo: &Memo) -> Column {
        let preliminary =
            self.graph
                .sample_with(self.router.chunk_surface, [x, 0, z], Mode::Point, memo);
        self.column_info_with(x, z, steep, preliminary, true)
    }

    fn column_info_with(
        &self,
        x: i32,
        z: i32,
        steep: bool,
        preliminary: f32,
        needs_secondary: bool,
    ) -> Column {
        let noise = |id: u32| &self.graph.noises[id as usize];
        let surface_sample = noise(self.surface_noise).sample(f64::from(x), 0.0, f64::from(z));
        let secondary_sample = if needs_secondary {
            noise(self.secondary_noise).sample(f64::from(x), 0.0, f64::from(z))
        } else {
            0.0
        };
        self.column_info_from_samples(x, z, steep, preliminary, surface_sample, secondary_sample)
    }

    fn column_info_from_samples(
        &self,
        x: i32,
        z: i32,
        steep: bool,
        preliminary: f32,
        surface_sample: f32,
        secondary_sample: f32,
    ) -> Column {
        // A depth between -1 and 0 is zero, which still allows badlands bands.
        let surface_depth = (f64::from(surface_sample) * 2.75
            + 3.0
            + self.random.at(x, 0, z).next_double() * 0.25) as i32;
        Column {
            x,
            z,
            surface_depth,
            secondary: f64::from(secondary_sample),
            min_surface: preliminary.floor() as i32 + surface_depth - 8,
            steep,
        }
    }
}

/// The blocks the material rules tell apart in a filled column.
pub(crate) struct RuleBlocks {
    /// The only block rules replace.
    pub default_block: State,
    pub fluids: [State; 2],
}

/// Runs material rules down the `heights` of one column, top to bottom.
pub(crate) fn run_rules(
    material: &Rule,
    world: &mut impl World,
    column: &mut impl ColumnBlocks,
    info: &Column,
    heights: std::ops::Range<i32>,
    blocks: &RuleBlocks,
) {
    run_rules_split(
        Some(material),
        None,
        Some(material),
        None,
        world,
        column,
        info,
        heights,
        blocks,
    );
}

struct DeepAbove<'a> {
    bound: crate::material::FloorDepthBound,
    rule: Option<&'a Rule>,
    max_y: Option<i32>,
    max_sb: Option<i32>,
}

/// Runs material rules down the `heights` of one column, selecting `above` for
/// heights at or above `info.min_surface` and `below` underneath. When
/// `below_bands` is provided, the underground rule does not depend on
/// `stone_above`, `stone_below` or `water` and runs directly per compiled band.
#[allow(clippy::too_many_arguments)]
fn run_rules_split(
    above: Option<&Rule>,
    above_deep: Option<DeepAbove<'_>>,
    below: Option<&Rule>,
    below_bands: Option<&[BandRule]>,
    world: &mut impl World,
    column: &mut impl ColumnBlocks,
    info: &Column,
    heights: std::ops::Range<i32>,
    blocks: &RuleBlocks,
) {
    let min_y = heights.start;
    let fluid = |b: u16| blocks.fluids.contains(&b);
    if let Some(bands) = below_bands {
        let above_start = info.min_surface.clamp(heights.start, heights.end);
        if let Some(above_rule) = above
            && above_start < heights.end
        {
            let max_sb = above_rule.max_stone_below();
            let deep_info =
                above_deep.map(|d| (d.bound.threshold(info), d.rule, d.max_y, d.max_sb));
            let mut stone_above = 0;
            let mut water = None;
            let mut stone_below = None;
            for y in (above_start..heights.end).rev() {
                let block = column.get(y);
                if block == 0 {
                    stone_above = 0;
                    water = None;
                    stone_below = None;
                    continue;
                }
                if fluid(block) {
                    if water.is_none() {
                        water = Some(y + 1);
                    }
                    stone_below = None;
                    continue;
                }
                stone_above += 1;
                if block != blocks.default_block {
                    if stone_below.is_some_and(|b| b == y) {
                        stone_below = None;
                    }
                    continue;
                }
                let (active_rule, active_max_sb) = match deep_info {
                    Some((thresh, deep_rule, deep_max_y, deep_max_sb)) if stone_above > thresh => {
                        match deep_rule {
                            Some(rule) if !deep_max_y.is_some_and(|my| y >= my) => {
                                (rule, deep_max_sb)
                            }
                            _ => {
                                if stone_below.is_some_and(|b| b == y) {
                                    stone_below = None;
                                }
                                continue;
                            }
                        }
                    }
                    _ => (above_rule, max_sb),
                };
                let sb = match active_max_sb {
                    Some(0) => {
                        if stone_below.is_some_and(|b| b == y) {
                            stone_below = None;
                        }
                        i32::MAX
                    }
                    Some(1) => {
                        if y > min_y && matches!(column.get(y - 1), b if b == 0 || fluid(b)) {
                            1
                        } else {
                            2
                        }
                    }
                    _ => {
                        let bottom = *stone_below.get_or_insert_with(|| {
                            let mut bottom = y;
                            while bottom > min_y
                                && !matches!(column.get(bottom - 1), b if b == 0 || fluid(b))
                            {
                                bottom -= 1;
                            }
                            bottom
                        });
                        if y == bottom {
                            stone_below = None;
                        }
                        if bottom == min_y {
                            i32::MAX
                        } else {
                            y - bottom + 1
                        }
                    }
                };
                let here = Here {
                    y,
                    stone_above,
                    stone_below: sb,
                    water,
                };
                if let Some(state) = active_rule.apply(world, info, &here)
                    && state != blocks.default_block
                {
                    column.set(y, state);
                }
            }
        }
        if heights.start < above_start {
            run_below_bands(
                bands,
                world,
                column,
                info,
                heights.start..above_start,
                blocks.default_block,
            );
        }
        return;
    }

    let below_max_y = below.and_then(Rule::max_y_exclusive);
    let max_sb = match (
        above.map_or(Some(0), Rule::max_stone_below),
        below.map_or(Some(0), Rule::max_stone_below),
    ) {
        (Some(a), Some(b)) => Some(a.max(b)),
        _ => None,
    };
    let mut stone_above = 0;
    let mut water = None;
    let mut stone_below = None;
    for y in heights.rev() {
        let block = column.get(y);
        if block == 0 {
            stone_above = 0;
            water = None;
            stone_below = None;
            continue;
        }
        if fluid(block) {
            if water.is_none() {
                water = Some(y + 1);
            }
            stone_below = None;
            continue;
        }
        stone_above += 1;
        let sb = match max_sb {
            Some(0) => i32::MAX,
            Some(1) => {
                if y > min_y && matches!(column.get(y - 1), b if b == 0 || fluid(b)) {
                    1
                } else {
                    2
                }
            }
            _ => {
                let bottom = *stone_below.get_or_insert_with(|| {
                    // The bottom of this run of solid blocks.
                    let mut bottom = y;
                    while bottom > min_y
                        && !matches!(column.get(bottom - 1), b if b == 0 || fluid(b))
                    {
                        bottom -= 1;
                    }
                    bottom
                });
                if y == bottom {
                    stone_below = None;
                }
                if bottom == min_y {
                    i32::MAX
                } else {
                    y - bottom + 1
                }
            }
        };
        if block != blocks.default_block {
            continue;
        }
        let Some(rule) = (if y >= info.min_surface {
            above
        } else if below_max_y.is_some_and(|max_y| y >= max_y) {
            continue;
        } else {
            below
        }) else {
            continue;
        };
        let here = Here {
            y,
            stone_above,
            stone_below: sb,
            water,
        };
        if let Some(state) = rule.apply(world, info, &here)
            && state != blocks.default_block
        {
            column.set(y, state);
        }
    }
}

/// Applies compiled context-free underground bands across `below_range`.
fn run_below_bands(
    bands: &[BandRule],
    world: &mut impl World,
    column: &mut impl ColumnBlocks,
    info: &Column,
    below_range: std::ops::Range<i32>,
    default_block: State,
) {
    for band in bands {
        let lo = band.range.start.max(below_range.start);
        let hi = band.range.end.min(below_range.end);
        if lo >= hi {
            continue;
        }
        match &band.kind {
            BandKind::Block(state) => {
                let state = *state;
                if state != default_block {
                    for y in lo..hi {
                        if column.get(y) == default_block {
                            column.set(y, state);
                        }
                    }
                }
            }
            BandKind::GradientBlock {
                random,
                true_at,
                false_at,
                state,
                fallback,
            } => {
                let state = *state;
                let fallback = *fallback;
                let true_at = *true_at;
                let false_at = *false_at;
                let span = f64::from(false_at - true_at);
                if lo > true_at && hi <= false_at {
                    for y in lo..hi {
                        if column.get(y) != default_block {
                            continue;
                        }
                        let chance = f64::from(false_at - y) / span;
                        let target = if f64::from(random.float_at(info.x, y, info.z)) < chance {
                            Some(state)
                        } else {
                            fallback
                        };
                        if let Some(s) = target
                            && s != default_block
                        {
                            column.set(y, s);
                        }
                    }
                } else {
                    for y in lo..hi {
                        if column.get(y) != default_block {
                            continue;
                        }
                        let hit = if y <= true_at {
                            true
                        } else if y >= false_at {
                            false
                        } else {
                            let chance = f64::from(false_at - y) / span;
                            f64::from(random.float_at(info.x, y, info.z)) < chance
                        };
                        let target = if hit { Some(state) } else { fallback };
                        if let Some(s) = target
                            && s != default_block
                        {
                            column.set(y, s);
                        }
                    }
                }
            }
            BandKind::General(rule) => {
                for y in (lo..hi).rev() {
                    if column.get(y) != default_block {
                        continue;
                    }
                    let here = Here {
                        y,
                        stone_above: 0,
                        stone_below: i32::MAX,
                        water: None,
                    };
                    if let Some(state) = rule.apply(world, info, &here)
                        && state != default_block
                    {
                        column.set(y, state);
                    }
                }
            }
        }
    }
}

/// One column of a chunk's sections.
struct SectionColumn<'a> {
    sections: &'a mut [Section],
    index: usize,
    /// What lies outside the world, so a search down stops there.
    outside: State,
}

impl<'a> SectionColumn<'a> {
    #[inline(always)]
    fn new(sections: &'a mut [Section], lx: usize, lz: usize, outside: State) -> Self {
        Self {
            sections,
            index: lz * 16 + lx,
            outside,
        }
    }

    #[inline(always)]
    fn slot(&self, y: i32) -> Option<(usize, usize)> {
        let i = usize::try_from(y - MIN_Y)
            .ok()
            .filter(|&i| i < HEIGHT as usize)?;
        Some((i >> 4, (i & 15) * 256 + self.index))
    }
}

impl ColumnBlocks for SectionColumn<'_> {
    #[inline(always)]
    fn get(&self, y: i32) -> State {
        self.slot(y)
            .map_or(self.outside, |(s, i)| self.sections[s].blocks[i])
    }

    #[inline(always)]
    fn set(&mut self, y: i32, state: State) {
        if let Some((s, i)) = self.slot(y) {
            self.sections[s].blocks[i] = state;
        }
    }
}

/// What carvers need to know of a chunk's terrain, from
/// [`Generator::generate_carved`].
pub struct Carving<'a> {
    heights: [i32; 256],
    aquifer: AquiferSampler<'a>,
    surface: Surface<'a>,
}

impl Carving<'_> {
    /// What a carved-out block at `x`, `y`, `z` in the chunk holds: what
    /// the aquifer puts where the density is zero, or `None` where it keeps
    /// the block solid. The second value marks fluid due a generation update.
    pub fn opened(&mut self, x: i32, y: i32, z: i32) -> (Option<State>, bool) {
        let blocks = &self.surface.generator.blocks;
        let (substance, update) = self.aquifer.substance([x, y, z], 0.0);
        let state = match substance {
            Substance::Solid => None,
            Substance::Air => Some(0),
            Substance::Fluid => Some(blocks.default_fluid),
            Substance::Lava => Some(blocks.lava),
        };
        (
            state,
            update && matches!(substance, Substance::Fluid | Substance::Lava),
        )
    }

    /// What the material rules put at `x`, `y`, `z` in the chunk as the top
    /// block of the ground, under fluid or not. Slopes come from the noise terrain.
    pub fn top_material(&mut self, x: i32, y: i32, z: i32, under_fluid: bool) -> Option<State> {
        self.floor_material([x, y, z], under_fluid.then_some(y + 1), 1)
    }

    /// The surface rule for a newly exposed floor in its original column.
    pub fn floor_material(
        &mut self,
        [x, y, z]: [i32; 3],
        water: Option<i32>,
        stone_below: i32,
    ) -> Option<State> {
        let generator = self.surface.generator;
        if self.surface.column != [x, z] {
            self.surface.start_column(x, z);
        }
        let steep = steep(&self.heights, x & 15, z & 15);
        let info = generator.column_info(x, z, steep, self.surface.memo);
        let here = Here {
            y,
            stone_above: 1,
            stone_below,
            water,
        };
        generator.material.apply(&mut self.surface, &info, &here)
    }
}

/// The material rules' view of a chunk being generated.
struct Surface<'a> {
    generator: &'a Generator,
    biomes: &'a mut ChunkBiomes,
    chunk_biomes: &'a BiomeSet,
    /// Pre-zoomed block biomes for every section in this chunk, borrowed during
    /// `Generator::surface` so biome lookups avoid re-zooming.
    block_biomes: Option<&'a [BlockBiomes; SECTIONS]>,
    chunk: [i32; 2],
    lattices: &'a Lattices,
    memo: &'a Memo,
    /// The column the rules are working down, and what has been worked out
    /// for it so far.
    column: [i32; 2],
    /// Whether `column` lies inside `chunk` (covered by `chunk_biomes`).
    column_in_chunk: bool,
    /// Cached biome for the last queried height in `column`.
    last_biome: (i32, u16),
    /// Two dimensional noise values, by noise.
    noises: Vec<(u32, f32)>,
    /// Biome registry ids up the column, for each section whose bit is set
    /// in `biomes_ready`.
    biomes_ready: u32,
    column_biomes: [u16; column::LEN],
    /// Density functions' values up the column, by `(node, min_y, max_y)`.
    /// `None` means every height in `min_y..max_y` evaluated `<= 0.0`, so the
    /// buffer was returned immediately to `buffers`.
    values: Vec<(NodeId, i32, i32, Option<Box<column::Values>>)>,
    buffers: column::Buffers,
}

impl<'a> Surface<'a> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        generator: &'a Generator,
        biomes: &'a mut ChunkBiomes,
        chunk_biomes: &'a BiomeSet,
        block_biomes: Option<&'a [BlockBiomes; SECTIONS]>,
        chunk: [i32; 2],
        lattices: &'a Lattices,
        memo: &'a Memo,
    ) -> Self {
        Self {
            generator,
            biomes,
            chunk_biomes,
            block_biomes,
            chunk,
            lattices,
            memo,
            column: [i32::MIN; 2],
            column_in_chunk: false,
            last_biome: (i32::MIN, 0),
            noises: Vec::new(),
            biomes_ready: 0,
            column_biomes: [0; column::LEN],
            values: Vec::new(),
            buffers: column::Buffers::default(),
        }
    }

    /// Moves on to the column at `x`, `z`.
    fn start_column(&mut self, x: i32, z: i32) {
        self.column = [x, z];
        self.column_in_chunk = (x >> 4) == self.chunk[0] && (z >> 4) == self.chunk[1];
        self.last_biome = (i32::MIN, 0);
        self.noises.clear();
        self.biomes_ready = 0;
        while let Some((_, _, _, buffer)) = self.values.pop() {
            if let Some(buffer) = buffer {
                self.buffers.give(buffer);
            }
        }
    }
}

impl World for Surface<'_> {
    fn graph(&self) -> &Graph {
        &self.generator.graph
    }

    fn mode(&self) -> Mode<'_> {
        Mode::Chunk(self.lattices)
    }

    fn memo(&self) -> &Memo {
        self.memo
    }

    fn noise_2d(&mut self, id: u32, x: i32, z: i32) -> f32 {
        let sample =
            || self.generator.graph.noises[id as usize].sample(f64::from(x), 0.0, f64::from(z));
        if self.column != [x, z] {
            return sample();
        }
        if let Some(&(_, v)) = self.noises.iter().find(|n| n.0 == id) {
            return v;
        }
        let v = sample();
        self.noises.push((id, v));
        v
    }

    fn may_have_any_biome(&self, ids: &[u16], x: i32, z: i32) -> bool {
        // When `block_biomes` is set, the active rules are already specialised
        // to `chunk_biomes`, so every remaining biome condition can match.
        if self.block_biomes.is_none() && self.column == [x, z] && self.column_in_chunk {
            self.chunk_biomes.contains_any(ids)
        } else {
            true
        }
    }

    fn biome(&mut self, x: i32, y: i32, z: i32) -> u16 {
        if let Some(block_biomes) = self.block_biomes
            && self.column == [x, z]
            && self.column_in_chunk
            && (MIN_Y..MIN_Y + HEIGHT).contains(&y)
        {
            let i = (y - MIN_Y) as usize;
            return match &block_biomes[i >> 4] {
                BlockBiomes::Uniform(id) => *id,
                BlockBiomes::Mixed(blocks) => {
                    blocks[((i & 15) << 8) | (((z & 15) as usize) << 4) | (x & 15) as usize]
                }
            };
        }
        let g = self.generator;
        if self.column != [x, z] || !(MIN_Y..MIN_Y + HEIGHT).contains(&y) {
            return g.biome_ids[self.biomes.at_block(g, x, y, z, self.memo)];
        }
        if self.last_biome.0 == y {
            return self.last_biome.1;
        }
        // A section's worth at a time: the rules mostly ask near the surface.
        let i = (y - MIN_Y) as usize;
        let section = i / 16;
        if self.biomes_ready & 1 << section == 0 {
            let mut indices = [0; 16];
            let bottom = MIN_Y + (section * 16) as i32;
            self.biomes
                .column(g, [x, bottom, z], &mut indices, self.memo);
            for (id, index) in self.column_biomes[section * 16..].iter_mut().zip(indices) {
                *id = g.biome_ids[index];
            }
            self.biomes_ready |= 1 << section;
        }
        let id = self.column_biomes[i];
        self.last_biome = (y, id);
        id
    }

    fn column_value(&mut self, id: NodeId, y: i32) -> f32 {
        self.column_value_in(id, y, None)
    }

    fn column_value_in(&mut self, id: NodeId, y: i32, range: Option<std::ops::Range<i32>>) -> f32 {
        let i = (y - MIN_Y) as usize;
        if let Some((_, _, _, values)) = self
            .values
            .iter()
            .find(|&&(entry_id, lo, hi, _)| entry_id == id && y >= lo && y < hi)
        {
            return values.as_deref().map_or(0.0, |v| v[i]);
        }
        let (lo, hi) = match range {
            Some(r) => (r.start.max(MIN_Y), r.end.min(MIN_Y + HEIGHT)),
            None => (MIN_Y, MIN_Y + HEIGHT),
        };
        let mut values = self.buffers.take();
        let pass = column::Column {
            graph: &self.generator.graph,
            lattices: self.lattices,
            memo: self.memo,
            x: self.column[0],
            z: self.column[1],
        };
        let lo_idx = (lo - MIN_Y) as usize;
        let hi_idx = (hi - MIN_Y) as usize;
        pass.eval_from(id, lo, &mut values[lo_idx..hi_idx], &mut self.buffers);
        let v = values[i];
        if values[lo_idx..hi_idx].iter().all(|&val| val <= 0.0) {
            self.buffers.give(values);
            self.values.push((id, lo, hi, None));
            return 0.0;
        }
        self.values.push((id, lo, hi, Some(values)));
        v
    }

    fn cold(&mut self, x: i32, y: i32, z: i32) -> bool {
        let biome = self.biome(x, y, z);
        self.generator.is_cold(biome, [x, y, z])
    }

    fn band(&mut self, x: i32, y: i32, z: i32) -> State {
        let g = self.generator;
        let offset =
            (f64::from(self.noise_2d(g.band_offset_noise, x, z)) * 4.0 + 0.5).floor() as i32;
        g.bands[(y + offset).rem_euclid(192) as usize]
    }

    fn ore_random(&self) -> XoroshiroSeeder {
        self.generator.ore_random
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::test_util::ReferenceChunk;

    #[test]
    fn reusing_scratch_across_equal_sized_graphs_uses_the_new_input() {
        let mut scratch = Scratch::default();
        for (input, expected) in [(0, 11.0), (1, 22.0)] {
            let graph = Graph {
                nodes: vec![
                    Node::Constant(11.0),
                    Node::Constant(22.0),
                    Node::Upscale {
                        input,
                        cells: [4, 8, 4],
                    },
                ],
                axes: vec![0; 3],
                bounds: vec![(11.0, 22.0); 3],
                noises: Vec::new(),
                blended: Vec::new(),
            };
            let plan = Arc::new(LatticePlan::new(&graph, &[2]));
            let cache = Arc::new(BorderLatticeCache::new());
            let lattices = Scratch::density_for(&mut scratch.density, &graph, &plan, &cache, 0, 0);
            let value = graph.sample_with(2, [1, 2, 3], Mode::Chunk(lattices), lattices.memo());
            assert_eq!(value, expected);
        }
    }

    #[test]
    fn shared_worldgen_preserves_whole_chunks_in_both_dimensions() {
        let definitions = Worldgen::load();
        let overworld = Generator::with_worldgen(42, &definitions);
        let nether = crate::Nether::with_worldgen(-17, &definitions);
        drop(definitions);

        assert!(overworld.generate(-2, 3) == Generator::new(42).generate(-2, 3));
        assert!(nether.generate(4, -1) == crate::Nether::new(-17).generate(4, -1));
    }

    #[test]
    fn surface_extensions_match_vanilla() {
        const COLUMN_SIZE: usize = HEIGHT as usize;
        struct SampleColumn([State; COLUMN_SIZE]);

        impl ColumnBlocks for SampleColumn {
            fn get(&self, y: i32) -> State {
                self.0.get((y - MIN_Y) as usize).copied().unwrap_or(0)
            }

            fn set(&mut self, y: i32, state: State) {
                self.0[(y - MIN_Y) as usize] = state;
            }
        }

        let Some(text) = crate::test_util::reference("columns.txt") else {
            return;
        };
        let biomes = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
        let mut generators = HashMap::new();
        for line in text.lines() {
            let (input, expected) = line.split_once(" :").unwrap();
            let mut fields = input.split_whitespace();
            let shape = fields.next().unwrap();
            let seed = fields.next().unwrap().parse().unwrap();
            let [x, z, floor, top] =
                std::array::from_fn(|_| fields.next().unwrap().parse().unwrap());
            let generator = generators
                .entry(seed)
                .or_insert_with(|| Generator::new(seed));
            let blocks = &generator.blocks.pillars;
            let original = std::array::from_fn(|i| {
                let y = MIN_Y + i as i32;
                if y < floor {
                    blocks.stone
                } else if y < top {
                    blocks.water
                } else {
                    0
                }
            });
            let mut column = SampleColumn(original);
            let noises = &generator.graph.noises;
            if shape == "badlands" {
                let height = generator
                    .pillars
                    .badlands(noises, blocks, &mut column, x, z, top);
                assert_eq!(height, expected.trim().parse::<i32>().unwrap(), "{line}");
                let mut expected = original;
                expected[(top - MIN_Y) as usize..(height - MIN_Y) as usize].fill(blocks.stone);
                assert_eq!(column.0, expected, "{line}");
            } else {
                assert_eq!(shape, "iceberg");
                let lowest = fields.next().unwrap().parse().unwrap();
                let biome = biomes.id_of(fields.next().unwrap()).unwrap() as u16;
                let sea = generator.sea_level;
                let melts = Temperature::melts(generator.temperature_of(biome, [x, sea, z]));
                generator.pillars.iceberg(
                    noises,
                    blocks,
                    generator.random,
                    &mut column,
                    [x, z],
                    lowest,
                    sea,
                    melts,
                );
                let mut expected_column = original;
                for write in expected.split_whitespace() {
                    let (y, name) = write.split_once('=').unwrap();
                    let id = glowberry_data::BlockId::from_name(name)
                        .unwrap()
                        .default_state()
                        .id();
                    expected_column[(y.parse::<i32>().unwrap() - MIN_Y) as usize] = id;
                }
                let first_difference = column
                    .0
                    .iter()
                    .zip(expected_column)
                    .position(|(&a, b)| a != b);
                assert!(
                    first_difference.is_none(),
                    "{line}, first difference at y={}",
                    MIN_Y + first_difference.unwrap_or_default() as i32
                );
            }
        }
    }

    #[test]
    fn marked_badlands_water_flows_in_column_order() {
        // These flows meet at (-605, 62, 2844). Reversing them makes a source.
        let chunk = Generator::new(-7201781277196754223).generate(-38, 177);
        let marks: Vec<_> = chunk
            .fluid_updates
            .iter()
            .filter_map(|&pos| {
                let x = -38 * 16 + (pos & 15) as i32;
                let z = 177 * 16 + ((pos >> 4) & 15) as i32;
                let y = MIN_Y + (pos >> 8) as i32;
                (y == 62 && matches!((x, z), (-605, 2845) | (-603, 2844))).then_some((x, z))
            })
            .collect();
        assert_eq!(marks, [(-605, 2845), (-603, 2844)]);
    }

    /// The height estimates `tools/structure-probe heights` dumped, which
    /// structure starts are placed by.
    #[test]
    fn base_heights_match_vanilla() {
        let Some(dir) = std::env::var_os("GLOWBERRY_STRUCTURE_PROBE") else {
            eprintln!("GLOWBERRY_STRUCTURE_PROBE unset: base heights not checked");
            return;
        };
        let text = std::fs::read_to_string(std::path::Path::new(&dir).join("heights.txt")).unwrap();
        let mut generators: HashMap<i64, Generator> = HashMap::new();
        let mut wrong = Vec::new();
        let mut checked = 0;
        for line in text.lines() {
            let fields: Vec<&str> = line.split(' ').collect();
            let ["height", seed, x, z, surface, floor] = fields[..] else {
                continue;
            };
            let seed: i64 = seed.parse().unwrap();
            let [x, z, surface, floor] = [x, z, surface, floor].map(|v| v.parse::<i32>().unwrap());
            let generator = generators
                .entry(seed)
                .or_insert_with(|| Generator::new(seed));
            let ours = [true, false].map(|fluid| generator.base_height(x, z, fluid));
            if ours != [surface, floor] {
                wrong.push(format!("{line}: ours {ours:?}"));
            }
            checked += 1;
        }
        assert!(checked > 0, "no heights in the dump");
        assert!(
            wrong.is_empty(),
            "{} of {checked} differ, first: {:?}",
            wrong.len(),
            &wrong[..wrong.len().min(100)]
        );
    }

    #[test]
    fn fill_matches_vanilla() {
        let mut generators: HashMap<i64, Generator> = HashMap::new();
        let mut wrong = Vec::new();
        for reference in ReferenceChunk::all() {
            let generator = generators
                .entry(reference.seed)
                .or_insert_with(|| Generator::new(reference.seed));
            let chunk = generator.generate_until(reference.x, reference.z, Stage::Filled);
            for y in -64..320 {
                for z in 0..16 {
                    for x in 0..16 {
                        let ours = chunk.block(x as i32, y, z as i32);
                        let theirs = reference.filled(x, y, z);
                        if ours != theirs {
                            wrong.push(format!(
                                "{} {} {} at {x} {y} {z}: ours {ours} theirs {theirs}",
                                reference.seed, reference.x, reference.z
                            ));
                        }
                    }
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "{} wrong:\n{}",
            wrong.len(),
            wrong[..wrong.len().min(20)].join("\n")
        );
    }

    #[test]
    fn surface_matches_vanilla() {
        let mut generators: HashMap<i64, Generator> = HashMap::new();
        let mut pairs: HashMap<(u16, u16), (usize, String)> = HashMap::new();
        let mut total = 0;
        for reference in ReferenceChunk::all() {
            let generator = generators
                .entry(reference.seed)
                .or_insert_with(|| Generator::new(reference.seed));
            let chunk = generator.generate(reference.x, reference.z);
            for y in -64..320 {
                for z in 0..16 {
                    for x in 0..16 {
                        let ours = chunk.block(x as i32, y, z as i32);
                        let theirs = reference.surface(x, y, z);
                        if ours != theirs {
                            total += 1;
                            let e = pairs.entry((theirs, ours)).or_insert((0, String::new()));
                            e.0 += 1;
                            if e.1.is_empty() {
                                e.1 = format!(
                                    "{} {} {} ({}) at {x} {y} {z}",
                                    reference.seed, reference.x, reference.z, reference.tag
                                );
                            }
                        }
                    }
                }
            }
        }
        let name = |s: u16| glowberry_data::BlockState(s).block().name();
        let mut pairs: Vec<_> = pairs.into_iter().collect();
        pairs.sort_by_key(|p| std::cmp::Reverse(p.1.0));
        let report: Vec<String> = pairs
            .iter()
            .take(40)
            .map(|((theirs, ours), (n, first))| {
                format!(
                    "{n} theirs {} ours {} (first {first})",
                    name(*theirs),
                    name(*ours)
                )
            })
            .collect();
        assert!(total == 0, "{total} wrong:\n{}", report.join("\n"));
    }

    #[test]
    fn badlands_bands_at_zero_surface_depth() {
        use glowberry_data::block::{BROWN_TERRACOTTA, STONE, YELLOW_TERRACOTTA};

        // The terrain harness records surface depth zero at (725, -380).
        let chunk = Generator::new(2024).generate(45, -24);
        for (y, expected) in [(39, STONE), (40, BROWN_TERRACOTTA), (42, YELLOW_TERRACOTTA)] {
            assert_eq!(chunk.block(5, y, 4), expected.0, "at y {y}");
        }
    }

    #[test]
    fn aquifer_marks_fluid_near_different_cells() {
        // The worldgen probe's aquifer answers at density -0.2 in seed 7.
        let generator = Generator::new(7);
        generator.generate_carved(&mut Scratch::default(), -23, 26, |_, carving| {
            for (pos, update) in [
                ([-368, 40, 419], true),
                ([-353, 46, 428], true),
                ([-356, 54, 431], false),
            ] {
                assert_eq!(
                    carving.aquifer.substance(pos, -0.2),
                    (Substance::Fluid, update),
                    "{pos:?}"
                );
            }
        });
    }

    #[test]
    fn aquifer_keeps_water_at_the_lava_floor() {
        // The probe's answers on the floor and the layer immediately above it.
        let generator = Generator::new(-7_201_781_277_196_754_223);
        generator.generate_carved(&mut Scratch::default(), 5, -8, |_, carving| {
            for (y, density, expected) in [
                (-55, 0.0, (Substance::Lava, false)),
                (-54, 0.0, (Substance::Fluid, true)),
                (-54, 0.03, (Substance::Solid, false)),
                (-53, 0.0, (Substance::Solid, false)),
            ] {
                assert_eq!(carving.aquifer.substance([91, y, -118], density), expected);
            }
        });

        let generator = Generator::new(-7_698_004_251_479_945_323);
        generator.generate_carved(&mut Scratch::default(), -34, 12, |_, carving| {
            for (z, update) in [(203, true), (204, false)] {
                assert_eq!(
                    carving.aquifer.substance([-542, -54, z], 0.0),
                    (Substance::Fluid, update)
                );
                assert_eq!(
                    carving.aquifer.column(-542, z)(-54, 0.0),
                    (Substance::Fluid, update)
                );
            }
        });
    }

    /// What carvers are told, against `carving.txt`: the aquifer at density
    /// zero, and the top block the rules give after columns are dug down,
    /// on finished chunks.
    #[test]
    fn carving_matches_vanilla() {
        let Some(text) = crate::test_util::reference("carving.txt") else {
            return;
        };
        let state = |name: &str| match name {
            "none" | "solid" => None,
            name => Some(
                glowberry_data::BlockId::from_name(name)
                    .unwrap()
                    .default_state()
                    .0,
            ),
        };
        let mut chunks: Vec<(i64, i32, i32, Vec<&str>)> = Vec::new();
        for line in text.lines() {
            let w: Vec<&str> = line.split(' ').collect();
            if w[0] == "chunk" {
                chunks.push((
                    w[1].parse().unwrap(),
                    w[2].parse().unwrap(),
                    w[3].parse().unwrap(),
                    Vec::new(),
                ));
            } else {
                chunks.last_mut().unwrap().3.push(line);
            }
        }
        let mut generators: HashMap<i64, Generator> = HashMap::new();
        let (mut checked, mut wrong) = (0, Vec::new());
        for (seed, cx, cz, lines) in chunks {
            let generator = generators
                .entry(seed)
                .or_insert_with(|| Generator::new(seed));
            generator.generate_carved(&mut Scratch::default(), cx, cz, |chunk, carving| {
                for line in lines {
                    let w: Vec<&str> = line.split(' ').collect();
                    let n = |i: usize| w[i].parse::<i32>().unwrap();
                    let ours = match w[0] {
                        "carve" => {
                            let air = state(w[5]).unwrap();
                            for y in (n(3) - n(4) + 1..=n(3)).rev() {
                                chunk.set_block(n(1), y, n(2), air);
                            }
                            continue;
                        }
                        "open" => carving.opened(n(1), n(2), n(3)).0,
                        "top" => carving.top_material(n(1), n(2), n(3), w[4] == "true"),
                        _ => unreachable!("{line}"),
                    };
                    checked += 1;
                    let theirs = state(w.last().unwrap());
                    if ours != theirs {
                        let name = |s: Option<u16>| {
                            s.map_or("none", |s| glowberry_data::BlockState(s).block().name())
                        };
                        wrong.push(format!("{seed} {cx} {cz} {line}: ours {}", name(ours)));
                    }
                }
            });
        }
        assert!(
            wrong.is_empty(),
            "{} of {checked} wrong:\n{}",
            wrong.len(),
            wrong[..wrong.len().min(30)].join("\n")
        );
    }

    /// For working things out: prints one column, vanilla's filled and
    /// surface blocks next to ours, from `GLOWBERRY_COLUMN` = "seed cx cz x z ylow yhigh".
    #[test]
    #[ignore]
    fn print_column() {
        let Ok(spec) = std::env::var("GLOWBERRY_COLUMN") else {
            return;
        };
        let v: Vec<i64> = spec.split(' ').map(|w| w.parse().unwrap()).collect();
        let reference = ReferenceChunk::all()
            .into_iter()
            .find(|r| r.seed == v[0] && i64::from(r.x) == v[1] && i64::from(r.z) == v[2])
            .unwrap();
        let generator = Generator::new(v[0]);
        let chunk = generator.generate(reference.x, reference.z);
        let name = |s: u16| {
            glowberry_data::BlockState(s)
                .block()
                .name()
                .trim_start_matches("minecraft:")
        };
        let (x, z) = (v[3] as usize, v[4] as usize);
        let (bx, bz) = (reference.x * 16 + x as i32, reference.z * 16 + z as i32);
        for (dx, dz) in [(0, 0), (-1, 0), (1, 0), (0, -1), (0, 1)] {
            println!(
                "chunk surface {} preliminary {} at {dx} {dz}",
                generator.graph.sample(
                    generator.router.chunk_surface,
                    [bx + dx, 0, bz + dz],
                    Mode::Point
                ),
                generator.graph.sample(
                    generator.router.aquifer.surface,
                    [bx + dx, 0, bz + dz],
                    Mode::Point
                )
            );
        }
        for y in (v[5] as i32..=v[6] as i32).rev() {
            println!(
                "{y:4} filled {:12} theirs {:20} ours {}",
                name(reference.filled(x, y, z)),
                name(reference.surface(x, y, z)),
                name(chunk.block(x as i32, y, z as i32))
            );
        }
    }

    #[test]
    fn base_height_with_matches_base_column() {
        let generator = Generator::new(114_862_964_781_274_189);
        let mut scratch = Scratch::default();
        for &(x, z) in &[
            (0, 0),
            (5, 11),
            (15, 15),
            (16, 0),
            (-37, 129),
            (1_000_000, 1_000_000),
            (1_000_007, 1_000_003),
        ] {
            let column = generator.base_column(x, z);
            assert_eq!(generator.base_column_with(&mut scratch, x, z), column);
            for fluid in [false, true] {
                let expected = column
                    .iter()
                    .rposition(|&b| b == Estimate::Solid || fluid && b != Estimate::Air)
                    .map_or(MIN_Y, |index| MIN_Y + index as i32 + 1);
                assert_eq!(
                    generator.base_height_with(&mut scratch, x, z, fluid),
                    expected,
                    "at ({x}, {z}) fluid={fluid}"
                );
            }
        }
    }

    #[test]
    fn biomes_match_vanilla() {
        let registry = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
        let mut generators: HashMap<i64, Generator> = HashMap::new();
        let mut wrong = Vec::new();
        for reference in ReferenceChunk::all() {
            let generator = generators
                .entry(reference.seed)
                .or_insert_with(|| Generator::new(reference.seed));
            let chunk = generator.generate(reference.x, reference.z);
            for qy in 0..96 {
                for qz in 0..4 {
                    for qx in 0..4 {
                        let ours = chunk.sections[qy / 4].biomes[((qy % 4) * 4 + qz) * 4 + qx];
                        let theirs = registry.id_of(reference.biome(qx, qy, qz)).unwrap() as u16;
                        if ours != theirs {
                            wrong.push(format!(
                                "{} {} {} cell {qx} {qy} {qz}: ours {ours} theirs {}",
                                reference.seed,
                                reference.x,
                                reference.z,
                                reference.biome(qx, qy, qz)
                            ));
                        }
                    }
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "{} wrong:\n{}",
            wrong.len(),
            wrong[..wrong.len().min(20)].join("\n")
        );
    }

    #[test]
    fn overworld_activates_sky_plan_and_batch_noise_matches_scalar() {
        let generator = Generator::new(42);
        let plan = generator
            .router
            .final_plan
            .as_ref()
            .expect("overworld final_density matches min(left, right)");
        let sky = plan.sky.as_ref().expect("overworld left matches SkyPlan");
        assert!(sky.min_layer < sky.top_layer);

        let ys = [-64, -32, 0, 16, 48, 80, 160, 248];
        for (x, z) in [(0, 0), (-123, 456), (1_000_004, -1_000_008)] {
            for noise in &generator.graph.noises {
                let batch = noise.sample_scaled_8y(x, z, ys, 1.0, 0.5);
                for (k, &y) in ys.iter().enumerate() {
                    let scalar = noise.sample_scaled([x, y, z], 1.0, 0.5);
                    assert_eq!(batch[k].to_bits(), scalar.to_bits());
                }
            }
            for blended in &generator.graph.blended {
                let batch = blended.sample_8y(x, z, ys);
                for (k, &y) in ys.iter().enumerate() {
                    let scalar = blended.sample(x, y, z);
                    assert_eq!(batch[k].to_bits(), scalar.to_bits());
                }
            }
        }
    }

    #[test]
    fn overworld_prunes_ore_veins_and_compiles_below_bands() {
        let generator = Generator::new(42);
        let mut biomes = BiomeSet::default();
        let plains = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome")
            .unwrap()
            .id_of("minecraft:plains")
            .unwrap() as u16;
        biomes.insert(plains);

        let above = generator
            .material
            .specialise(&biomes, Some(true))
            .expect("overworld above rule");
        assert!(matches!(above.max_stone_below(), Some(0 | 1)));

        let below = generator
            .material
            .specialise(&biomes, Some(false))
            .expect("overworld below rule");
        assert!(!below.uses_column_context());

        let mut pruned_any = false;
        let mut scratch = Scratch::default();
        for cx in 0..16 {
            let lattices = Scratch::density_for(
                &mut scratch.density,
                &generator.graph,
                &generator.lattice_plan,
                &generator.border_lattices,
                cx * 16,
                0,
            );
            let pruned = below
                .prune_ore_veins(&generator.graph, lattices)
                .and_then(|r| r.strip_default_fallback(generator.blocks.default_block))
                .expect("bedrock and deepslate remain");
            let bands =
                pruned.compile_y_bands(MIN_Y, MIN_Y + HEIGHT, generator.blocks.default_block);
            if bands
                .iter()
                .all(|b| !matches!(b.kind, BandKind::General(_)))
            {
                pruned_any = true;
                assert!(bands.iter().any(|b| matches!(b.kind, BandKind::Block(_))));
                assert!(
                    bands
                        .iter()
                        .any(|b| matches!(b.kind, BandKind::GradientBlock { .. }))
                );
                break;
            }
        }
        assert!(
            pruned_any,
            "expected at least one chunk in 0..16 to prune both ore veins"
        );
    }

    #[test]
    fn cross_chunk_caches_preserve_exact_chunks_regardless_of_order() {
        let definitions = Worldgen::load();
        let forward = Generator::with_worldgen(42, &definitions);
        let reverse = Generator::with_worldgen(42, &definitions);
        let coords = [
            (-1, -1),
            (0, -1),
            (1, -1),
            (-1, 0),
            (0, 0),
            (1, 0),
            (-1, 1),
            (0, 1),
            (1, 1),
        ];
        let mut f_scratch = Scratch::default();
        let f_chunks: Vec<_> = coords
            .iter()
            .map(|&(cx, cz)| forward.generate_with(&mut f_scratch, cx, cz))
            .collect();
        let mut r_scratch = Scratch::default();
        let mut r_chunks: Vec<_> = coords
            .iter()
            .rev()
            .map(|&(cx, cz)| reverse.generate_with(&mut r_scratch, cx, cz))
            .collect();
        r_chunks.reverse();
        for ((cx, cz), (a, b)) in coords.iter().zip(f_chunks.iter().zip(r_chunks.iter())) {
            assert!(a == b, "cross-chunk cache mismatch at chunk ({cx}, {cz})");
        }
    }
}
