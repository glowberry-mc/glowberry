//! A feature sees its own writes, including the space freed by the saplings.
//! Only publish the result if it fits and every chunk it needs is loaded.
//! In particular a failed attempt must not dirty chunks or trigger observers.

use std::{cell::Cell, collections::HashMap};

use glowberry_data::{BlockId, BlockState, FluidId, block};
use glowberry_features::{
    block_entity::with_metadata,
    decoration::{FeatureWorld, Heightmap, TreeFootprint},
    feature::Feature,
    random::FeatureRandom,
    value::Bounds,
};
use glowberry_nbt::Compound;
use glowberry_protocol::packets::block::{BlockPos, DIRECTIONS_3D};

use crate::{
    block::{BlockWorld, DirectionExt, flags, level::RIPPLE_BUDGET},
    block_entity::BlockEntityData,
    world::chunk::ChunkPos,
};

enum Tick {
    Block(BlockPos, BlockId),
    Fluid(BlockPos, FluidId),
}

pub(super) struct Plot<'a, 'w> {
    level: &'a mut BlockWorld<'w>,
    blocks: HashMap<BlockPos, BlockState>,
    order: Vec<BlockPos>,
    entities: Vec<(BlockPos, Compound)>,
    ticks: Vec<Tick>,
    tree: Option<TreeFootprint>,
    missing: Cell<bool>,
}

impl<'a, 'w> Plot<'a, 'w> {
    pub(super) fn new(level: &'a mut BlockWorld<'w>) -> Self {
        Self {
            level,
            blocks: HashMap::new(),
            order: Vec::new(),
            entities: Vec::new(),
            ticks: Vec::new(),
            tree: None,
            missing: Cell::new(false),
        }
    }

    pub(super) fn grow(
        mut self,
        feature: &Feature,
        random: &mut FeatureRandom,
        plants: &[BlockPos],
    ) {
        for &at in plants {
            let left = self.level.fluid_left_behind(self.level.block(at));
            self.set_block(at.x, at.y, at.z, left);
        }
        let BlockPos { x, y, z } = plants[0];
        if feature.place(&mut self, random, [x, y, z], &|_, _| true) {
            self.publish(plants);
        }
    }

    fn require_chunk(&self, pos: BlockPos) {
        let loaded = match self.level.world() {
            Some(world) => world.loaded(ChunkPos::of_block(pos)).is_some(),
            None => self.level.block(pos) != block::VOID_AIR,
        };
        if !loaded {
            self.missing.set(true);
        }
    }

    pub(super) fn read(&self, pos: BlockPos) -> BlockState {
        let state = self.level.block(pos);
        // Most reads need no second lookup. Void air can itself be a placed block.
        if state == block::VOID_AIR && self.bounds().contains(pos.y) {
            self.require_chunk(pos);
        }
        state
    }

    pub(super) fn publish(self, cleared: &[BlockPos]) {
        if self.missing.get() {
            return;
        }
        // Tree writes notify redstone straight away. Even a suppressed
        // reshape would schedule ticks inside the canopy, so give only
        // the boundary pass a shape budget.
        let budget = if self.tree.is_some() {
            0
        } else {
            RIPPLE_BUDGET
        };
        for pos in self.order {
            let state = self.blocks[&pos];
            // A mangrove can leave the propagule's cell empty. Clearing the
            // seedling sends the state but only actual tree blocks notify.
            let flags = if cleared.contains(&pos)
                && state == self.level.fluid_left_behind(self.level.block(pos))
            {
                flags::SEND
            } else {
                flags::DEFAULT
            };
            self.level.write(pos, state, flags, budget);
        }
        if !self.entities.is_empty()
            && let Some(world) = self.level.world_mut()
        {
            for (pos, data) in self.entities {
                world.set_block_entity(pos, BlockEntityData::from_nbt(Box::new(data)));
            }
        }
        for tick in self.ticks {
            match tick {
                Tick::Block(pos, id) => self.level.schedule_tick_as(pos, id, 1, 0),
                Tick::Fluid(pos, id) => {
                    let delay = if id == FluidId::WATER {
                        5
                    } else {
                        self.level
                            .world()
                            .map_or(
                                crate::world::Dimension::Overworld,
                                crate::world::World::dimension,
                            )
                            .lava_delay()
                    };
                    self.level.schedule_fluid(pos, id, delay);
                }
            }
        }
        if let Some(shape) = self.tree {
            shape.visit_edges(|[x, y, z], [nx, ny, nz], face| {
                let a = BlockPos::new(x, y, z);
                let b = BlockPos::new(nx, ny, nz);
                let dir = DIRECTIONS_3D[face as usize];
                self.level.notify_shape(
                    a,
                    dir,
                    self.level.block(b),
                    flags::SEND,
                    RIPPLE_BUDGET - 1,
                );
                self.level.notify_shape(
                    b,
                    dir.opposite(),
                    self.level.block(a),
                    flags::SEND,
                    RIPPLE_BUDGET - 1,
                );
            });
        }
    }
}

impl FeatureWorld for Plot<'_, '_> {
    fn block(&self, x: i32, y: i32, z: i32) -> BlockState {
        let pos = BlockPos::new(x, y, z);
        self.blocks
            .get(&pos)
            .copied()
            .unwrap_or_else(|| self.read(pos))
    }

    fn set_block(&mut self, x: i32, y: i32, z: i32, state: BlockState) {
        if !self.bounds().contains(y) {
            return;
        }
        let pos = BlockPos::new(x, y, z);
        if self.blocks.insert(pos, state).is_none() {
            self.require_chunk(pos);
            self.order.push(pos);
        }
    }

    fn set_block_entity(&mut self, pos: [i32; 3], id: &str, data: Compound) {
        let at = BlockPos::new(pos[0], pos[1], pos[2]);
        self.require_chunk(at);
        self.entities.push((at, with_metadata(pos, id, data)));
    }

    fn tree_edges(&mut self, shape: TreeFootprint) {
        // The outside neighbour might be the first read across a chunk boundary.
        shape.visit_edges(|[x, _, z], [nx, ny, nz], _| {
            if x >> 4 != nx >> 4 || z >> 4 != nz >> 4 {
                self.require_chunk(BlockPos::new(nx, ny, nz));
            }
        });
        self.tree = Some(shape);
    }

    fn bounds(&self) -> Bounds {
        Bounds {
            min_y: self.level.min_y(),
            max_y: self.level.max_y(),
        }
    }

    fn light_level(&self, [x, y, z]: [i32; 3]) -> u8 {
        let pos = BlockPos::new(x, y, z);
        self.require_chunk(pos);
        self.level.brightness(pos)
    }

    fn height(&self, map: Heightmap, x: i32, z: i32) -> i32 {
        let slot = match map {
            Heightmap::WorldSurface | Heightmap::WorldSurfaceWg => 0,
            Heightmap::OceanFloor | Heightmap::OceanFloorWg => 1,
            Heightmap::MotionBlocking => 2,
            Heightmap::MotionBlockingNoLeaves => 3,
        };
        let Some(world) = self.level.world() else {
            return self.level.min_y();
        };
        let Some(chunk) = world.loaded(ChunkPos {
            x: x >> 4,
            z: z >> 4,
        }) else {
            self.missing.set(true);
            return self.level.min_y();
        };
        chunk.height(slot, (x & 15) as usize, (z & 15) as usize)
    }

    fn biome(&self, x: i32, y: i32, z: i32) -> u16 {
        self.require_chunk(BlockPos::new(x, y, z));
        self.level.blocks().biome([x, y, z])
    }

    fn sea_level(&self) -> i32 {
        self.level.world().map_or(0, |w| w.sea_level())
    }

    fn seed(&self) -> i64 {
        self.level.world().map_or(0, |w| w.seed())
    }

    fn schedule_block_tick(&mut self, x: i32, y: i32, z: i32, id: BlockId) {
        let pos = BlockPos::new(x, y, z);
        self.require_chunk(pos);
        self.ticks.push(Tick::Block(pos, id));
    }

    fn schedule_fluid_tick(&mut self, x: i32, y: i32, z: i32, id: FluidId) {
        let pos = BlockPos::new(x, y, z);
        self.require_chunk(pos);
        self.ticks.push(Tick::Fluid(pos, id));
    }

    fn mark_post_processing(&mut self, _: i32, _: i32, _: i32) {}
    fn biomes_near(&self, _: (i32, i32)) -> Vec<u16> {
        Vec::new()
    }
    fn is_cold(&self, _: u16, _: [i32; 3]) -> bool {
        false
    }
}
