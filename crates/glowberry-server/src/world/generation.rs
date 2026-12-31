//! Making chunks the world doesn't have on disk yet.
//!
//! Flat chunks without structures or features and the debug world's stay on
//! the chunk IO thread. Vanilla's
//! terrain takes milliseconds a chunk, so it runs on a small pool of worker
//! threads in three kinds of job, as vanilla's own stages do:
//!
//! - **Terrain**: noise, surface rules and carvers, which only touch the
//!   chunk itself. Each worker keeps its own `Scratch` and converts the
//!   result straight into the server's palette storage.
//! - **Decoration**: structures and features. Features write into the
//!   eight neighbours too, so the job borrows all nine chunks and gives
//!   them back.
//! - **Light**: the interior of a finished chunk, before the game thread
//!   settles its seams with loaded neighbours.
//!
//! A structure's start is worked out from the seed and the terrain's
//! estimate alone (`glowberry-structures`), so nothing waits on chunks far
//! away. The chunk it begins in keeps it as vanilla saves it, along with
//! what its pieces remember between the chunks they are placed in.
//!
//! The chunk IO thread decides which job runs when (see `pipeline.rs`).
//! Results go back to it through its request channel.
//!
//! Workers reuse scratch while jobs are queued, release it before waiting,
//! then trim the heap and exit after ten seconds without work.

use glowberry_block_updates::scheduled::TickStorage;
use std::{
    cmp::{Ordering, Reverse},
    collections::{BinaryHeap, VecDeque},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{self, AtomicBool},
        mpsc::Sender,
    },
};
#[cfg(not(target_arch = "wasm32"))]
use std::{
    sync::{
        Condvar,
        atomic::{AtomicU64, AtomicUsize, Ordering as AtomicOrdering},
        mpsc::channel,
    },
    time::{Duration, Instant},
};

use glowberry_data::{
    BlockId, BlockState, FluidId, block,
    property::{Direction, THICKNESS, Thickness, VERTICAL_DIRECTION, VerticalDirection},
};
use glowberry_features::{
    block::{Direction as Face, supports_on, supports_seagrass},
    block_entity::{default_data, with_metadata},
    carving::{Carvable, Carvers},
    decoration::{FeatureWorld, Features, Heightmap},
    random::FeatureRandom,
    value::{Bounds as Heights, OVERWORLD},
};
use glowberry_light::Height;
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::packets::block::BlockPos;
use glowberry_structures::{Bounds, LevelRandoms, Piece, Start, Structures, command::Plan};
use glowberry_terrain::{Carving, Estimate, Generator, Preset, Scratch};

use crate::{
    block::{BlockWorld, Changes, Effect, NEIGHBOUR_ORDER, NeighbourChange, relative},
    block_entity::{BlockEntityData, LocalPos},
};

use super::{
    Dimension, World,
    chunk::{Chunk, ChunkPos},
    debug::DebugGenerator,
    flat::{self, FlatGenerator},
    io::Request,
    maps,
    scheduled::{ChunkTicks, Kind},
    storage, timing,
};

fn has_faces(state: BlockState) -> bool {
    state.block() == block::GLOW_LICHEN.block() || state.block() == block::SCULK_VEIN.block()
}

impl Chunk {
    /// The decoration loan ends before the game checks shapes. Ask only about
    /// marked growth facing out of the chunk. A later pass can supply neighbours
    /// that had already left the pipeline when this chunk was handed off.
    pub(super) fn remember_support<'a>(
        &mut self,
        at: ChunkPos,
        mut neighbour: impl FnMut(ChunkPos) -> Option<&'a Chunk>,
    ) {
        let mut found = smallvec::SmallVec::<[_; 4]>::new();
        self.unresolved_faces(at, |other, face| {
            if let Some(chunk) = neighbour(ChunkPos::of_block(other)) {
                let answer = (other, chunk.supports_face(other, face));
                if !found.contains(&answer) {
                    found.push(answer);
                }
            }
        });
        if !found.is_empty() {
            self.generation.as_mut().unwrap().edge_support.extend(found);
        }
    }

    pub(super) fn unresolved_faces(&self, at: ChunkPos, mut visit: impl FnMut(BlockPos, Face)) {
        let Some(proto) = &self.generation else {
            return;
        };
        for &local in &proto.post_processing {
            if !matches!(local.x(), 0 | 15) && !matches!(local.z(), 0 | 15) {
                continue;
            }
            let state = self.block(local.x(), local.y(), local.z());
            if !has_faces(state) {
                continue;
            }
            let pos = local.world_pos(at);
            for face in Face::HORIZONTAL {
                let [dx, _, dz] = face.offset();
                let other = BlockPos::new(pos.x + dx, pos.y, pos.z + dz);
                if ChunkPos::of_block(other) != at
                    && state.get_str(face.name()) == Some("true")
                    && !proto.edge_support.iter().any(|&(pos, _)| pos == other)
                {
                    visit(other, face.opposite());
                }
            }
        }
    }

    fn supports_face(&self, pos: BlockPos, face: Face) -> bool {
        supports_on(
            self.block((pos.x & 15) as usize, pos.y, (pos.z & 15) as usize),
            face,
        )
    }
}

impl World {
    /// Refreshes shapes and immediately updates each marked fluid before the
    /// new chunk is lit. Any further flow stays queued for the game tick.
    pub(super) fn finish_generated_shapes(&mut self, at: ChunkPos) {
        let rules = Arc::clone(&self.block_rules);
        let flows = self.flows();
        let updates = self.chunks.get_mut(&at).unwrap().take_generation_updates();
        let mut changes = Changes::default();
        for local in updates {
            let pos = local.world_pos(at);
            let state = self.block(pos);
            let fluid = state.data().fluid;
            if !fluid.is_empty() {
                let mut level = BlockWorld::for_generation(self, &rules, &mut changes);
                super::fluid::tick(&mut level, pos, fluid.kind().0, flows);
                // An aquifer and a magma block can mark the same source.
                // The first visit builds the column. The next sees bubbles
                // and asks for a check of the block beneath them.
                if state == block::WATER {
                    let below = level.block(relative(pos, Direction::Down));
                    if rules.bubble_base(below).is_some() {
                        (crate::block::Behaviour::COLUMN_WATER.scheduled_tick)(
                            &mut level, pos, state,
                        );
                    }
                } else if state.block() == block::BUBBLE_COLUMN.block() {
                    level.reshaped(NeighbourChange {
                        pos,
                        state,
                        direction: Direction::Down,
                        neighbour: level.block(relative(pos, Direction::Down)),
                    });
                }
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
            // Unlike feature edge updates, these run on a finished chunk
            // and keep the normal gravity delay.
            if glowberry_features::block::falling(before.block()) {
                self.schedule_block_tick(pos, before.block(), 2);
                continue;
            }
            if has_faces(before) {
                // Faces resting on blocks placed after them are dropped together.
                let refreshed = self.generated_faces(at, pos, before);
                if refreshed != before {
                    let chunk = self.chunks.get_mut(&at).unwrap();
                    chunk.set_block(local.x(), local.y(), local.z(), refreshed);
                    if !glowberry_light::lights_alike(before, refreshed) {
                        self.light.block_changed(pos.x, pos.y, pos.z);
                    }
                }
                continue;
            }
            // Template edges already joined in placement order. Rechecking a
            // stack now would raise the lower arms to match the finished wall
            // above. Only leaves grown over the wall need a fresh shape.
            let wall = glowberry_structures::dry_wall(before);
            if wall
                && !glowberry_data::tags::block::LEAVES
                    .contains(self.block(relative(pos, Direction::Up)).block().0)
            {
                continue;
            }
            if wall || glowberry_structures::pieces::built::refresh_after_decoration(before) {
                let refreshed = self.refresh_structure_shape(pos, before, &rules, &mut changes);
                if refreshed != before {
                    let chunk = self.chunks.get_mut(&at).unwrap();
                    chunk.set_block(local.x(), local.y(), local.z(), refreshed);
                    if !glowberry_light::lights_alike(before, refreshed) {
                        self.light.block_changed(pos.x, pos.y, pos.z);
                    }
                }
                continue;
            }
            let level = BlockWorld::for_generation(self, &rules, &mut changes);
            let mut state = before;
            if before == block::SEAGRASS
                && !supports_seagrass(level.block(relative(pos, Direction::Down)))
            {
                state = block::WATER;
            } else if before.get(THICKNESS) == Some(Thickness::TipMerge)
                && let Some(facing) = before.get(VERTICAL_DIRECTION)
            {
                // Decoration can leave one of the joined tips missing.
                let (towards_tip, opposite) = match facing {
                    VerticalDirection::Up => (Direction::Up, VerticalDirection::Down),
                    VerticalDirection::Down => (Direction::Down, VerticalDirection::Up),
                };
                let tip = level.block(relative(pos, towards_tip));
                if tip.block() != before.block() || tip.get(VERTICAL_DIRECTION) != Some(opposite) {
                    state = before.with(THICKNESS, Thickness::Tip).unwrap();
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
                if !glowberry_light::lights_alike(before, state) {
                    self.light.block_changed(pos.x, pos.y, pos.z);
                }
                if state.block() != before.block() {
                    chunk.remove_block_entity(local);
                }
                if state == block::WATER {
                    // Water exposed by a shape update starts its bubble column on a later tick.
                    let mut level = BlockWorld::for_generation(self, &rules, &mut changes);
                    (crate::block::Behaviour::COLUMN_WATER.on_write)(
                        &mut level, pos, state, before,
                    );
                    let effects = level.effects;
                    self.schedule_generation_effects(effects);
                }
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
    fn generated_faces(&self, at: ChunkPos, pos: BlockPos, state: BlockState) -> BlockState {
        let mut refreshed = state;
        let mut supported = false;
        for face in Face::ALL {
            if state.get_str(face.name()) != Some("true") {
                continue;
            }
            let [dx, dy, dz] = face.offset();
            let other = BlockPos::new(pos.x + dx, pos.y + dy, pos.z + dz);
            let neighbour = ChunkPos::of_block(other);
            let attached = if neighbour != at && !self.chunks.contains_key(&neighbour) {
                // A live wall can unload after IO returns this chunk. Keep
                // the generated face unless a neighbour ruled it out.
                self.chunks[&at]
                    .generation
                    .as_ref()
                    .is_none_or(|g| !g.edge_support.contains(&(other, false)))
            } else {
                supports_on(self.block(other), face.opposite())
            };
            if attached {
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
    /// What a worker elsewhere is told to build.
    #[cfg(any(test, feature = "embedded"))]
    preset: Preset,
    stages: OnceLock<OverworldFeatures>,
    /// `None` in a world made without structures.
    structures: Option<Structures>,
    level_randoms: LevelRandoms,
    seed: i64,
    /// Whether the world is on peaceful difficulty, which the game thread
    /// keeps up to date: a structure's hostile mobs stay away then.
    peaceful: AtomicBool,
}

struct OverworldFeatures {
    carvers: Carvers,
    features: Features,
}

/// The ground as structure starts ask about it, before it is generated.
struct Estimated<'a> {
    generator: &'a Generator,
    scratch: std::cell::RefCell<EstimatedScratch<'a>>,
}

enum EstimatedScratch<'a> {
    Borrowed(&'a mut Scratch),
    Owned(Option<Box<Scratch>>),
}

impl<'a> Estimated<'a> {
    fn new(generator: &'a Generator) -> Self {
        Self {
            generator,
            scratch: std::cell::RefCell::new(EstimatedScratch::Owned(None)),
        }
    }

    fn with_scratch(generator: &'a Generator, scratch: &'a mut Scratch) -> Self {
        Self {
            generator,
            scratch: std::cell::RefCell::new(EstimatedScratch::Borrowed(scratch)),
        }
    }

    fn with_buf<R>(&self, f: impl FnOnce(&mut Scratch) -> R) -> R {
        let mut slot = self.scratch.borrow_mut();
        match &mut *slot {
            EstimatedScratch::Borrowed(scratch) => f(scratch),
            EstimatedScratch::Owned(scratch) => {
                f(scratch.get_or_insert_with(|| Box::new(Scratch::default())))
            }
        }
    }
}

impl glowberry_structures::Terrain for Estimated<'_> {
    #[inline]
    fn height(&self, heightmap: Heightmap, x: i32, z: i32) -> i32 {
        self.with_buf(|scratch| {
            self.generator
                .base_height_with(scratch, x, z, heightmap == Heightmap::WorldSurfaceWg)
        })
    }

    fn biome(&self, cell: [i32; 3]) -> u16 {
        self.with_buf(|scratch| self.generator.biome_at_quart_with(scratch, cell, &mut None))
    }

    fn single_biome(&self) -> Option<u16> {
        self.generator.single_biome()
    }

    fn biome_with_previous(&self, cell: [i32; 3], last: &mut Option<u16>) -> u16 {
        self.with_buf(|scratch| self.generator.biome_at_quart_with(scratch, cell, last))
    }

    fn column_may_have_biome(&self, qx: i32, qz: i32, allowed: glowberry_data::TagKey) -> bool {
        self.with_buf(|scratch| {
            self.generator
                .column_may_have_biome(scratch, qx, qz, |id| allowed.contains(id))
        })
    }

    fn all_biomes_in_box(
        &self,
        min: [i32; 3],
        max: [i32; 3],
        allowed: glowberry_data::TagKey,
    ) -> bool {
        self.with_buf(|scratch| {
            self.generator
                .all_biomes_in_quart_box(scratch, min, max, |id| allowed.contains(id))
        })
    }

    fn sea_level(&self) -> i32 {
        self.generator.sea_level()
    }

    fn column(&self, x: i32, z: i32) -> Box<[Estimate]> {
        self.with_buf(|scratch| self.generator.base_column_with(scratch, x, z))
    }

    fn is_cold(&self, biome: u16, block: [i32; 3]) -> bool {
        self.generator.is_cold(biome, block)
    }
}

/// The Nether's ground as structure starts ask about it. Its biomes are
/// the same all the way up a column.
struct EstimatedNether<'a>(&'a glowberry_terrain::Nether);

impl glowberry_structures::Terrain for EstimatedNether<'_> {
    #[inline]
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
    terrain: &impl glowberry_structures::Terrain,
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

fn nearest_stronghold(
    structures: Option<&Structures>,
    terrain: &impl glowberry_structures::Terrain,
    from: BlockPos,
) -> Option<BlockPos> {
    let [x, z] = structures?.nearest_stronghold(terrain, [from.x, from.z])?;
    Some(BlockPos::new(x, 0, z))
}

/// Decorates the middle chunk of `level`: each step places the part of
/// every structure that reaches the chunk, then the step's features.
fn decorate(
    features: &Features,
    structures: Option<&Structures>,
    terrain: &impl glowberry_structures::Terrain,
    mut level: Region<'_>,
) -> Decoration {
    let at = (level.centre.x, level.centre.z);
    let touching = timing::STARTS.measure(|| {
        let touching = structures.map_or(Vec::new(), |structures| structures.touching(terrain, at));
        level.reference(&touching);
        touching
    });
    let clip = Bounds::of_chunk(at);
    timing::DECORATION.measure(|| {
        features.decorate_with(at, &mut level, |step, level, decoration| {
            for start in touching.iter().filter(|start| start.step() == step) {
                let mut random = FeatureRandom::default();
                random.feature_seed(decoration, start.order(), step);
                timing::PLACEMENT.measure(|| level.place(start, &mut random, &clip));
            }
        })
    });
    Decoration {
        written: level.written,
        room_starts: level.room_starts,
        cave_spawners: level.cave_spawners,
    }
}

impl Overworld {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(seed: i64, generate_structures: bool) -> Self {
        Self::with_preset(seed, generate_structures, Preset::default())
    }

    pub fn with_preset(seed: i64, generate_structures: bool, preset: Preset) -> Self {
        Self::with_generator(
            seed,
            generate_structures,
            preset,
            Generator::with_preset(seed, preset),
        )
    }

    pub(super) fn with_generator(
        seed: i64,
        generate_structures: bool,
        preset: Preset,
        generator: Generator,
    ) -> Self {
        let structures =
            generate_structures.then(|| match (preset.biome, generator.listed_biomes()) {
                (Some(biome), _) => Structures::single_biome(seed, biome),
                (_, Some(ids)) => Structures::listed_biomes(seed, ids),
                _ => Structures::overworld(seed),
            });
        Self {
            generator,
            #[cfg(any(test, feature = "embedded"))]
            preset,
            stages: OnceLock::new(),
            structures,
            level_randoms: LevelRandoms::new(seed),
            seed,
            peaceful: AtomicBool::new(false),
        }
    }

    // A saved world may never need either stage. The first job can be
    // decoration of saved terrain, so both stages share the same parse.
    fn stages(&self) -> &OverworldFeatures {
        self.stages.get_or_init(|| {
            let data = glowberry_features::Worldgen::load();
            if let Some(ids) = self.generator.listed_biomes() {
                // Registration requires the same ordered carver list in every biome.
                return OverworldFeatures {
                    carvers: data.single_biome_carvers(ids[0]),
                    features: data.listed_features(self.seed, ids),
                };
            }
            match self.generator.single_biome() {
                Some(biome) => OverworldFeatures {
                    carvers: data.single_biome_carvers(biome),
                    features: data.single_biome_features(self.seed, biome),
                },
                None => OverworldFeatures {
                    carvers: data.overworld_carvers(),
                    features: data.overworld_features(self.seed),
                },
            }
        })
    }

    pub fn set_peaceful(&self, peaceful: bool) {
        self.peaceful.store(peaceful, atomic::Ordering::Relaxed);
    }

    /// Gives a chunk with new terrain the structures that begin in it,
    /// unless it was saved with structures of its own already.
    pub fn begin_structures(&self, pos: ChunkPos, chunk: &mut Chunk) {
        let terrain = Estimated::new(&self.generator);
        begin_structures(self.structures.as_ref(), &terrain, pos, chunk);
    }

    pub fn begin_structures_with(&self, scratch: &mut Scratch, pos: ChunkPos, chunk: &mut Chunk) {
        let terrain = Estimated::with_scratch(&self.generator, scratch);
        begin_structures(self.structures.as_ref(), &terrain, pos, chunk);
    }

    /// The chunk at `pos` with its terrain carved, ready to decorate.
    pub fn terrain(&self, scratch: &mut Scratch, pos: ChunkPos) -> Chunk {
        // Finish parsing before workers fill their terrain scratch.
        let carvers = &self.stages().carvers;
        let density = timing::STARTS.measure(|| {
            self.structures.as_ref().and_then(|structures| {
                let terrain = Estimated::with_scratch(&self.generator, scratch);
                structures.density(&terrain, (pos.x, pos.z))
            })
        });
        timing::TERRAIN.measure(|| {
            let mut generated = self.generator.generate_carved_with_density(
                scratch,
                pos.x,
                pos.z,
                density.as_ref(),
                |chunk, carving| {
                    let before = chunk.fluid_updates.len();
                    let terrain = &mut CarvedTerrain { chunk, carving };
                    timing::CARVING
                        .measure(|| carvers.carve(self.seed, (pos.x, pos.z), OVERWORLD, terrain));
                    // Terrain visits each wet cell once, including carved openings.
                    // Decoration can then mark a position again, in placement order.
                    if chunk.fluid_updates.len() != before {
                        chunk.fluid_updates.sort_unstable_by_key(|&index| {
                            let p = LocalPos::from_index(index);
                            (p.x(), p.z(), Reverse(p.y()))
                        });
                        chunk.fluid_updates.dedup();
                    }
                },
            );
            let mut chunk = convert(&generated, Height::OVERWORLD);
            chunk.generation.as_mut().unwrap().post_processing = generated
                .fluid_updates
                .drain(..)
                .map(LocalPos::from_index)
                .collect();
            scratch.recycle(generated);
            chunk
        })
    }

    /// Decorates the middle chunk of `region`, laid out as [`Region`] is.
    /// Returns which chunks it wrote to and which starts need a progress update.
    pub fn decorate(
        &self,
        centre: ChunkPos,
        region: &mut [Option<Box<Chunk>>; 9],
        read_spawner: &dyn Fn(Vec<[i32; 3]>, Option<[i32; 3]>) -> bool,
    ) -> Decoration {
        self.decorate_with(&mut Scratch::default(), centre, region, read_spawner)
    }

    pub fn decorate_with(
        &self,
        scratch: &mut Scratch,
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
        let terrain = Estimated::with_scratch(&self.generator, scratch);
        decorate(
            &self.stages().features,
            self.structures.as_ref(),
            &terrain,
            level,
        )
    }
}

/// A dimension's generator as the worldgen pool runs it, in vanilla's
/// stages.
pub trait Staged: Send + Sync {
    // A flat world has no coastlines.
    fn outline(&self, _: &mut maps::MapFile) {}

    /// The block column of the stronghold nearest to a position, for eyes of
    /// ender.
    fn nearest_stronghold(&self, _from: BlockPos) -> Option<BlockPos> {
        None
    }

    fn locate(&self, _: maps::Query) -> Option<maps::Candidate> {
        None
    }

    /// The pieces of a structure on this dimension's ground.
    fn lay_out(&self, plan: &Plan, seed: i64) -> Option<Vec<Piece>>;

    /// Every biome the generator can place, by registry id.
    fn biomes(&self) -> &[u16];

    fn sampler(&self) -> super::locate::Sampler<'_>;

    /// The chunk at `pos` with its terrain carved, ready to decorate.
    fn terrain(&self, scratch: &mut Scratch, pos: ChunkPos) -> Chunk;

    /// Gives a chunk with new terrain the structures that begin in it.
    fn begin_structures(&self, pos: ChunkPos, chunk: &mut Chunk);

    fn begin_structures_with(&self, _scratch: &mut Scratch, pos: ChunkPos, chunk: &mut Chunk) {
        self.begin_structures(pos, chunk);
    }

    /// Decorates the middle chunk of `region`.
    fn decorate(
        &self,
        centre: ChunkPos,
        region: &mut [Option<Box<Chunk>>; 9],
        read_spawner: &dyn Fn(Vec<[i32; 3]>, Option<[i32; 3]>) -> bool,
    ) -> Decoration;

    fn decorate_with(
        &self,
        _scratch: &mut Scratch,
        centre: ChunkPos,
        region: &mut [Option<Box<Chunk>>; 9],
        read_spawner: &dyn Fn(Vec<[i32; 3]>, Option<[i32; 3]>) -> bool,
    ) -> Decoration {
        self.decorate(centre, region, read_spawner)
    }

    /// Whether the world is on peaceful difficulty.
    fn set_peaceful(&self, peaceful: bool);
}

impl Staged for Overworld {
    fn outline(&self, map: &mut maps::MapFile) {
        map.outline(&self.generator);
    }

    fn nearest_stronghold(&self, from: BlockPos) -> Option<BlockPos> {
        nearest_stronghold(
            self.structures.as_ref(),
            &Estimated::new(&self.generator),
            from,
        )
    }

    fn locate(&self, query: maps::Query) -> Option<maps::Candidate> {
        query.locate(self.structures.as_ref()?, &Estimated::new(&self.generator))
    }

    fn lay_out(&self, plan: &Plan, seed: i64) -> Option<Vec<Piece>> {
        plan.lay_out(&Estimated::new(&self.generator), seed)
    }

    fn biomes(&self) -> &[u16] {
        self.generator.possible_biomes()
    }

    fn sampler(&self) -> super::locate::Sampler<'_> {
        let mut scratch = Scratch::default();
        Box::new(move |cell| {
            self.generator
                .biome_at_quart_with(&mut scratch, cell, &mut None)
        })
    }

    fn terrain(&self, scratch: &mut Scratch, pos: ChunkPos) -> Chunk {
        Overworld::terrain(self, scratch, pos)
    }

    fn begin_structures(&self, pos: ChunkPos, chunk: &mut Chunk) {
        Overworld::begin_structures(self, pos, chunk);
    }

    fn begin_structures_with(&self, scratch: &mut Scratch, pos: ChunkPos, chunk: &mut Chunk) {
        Overworld::begin_structures_with(self, scratch, pos, chunk);
    }

    fn decorate(
        &self,
        centre: ChunkPos,
        region: &mut [Option<Box<Chunk>>; 9],
        read_spawner: &dyn Fn(Vec<[i32; 3]>, Option<[i32; 3]>) -> bool,
    ) -> Decoration {
        Overworld::decorate(self, centre, region, read_spawner)
    }

    fn decorate_with(
        &self,
        scratch: &mut Scratch,
        centre: ChunkPos,
        region: &mut [Option<Box<Chunk>>; 9],
        read_spawner: &dyn Fn(Vec<[i32; 3]>, Option<[i32; 3]>) -> bool,
    ) -> Decoration {
        Overworld::decorate_with(self, scratch, centre, region, read_spawner)
    }

    fn set_peaceful(&self, peaceful: bool) {
        Overworld::set_peaceful(self, peaceful);
    }
}

/// Vanilla's Nether for one seed: terrain, carvers, structures and
/// features.
pub struct Nether {
    pub generator: glowberry_terrain::Nether,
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
    pub fn new(seed: i64, generate_structures: bool) -> Self {
        Self {
            generator: glowberry_terrain::Nether::new(seed),
            carvers: Carvers::nether(),
            features: Features::nether(seed),
            seed,
            structures: generate_structures.then(|| Structures::nether(seed)),
            peaceful: AtomicBool::new(false),
        }
    }
}

impl Staged for Nether {
    fn locate(&self, query: maps::Query) -> Option<maps::Candidate> {
        query.locate(self.structures.as_ref()?, &EstimatedNether(&self.generator))
    }

    fn lay_out(&self, plan: &Plan, seed: i64) -> Option<Vec<Piece>> {
        plan.lay_out(&EstimatedNether(&self.generator), seed)
    }

    fn biomes(&self) -> &[u16] {
        self.generator.possible_biomes()
    }

    fn sampler(&self) -> super::locate::Sampler<'_> {
        Box::new(|[x, _, z]| self.generator.biome_at_quart(x, z))
    }

    fn terrain(&self, _: &mut Scratch, pos: ChunkPos) -> Chunk {
        let density = timing::STARTS.measure(|| {
            self.structures.as_ref().and_then(|structures| {
                structures.density(&EstimatedNether(&self.generator), (pos.x, pos.z))
            })
        });
        timing::TERRAIN.measure(|| {
            let mut generated =
                self.generator
                    .generate_with_density(pos.x, pos.z, density.as_ref());
            let terrain = &mut NetherCarved {
                chunk: &mut generated,
                sea_level: self.generator.sea_level(),
            };
            timing::CARVING.measure(|| {
                self.carvers
                    .carve(self.seed, (pos.x, pos.z), NETHER_GENERATION, terrain)
            });
            convert(&generated, Dimension::Nether.height())
        })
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

/// A flat world with structures, features or plants on its layers.
pub struct Superflat {
    pub(super) flat: FlatGenerator,
    pub(super) seed: i64,
    features: Features,
    /// `None` in a world made without structures.
    structures: Option<Structures>,
    peaceful: AtomicBool,
}

impl glowberry_structures::Terrain for FlatGenerator {
    fn height(&self, heightmap: Heightmap, _: i32, _: i32) -> i32 {
        self.base_height(heightmap.kept() == Heightmap::WorldSurface)
    }

    fn biome(&self, _: [i32; 3]) -> u16 {
        self.biome
    }

    fn single_biome(&self) -> Option<u16> {
        Some(self.biome)
    }

    fn sea_level(&self) -> i32 {
        flat::SEA_LEVEL
    }

    fn min_y(&self) -> i32 {
        flat_generation(self.height).min_y
    }

    fn generator_min_y(&self) -> i32 {
        0
    }

    fn top_y(&self) -> i32 {
        flat_generation(self.height).max_y
    }

    fn column_bottom(&self) -> i32 {
        self.height.min_y
    }

    fn column(&self, _: i32, _: i32) -> Box<[Estimate]> {
        FlatGenerator::column(self)
    }

    fn is_cold(&self, biome: u16, pos: [i32; 3]) -> bool {
        Ground::is_cold(self, biome, pos)
    }
}

impl Ground for FlatGenerator {
    fn is_cold(&self, biome: u16, pos: [i32; 3]) -> bool {
        super::is_cold(biome, pos, flat::SEA_LEVEL)
    }

    fn sea_level(&self) -> i32 {
        flat::SEA_LEVEL
    }
}

/// The heights features and structures place themselves in. Vanilla measures
/// them from the higher of y 0 and the bottom of the dimension.
fn flat_generation(height: Height) -> Heights {
    let bounds = bounds(height);
    Heights {
        min_y: bounds.min_y.max(0),
        max_y: bounds.min_y.max(0) + (bounds.max_y - bounds.min_y).min(383),
    }
}

impl Staged for Superflat {
    fn nearest_stronghold(&self, from: BlockPos) -> Option<BlockPos> {
        nearest_stronghold(self.structures.as_ref(), &self.flat, from)
    }

    fn locate(&self, query: maps::Query) -> Option<maps::Candidate> {
        query.locate(self.structures.as_ref()?, &self.flat)
    }

    fn lay_out(&self, plan: &Plan, seed: i64) -> Option<Vec<Piece>> {
        plan.lay_out(&self.flat, seed)
    }

    fn biomes(&self) -> &[u16] {
        std::slice::from_ref(&self.flat.biome)
    }

    fn sampler(&self) -> super::locate::Sampler<'_> {
        Box::new(|_| self.flat.biome)
    }

    fn terrain(&self, _: &mut Scratch, _: ChunkPos) -> Chunk {
        let mut chunk = self.flat.generate();
        chunk.freeze_worldgen_heightmaps();
        chunk
    }

    fn begin_structures(&self, pos: ChunkPos, chunk: &mut Chunk) {
        begin_structures(self.structures.as_ref(), &self.flat, pos, chunk);
    }

    fn decorate(
        &self,
        centre: ChunkPos,
        chunks: &mut [Option<Box<Chunk>>; 9],
        read_spawner: &dyn Fn(Vec<[i32; 3]>, Option<[i32; 3]>) -> bool,
    ) -> Decoration {
        let level = Region {
            centre,
            chunks,
            written: [false; 9],
            room_starts: Vec::new(),
            cave_spawners: Vec::new(),
            read_spawner,
            ground: &self.flat,
            bounds: bounds(self.flat.height),
            generation: flat_generation(self.flat.height),
            sky: self.flat.height.sky,
            seed: self.seed,
            random: LevelRandoms::new(self.seed).of_chunk((centre.x, centre.z)),
            peaceful: self.peaceful.load(atomic::Ordering::Relaxed),
        };
        decorate(&self.features, self.structures.as_ref(), &self.flat, level)
    }

    fn set_peaceful(&self, peaceful: bool) {
        self.peaceful.store(peaceful, atomic::Ordering::Relaxed);
    }
}

/// A world whose chunks are quicker to make than to hand to a worker.
#[derive(Clone)]
pub enum Quick {
    Flat(FlatGenerator),
    Debug(DebugGenerator),
}

impl Quick {
    pub(super) fn generate(&self, pos: ChunkPos, saved: &[u128]) -> Chunk {
        match self {
            Self::Flat(flat) => flat.generate(),
            Self::Debug(debug) => debug.generate(pos, saved),
        }
    }

    /// The pieces of a structure a command asks for. The debug world has no
    /// ground to lay any out on.
    pub(super) fn lay_out(&self, plan: &Plan, seed: i64) -> Option<Vec<Piece>> {
        match self {
            Self::Flat(flat) => plan.lay_out(flat, seed),
            Self::Debug(_) => None,
        }
    }

    pub(super) fn biome(&self) -> u16 {
        match self {
            Self::Flat(flat) => flat.biome,
            Self::Debug(debug) => debug.biome,
        }
    }
}

pub struct End {
    generator: glowberry_terrain::End,
    features: Features,
    seed: i64,
    structures: Option<Structures>,
}

impl End {
    pub fn new(seed: i64, generate_structures: bool) -> Self {
        Self {
            generator: glowberry_terrain::End::new(seed),
            features: Features::end(seed),
            structures: generate_structures.then(|| Structures::end(seed)),
            seed,
        }
    }
}

impl Ground for End {
    fn is_cold(&self, _: u16, _: [i32; 3]) -> bool {
        false
    }
    fn sea_level(&self) -> i32 {
        0
    }
}

impl Staged for End {
    fn locate(&self, query: maps::Query) -> Option<maps::Candidate> {
        query.locate(self.structures.as_ref()?, &self.generator)
    }

    fn lay_out(&self, plan: &Plan, seed: i64) -> Option<Vec<Piece>> {
        plan.lay_out(&self.generator, seed)
    }

    fn biomes(&self) -> &[u16] {
        self.generator.possible_biomes()
    }

    fn sampler(&self) -> super::locate::Sampler<'_> {
        Box::new(|[x, _, z]| self.generator.biome_at_quart(x, z))
    }

    fn terrain(&self, _: &mut Scratch, pos: ChunkPos) -> Chunk {
        timing::TERRAIN.measure(|| {
            convert(
                &self.generator.generate(pos.x, pos.z),
                Dimension::End.height(),
            )
        })
    }

    fn begin_structures(&self, pos: ChunkPos, chunk: &mut Chunk) {
        begin_structures(self.structures.as_ref(), &self.generator, pos, chunk);
    }

    fn decorate(
        &self,
        centre: ChunkPos,
        region: &mut [Option<Box<Chunk>>; 9],
        read_spawner: &dyn Fn(Vec<[i32; 3]>, Option<[i32; 3]>) -> bool,
    ) -> Decoration {
        let at = (centre.x, centre.z);
        let level = Region {
            centre,
            chunks: region,
            written: [false; 9],
            room_starts: Vec::new(),
            cave_spawners: Vec::new(),
            read_spawner,
            ground: self,
            bounds: bounds(Dimension::End.height()),
            generation: Heights {
                min_y: 0,
                max_y: 127,
            },
            sky: Dimension::End.height().sky,
            seed: self.seed,
            random: LevelRandoms::new(self.seed).of_chunk(at),
            peaceful: false,
        };
        decorate(
            &self.features,
            self.structures.as_ref(),
            &self.generator,
            level,
        )
    }

    // City sentries are placed even on Peaceful.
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
    fn is_cold(&self, biome: u16, pos: [i32; 3]) -> bool;
    /// The sea level features measure from.
    fn sea_level(&self) -> i32;
}

impl Ground for Generator {
    fn is_cold(&self, biome: u16, pos: [i32; 3]) -> bool {
        Generator::is_cold(self, biome, pos)
    }

    fn sea_level(&self) -> i32 {
        Generator::sea_level(self)
    }
}

impl Ground for glowberry_terrain::Nether {
    fn is_cold(&self, _: u16, _: [i32; 3]) -> bool {
        false
    }

    fn sea_level(&self) -> i32 {
        glowberry_terrain::Nether::sea_level(self)
    }
}

/// How a dimension makes new chunks.
#[derive(Clone)]
pub enum Terrain {
    Quick(Quick),
    Superflat(Arc<Superflat>),
    Normal(Arc<Overworld>),
    Nether(Arc<Nether>),
    End(Arc<End>),
}

impl Terrain {
    /// The overworld's noise terrain, if that is what this is.
    pub(super) fn overworld(&self) -> Option<Arc<Overworld>> {
        match self {
            Self::Normal(overworld) => Some(overworld.clone()),
            _ => None,
        }
    }

    /// A flat world, generated in place if there is nothing to decorate it
    /// with.
    pub(super) fn flat(flat: FlatGenerator, seed: i64, enabled: bool) -> Self {
        let structures = enabled
            .then(|| Structures::flat(seed, flat.biome, flat.sets.as_deref()))
            .filter(|structures| !structures.is_empty());
        let plain = !flat.features && !flat.lakes && flat.plants().next().is_none();
        if plain && structures.is_none() {
            return Self::Quick(Quick::Flat(flat));
        }
        let features = if plain {
            Features::none(seed)
        } else {
            glowberry_features::Worldgen::load().flat_features(
                seed,
                flat.biome,
                flat.features,
                flat.lakes,
                flat.plants(),
            )
        };
        Self::Superflat(Arc::new(Superflat {
            flat,
            seed,
            features,
            structures,
            peaceful: AtomicBool::new(false),
        }))
    }

    /// The sea level clients and mobs are told, which rain also goes by.
    pub(super) fn sea_level(&self) -> i32 {
        match self {
            Self::Superflat(_) | Self::Quick(Quick::Flat(_)) => flat::SEA_LEVEL,
            Self::Normal(overworld) => overworld.generator.sea_level(),
            Self::Nether(nether) => nether.generator.sea_level(),
            Self::End(end) => Ground::sea_level(&**end),
            Self::Quick(Quick::Debug(debug)) => debug.sea_level,
        }
    }

    /// What a worker elsewhere needs to build the same generator: the seed,
    /// whether it has structures and how it is saved if it isn't the
    /// dimension's own.
    #[cfg(any(test, feature = "embedded"))]
    pub(super) fn worker_settings(&self) -> (i64, bool, Option<Compound>) {
        use super::preset::Source;
        match self {
            Self::Normal(g) => {
                let source = Source::Noise(g.preset);
                let own = source == Source::OWN;
                let saved = (!own).then(|| source.save());
                (g.seed, g.structures.is_some(), saved)
            }
            Self::Nether(g) => (g.seed, g.structures.is_some(), None),
            Self::End(g) => (g.seed, g.structures.is_some(), None),
            Self::Superflat(g) => (g.seed, g.structures.is_some(), Some(g.flat.settings())),
            Self::Quick(_) => unreachable!("chunks made in place have no worker jobs"),
        }
    }

    /// The generator the worldgen pool runs, unless chunks are made on the
    /// IO thread.
    pub fn staged(&self) -> Option<Arc<dyn Staged>> {
        match self {
            Self::Quick(_) => None,
            Self::Superflat(generator) => Some(generator.clone()),
            Self::Normal(overworld) => Some(overworld.clone()),
            Self::Nether(nether) => Some(nether.clone()),
            Self::End(end) => Some(end.clone()),
        }
    }
}

/// A chunk save waiting to be serialised and compressed on a worker thread.
#[cfg(not(target_arch = "wasm32"))]
pub struct SaveJob {
    pub pos: ChunkPos,
    pub generation: u64,
    pub chunk: Arc<Chunk>,
    pub time: i64,
    pub stage: Option<super::pipeline::Stage>,
    pub compression: glowberry_anvil::Compression,
}

/// Compressed chunk bytes ready for the IO thread to write to its region file.
#[cfg(not(target_arch = "wasm32"))]
pub struct EncodedSave {
    pub pos: ChunkPos,
    pub generation: u64,
    pub result: Result<Vec<u8>, String>,
}

/// A job for the worldgen pool.
pub enum Job {
    MapWork(maps::Work),
    Terrain(ChunkPos, Option<Box<Chunk>>),
    /// Decorate the middle of these nine chunks. A chunk that is absent
    /// (finished on disk before its neighbours were) reads as air and
    /// ignores writes.
    Decorate(ChunkPos, Box<[Option<Box<Chunk>>; 9]>),
    /// Serialise and compress a chunk for the IO thread to write.
    #[cfg(not(target_arch = "wasm32"))]
    EncodeSave(SaveJob),
    /// Pre-light a finished chunk together with its available decorated
    /// neighbours (and outer-face snapshots for already finished neighbours)
    /// before handing it to the game thread.
    Prelight(
        ChunkPos,
        u64,
        Box<[Option<Box<Chunk>>; 9]>,
        Box<[Option<Arc<glowberry_light::BorderFaces>>; 9]>,
    ),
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

/// How long an idle thread waits for another burst before retiring.
#[cfg(not(target_arch = "wasm32"))]
const IDLE: Duration = Duration::from_secs(10);

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
#[repr(align(64))]
struct Padded<T>(T);

#[cfg(not(target_arch = "wasm32"))]
impl<T> std::ops::Deref for Padded<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// Per-pool timing and concurrency counters, updated once per job.
#[derive(Default)]
struct PoolMetrics {
    terrain_ns: Padded<AtomicU64>,
    terrain_jobs: Padded<AtomicU64>,
    decorate_ns: Padded<AtomicU64>,
    decorate_jobs: Padded<AtomicU64>,
    idle_ns: Padded<AtomicU64>,
    lock_wait_ns: Padded<AtomicU64>,
    active_terrain: Padded<AtomicUsize>,
    max_active_terrain: Padded<AtomicUsize>,
    active_decorate: Padded<AtomicUsize>,
    max_active_decorate: Padded<AtomicUsize>,
}

#[cfg(not(target_arch = "wasm32"))]
/// Snapshot of the pool counters read after a run.
#[derive(Clone, Copy, Debug, Default)]
pub struct PoolSnapshot {
    pub terrain_ns: u64,
    pub terrain_jobs: u64,
    pub decorate_ns: u64,
    pub decorate_jobs: u64,
    pub idle_ns: u64,
    pub lock_wait_ns: u64,
    pub max_active_terrain: usize,
    pub max_active_decorate: usize,
}

#[cfg(not(target_arch = "wasm32"))]
impl PoolMetrics {
    pub fn snapshot(&self) -> PoolSnapshot {
        PoolSnapshot {
            terrain_ns: self.terrain_ns.load(AtomicOrdering::Relaxed),
            terrain_jobs: self.terrain_jobs.load(AtomicOrdering::Relaxed),
            decorate_ns: self.decorate_ns.load(AtomicOrdering::Relaxed),
            decorate_jobs: self.decorate_jobs.load(AtomicOrdering::Relaxed),
            idle_ns: self.idle_ns.load(AtomicOrdering::Relaxed),
            lock_wait_ns: self.lock_wait_ns.load(AtomicOrdering::Relaxed),
            max_active_terrain: self.max_active_terrain.load(AtomicOrdering::Relaxed),
            max_active_decorate: self.max_active_decorate.load(AtomicOrdering::Relaxed),
        }
    }
}

struct JobQueue {
    /// Closed when the pool is dropped.
    pending: Mutex<QueueState>,
    #[cfg(not(target_arch = "wasm32"))]
    ready: Condvar,
    /// Notified when the last live worker exits during shutdown.
    #[cfg(not(target_arch = "wasm32"))]
    drained: Condvar,
    #[cfg(not(target_arch = "wasm32"))]
    metrics: PoolMetrics,
}

impl JobQueue {
    fn new() -> Self {
        Self {
            pending: Mutex::new(QueueState::new()),
            #[cfg(not(target_arch = "wasm32"))]
            ready: Condvar::new(),
            #[cfg(not(target_arch = "wasm32"))]
            drained: Condvar::new(),
            #[cfg(not(target_arch = "wasm32"))]
            metrics: PoolMetrics::default(),
        }
    }

    /// The outer option closes the scheduler. An empty inner option lets
    /// native workers sleep and an event loop return to the host.
    fn claim(&self) -> Option<Option<Job>> {
        let job = self.dispatch(|state| state.jobs.as_mut().map(PendingJobs::pop))?;
        if job.as_ref().is_some_and(Job::is_worldgen) {
            timing::JOBS.leave();
        }
        Some(job)
    }

    // Do not read clocks or publish counters under the job mutex. On a
    // contended acquisition this bounds the wait by including the short
    // queue operation. Uncontended dispatch does not read a clock at all.
    fn dispatch<T>(&self, f: impl FnOnce(&mut QueueState) -> T) -> T {
        #[cfg(not(target_arch = "wasm32"))]
        if let Ok(mut state) = self.pending.try_lock() {
            return f(&mut state);
        }
        #[cfg(not(target_arch = "wasm32"))]
        let start = Instant::now();
        let result = f(&mut self.pending.lock().expect("worldgen job queue"));
        #[cfg(not(target_arch = "wasm32"))]
        {
            let end = Instant::now();
            timing::LOCK.add(start, end);
            self.metrics
                .lock_wait_ns
                .fetch_add((end - start).as_nanos() as u64, AtomicOrdering::Relaxed);
        }
        result
    }
}

struct QueueState {
    jobs: Option<PendingJobs>,
    #[cfg(not(target_arch = "wasm32"))]
    workers: Workers,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct Workers {
    /// Includes retiring threads until they finish trimming the heap.
    live_workers: usize,
    retiring: usize,
    idle_workers: usize,
    next_id: usize,
}

impl QueueState {
    fn new() -> Self {
        Self {
            jobs: Some(PendingJobs::default()),
            #[cfg(not(target_arch = "wasm32"))]
            workers: Workers::default(),
        }
    }
}

impl Job {
    /// The job position and the radius of finished chunks that depend on it.
    pub fn target(&self) -> (ChunkPos, i32) {
        match self {
            Self::MapWork(_) => unreachable!("map searches do not depend on player views"),
            Self::Terrain(pos, _) => (*pos, 2),
            Self::Decorate(pos, _) => (*pos, 1),
            #[cfg(not(target_arch = "wasm32"))]
            Self::EncodeSave(save) => (save.pos, 0),
            Self::Prelight(pos, ..) => (*pos, 0),
        }
    }

    fn is_worldgen(&self) -> bool {
        matches!(self, Self::Terrain(..) | Self::Decorate(..))
    }
}

struct Queued {
    distance: u32,
    serial: u64,
    job: Job,
}

impl Queued {
    fn key(&self) -> Reverse<(u32, u8, u64)> {
        let stage = match &self.job {
            #[cfg(not(target_arch = "wasm32"))]
            Job::EncodeSave(..) => 0,
            Job::Prelight(..) => 0,
            Job::Decorate(..) => 1,
            Job::Terrain(..) => 2,
            Job::MapWork(_) => unreachable!("searches have their own queue"),
        };
        let distance = if stage == 0 { 0 } else { self.distance };
        Reverse((distance, stage, self.serial))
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

/// Bound the wait even when lighting and saves keep arriving.
const CHUNKS_PER_SEARCH: u8 = 8;

#[derive(Default)]
struct PendingJobs {
    heap: BinaryHeap<Queued>,
    searches: VecDeque<maps::Work>,
    chunks_ahead: u8,
    serial: u64,
}

impl PendingJobs {
    fn push(&mut self, job: Job, distance: u32) {
        if let Job::MapWork(search) = job {
            self.searches.push_back(search);
            return;
        }
        self.heap.push(Queued {
            distance,
            serial: self.serial,
            job,
        });
        self.serial += 1;
    }

    fn pop(&mut self) -> Option<Job> {
        if !self.searches.is_empty() {
            if self.heap.is_empty() || self.chunks_ahead == CHUNKS_PER_SEARCH {
                self.chunks_ahead = 0;
                let search = self.searches.pop_front();
                if self.searches.is_empty() {
                    self.searches = VecDeque::new();
                }
                return search.map(Job::MapWork);
            }
            self.chunks_ahead += 1;
        }
        self.heap.pop().map(|queued| queued.job)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn is_empty(&self) -> bool {
        self.heap.is_empty() && self.searches.is_empty()
    }

    fn reprioritise(&mut self, mut priority: impl FnMut(&Job) -> Option<u32>) -> Vec<Job> {
        let mut kept = std::mem::take(&mut self.heap).into_vec();
        let mut cancelled = Vec::new();
        let mut index = 0;
        while index < kept.len() {
            if !kept[index].job.is_worldgen() {
                index += 1;
            } else if let Some(distance) = priority(&kept[index].job) {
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

#[cfg(not(target_arch = "wasm32"))]
struct WorkerGuard {
    queue: Arc<JobQueue>,
    retiring: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl WorkerGuard {
    // Reserve before spawn. If the OS refuses the thread, dropping the
    // unstarted closure returns the reservation before Pool waits for it.
    fn reserve(queue: &Arc<JobQueue>, state: &mut QueueState) -> Self {
        state.workers.live_workers += 1;
        Self {
            queue: queue.clone(),
            retiring: false,
        }
    }

    fn next(
        &mut self,
        scratch: &mut Option<Scratch>,
        save_scratch: &mut Option<SaveScratch>,
        relighter: &mut Option<glowberry_light::Relighter>,
        timeout: Duration,
    ) -> Option<Job> {
        if let Some(job) = self.queue.claim()? {
            return Some(job);
        }
        // Free large buffers outside the lock. The wait predicate also
        // catches jobs submitted while freeing them.
        *scratch = None;
        *save_scratch = None;
        *relighter = None;
        let start = Instant::now();
        let mut state = self.queue.pending.lock().expect("worldgen job queue");
        state.workers.idle_workers += 1;
        let (mut state, _) = self
            .queue
            .ready
            .wait_timeout_while(state, timeout, |state| {
                state.jobs.as_ref().is_some_and(PendingJobs::is_empty)
            })
            .expect("worldgen job queue");
        state.workers.idle_workers -= 1;
        let job = state.jobs.as_mut().and_then(PendingJobs::pop);
        if job.is_none() && state.jobs.is_some() {
            // Release the dispatch slot atomically with observing an empty
            // queue. Shutdown still waits for this thread to finish.
            state.workers.retiring += 1;
            self.retiring = true;
        }
        drop(state);
        let end = Instant::now();
        timing::IDLE.add(start, end);
        self.queue
            .metrics
            .idle_ns
            .fetch_add((end - start).as_nanos() as u64, AtomicOrdering::Relaxed);
        if job.as_ref().is_some_and(Job::is_worldgen) {
            timing::JOBS.leave();
        }
        job
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for WorkerGuard {
    fn drop(&mut self) {
        let mut state = self.queue.pending.lock().expect("worldgen job queue");
        state.workers.live_workers -= 1;
        if self.retiring {
            state.workers.retiring -= 1;
        }
        if state.workers.live_workers == 0 {
            self.queue.drained.notify_all();
        }
    }
}

/// Worker threads that take the nearest job, favouring ready decoration at equal distance.
///
/// Workers spawn on demand up to `max_threads` during a burst and exit cleanly
/// after ten seconds idle. Only consecutive jobs share scratch.
pub struct Pool {
    #[cfg(not(target_arch = "wasm32"))]
    generator: Arc<dyn Staged>,
    #[cfg(not(target_arch = "wasm32"))]
    done: Sender<Request>,
    jobs: Arc<JobQueue>,
    #[cfg(not(target_arch = "wasm32"))]
    max_threads: usize,
}

impl Pool {
    pub fn start(generator: Arc<dyn Staged>, threads: usize, done: Sender<Request>) -> Self {
        let jobs = Arc::new(JobQueue::new());
        #[cfg(target_arch = "wasm32")]
        {
            assert_eq!(threads, 0, "Wasm worldgen runs inline");
            drop((generator, done));
        }
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            generator,
            #[cfg(not(target_arch = "wasm32"))]
            done,
            jobs,
            #[cfg(not(target_arch = "wasm32"))]
            max_threads: threads,
        }
    }

    /// A threadless host takes the same next job a worker would claim.
    #[cfg(any(test, feature = "embedded"))]
    pub(super) fn take(&self) -> Option<Job> {
        #[cfg(not(target_arch = "wasm32"))]
        debug_assert!(self.max_threads == 0);
        self.jobs.claim().flatten()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn metrics(&self) -> PoolSnapshot {
        self.jobs.metrics.snapshot()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn max_threads(&self) -> usize {
        self.max_threads
    }

    pub fn submit(&self, job: Job, distance: u32) {
        if job.is_worldgen() {
            timing::JOBS.enter();
        }
        #[cfg(not(target_arch = "wasm32"))]
        let mut spawn = None;
        self.jobs.dispatch(|state| {
            let pending = state.jobs.as_mut().expect("the worldgen pool is open");
            pending.push(job, distance);
            #[cfg(not(target_arch = "wasm32"))]
            {
                let demand = pending.heap.len() + pending.searches.len();
                if state.workers.idle_workers > 0 {
                    self.jobs.ready.notify_one();
                }
                // Notified waiters still count as idle until they reacquire the
                // mutex. Each can cover only one of the queued jobs.
                if demand > state.workers.idle_workers
                    && state.workers.live_workers - state.workers.retiring < self.max_threads
                {
                    let id = state.workers.next_id;
                    state.workers.next_id += 1;
                    spawn = Some((id, WorkerGuard::reserve(&self.jobs, state)));
                }
            }
        });
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((id, guard)) = spawn {
            let generator = self.generator.clone();
            let done = self.done.clone();
            std::thread::Builder::new()
                .name(format!("worldgen-{id}"))
                .spawn(move || work(&*generator, guard, &done))
                .expect("spawning a worldgen thread");
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn submit_save(&self, job: SaveJob) {
        self.submit(Job::EncodeSave(job), 0);
    }

    #[cfg(any(test, feature = "embedded"))]
    pub(super) fn visit_pending(&self, mut visit: impl FnMut(&Job)) {
        self.jobs.dispatch(|state| {
            if let Some(jobs) = &state.jobs {
                for queued in &jobs.heap {
                    visit(&queued.job);
                }
            }
        });
    }

    pub fn submit_prelight(
        &self,
        pos: ChunkPos,
        seq: u64,
        region: Box<[Option<Box<Chunk>>; 9]>,
        borders: Box<[Option<Arc<glowberry_light::BorderFaces>>; 9]>,
    ) {
        self.submit(Job::Prelight(pos, seq, region, borders), 0);
    }

    /// Updates pending jobs under the same lock workers use to claim them.
    pub fn reprioritise(&self, priority: impl FnMut(&Job) -> Option<u32>) -> Vec<Job> {
        let cancelled = self.jobs.dispatch(|state| {
            state
                .jobs
                .as_mut()
                .expect("the worldgen pool is open")
                .reprioritise(priority)
        });
        for _ in &cancelled {
            timing::JOBS.leave();
        }
        cancelled
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for Pool {
    fn drop(&mut self) {
        let mut state = self.jobs.pending.lock().expect("worldgen job queue");
        state.jobs = None;
        self.jobs.ready.notify_all();
        let _state = self
            .jobs
            .drained
            .wait_while(state, |state| state.workers.live_workers > 0)
            .expect("worldgen job queue");
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct SaveScratch {
    buf: Vec<u8>,
    compressor: glowberry_anvil::Compressor,
}

#[cfg(not(target_arch = "wasm32"))]
impl SaveScratch {
    fn for_scheme(slot: &mut Option<Self>, scheme: glowberry_anvil::Compression) -> &mut Self {
        if slot
            .as_ref()
            .is_none_or(|s| s.compressor.scheme() != scheme)
        {
            *slot = Some(Self {
                buf: Vec::with_capacity(32 * 1024),
                compressor: glowberry_anvil::Compressor::new(scheme),
            });
        }
        slot.as_mut().unwrap()
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn work(generator: &dyn Staged, mut worker: WorkerGuard, done: &Sender<Request>) {
    let mut scratch = None;
    let mut save_scratch = None;
    let mut relighter: Option<glowberry_light::Relighter> = None;
    while let Some(job) = worker.next(&mut scratch, &mut save_scratch, &mut relighter, IDLE) {
        match job {
            Job::MapWork(search) => {
                if let Some(request) = search.run(generator) {
                    let _ = done.send(request);
                }
            }
            Job::EncodeSave(save) => {
                let ss = SaveScratch::for_scheme(&mut save_scratch, save.compression);
                let encoded = timing::SERIALISE.measure(|| {
                    storage::save_bytes(save.pos, &save.chunk, save.stage, save.time, &mut ss.buf)
                });
                let result = encoded
                    .map_err(|e| e.to_string())
                    .map(|()| timing::COMPRESS.measure(|| ss.compressor.compress(&ss.buf)));
                let msg = EncodedSave {
                    pos: save.pos,
                    generation: save.generation,
                    result,
                };
                if done.send(Request::EncodedSave(msg)).is_err() {
                    return;
                }
                continue;
            }
            Job::Prelight(pos, seq, mut region, borders) => {
                let centre_borders = prelight_region(&mut region, &borders, &mut relighter);
                if let Some(centre) = &mut region[4] {
                    centre.compact_sections();
                }
                if done
                    .send(Request::Prelit(
                        pos,
                        seq,
                        region,
                        Some(Arc::new(centre_borders)),
                    ))
                    .is_err()
                {
                    return;
                }
                continue;
            }
            job => {
                let metrics = &worker.queue.metrics;
                let (active, peak, elapsed, count) = match &job {
                    Job::Terrain(..) => (
                        &metrics.active_terrain,
                        &metrics.max_active_terrain,
                        &metrics.terrain_ns,
                        &metrics.terrain_jobs,
                    ),
                    Job::Decorate(..) => (
                        &metrics.active_decorate,
                        &metrics.max_active_decorate,
                        &metrics.decorate_ns,
                        &metrics.decorate_jobs,
                    ),
                    Job::MapWork(_) | Job::EncodeSave(..) | Job::Prelight(..) => {
                        unreachable!("handled above")
                    }
                };
                peak.fetch_max(
                    active.fetch_add(1, AtomicOrdering::Relaxed) + 1,
                    AtomicOrdering::Relaxed,
                );
                let started = Instant::now();
                let result = job.run(generator, &mut scratch, &|spots, claim| {
                    let (reply, found) = channel();
                    done.send(Request::FindCaveSpider(spots, claim, reply))
                        .is_ok()
                        && found.recv().unwrap_or(false)
                });
                elapsed.fetch_add(started.elapsed().as_nanos() as u64, AtomicOrdering::Relaxed);
                count.fetch_add(1, AtomicOrdering::Relaxed);
                active.fetch_sub(1, AtomicOrdering::Relaxed);
                timing::RESULTS.enter();
                if done.send(Request::Generated(result)).is_err() {
                    return;
                }
            }
        }
    }
    drop(scratch);
    drop(save_scratch);
    drop(relighter);
    crate::memory::trim();
}

pub(super) fn prelight_region(
    region: &mut [Option<Box<Chunk>>; 9],
    borders: &[Option<Arc<glowberry_light::BorderFaces>>; 9],
    relighter: &mut Option<glowberry_light::Relighter>,
) -> glowberry_light::BorderFaces {
    use super::population::PopulationLight;

    let height = region[4]
        .as_deref()
        .expect("prelight centre chunk")
        .light
        .height();
    let engine = match relighter {
        Some(engine) if engine.height() == height => engine,
        slot => slot.insert(glowberry_light::Relighter::new(height)),
    };
    // Keep the same loans and promotion order, but only light neighbours that
    // can turn a dark spawn check into a bright one. A path through a second
    // neighbour must be within reach of both faces.
    let (centre_borders, pop_light) = timing::LIGHT.measure(|| {
        let centre = region[4].as_deref_mut().unwrap();
        if !centre.light.has_levels() {
            engine.prelight(centre);
        }
        let centre = region[4].as_deref().unwrap();
        let needed: [bool; 9] = std::array::from_fn(|i| {
            i != 4
                && (region[i].is_some() || borders[i].is_some())
                && PopulationLight::needs_border(centre, i as i32 % 3 - 1, i as i32 / 3 - 1)
        });
        if !needed.contains(&true) {
            return (glowberry_light::BorderFaces::extract(centre, height), None);
        }
        let isolated = PopulationLight::sample(centre);
        let y_range = PopulationLight::surface_y_range(centre);
        let mut refs = region.each_mut().map(|slot| slot.as_deref_mut());
        let mut faces = borders.each_ref().map(|slot| slot.as_deref());
        for i in 0..9 {
            if i != 4 && !needed[i] {
                refs[i] = None;
                faces[i] = None;
            }
        }
        let (border, settled) = engine.prelight_region(
            &mut refs,
            &faces,
            crate::game::ANIMAL_MIN_LIGHT,
            Some(y_range),
            PopulationLight::sample,
        );
        (border, settled.without(isolated))
    });
    region[4]
        .as_deref_mut()
        .expect("prelight centre chunk")
        .set_population_light(pop_light);
    centre_borders
}

#[cfg(any(test, feature = "embedded"))]
pub(super) fn prelight_region_chunks(
    region: &mut [Option<Chunk>; 9],
    borders: &[Option<glowberry_light::BorderFaces>; 9],
    relighter: &mut Option<glowberry_light::Relighter>,
) -> (
    glowberry_light::BorderFaces,
    Option<super::population::PopulationLight>,
) {
    let centre = region[4].as_ref().expect("prelight centre chunk");
    let height = centre.light.height();
    let y_range = Some(super::population::PopulationLight::surface_y_range(centre));
    let engine = match relighter {
        Some(engine) if engine.height() == height => engine,
        slot => slot.insert(glowberry_light::Relighter::new(height)),
    };
    let mut refs: [Option<&mut Chunk>; 9] = region.each_mut().map(Option::as_mut);
    let border_refs: [Option<&glowberry_light::BorderFaces>; 9] =
        borders.each_ref().map(Option::as_ref);
    let (centre_borders, settled) = timing::LIGHT.measure(|| {
        engine.prelight_region(
            &mut refs,
            &border_refs,
            crate::game::ANIMAL_MIN_LIGHT,
            y_range,
            super::population::PopulationLight::sample,
        )
    });
    let isolated = super::population::PopulationLight::sample(
        region[4].as_ref().expect("prelight centre chunk"),
    );
    (centre_borders, settled.without(isolated))
}

impl Job {
    pub(super) fn run(
        self,
        generator: &dyn Staged,
        scratch: &mut Option<Scratch>,
        read_spawner: &dyn Fn(Vec<[i32; 3]>, Option<[i32; 3]>) -> bool,
    ) -> Done {
        match self {
            Job::MapWork(_) | Job::Prelight(..) => unreachable!("these jobs reply directly"),
            Job::Terrain(pos, saved) => {
                let scratch = scratch.get_or_insert_with(Scratch::default);
                let mut chunk = generator.terrain(scratch, pos);
                if let Some(saved) = saved {
                    chunk.retained = saved.retained;
                    chunk.inhabited_time = saved.inhabited_time;
                }
                timing::STARTS
                    .measure(|| generator.begin_structures_with(scratch, pos, &mut chunk));
                Done::Terrain(pos, Box::new(chunk))
            }
            Job::Decorate(centre, mut region) => {
                let scratch = scratch.get_or_insert_with(Scratch::default);
                let decoration =
                    generator.decorate_with(scratch, centre, &mut region, read_spawner);
                Done::Decorated {
                    centre,
                    region,
                    decoration,
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            Job::EncodeSave(..) => {
                unreachable!("non-worldgen jobs run directly on workers")
            }
        }
    }
}

/// Packs a generated chunk into the server's storage, keeping what the
/// rest of generation needs. It is new, so it needs saving.
pub fn convert(generated: &glowberry_terrain::Chunk, height: Height) -> Chunk {
    Chunk::from_terrain(generated, height)
}

/// A freshly generated chunk as carvers see it.
struct CarvedTerrain<'a, 'b> {
    chunk: &'a mut glowberry_terrain::Chunk,
    carving: &'a mut Carving<'b>,
}

impl Carvable for CarvedTerrain<'_, '_> {
    fn block(&self, x: i32, y: i32, z: i32) -> u16 {
        self.carving.block(self.chunk, x, y, z)
    }

    fn set_block(&mut self, x: i32, y: i32, z: i32, state: u16) {
        self.carving.set_block(self.chunk, x, y, z, state);
    }

    fn opened(&mut self, x: i32, y: i32, z: i32) -> Option<u16> {
        let (state, update) = self.carving.opened(x, y, z);
        if update {
            self.chunk.mark_fluid_update(x, y, z);
        }
        state
    }

    fn floor_material(
        &mut self,
        position: [i32; 3],
        water: Option<i32>,
        stone_below: i32,
    ) -> Option<u16> {
        self.carving.floor_material(position, water, stone_below)
    }
}

/// A new Nether chunk as its carver sees it. There is no aquifer: a carved
/// block below the lava sea's surface fills with lava.
struct NetherCarved<'a> {
    chunk: &'a mut glowberry_terrain::Chunk,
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

    fn floor_material(&mut self, _: [i32; 3], _: Option<i32>, _: i32) -> Option<u16> {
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
    random: glowberry_terrain::random::Xoroshiro,
    peaceful: bool,
}

impl Region<'_> {
    /// The slot and chunk-local x and z of a block, if it is in the region.
    #[inline]
    fn locate(&self, x: i32, z: i32) -> Option<(usize, usize, usize)> {
        let ux = ((x >> 4) - self.centre.x + 1) as u32;
        let uz = ((z >> 4) - self.centre.z + 1) as u32;
        if ux < 3 && uz < 3 {
            Some(((uz * 3 + ux) as usize, (x & 15) as usize, (z & 15) as usize))
        } else {
            None
        }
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
            .and_then(|tag| Start::from_nbt(start.id(), tag));
        let before = saved.unwrap_or_else(|| start.clone());
        let mut placed = before.clone();
        placed.place(self, random, clip);
        if placed != before {
            // An outlying ruin can stand beyond the nine borrowed chunks.
            // Its height travels back to the start like a distant room flag.
            let progress = match placed.id() {
                "minecraft:stronghold"
                | "minecraft:fortress"
                | "minecraft:mineshaft"
                | "minecraft:mineshaft_mesa" => true,
                "minecraft:ocean_ruin_cold" | "minecraft:ocean_ruin_warm" if slot.is_none() => self
                    .chunks[4]
                    .as_mut()
                    .is_some_and(|chunk| storage::record_ruin_heights(chunk, &placed, clip)),
                _ => false,
            };
            if progress {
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

impl glowberry_structures::World for Region<'_> {
    fn random(&mut self) -> &mut glowberry_terrain::random::Xoroshiro {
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
            let id = crate::host::uuid().as_u128();
            let words: Vec<i32> = [96, 64, 32, 0].map(|shift| (id >> shift) as i32).to_vec();
            data.insert("UUID", Tag::int_array(words));
            storage::add_proto_entity(chunk, data);
            self.written[slot] = true;
        }
    }
}

impl FeatureWorld for Region<'_> {
    fn with_level_random<T>(
        &mut self,
        draw: impl FnOnce(&mut dyn glowberry_terrain::random::Rng) -> T,
    ) -> T {
        draw(&mut self.random)
    }

    fn spawn_crystal(&mut self, at: [f64; 3], yaw: f32) {
        // add_entity assigns the UUID. Include zero motion so even a saved
        // partial chunk can enter the usual live entity loader on promotion.
        let crystal = Compound::new()
            .with("id", crate::entity::crystal::NAME)
            .with("Motion", vec![Tag::Double(0.0); 3])
            .with("Pos", Tag::list(at.map(Tag::Double).to_vec()))
            .with(
                "Rotation",
                Tag::list(vec![Tag::Float(yaw), Tag::Float(0.0)]),
            )
            .with("ShowBottom", true);
        glowberry_structures::World::add_entity(self, crystal);
    }

    #[inline]
    fn block(&self, x: i32, y: i32, z: i32) -> BlockState {
        if !self.bounds.contains(y) {
            return BlockState::AIR;
        }
        self.locate(x, z)
            .and_then(|(slot, x, z)| Some(self.chunks[slot].as_ref()?.block(x, y, z)))
            .unwrap_or(BlockState::AIR)
    }

    #[inline]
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
                if let Some((id, data)) = default_data(state) {
                    let pos = LocalPos::from_block(BlockPos::new(x, y, z)).unwrap();
                    let nbt = with_metadata([x, y, z], id, data).with("keepPacked", 0i8);
                    chunk.set_block_entity(pos, BlockEntityData::from_nbt(Box::new(nbt)));
                } else if !chunk.block_entities.is_empty() {
                    let pos = LocalPos::from_block(BlockPos::new(x, y, z)).unwrap();
                    chunk.remove_block_entity(pos);
                }
            }
            // Several layers of a ruin can place the same vent. Each
            // placement marks the block above, even on an unchanged write.
            if matches!(state, block::MAGMA_BLOCK | block::SOUL_SAND) {
                let above = self.block(x, y + 1, z);
                if above.data().fluid.is_water()
                    || glowberry_features::block::falling(above.block())
                {
                    self.mark_post_processing(x, y + 1, z);
                }
            }
        }
    }

    fn set_block_entity(&mut self, [x, y, z]: [i32; 3], id: &str, data: Compound) {
        if !self.bounds.contains(y) {
            return;
        }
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

    #[inline]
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
        // missing block light as none, as in vanilla.
        if self.sky { 15 } else { 0 }
    }

    fn biome(&self, x: i32, y: i32, z: i32) -> u16 {
        // A placement above the build limit sees the top block's biome.
        self.locate(x, z)
            .and_then(|(slot, block_x, block_z)| {
                let chunk = self.chunks[slot].as_ref()?;
                Some(chunk.biome(block_x, y, block_z))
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
                section.biomes.any_state(|id| {
                    biomes.push(id);
                    false
                });
            }
        }
        biomes
    }

    fn any_ocean_floor_at_least(&self, x0: i32, x1: i32, z0: i32, z1: i32, min_y: i32) -> bool {
        if x0 >= x1 || z0 >= z1 {
            return false;
        }
        if min_y <= self.bounds.min_y {
            return true;
        }
        let cx0 = x0 >> 4;
        let cx1 = (x1 - 1) >> 4;
        let cz0 = z0 >> 4;
        let cz1 = (z1 - 1) >> 4;
        for cx in cx0..=cx1 {
            let ux = (cx - self.centre.x + 1) as u32;
            if ux >= 3 {
                continue;
            }
            let lx0 = if cx == cx0 { (x0 & 15) as usize } else { 0 };
            let lx1 = if cx == cx1 {
                ((x1 - 1) & 15) as usize + 1
            } else {
                16
            };
            for cz in cz0..=cz1 {
                let uz = (cz - self.centre.z + 1) as u32;
                if uz >= 3 {
                    continue;
                }
                let Some(chunk) = &self.chunks[(uz * 3 + ux) as usize] else {
                    continue;
                };
                let lz0 = if cz == cz0 { (z0 & 15) as usize } else { 0 };
                let lz1 = if cz == cz1 {
                    ((z1 - 1) & 15) as usize + 1
                } else {
                    16
                };
                if chunk.any_worldgen_ocean_floor_at_least(lx0, lx1, lz0, lz1, min_y) {
                    return true;
                }
            }
        }
        false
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
        let Some((slot, local_x, local_z)) = self.locate(x, z) else {
            return false;
        };
        let Some(chunk) = &mut self.chunks[slot] else {
            return false;
        };
        let (matched, changed) = chunk.replace_column(
            local_x,
            local_z,
            base_y,
            mask,
            height_independent,
            pick,
            |chunk, wy, _old, state| {
                if let Some((id, data)) = default_data(state) {
                    let pos = LocalPos::from_block(BlockPos::new(x, wy, z)).unwrap();
                    let nbt = with_metadata([x, wy, z], id, data).with("keepPacked", 0i8);
                    chunk.set_block_entity(pos, BlockEntityData::from_nbt(Box::new(nbt)));
                } else if !chunk.block_entities.is_empty() {
                    let pos = LocalPos::from_block(BlockPos::new(x, wy, z)).unwrap();
                    chunk.remove_block_entity(pos);
                }
            },
        );
        if matched || changed {
            self.written[slot] = true;
        }
        matched
    }

    fn read_column(&self, x: i32, z: i32, base_y: i32, mask: u16, out: &mut [BlockState; 16]) {
        let Some((slot, local_x, local_z)) = self.locate(x, z) else {
            let mut m = mask;
            while m != 0 {
                let k = m.trailing_zeros() as usize;
                m &= m - 1;
                out[k] = BlockState::AIR;
            }
            return;
        };
        let Some(chunk) = &self.chunks[slot] else {
            let mut m = mask;
            while m != 0 {
                let k = m.trailing_zeros() as usize;
                m &= m - 1;
                out[k] = BlockState::AIR;
            }
            return;
        };
        chunk.read_column(local_x, local_z, base_y, mask, out);
    }

    #[inline]
    fn touches_air(&self, x: i32, y: i32, z: i32) -> bool {
        let lx = (x & 15) as usize;
        let lz = (z & 15) as usize;
        if (1..=14).contains(&lx)
            && (1..=14).contains(&lz)
            && y > self.bounds.min_y
            && y < self.bounds.max_y
            && let Some((slot, _, _)) = self.locate(x, z)
            && let Some(chunk) = &self.chunks[slot]
        {
            return chunk.block(lx, y - 1, lz).data().is_air()
                || chunk.block(lx, y + 1, lz).data().is_air()
                || chunk.block(lx, y, lz - 1).data().is_air()
                || chunk.block(lx, y, lz + 1).data().is_air()
                || chunk.block(lx - 1, y, lz).data().is_air()
                || chunk.block(lx + 1, y, lz).data().is_air();
        }
        self.block(x, y - 1, z).data().is_air()
            || self.block(x, y + 1, z).data().is_air()
            || self.block(x, y, z - 1).data().is_air()
            || self.block(x, y, z + 1).data().is_air()
            || self.block(x - 1, y, z).data().is_air()
            || self.block(x + 1, y, z).data().is_air()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::wait::HANG;

    #[test]
    fn flat_trial_chambers_fit_below_zero() {
        let flat = FlatGenerator::classic();
        let sets = [Box::from("minecraft:trial_chambers")];
        let structures = Structures::flat(42, flat.biome, Some(&sets));
        let chunk = (17, 7);
        let starts = structures.starts_in(&flat, chunk);
        let [start] = starts.as_slice() else {
            panic!("expected the trial chambers at 272, 112");
        };
        assert_eq!(start.pieces.len(), 313);
        let plan = Plan::structure("minecraft:trial_chambers", chunk).unwrap();
        assert_eq!(plan.lay_out(&flat, 42).unwrap(), start.pieces);
    }

    #[test]
    fn placed_portal_sinks_to_the_surface_of_a_tall_flat_world() {
        let flat = FlatGenerator::from_json(
            r#"{"layers":[{"block":"minecraft:stone","height":84}],"biome":"minecraft:plains"}"#,
        )
        .unwrap();
        let plan = Plan::structure("minecraft:ruined_portal_nether", (1, 1)).unwrap();
        let pieces = Quick::Flat(flat).lay_out(&plan, 42).unwrap();
        assert_eq!(pieces[0].bounds.min[1], 19);
    }

    #[test]
    fn failed_spawn_returns_the_worker_slot() {
        let queue = Arc::new(JobQueue::new());
        let guard = queue.dispatch(|state| WorkerGuard::reserve(&queue, state));
        assert_eq!(queue.dispatch(|state| state.workers.live_workers), 1);

        // A failed spawn drops the closure without ever entering the worker loop.
        let unstarted = move || drop(guard);
        drop(unstarted);
        assert_eq!(queue.dispatch(|state| state.workers.live_workers), 0);
    }

    #[test]
    fn submission_during_retirement_replaces_the_last_worker() {
        let (done, results) = channel();
        let pool = Pool::start(Arc::new(End::new(42, false)), 1, done);
        let mut worker = WorkerGuard::reserve(&pool.jobs, &mut pool.jobs.pending.lock().unwrap());
        let mut scratch = Some(Scratch::default());
        let mut save_scratch = None;
        let mut relighter = None;
        assert!(
            worker
                .next(
                    &mut scratch,
                    &mut save_scratch,
                    &mut relighter,
                    Duration::ZERO
                )
                .is_none()
        );
        assert!(scratch.is_none());
        let pos = ChunkPos { x: 1, z: 2 };
        pool.submit(Job::Terrain(pos, None), 0);
        // The retiring thread has not yet dropped its guard.
        assert!(matches!(results.recv_timeout(HANG),
            Ok(Request::Generated(Done::Terrain(at, _))) if at == pos));
        drop(worker);
    }

    #[test]
    fn one_waiter_cannot_cover_a_whole_burst() {
        let (done, results) = channel();
        let pool = Pool::start(Arc::new(End::new(42, false)), 2, done);
        // Hold one worker in the state between notification and waking.
        let mut state = pool.jobs.pending.lock().unwrap();
        let waiter = WorkerGuard::reserve(&pool.jobs, &mut state);
        state.workers.idle_workers = 1;
        drop(state);

        for x in 0..2 {
            pool.submit(Job::Terrain(ChunkPos { x, z: 0 }, None), 0);
        }
        let result = results.recv_timeout(HANG);
        pool.jobs.pending.lock().unwrap().workers.idle_workers -= 1;
        drop(waiter);
        assert!(matches!(result, Ok(Request::Generated(Done::Terrain(..)))));
    }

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
