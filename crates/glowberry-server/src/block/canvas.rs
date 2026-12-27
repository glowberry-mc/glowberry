//! The world as features and structures see it when a command places one.
//!
//! Growth buffers what it changes in a `Plot`, since it may have to give up.
//! A command's feature keeps whatever it managed, as in vanilla, so blocks go
//! straight in here and nothing is held but the entities.

use glowberry_anvil::Difficulty;
use glowberry_data::{BlockId, BlockState, FluidId};
use glowberry_features::{
    block::Direction,
    block_entity::with_metadata,
    decoration::{FeatureWorld, Heightmap, Stir, TreeFootprint},
    value::Bounds,
};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::packets::block::{BlockPos, DIRECTIONS_3D};
use glowberry_structures::World as StructureWorld;
use glowberry_terrain::random::Xoroshiro;

use super::{BlockWorld, DirectionExt, NeighbourChange, flags, level::RIPPLE_BUDGET};
use crate::{
    block_entity::BlockEntityData,
    world::{Dimension, World, chunk::ChunkPos},
};

/// Tells the blocks on either side of a finished tree's outline about each
/// other.
pub(super) fn settle_tree(level: &mut BlockWorld<'_>, shape: &TreeFootprint) {
    shape.visit_edges(|[x, y, z], [nx, ny, nz], face| {
        let a = BlockPos::new(x, y, z);
        let b = BlockPos::new(nx, ny, nz);
        let dir = DIRECTIONS_3D[face as usize];
        level.notify_shape(a, dir, level.block(b), flags::SEND, RIPPLE_BUDGET - 1);
        level.notify_shape(
            b,
            dir.opposite(),
            level.block(a),
            flags::SEND,
            RIPPLE_BUDGET - 1,
        );
    });
}

/// One above the highest block of a column that counts for `map`, or `None`
/// if its chunk isn't loaded.
pub(super) fn height(world: &World, map: Heightmap, x: i32, z: i32) -> Option<i32> {
    let slot = match map {
        Heightmap::WorldSurface | Heightmap::WorldSurfaceWg => 0,
        Heightmap::OceanFloor | Heightmap::OceanFloorWg => 1,
        Heightmap::MotionBlocking => 2,
        Heightmap::MotionBlockingNoLeaves => 3,
    };
    let chunk = world.loaded(ChunkPos {
        x: x >> 4,
        z: z >> 4,
    })?;
    Some(chunk.height(slot, (x & 15) as usize, (z & 15) as usize))
}

pub(crate) struct Canvas<'a, 'w> {
    level: &'a mut BlockWorld<'w>,
    flags: u32,
    budget: u32,
    breaks: bool,
    random: Xoroshiro,
    /// Entities to add once the blocks are in.
    pub entities: Vec<Compound>,
}

impl<'a, 'w> Canvas<'a, 'w> {
    /// A `strict` one leaves every neighbour as it is.
    pub fn new(level: &'a mut BlockWorld<'w>, strict: bool, random: Xoroshiro) -> Self {
        Self {
            level,
            flags: if strict { flags::STRICT } else { flags::SEND },
            budget: RIPPLE_BUDGET,
            breaks: false,
            random,
            entities: Vec::new(),
        }
    }

    fn world(&self) -> &World {
        self.level.world().expect("a command edits the live world")
    }

    fn pos(x: i32, y: i32, z: i32) -> BlockPos {
        BlockPos::new(x, y, z)
    }
}

impl FeatureWorld for Canvas<'_, '_> {
    fn with_level_random<T>(
        &mut self,
        draw: impl FnOnce(&mut dyn glowberry_terrain::random::Rng) -> T,
    ) -> T {
        draw(&mut self.random)
    }

    fn stir(&mut self, stir: Stir) {
        self.breaks = stir == Stir::Breaks;
        (self.flags, self.budget) = match stir {
            Stir::Nothing => (flags::STRICT, 0),
            Stir::Pieces => (flags::SEND | flags::NO_RESHAPE, 0),
            Stir::Shapes | Stir::Breaks => (flags::SEND, RIPPLE_BUDGET),
            Stir::Neighbours => (flags::DEFAULT, RIPPLE_BUDGET),
            Stir::Tree => (flags::DEFAULT, 0),
        };
    }

    fn block(&self, x: i32, y: i32, z: i32) -> BlockState {
        self.level.block(Self::pos(x, y, z))
    }

    fn set_block(&mut self, x: i32, y: i32, z: i32, state: BlockState) {
        let pos = Self::pos(x, y, z);
        if self.breaks && self.level.block(pos) != state {
            self.level.break_unsupported(pos);
        }
        self.level.write(pos, state, self.flags, self.budget);
    }

    fn set_block_entity(&mut self, pos: [i32; 3], id: &str, data: Compound) {
        let at = Self::pos(pos[0], pos[1], pos[2]);
        let data = BlockEntityData::from_nbt(Box::new(with_metadata(pos, id, data)));
        if let Some(world) = self.level.world_mut()
            && world.loaded(ChunkPos::of_block(at)).is_some()
        {
            // Clients get it along with the block, if that changed.
            world.set_block_entity(at, data);
        }
    }

    fn spawn_crystal(&mut self, at: [f64; 3], yaw: f32) {
        let rotation = vec![Tag::Float(yaw), Tag::Float(0.0)];
        self.entities.push(
            Compound::new()
                .with("id", crate::entity::crystal::NAME)
                .with("Pos", Tag::list(at.map(Tag::Double).to_vec()))
                .with("Rotation", Tag::list(rotation))
                .with("ShowBottom", true),
        );
    }

    fn schedule_block_tick(&mut self, x: i32, y: i32, z: i32, id: BlockId) {
        self.level.schedule_tick_as(Self::pos(x, y, z), id, 1, 0);
    }

    fn schedule_fluid_tick(&mut self, x: i32, y: i32, z: i32, id: FluidId) {
        let delay = self.world().dimension().fluid_delay(id);
        self.level.schedule_fluid(Self::pos(x, y, z), id, delay);
    }

    /// Everything already settles as it goes in.
    fn mark_post_processing(&mut self, _: i32, _: i32, _: i32) {}

    fn height(&self, map: Heightmap, x: i32, z: i32) -> i32 {
        height(self.world(), map, x, z).unwrap_or_else(|| self.level.min_y())
    }

    fn light_level(&self, [x, y, z]: [i32; 3]) -> u8 {
        self.level.brightness(Self::pos(x, y, z))
    }

    fn biome(&self, x: i32, y: i32, z: i32) -> u16 {
        self.world().biome([x, y, z])
    }

    fn is_cold(&self, biome: u16, pos: [i32; 3]) -> bool {
        self.world().is_cold(biome, pos)
    }

    fn sea_level(&self) -> i32 {
        self.world().sea_level()
    }

    /// Only decoration asks, to choose what to place.
    fn biomes_near(&self, _: (i32, i32)) -> Vec<u16> {
        Vec::new()
    }

    fn seed(&self) -> i64 {
        self.world().seed()
    }

    fn bounds(&self) -> Bounds {
        Bounds {
            min_y: self.level.min_y(),
            max_y: self.level.max_y(),
        }
    }

    fn generation(&self) -> Bounds {
        match self.world().dimension() {
            Dimension::Overworld => self.bounds(),
            // Neither fills its top half with ground.
            Dimension::Nether | Dimension::End => Bounds {
                min_y: 0,
                max_y: 127,
            },
        }
    }

    fn tree_edges(&mut self, shape: TreeFootprint) {
        settle_tree(self.level, &shape);
    }
}

impl StructureWorld for Canvas<'_, '_> {
    fn add_entity(&mut self, data: Compound) {
        self.entities.push(data);
    }

    fn random(&mut self) -> &mut Xoroshiro {
        &mut self.random
    }

    fn peaceful(&self) -> bool {
        self.world().difficulty() == Difficulty::Peaceful
    }

    fn set_aside(&mut self, [x, y, z]: [i32; 3]) {
        self.level.set_aside(Self::pos(x, y, z));
    }

    fn reshape(
        &mut self,
        [x, y, z]: [i32; 3],
        state: BlockState,
        side: Direction,
        neighbour: BlockState,
    ) -> BlockState {
        self.level.reshaped(NeighbourChange {
            pos: Self::pos(x, y, z),
            state,
            direction: DIRECTIONS_3D[side as usize],
            neighbour,
        })
    }
}
