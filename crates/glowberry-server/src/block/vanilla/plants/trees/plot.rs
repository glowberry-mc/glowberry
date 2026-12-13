//! A feature sees its own writes, including the space freed by the saplings.
//! Only publish the result if it fits and every chunk it writes is loaded.
//! In particular a failed attempt must not dirty chunks or trigger observers.

use std::collections::HashMap;

use glowberry_data::{BlockId, BlockState, FluidId, block};
use glowberry_features::{
    block::Direction,
    block_entity::with_metadata,
    decoration::{FeatureWorld, Heightmap},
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

struct Plot<'a, 'w> {
    level: &'a mut BlockWorld<'w>,
    blocks: HashMap<BlockPos, BlockState>,
    order: Vec<BlockPos>,
    entities: Vec<(BlockPos, Compound)>,
    missing: bool,
}

pub(super) fn grow(
    level: &mut BlockWorld<'_>,
    feature: &Feature,
    random: &mut FeatureRandom,
    plants: &[BlockPos],
) {
    let mut plot = Plot {
        level,
        blocks: HashMap::new(),
        order: Vec::new(),
        entities: Vec::new(),
        missing: false,
    };
    for &at in plants {
        let left = plot.level.fluid_left_behind(plot.level.block(at));
        plot.set_block(at.x, at.y, at.z, left);
    }
    let BlockPos { x, y, z } = plants[0];
    if feature.place(&mut plot, random, [x, y, z], &|_, _| true) {
        plot.publish(flags::SEND);
    }
}

impl Plot<'_, '_> {
    fn publish(&mut self, flags: u32) {
        if self.missing || self.order.is_empty() {
            return;
        }
        for pos in self.order.drain(..) {
            self.level.set_block(pos, self.blocks[&pos], flags);
        }
        if !self.entities.is_empty()
            && let Some(world) = self.level.world_mut()
        {
            for (pos, data) in self.entities.drain(..) {
                world.set_block_entity(pos, BlockEntityData::from_nbt(Box::new(data)));
            }
        }
    }
}

impl FeatureWorld for Plot<'_, '_> {
    fn block(&self, x: i32, y: i32, z: i32) -> BlockState {
        let pos = BlockPos::new(x, y, z);
        self.blocks
            .get(&pos)
            .copied()
            .unwrap_or_else(|| self.level.block(pos))
    }

    fn set_block(&mut self, x: i32, y: i32, z: i32, state: BlockState) {
        if !self.bounds().contains(y) {
            return;
        }
        let pos = BlockPos::new(x, y, z);
        if self.blocks.insert(pos, state).is_none() {
            self.missing |= self.level.block(pos) == block::VOID_AIR;
            self.order.push(pos);
        }
    }

    fn set_block_entity(&mut self, pos: [i32; 3], id: &str, data: Compound) {
        self.entities.push((
            BlockPos::new(pos[0], pos[1], pos[2]),
            with_metadata(pos, id, data),
        ));
    }

    fn tree_edge(&mut self, [x, y, z]: [i32; 3], [nx, ny, nz]: [i32; 3], face: Direction) -> bool {
        // Tree placement is complete when the boundary pass begins. From
        // here on, updates read the live blocks, including earlier changes.
        self.publish(flags::SEND | flags::NO_RESHAPE);
        if !self.missing {
            let a = BlockPos::new(x, y, z);
            let b = BlockPos::new(nx, ny, nz);
            let dir = DIRECTIONS_3D[face as usize];
            self.level
                .notify_shape(a, dir, self.level.block(b), flags::SEND, RIPPLE_BUDGET - 1);
            self.level.notify_shape(
                b,
                dir.opposite(),
                self.level.block(a),
                flags::SEND,
                RIPPLE_BUDGET - 1,
            );
        }
        true
    }

    fn bounds(&self) -> Bounds {
        Bounds {
            min_y: self.level.min_y(),
            max_y: self.level.max_y(),
        }
    }

    fn light_level(&self, [x, y, z]: [i32; 3]) -> u8 {
        self.level.brightness(BlockPos::new(x, y, z))
    }

    fn height(&self, map: Heightmap, x: i32, z: i32) -> i32 {
        let slot = match map {
            Heightmap::WorldSurface | Heightmap::WorldSurfaceWg => 0,
            Heightmap::OceanFloor | Heightmap::OceanFloorWg => 1,
            Heightmap::MotionBlocking => 2,
            Heightmap::MotionBlockingNoLeaves => 3,
        };
        self.level
            .world()
            .and_then(|w| {
                w.loaded(ChunkPos {
                    x: x >> 4,
                    z: z >> 4,
                })
            })
            .map_or(self.level.min_y(), |c| {
                c.height(slot, (x & 15) as usize, (z & 15) as usize)
            })
    }

    fn biome(&self, x: i32, y: i32, z: i32) -> u16 {
        self.level.world().map_or(0, |w| w.biome([x, y, z]))
    }

    fn sea_level(&self) -> i32 {
        self.level.world().map_or(0, |w| w.sea_level())
    }

    fn seed(&self) -> i64 {
        self.level.world().map_or(0, |w| w.seed())
    }

    fn schedule_block_tick(&mut self, x: i32, y: i32, z: i32, id: BlockId) {
        self.level
            .schedule_tick_as(BlockPos::new(x, y, z), id, 1, 0);
    }

    fn schedule_fluid_tick(&mut self, x: i32, y: i32, z: i32, id: FluidId) {
        self.level.schedule_fluid(
            BlockPos::new(x, y, z),
            id,
            if id == FluidId::WATER { 5 } else { 30 },
        );
    }

    fn mark_post_processing(&mut self, _: i32, _: i32, _: i32) {}
    fn biomes_near(&self, _: (i32, i32)) -> Vec<u16> {
        Vec::new()
    }
    fn is_cold(&self, _: u16, _: [i32; 3]) -> bool {
        false
    }
}
