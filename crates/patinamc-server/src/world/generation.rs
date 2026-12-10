//! Making chunks the world doesn't have on disk yet.
//!
//! Flat chunks are cheap enough to build on the chunk IO thread. Vanilla's
//! terrain takes milliseconds a chunk, so it runs on a small pool of worker
//! threads in two kinds of job, as vanilla's own stages do:
//!
//! - **Terrain**: noise, surface rules and carvers, which only touch the
//!   chunk itself. Each worker keeps its own `Scratch` and converts the
//!   result straight into the server's palette storage.
//! - **Decoration**: structures and features. Features write into the
//!   eight neighbours too, so the job borrows all nine chunks and gives
//!   them back.
//!
//! A structure's start is worked out from the seed and the terrain's
//! estimate alone (`patinamc-structures`), so nothing waits on chunks far
//! away. The chunk it begins in keeps it as vanilla saves it, along with
//! what its pieces remember between the chunks they are placed in.
//!
//! The chunk IO thread decides which job runs when (see `pipeline.rs`).
//! Results go back to it through its request channel.
//!
//! Terrain keeps nothing between chunks, but a burst leaves freed memory
//! in the allocator's arenas, so a worker that has waited [`IDLE`] for a
//! job drops its scratch and trims the heap.

use std::{
    cmp::{Ordering, Reverse},
    collections::BinaryHeap,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{self, AtomicBool},
        mpsc::{Sender, channel},
    },
    thread::JoinHandle,
    time::Duration,
};

use patinamc_data::{BlockId, BlockState, FluidId, SyncedRegistry, block, property::Direction};
use patinamc_features::{
    block_entity::{default_data, with_metadata},
    carving::{Carvable, Carvers},
    mushroom_survives,
    random::FeatureRandom,
    value::{Bounds as Heights, OVERWORLD},
};
use patinamc_light::{Channel, Height};
use patinamc_nbt::{Compound, Tag};
use patinamc_protocol::packets::block::BlockPos;
use patinamc_structures::{Bounds, LevelRandoms, Start, Structures};
use patinamc_terrain::{Carving, Estimate, Generator, Scratch};
use tracing::error;

use crate::{
    block::{BlockWorld, Changes, Effect, NEIGHBOUR_ORDER, NeighbourChange, relative},
    block_entity::{BlockEntityData, LocalPos},
    memory,
};

use super::{
    Dimension, World,
    chunk::{Chunk, ChunkPos, Section},
    flat::FlatGenerator,
    io::Request,
    palette::Biomes,
    scheduled::{ChunkTicks, Kind},
    storage,
};

impl World {
    /// Refreshes shapes and immediately updates each marked fluid before the
    /// new chunk is lit. Any further flow stays queued for the game tick.
    pub(super) fn finish_generated_shapes(&mut self, at: ChunkPos) {
        let rules = Arc::clone(&self.block_rules);
        let water_sources = self.water_source_conversion();
        let updates = self.chunks.get_mut(&at).unwrap().take_generation_updates();
        let bases: smallvec::SmallVec<[_; 8]> = self.chunks[&at].bubble_bases(&rules).collect();
        let mut changes = Changes::default();
        let mut mushrooms = Vec::new();
        for local in updates {
            let pos = local.world_pos(at);
            let state = self.block(pos);
            let fluid = state.data().fluid;
            if !fluid.is_empty() {
                let mut level = BlockWorld::for_generation(self, &rules, &mut changes);
                super::fluid::tick(&mut level, pos, fluid.kind().0, water_sources);
                let effects = level.effects;
                self.schedule_generation_effects(effects);
                let kind = state.block();
                if kind != block::WATER.block()
                    && kind != block::LAVA.block()
                    && kind != block::TALL_SEAGRASS.block()
                {
                    self.schedule_fluid(pos, self.block(pos));
                }
            }
            let before = self.block(pos);
            if before.data().is_air()
                || before.block() == block::WATER.block()
                || before.block() == block::LAVA.block()
            {
                continue;
            }
            if mushroom_survives(before, block::AIR, 0).is_some() {
                // Its light isn't known yet: see `drop_bright_mushrooms`.
                mushrooms.push(local);
                continue;
            }
            if before.block() == block::GLOW_LICHEN.block()
                || before.block() == block::SCULK_VEIN.block()
            {
                // Faces resting on blocks placed after them are dropped together.
                let refreshed = self.generated_faces(pos, before);
                if refreshed != before {
                    let chunk = self.chunks.get_mut(&at).unwrap();
                    chunk.set_block(local.x(), local.y(), local.z(), refreshed);
                }
                continue;
            }
            if patinamc_structures::pieces::built::refresh_after_decoration(before)
                || patinamc_structures::wall_under_foliage(before, || {
                    self.block(BlockPos::new(pos.x, pos.y + 1, pos.z))
                })
            {
                let refreshed = self.refresh_structure_shape(pos, before, &rules, &mut changes);
                if refreshed != before {
                    let chunk = self.chunks.get_mut(&at).unwrap();
                    chunk.set_block(local.x(), local.y(), local.z(), refreshed);
                }
                continue;
            }
            let level = BlockWorld::for_generation(self, &rules, &mut changes);
            let mut state = before;
            if before == block::SEAGRASS
                && !supports_seagrass(level.block(relative(pos, Direction::Down)))
            {
                state = block::WATER;
            } else if before.block() == block::POINTED_DRIPSTONE.block()
                && before.get_str("thickness") == Some("tip_merge")
            {
                // Decoration can leave one of the joined tips missing.
                let up = before.get_str("vertical_direction") == Some("up");
                let (towards_tip, opposite) = if up {
                    (Direction::Up, "down")
                } else {
                    (Direction::Down, "up")
                };
                let tip = level.block(relative(pos, towards_tip));
                if tip.block() != before.block()
                    || tip.get_str("vertical_direction") != Some(opposite)
                {
                    state = before.with_str("thickness", "tip").unwrap();
                }
            } else {
                for direction in NEIGHBOUR_ORDER {
                    let neighbour = level.block(relative(pos, direction));
                    state = (level.behaviour(state).reshape)(
                        &level,
                        NeighbourChange {
                            pos,
                            state,
                            direction,
                            neighbour,
                        },
                    );
                    if state.data().is_air() {
                        state = level.fluid_left_behind(before);
                        break;
                    }
                }
            }
            if state != before {
                // The other marked blocks get their own turn in this pass.
                let chunk = self.chunks.get_mut(&at).unwrap();
                chunk.set_block(local.x(), local.y(), local.z(), state);
                if state.block() != before.block() {
                    chunk.remove_block_entity(local);
                }
                if state == block::WATER {
                    // Water exposed by a shape update starts its bubble column on a later tick.
                    let mut level = BlockWorld::for_generation(self, &rules, &mut changes);
                    (crate::block::bubble::COLUMN_WATER.on_write)(&mut level, pos, state, before);
                    let effects = level.effects;
                    self.schedule_generation_effects(effects);
                }
            }
        }
        for (x, y, z) in bases {
            let pos = BlockPos::new(at.x * 16 + x as i32, y + 1, at.z * 16 + z as i32);
            if self.block(pos) != block::WATER {
                continue;
            }
            let mut level = BlockWorld::for_generation(self, &rules, &mut changes);
            (crate::block::bubble::COLUMN_WATER.scheduled_tick)(&mut level, pos, block::WATER);
            let effects = level.effects;
            self.schedule_generation_effects(effects);
        }
        // The mushrooms wait in the chunk's list for their light.
        if let Some(proto) = &mut self.chunks.get_mut(&at).unwrap().generation {
            proto.post_processing = mushrooms;
        }
    }

    /// Removes the new chunk's mushrooms that are too brightly lit to stay,
    /// once it is lit. Features place them with no block light to go by.
    pub(super) fn drop_bright_mushrooms(&mut self, at: ChunkPos) {
        let sky = self.height.sky;
        for local in self.chunks.get_mut(&at).unwrap().take_generation_updates() {
            let pos = local.world_pos(at);
            let chunk = &self.chunks[&at];
            let level = |channel| chunk.light.level(channel, local.x(), local.y(), local.z());
            let light = if sky {
                level(Channel::Sky).max(level(Channel::Block))
            } else {
                level(Channel::Block)
            };
            let below = self.block(relative(pos, Direction::Down));
            if mushroom_survives(self.block(pos), below, light) == Some(false) {
                self.set_block(pos, block::AIR);
            }
        }
    }

    fn refresh_structure_shape(
        &mut self,
        pos: BlockPos,
        mut state: BlockState,
        rules: &crate::block::Rules,
        changes: &mut Changes,
    ) -> BlockState {
        let neighbours = NEIGHBOUR_ORDER.map(|direction| {
            let other = relative(pos, direction);
            self.chunks
                .contains_key(&ChunkPos::of_block(other))
                .then(|| (direction, self.block(other)))
        });
        let level = BlockWorld::for_generation(self, rules, changes);
        for (direction, neighbour) in neighbours.into_iter().flatten() {
            state = (level.behaviour(state).reshape)(
                &level,
                NeighbourChange {
                    pos,
                    state,
                    direction,
                    neighbour,
                },
            );
            if state.data().is_air() {
                break;
            }
        }
        state
    }

    /// Decoration in another chunk can remove the wall a growth attached to.
    fn generated_faces(&self, pos: BlockPos, state: BlockState) -> BlockState {
        let mut refreshed = state;
        let mut supported = false;
        for face in patinamc_features::block::Direction::ALL {
            if state.get_str(face.name()) != Some("true") {
                continue;
            }
            let [dx, dy, dz] = face.offset();
            let neighbour = self.block(BlockPos::new(pos.x + dx, pos.y + dy, pos.z + dz));
                supported = true;
            } else {
                refreshed = refreshed
                    .with_str(face.name(), "false")
                    .unwrap_or(refreshed);
            }
        }
        if supported {
            refreshed
        } else if state.get_str("waterlogged") == Some("true") {
            block::WATER
        } else {
            block::AIR
        }
    }

    fn schedule_generation_effects(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::ScheduleTick { pos, block, delay } => {
                    self.schedule_block_tick(pos, block, delay);
                }
                Effect::ScheduleFluid { pos, fluid, delay } => {
                    self.schedule_tick(Kind::Fluid, pos, fluid.0, delay, 0);
                }
                _ => {}
            }
        }
    }
}

/// Vanilla's overworld for one seed: terrain, carvers, structures and
/// features.
pub struct Overworld {
    pub generator: Generator,
    carvers: Carvers,
    features: Features,
    /// `None` in a world made without structures.
    structures: Option<Structures>,
    level_randoms: LevelRandoms,
    seed: i64,
    /// Whether the world is on peaceful difficulty, which the game thread
    /// keeps up to date: a structure's hostile mobs stay away then.
    peaceful: AtomicBool,
}

/// The ground as structure starts ask about it, before it is generated.
struct Estimated<'a>(&'a Generator);

impl patinamc_structures::Terrain for Estimated<'_> {
    fn height(&self, heightmap: Heightmap, x: i32, z: i32) -> i32 {
        self.0
            .base_height(x, z, heightmap == Heightmap::WorldSurfaceWg)
    }

    fn biome(&self, [x, y, z]: [i32; 3]) -> u16 {
        self.0.biome_at_quart(x, y, z)
    }

    fn biome_with_previous(&self, cell: [i32; 3], last: &mut Option<u16>) -> u16 {
        self.0.biome_at_quart_with_previous(cell, last)
    }

    fn sea_level(&self) -> i32 {
        self.0.sea_level()
    }

    fn column(&self, x: i32, z: i32) -> Box<[Estimate]> {
        self.0.base_column(x, z)
    }

    fn is_cold(&self, biome: u16, block: [i32; 3]) -> bool {
        self.0.is_cold(biome, block)
    }
}

/// The Nether's ground as structure starts ask about it. Its biomes are
/// the same all the way up a column.
struct EstimatedNether<'a>(&'a patinamc_terrain::Nether);

impl patinamc_structures::Terrain for EstimatedNether<'_> {
    fn height(&self, heightmap: Heightmap, x: i32, z: i32) -> i32 {
        self.0
            .base_height(x, z, heightmap == Heightmap::WorldSurfaceWg)
    }

    fn biome(&self, [x, _, z]: [i32; 3]) -> u16 {
        self.0.biome_at_quart(x, z)
    }

    fn sea_level(&self) -> i32 {
        self.0.sea_level()
    }

    fn min_y(&self) -> i32 {
        self.0.noise_min_y()
    }

    fn top_y(&self) -> i32 {
        self.0.noise_max_y()
    }

    fn column(&self, x: i32, z: i32) -> Box<[Estimate]> {
        self.0.base_column(x, z)
    }

    fn is_cold(&self, _: u16, _: [i32; 3]) -> bool {
        false
    }
}

/// Gives a chunk with new terrain the structures that begin in it, unless
/// it was saved with structures of its own already.
fn begin_structures(
    structures: Option<&Structures>,
    terrain: &impl patinamc_structures::Terrain,
    pos: ChunkPos,
    chunk: &mut Chunk,
) {
    let Some(structures) = structures else {
        return;
    };
    if storage::has_structures(chunk) {
        return;
    }
    for start in structures.starts_in(terrain, (pos.x, pos.z)) {
        storage::set_structure_start(chunk, start.id(), start.nbt());
    }
}

/// Decorates the middle chunk of `level`: each step places the part of
/// every structure that reaches the chunk, then the step's features.
fn decorate(
    features: &Features,
    structures: Option<&Structures>,
    terrain: &impl patinamc_structures::Terrain,
    mut level: Region<'_>,
) -> Decoration {
    let at = (level.centre.x, level.centre.z);
    let touching = structures.map_or(Vec::new(), |structures| structures.touching(terrain, at));
    level.reference(&touching);
    let clip = Bounds::of_chunk(at);
    features.decorate_with(at, &mut level, |step, level, decoration| {
        for start in touching.iter().filter(|start| start.step() == step) {
            let mut random = FeatureRandom::default();
            random.feature_seed(decoration, start.order(), step);
            level.place(start, &mut random, &clip);
        }
    });
    Decoration {
        written: level.written,
        room_starts: level.room_starts,
        cave_spawners: level.cave_spawners,
    }
}

impl Overworld {
    pub fn new(seed: i64) -> Self {
        Self {
            generator: Generator::new(seed),
            carvers: Carvers::overworld(),
            features: Features::overworld(seed),
            structures: Some(Structures::overworld(seed)),
            level_randoms: LevelRandoms::new(seed),
            seed,
            peaceful: AtomicBool::new(false),
        }
    }

    pub fn set_peaceful(&self, peaceful: bool) {
        self.peaceful.store(peaceful, atomic::Ordering::Relaxed);
    }

    /// Turns structures on or off, as the world's `generate_structures`
    /// setting does.
    pub fn with_structures(mut self, on: bool) -> Self {
        self.structures = on.then(|| Structures::overworld(self.seed));
        self
    }

    pub fn nearest_stronghold(&self, from: BlockPos) -> Option<BlockPos> {
        let [x, z] = self
            .structures
            .as_ref()?
            .nearest_stronghold(&Estimated(&self.generator), [from.x, from.z])?;
        Some(BlockPos::new(x, 0, z))
    }

    /// Gives a chunk with new terrain the structures that begin in it,
    /// unless it was saved with structures of its own already.
    pub fn begin_structures(&self, pos: ChunkPos, chunk: &mut Chunk) {
        let terrain = Estimated(&self.generator);
        begin_structures(self.structures.as_ref(), &terrain, pos, chunk);
    }

    /// The chunk at `pos` with its terrain carved, ready to decorate.
    pub fn terrain(&self, scratch: &mut Scratch, pos: ChunkPos) -> Chunk {
        let density = self
            .structures
            .as_ref()
            .and_then(|structures| structures.density(&Estimated(&self.generator), (pos.x, pos.z)));
        let generated = self.generator.generate_carved_with_density(
            scratch,
            pos.x,
            pos.z,
            density.as_ref(),
            |chunk, carving| {
                let terrain = &mut CarvedTerrain { chunk, carving };
                self.carvers
                    .carve(self.seed, (pos.x, pos.z), OVERWORLD, terrain);
            },
        );
        let mut chunk = convert(&generated, Height::OVERWORLD);
        chunk.freeze_worldgen_heightmaps();
        chunk.generation.as_mut().unwrap().post_processing = generated
            .fluid_updates
            .into_iter()
            .map(LocalPos::from_index)
            .collect();
        chunk
    }

    /// Decorates the middle chunk of `region`, laid out as [`Region`] is.
    /// Returns which chunks it wrote to and which starts placed a chest or spawner.
    pub fn decorate(
        &self,
        centre: ChunkPos,
        region: &mut [Option<Box<Chunk>>; 9],
        read_spawner: &dyn Fn(Vec<[i32; 3]>, Option<[i32; 3]>) -> bool,
    ) -> Decoration {
        let level = Region {
            centre,
            chunks: region,
            written: [false; 9],
            room_starts: Vec::new(),
            cave_spawners: Vec::new(),
            read_spawner,
            ground: &self.generator,
            bounds: bounds(Height::OVERWORLD),
            generation: bounds(Height::OVERWORLD),
            sky: true,
            seed: self.seed,
            random: self.level_randoms.of_chunk((centre.x, centre.z)),
            peaceful: self.peaceful.load(atomic::Ordering::Relaxed),
        };
        let terrain = Estimated(&self.generator);
        decorate(&self.features, self.structures.as_ref(), &terrain, level)
    }
}

/// A dimension's generator as the worldgen pool runs it, in vanilla's
/// stages.
pub trait Staged: Send + Sync {
    /// The chunk at `pos` with its terrain carved, ready to decorate.
    fn terrain(&self, scratch: &mut Scratch, pos: ChunkPos) -> Chunk;

    /// Gives a chunk with new terrain the structures that begin in it.
    fn begin_structures(&self, pos: ChunkPos, chunk: &mut Chunk);

    /// Decorates the middle chunk of `region`.
    fn decorate(
        &self,
        centre: ChunkPos,
        region: &mut [Option<Box<Chunk>>; 9],
        read_spawner: &dyn Fn(Vec<[i32; 3]>, Option<[i32; 3]>) -> bool,
    ) -> Decoration;

    /// Whether the world is on peaceful difficulty.
    fn set_peaceful(&self, peaceful: bool);
}

impl Staged for Overworld {
    fn terrain(&self, scratch: &mut Scratch, pos: ChunkPos) -> Chunk {
        Overworld::terrain(self, scratch, pos)
    }

    fn begin_structures(&self, pos: ChunkPos, chunk: &mut Chunk) {
        Overworld::begin_structures(self, pos, chunk);
    }

    fn decorate(
        &self,
        centre: ChunkPos,
        region: &mut [Option<Box<Chunk>>; 9],
        read_spawner: &dyn Fn(Vec<[i32; 3]>, Option<[i32; 3]>) -> bool,
    ) -> Decoration {
        Overworld::decorate(self, centre, region, read_spawner)
    }

    fn set_peaceful(&self, peaceful: bool) {
        Overworld::set_peaceful(self, peaceful);
    }
}

/// Vanilla's Nether for one seed: terrain, carvers, structures and
/// features.
pub struct Nether {
    pub generator: patinamc_terrain::Nether,
    carvers: Carvers,
    features: Features,
    seed: i64,
    /// `None` in a world made without structures.
    structures: Option<Structures>,
    peaceful: AtomicBool,
}

/// The heights the Nether's generator fills, under its bedrock roof.
const NETHER_GENERATION: Heights = Heights {
    min_y: 0,
    max_y: 127,
};

impl Nether {
    pub fn new(seed: i64) -> Self {
        Self {
            generator: patinamc_terrain::Nether::new(seed),
            carvers: Carvers::nether(),
            features: Features::nether(seed),
            seed,
            structures: Some(Structures::nether(seed)),
            peaceful: AtomicBool::new(false),
        }
    }

    /// Turns structures on or off, as the world's `generate_structures`
    /// setting does.
    pub fn with_structures(mut self, on: bool) -> Self {
        self.structures = on.then(|| Structures::nether(self.seed));
        self
    }
}

impl Staged for Nether {
    fn terrain(&self, _: &mut Scratch, pos: ChunkPos) -> Chunk {
        let density = self.structures.as_ref().and_then(|structures| {
            structures.density(&EstimatedNether(&self.generator), (pos.x, pos.z))
        });
        let mut generated = self
            .generator
            .generate_with_density(pos.x, pos.z, density.as_ref());
        let terrain = &mut NetherCarved {
            chunk: &mut generated,
            sea_level: self.generator.sea_level(),
        };
        self.carvers
            .carve(self.seed, (pos.x, pos.z), NETHER_GENERATION, terrain);
        let mut chunk = convert(&generated, Dimension::Nether.height());
        chunk.freeze_worldgen_heightmaps();
        chunk
    }

    fn begin_structures(&self, pos: ChunkPos, chunk: &mut Chunk) {
        let terrain = EstimatedNether(&self.generator);
        begin_structures(self.structures.as_ref(), &terrain, pos, chunk);
    }

    fn decorate(
        &self,
        centre: ChunkPos,
        region: &mut [Option<Box<Chunk>>; 9],
        read_spawner: &dyn Fn(Vec<[i32; 3]>, Option<[i32; 3]>) -> bool,
    ) -> Decoration {
        let level = Region {
            centre,
            chunks: region,
            written: [false; 9],
            room_starts: Vec::new(),
            cave_spawners: Vec::new(),
            read_spawner,
            ground: &self.generator,
            bounds: bounds(Dimension::Nether.height()),
            generation: NETHER_GENERATION,
            sky: false,
            seed: self.seed,
            random: LevelRandoms::new(self.seed).of_chunk((centre.x, centre.z)),
            peaceful: self.peaceful.load(atomic::Ordering::Relaxed),
        };
        let terrain = EstimatedNether(&self.generator);
        decorate(&self.features, self.structures.as_ref(), &terrain, level)
    }

    fn set_peaceful(&self, peaceful: bool) {
        self.peaceful.store(peaceful, atomic::Ordering::Relaxed);
    }
}

/// Temporary void generator until the End's terrain and features land.
pub struct End {
    biome: u16,
}

impl End {
    pub fn new() -> Self {
        let biome = SyncedRegistry::get("minecraft:worldgen/biome")
            .and_then(|biomes| biomes.id_of("minecraft:the_end"))
            .expect("vanilla has the End biome") as u16;
        Self { biome }
    }
}

impl Staged for End {
    fn terrain(&self, _: &mut Scratch, _: ChunkPos) -> Chunk {
        let mut chunk = Chunk::empty_in(Dimension::End.height());
        for section in &mut chunk.sections {
            section.biomes = Biomes::Uniform(self.biome);
        }
        chunk.prime_heightmaps([true; 4]);
        chunk.dirty = true;
        chunk
    }

    fn begin_structures(&self, _: ChunkPos, _: &mut Chunk) {}

    fn decorate(
        &self,
        _: ChunkPos,
        _: &mut [Option<Box<Chunk>>; 9],
        _: &dyn Fn(Vec<[i32; 3]>, Option<[i32; 3]>) -> bool,
    ) -> Decoration {
        Decoration {
            written: [false; 9],
            room_starts: Vec::new(),
            cave_spawners: Vec::new(),
        }
    }

    fn set_peaceful(&self, _: bool) {}
}

/// A dimension's block heights as features count them.
fn bounds(height: Height) -> Heights {
    Heights {
        min_y: height.min_y,
        max_y: height.max_y() - 1,
    }
}

/// What decoration asks of the generator that made the terrain.
trait Ground: Sync {
    /// The quart cell a block takes its biome from.
    fn biome_cell(&self, x: i32, y: i32, z: i32) -> [i32; 3];
    fn is_cold(&self, biome: u16, pos: [i32; 3]) -> bool;
    /// The sea level features measure from.
    fn sea_level(&self) -> i32;
}

impl Ground for Generator {
    fn biome_cell(&self, x: i32, y: i32, z: i32) -> [i32; 3] {
        Generator::biome_cell(self, x, y, z)
    }

    fn is_cold(&self, biome: u16, pos: [i32; 3]) -> bool {
        Generator::is_cold(self, biome, pos)
    }

    fn sea_level(&self) -> i32 {
        Generator::sea_level(self)
    }
}

impl Ground for patinamc_terrain::Nether {
    fn biome_cell(&self, x: i32, y: i32, z: i32) -> [i32; 3] {
        patinamc_terrain::Nether::biome_cell(self, x, y, z)
    }

    fn is_cold(&self, _: u16, _: [i32; 3]) -> bool {
        false
    }

    fn sea_level(&self) -> i32 {
        patinamc_terrain::Nether::sea_level(self)
    }
}

/// How a dimension makes new chunks.
#[derive(Clone)]
pub enum Terrain {
    Flat(FlatGenerator),
    Normal(Arc<Overworld>),
    Nether(Arc<Nether>),
    End(Arc<End>),
}

impl Terrain {
    /// The generator the worldgen pool runs, unless chunks are made on the
    /// IO thread.
    pub fn staged(&self) -> Option<Arc<dyn Staged>> {
        match self {
            Self::Flat(_) => None,
            Self::Normal(overworld) => Some(overworld.clone()),
            Self::Nether(nether) => Some(nether.clone()),
            Self::End(end) => Some(end.clone()),
        }
    }
}

/// A job for the worldgen pool.
pub enum Job {
    Terrain(ChunkPos, Option<Box<Chunk>>),
    /// Decorate the middle of these nine chunks. A chunk that is absent
    /// (finished on disk before its neighbours were) reads as air and
    /// ignores writes.
    Decorate(ChunkPos, Box<[Option<Box<Chunk>>; 9]>),
}

pub struct Decoration {
    pub written: [bool; 9],
    pub room_starts: Vec<ChunkPos>,
    pub cave_spawners: Vec<[i32; 3]>,
}

/// A finished job, sent back to the chunk IO thread.
pub enum Done {
    Terrain(ChunkPos, Box<Chunk>),
    Decorated {
        centre: ChunkPos,
        region: Box<[Option<Box<Chunk>>; 9]>,
        decoration: Decoration,
    },
}

/// Each worker drops its scratch after this much time with no job.
const IDLE: Duration = Duration::from_secs(10);

struct JobQueue {
    /// Closed when the pool is dropped.
    pending: Mutex<Option<PendingJobs>>,
    ready: Condvar,
}

impl Job {
    /// The job position and the radius of finished chunks that depend on it.
    pub fn target(&self) -> (ChunkPos, i32) {
        match self {
            Self::Terrain(pos, _) => (*pos, 2),
            Self::Decorate(pos, _) => (*pos, 1),
        }
    }
}

struct Queued {
    distance: u32,
    serial: u64,
    job: Job,
}

impl Queued {
    fn key(&self) -> Reverse<(u32, bool, u64)> {
        Reverse((
            self.distance,
            matches!(self.job, Job::Terrain(..)),
            self.serial,
        ))
    }
}

impl PartialEq for Queued {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Eq for Queued {}

impl PartialOrd for Queued {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Queued {
    fn cmp(&self, other: &Self) -> Ordering {
        self.key().cmp(&other.key())
    }
}

#[derive(Default)]
struct PendingJobs {
    heap: BinaryHeap<Queued>,
    serial: u64,
}

impl PendingJobs {
    fn push(&mut self, job: Job, distance: u32) {
        self.heap.push(Queued {
            distance,
            serial: self.serial,
            job,
        });
        self.serial += 1;
    }

    fn pop(&mut self) -> Option<Job> {
        self.heap.pop().map(|queued| queued.job)
    }

    fn is_empty(&self) -> bool {
        self.heap.is_empty()
    }

    fn reprioritise(&mut self, mut priority: impl FnMut(&Job) -> Option<u32>) -> Vec<Job> {
        let mut kept = std::mem::take(&mut self.heap).into_vec();
        let mut cancelled = Vec::new();
        let mut index = 0;
        while index < kept.len() {
            if let Some(distance) = priority(&kept[index].job) {
                kept[index].distance = distance;
                index += 1;
            } else {
                cancelled.push(kept.swap_remove(index).job);
            }
        }
        self.heap = BinaryHeap::from(kept);
        cancelled
    }
}

enum NextJob {
    Run(Job),
    Idle,
    Closed,
}

impl JobQueue {
    fn next(&self, warm: bool) -> NextJob {
        let pending = self.pending.lock().expect("worldgen job queue");
        let empty =
            |pending: &mut Option<PendingJobs>| pending.as_ref().is_some_and(PendingJobs::is_empty);
        // The condition variable releases the queue while each worker waits.
        let mut pending = if warm {
            self.ready
                .wait_timeout_while(pending, IDLE, empty)
                .expect("worldgen job queue")
                .0
        } else {
            self.ready
                .wait_while(pending, empty)
                .expect("worldgen job queue")
        };
        match pending.as_mut() {
            Some(jobs) => jobs.pop().map_or(NextJob::Idle, NextJob::Run),
            None => NextJob::Closed,
        }
    }
}

/// Worker threads that take the nearest job, favouring ready decoration at equal distance.
pub struct Pool {
    jobs: Arc<JobQueue>,
    threads: Vec<JoinHandle<()>>,
}

impl Pool {
    pub fn start(generator: Arc<dyn Staged>, threads: usize, done: Sender<Request>) -> Self {
        let jobs = Arc::new(JobQueue {
            pending: Mutex::new(Some(PendingJobs::default())),
            ready: Condvar::new(),
        });
        let threads = (0..threads)
            .map(|i| {
                let (generator, jobs, done) = (generator.clone(), jobs.clone(), done.clone());
                std::thread::Builder::new()
                    .name(format!("worldgen-{i}"))
                    .spawn(move || work(&*generator, &jobs, &done))
                    .expect("spawning a worldgen thread")
            })
            .collect();
        Self { jobs, threads }
    }

    pub fn submit(&self, job: Job, distance: u32) {
        self.jobs
            .pending
            .lock()
            .expect("worldgen job queue")
            .as_mut()
            .expect("the worldgen pool is open")
            .push(job, distance);
        self.jobs.ready.notify_one();
    }

    /// Updates pending jobs under the same lock workers use to claim them.
    pub fn reprioritise(&self, priority: impl FnMut(&Job) -> Option<u32>) -> Vec<Job> {
        self.jobs
            .pending
            .lock()
            .expect("worldgen job queue")
            .as_mut()
            .expect("the worldgen pool is open")
            .reprioritise(priority)
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        *self.jobs.pending.lock().expect("worldgen job queue") = None;
        self.jobs.ready.notify_all();
        for thread in self.threads.drain(..) {
            if thread.join().is_err() {
                error!("a worldgen thread panicked");
            }
        }
    }
}

fn work(generator: &dyn Staged, jobs: &JobQueue, done: &Sender<Request>) {
    let mut scratch = None;
    loop {
        let job = match jobs.next(scratch.is_some()) {
            NextJob::Run(job) => job,
            NextJob::Idle => {
                scratch = None;
                memory::trim();
                continue;
            }
            NextJob::Closed => return,
        };
        let result = match job {
            Job::Terrain(pos, saved) => {
                let mut chunk =
                    generator.terrain(scratch.get_or_insert_with(Scratch::default), pos);
                if let Some(saved) = saved {
                    chunk.retained = saved.retained;
                    chunk.inhabited_time = saved.inhabited_time;
                }
                generator.begin_structures(pos, &mut chunk);
                Done::Terrain(pos, Box::new(chunk))
            }
            Job::Decorate(centre, mut region) => {
                let decoration = generator.decorate(centre, &mut region, &|spots, claim| {
                    let (reply, found) = channel();
                    done.send(Request::FindCaveSpider(spots, claim, reply))
                        .is_ok()
                        && found.recv().unwrap_or(false)
                });
                Done::Decorated {
                    centre,
                    region,
                    decoration,
                }
            }
        };
        if done.send(Request::Generated(result)).is_err() {
            return;
        }
    }
}

/// Packs a generated chunk into the server's storage. It is new, so it
/// needs saving.
pub fn convert(generated: &patinamc_terrain::Chunk, height: Height) -> Chunk {
    let mut chunk = Chunk::empty_in(height);
    chunk.sections = generated
        .sections
        .iter()
        .map(|s| Section::from_terrain(&s.blocks, &s.biomes))
        .collect();
    chunk.prime_heightmaps([true; 4]);
    chunk.dirty = true;
    chunk
}

/// A freshly generated chunk as carvers see it.
struct CarvedTerrain<'a, 'b> {
    chunk: &'a mut patinamc_terrain::Chunk,
    carving: &'a mut Carving<'b>,
}

impl Carvable for CarvedTerrain<'_, '_> {
    fn block(&self, x: i32, y: i32, z: i32) -> u16 {
        self.chunk.block(x, y, z)
    }

    fn set_block(&mut self, x: i32, y: i32, z: i32, state: u16) {
        self.chunk.set_block(x, y, z, state);
    }

    fn opened(&mut self, x: i32, y: i32, z: i32) -> Option<u16> {
        let (state, update) = self.carving.opened(x, y, z);
        if update {
            self.chunk.mark_fluid_update(x, y, z);
        }
        state
    }

    fn top_material(&mut self, x: i32, y: i32, z: i32, under_fluid: bool) -> Option<u16> {
        self.carving.top_material(self.chunk, x, y, z, under_fluid)
    }
}

/// A new Nether chunk as its carver sees it. There is no aquifer: a carved
/// block below the lava sea's surface fills with lava.
struct NetherCarved<'a> {
    chunk: &'a mut patinamc_terrain::Chunk,
    sea_level: i32,
}

impl Carvable for NetherCarved<'_> {
    fn block(&self, x: i32, y: i32, z: i32) -> u16 {
        self.chunk.block(x, y, z)
    }

    fn set_block(&mut self, x: i32, y: i32, z: i32, state: u16) {
        self.chunk.set_block(x, y, z, state);
    }

    fn opened(&mut self, _: i32, y: i32, _: i32) -> Option<u16> {
        Some(if y < self.sea_level {
            block::LAVA.0
        } else {
            block::AIR.0
        })
    }

    fn top_material(&mut self, _: i32, _: i32, _: i32, _: bool) -> Option<u16> {
        None
    }
}

/// A chunk and its eight neighbours as decoration sees them. Slot
/// `(dz + 1) * 3 + (dx + 1)` holds the chunk `dx`, `dz` from the centre.
struct Region<'a> {
    centre: ChunkPos,
    chunks: &'a mut [Option<Box<Chunk>>; 9],
    written: [bool; 9],
    room_starts: Vec<ChunkPos>,
    cave_spawners: Vec<[i32; 3]>,
    read_spawner: &'a dyn Fn(Vec<[i32; 3]>, Option<[i32; 3]>) -> bool,
    /// For the biome zoom.
    ground: &'a dyn Ground,
    /// The dimension's block heights, and those its generator fills.
    bounds: Heights,
    generation: Heights,
    /// Whether the dimension has sky light.
    sky: bool,
    seed: i64,
    /// The level's own random for this chunk's decoration.
    random: patinamc_terrain::random::Xoroshiro,
    peaceful: bool,
}

impl Region<'_> {
    /// The slot and chunk-local x and z of a block, if it is in the region.
    fn locate(&self, x: i32, z: i32) -> Option<(usize, usize, usize)> {
        let dx = (x >> 4) - self.centre.x;
        let dz = (z >> 4) - self.centre.z;
        ((-1..=1).contains(&dx) && (-1..=1).contains(&dz)).then(|| {
            (
                ((dz + 1) * 3 + dx + 1) as usize,
                (x & 15) as usize,
                (z & 15) as usize,
            )
        })
    }

    /// The slot of a chunk, if it is in the region.
    fn slot((x, z): (i32, i32), centre: ChunkPos) -> Option<usize> {
        let (dx, dz) = (x - centre.x, z - centre.z);
        ((-1..=1).contains(&dx) && (-1..=1).contains(&dz)).then(|| ((dz + 1) * 3 + dx + 1) as usize)
    }

    /// Records the structures that reach into the centre chunk with it, as
    /// vanilla saves them: by structure, the chunks they start in.
    fn reference(&mut self, touching: &[std::sync::Arc<Start>]) {
        let Some(chunk) = &mut self.chunks[4] else {
            return;
        };
        let mut rest = touching;
        while let Some(first) = rest.first() {
            // `touching` keeps each structure's starts together.
            let count = rest
                .iter()
                .take_while(|start| start.structure == first.structure)
                .count();
            let starts: Vec<(i32, i32)> = rest[..count].iter().map(|start| start.chunk).collect();
            storage::set_structure_references(chunk, first.id(), &starts);
            rest = &rest[count..];
        }
        self.written[4] |= !touching.is_empty();
    }

    /// Places what a structure has in `clip`, the centre chunk. The chunk
    /// the structure begins in holds what its pieces remember, when it is
    /// one of the nine: a start further off is worked out afresh.
    fn place(&mut self, start: &Start, random: &mut FeatureRandom, clip: &Bounds) {
        let slot = Self::slot(start.chunk, self.centre).filter(|&slot| self.chunks[slot].is_some());
        let saved = slot
            .and_then(|slot| self.chunks[slot].as_deref())
            .and_then(|chunk| storage::structure_start(chunk, start.id()))
            .and_then(Start::from_nbt);
        let before = saved.unwrap_or_else(|| start.clone());
        let mut placed = before.clone();
        placed.place(self, random, clip);
        if placed != before {
            if matches!(
                placed.id(),
                "minecraft:stronghold"
                    | "minecraft:fortress"
                    | "minecraft:mineshaft"
                    | "minecraft:mineshaft_mesa"
            ) {
                self.room_starts.push(ChunkPos {
                    x: start.chunk.0,
                    z: start.chunk.1,
                });
            }
            if let Some(slot) = slot
                && let Some(chunk) = &mut self.chunks[slot]
            {
                storage::set_structure_start(chunk, placed.id(), placed.nbt());
                self.written[slot] = true;
            }
        }
    }

    fn find_cave_spider(
        &self,
        spots: impl Iterator<Item = [i32; 3]>,
        claim: Option<[i32; 3]>,
    ) -> bool {
        let mut outside = Vec::new();
        for at in spots {
            let local = self
                .locate(at[0], at[2])
                .and_then(|(slot, _, _)| self.chunks[slot].as_deref());
            if let Some(chunk) = local {
                if storage::cave_spider_spawner(chunk, at) {
                    return true;
                }
            } else {
                outside.push(at);
            }
        }
        !outside.is_empty() && (self.read_spawner)(outside, claim)
    }

    fn schedule(&mut self, x: i32, y: i32, z: i32, kind: Kind, id: u16) {
        if let Some(pos) = LocalPos::from_block(BlockPos::new(x, y, z))
            && let Some((slot, _, _)) = self.locate(x, z)
            && let Some(chunk) = &mut self.chunks[slot]
        {
            ChunkTicks::generated(&mut chunk.ticks, kind, pos, id);
            self.written[slot] = true;
        }
    }
}

impl patinamc_structures::World for Region<'_> {
    fn random(&mut self) -> &mut patinamc_terrain::random::Xoroshiro {
        &mut self.random
    }

    fn peaceful(&self) -> bool {
        self.peaceful
    }

    fn has_cave_spider_spawner(&self, spots: impl Iterator<Item = [i32; 3]>) -> bool {
        self.find_cave_spider(spots, None)
    }

    fn claim_cave_spider_spawner(
        &self,
        at: [i32; 3],
        spots: impl Iterator<Item = [i32; 3]>,
    ) -> bool {
        !self.find_cave_spider(spots, Some(at))
    }

    fn add_entity(&mut self, mut data: Compound) {
        let Some([Tag::Double(x), _, Tag::Double(z)]) = data.list("Pos") else {
            return;
        };
        let (x, z) = (x.floor() as i32, z.floor() as i32);
        if let Some((slot, _, _)) = self.locate(x, z)
            && let Some(chunk) = &mut self.chunks[slot]
        {
            // A template's entities all carry the identity they were saved with.
            let id = uuid::Uuid::new_v4().as_u128();
            let words: Vec<i32> = [96, 64, 32, 0].map(|shift| (id >> shift) as i32).to_vec();
            data.insert("UUID", Tag::int_array(words));
            storage::add_proto_entity(chunk, data);
            self.written[slot] = true;
        }
    }
}

    fn block(&self, x: i32, y: i32, z: i32) -> BlockState {
        if !self.bounds.contains(y) {
            return BlockState::AIR;
        }
        self.locate(x, z)
            .and_then(|(slot, x, z)| Some(self.chunks[slot].as_ref()?.block(x, y, z)))
            .unwrap_or(BlockState::AIR)
    }

    fn set_block(&mut self, x: i32, y: i32, z: i32, state: BlockState) {
        if !self.bounds.contains(y) {
            return;
        }
        if let Some((slot, local_x, local_z)) = self.locate(x, z)
            && let Some(chunk) = &mut self.chunks[slot]
        {
            let old = chunk.set_block(local_x, y, local_z, state);
            self.written[slot] = true;
            if old.block() != state.block() {
                let pos = LocalPos::from_block(BlockPos::new(x, y, z)).unwrap();
                if let Some((id, data)) = default_data(state) {
                    let nbt = with_metadata([x, y, z], id, data).with("keepPacked", 0i8);
                    chunk.set_block_entity(pos, BlockEntityData::from_nbt(Box::new(nbt)));
                } else if !chunk.block_entities.is_empty() {
                    chunk.remove_block_entity(pos);
                }
            }
        }
    }

    fn set_block_entity(&mut self, [x, y, z]: [i32; 3], id: &str, data: Compound) {
        if let Some(pos) = LocalPos::from_block(BlockPos::new(x, y, z))
            && let Some((slot, _, _)) = self.locate(x, z)
            && let Some(chunk) = &mut self.chunks[slot]
        {
            let nbt = with_metadata([x, y, z], id, data).with("keepPacked", 0i8);
            if storage::spawns_cave_spiders(&nbt) {
                self.cave_spawners.push([x, y, z]);
            }
            chunk.set_block_entity(pos, BlockEntityData::from_nbt(Box::new(nbt)));
            self.written[slot] = true;
        }
    }

    fn schedule_block_tick(&mut self, x: i32, y: i32, z: i32, id: BlockId) {
        self.schedule(x, y, z, Kind::Block, id.0);
    }

    fn schedule_fluid_tick(&mut self, x: i32, y: i32, z: i32, id: FluidId) {
        self.schedule(x, y, z, Kind::Fluid, id.0);
    }

    fn mark_post_processing(&mut self, x: i32, y: i32, z: i32) {
        if let Some(pos) = LocalPos::from_block(BlockPos::new(x, y, z))
            && let Some((slot, _, _)) = self.locate(x, z)
            && let Some(chunk) = &mut self.chunks[slot]
            && let Some(proto) = &mut chunk.generation
        {
            proto.post_processing.push(pos);
            self.written[slot] = true;
        }
    }

    fn height(&self, heightmap: Heightmap, x: i32, z: i32) -> i32 {
        let Some((slot, x, z)) = self.locate(x, z) else {
            return self.bounds.min_y;
        };
        let Some(chunk) = &self.chunks[slot] else {
            return self.bounds.min_y;
        };
        match heightmap {
            Heightmap::WorldSurfaceWg => chunk.worldgen_height(0, x, z),
            Heightmap::OceanFloorWg => chunk.worldgen_height(1, x, z),
            Heightmap::WorldSurface => chunk.height(0, x, z),
            Heightmap::OceanFloor => chunk.height(1, x, z),
            Heightmap::MotionBlocking => chunk.height(2, x, z),
            Heightmap::MotionBlockingNoLeaves => chunk.height(3, x, z),
        }
    }

    fn light_level(&self, _: [i32; 3]) -> u8 {
        // Before the light stage, missing sky light reads as full light and
        // missing block light as none, as in vanilla. A mushroom a feature
        // puts beside lava goes once the chunk is lit.
        if self.sky { 15 } else { 0 }
    }

    fn biome(&self, x: i32, y: i32, z: i32) -> u16 {
        let [qx, qy, qz] = self.ground.biome_cell(x, y, z);
        let quart_y = (qy - (self.bounds.min_y >> 2))
            .clamp(0, (self.bounds.max_y >> 2) - (self.bounds.min_y >> 2));
        self.locate(qx << 2, qz << 2)
            .and_then(|(slot, block_x, block_z)| {
                let chunk = self.chunks[slot].as_ref()?;
                Some(chunk.biome(block_x >> 2, quart_y as usize, block_z >> 2))
            })
            .unwrap_or(0)
    }

    fn is_cold(&self, biome: u16, pos: [i32; 3]) -> bool {
        self.ground.is_cold(biome, pos)
    }

    fn sea_level(&self) -> i32 {
        self.ground.sea_level()
    }

    fn seed(&self) -> i64 {
        self.seed
    }

    fn bounds(&self) -> Heights {
        self.bounds
    }

    fn generation(&self) -> Heights {
        self.generation
    }

    fn biomes_near(&self, _: (i32, i32)) -> Vec<u16> {
        let mut biomes = Vec::new();
        for chunk in self.chunks.iter().flatten() {
            for section in &chunk.sections {
                match &section.biomes {
                    Biomes::Uniform(id) => biomes.push(*id),
                    Biomes::Mixed(cells) => biomes.extend(cells.iter()),
                }
            }
        }
        biomes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_decoration_runs_before_terrain_at_the_same_distance() {
        let mut jobs = PendingJobs::default();
        let first = ChunkPos { x: 0, z: 0 };
        let second = ChunkPos { x: 3, z: 0 };
        let distant = ChunkPos { x: 10, z: 0 };
        jobs.push(Job::Terrain(distant, None), 2);
        jobs.push(Job::Decorate(first, Box::default()), 2);
        jobs.push(Job::Decorate(second, Box::default()), 2);
        assert!(matches!(jobs.pop(), Some(Job::Decorate(pos, _)) if pos == first));
        assert!(matches!(jobs.pop(), Some(Job::Decorate(pos, _)) if pos == second));
        assert!(matches!(jobs.pop(), Some(Job::Terrain(pos, _)) if pos == distant));
        assert!(jobs.is_empty());
    }

    #[test]
    fn queued_jobs_follow_distance_then_stage_then_submission_order() {
        let pos = |x| ChunkPos { x, z: 0 };
        let mut pending = PendingJobs::default();
        pending.push(Job::Terrain(pos(1), None), 25);
        pending.push(Job::Decorate(pos(2), Box::default()), 9);
        pending.push(Job::Terrain(pos(3), None), 4);
        pending.push(Job::Terrain(pos(4), None), 4);
        pending.push(Job::Decorate(pos(5), Box::default()), 4);

        let cancelled = pending.reprioritise(|job| match job.target().0.x {
            1 => Some(1),
            4 => None,
            2 => Some(9),
            _ => Some(4),
        });

        assert!(matches!(cancelled.as_slice(), [Job::Terrain(p, None)] if *p == pos(4)));
        pending.push(Job::Terrain(pos(6), None), 4);
        let order: Vec<_> = std::iter::from_fn(|| pending.pop())
            .map(|job| job.target().0.x)
            .collect();
        assert_eq!(order, [1, 5, 3, 6, 2]);
    }
}
