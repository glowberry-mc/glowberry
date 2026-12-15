//! A dripleaf keeps its whole tilt cycle in the leaf and a pending block tick.

use glowberry_data::{
    BlockState, block,
    property::{Direction, FACING, WATERLOGGED},
};
use glowberry_features::random::FeatureRandom;
use glowberry_protocol::packets::block::BlockPos;

use super::{BlockWorld, flags, relative, set, upper};

pub(super) fn grow(
    level: &mut BlockWorld<'_>,
    mut pos: BlockPos,
    plant: BlockState,
    random: &mut FeatureRandom,
) -> bool {
    let facing = plant.get(FACING).unwrap();
    let small = plant.block() == block::SMALL_DRIPLEAF.block();
    if small && upper(plant) {
        pos.y -= 1;
    }
    while pos.y < level.max_y() && level.block(pos).block() == block::BIG_DRIPLEAF_STEM.block() {
        pos.y += 1;
    }
    if !small && level.block(pos).block() != block::BIG_DRIPLEAF.block() {
        return false;
    }
    let height = if small { random.between(2, 5) } else { 2 };
    let mut top = pos;
    while top.y < level.max_y() && top.y - pos.y + 1 < height {
        let next = level.block(relative(top, Direction::Up));
        if !(next.data().is_air()
            || next.block() == block::WATER.block()
            || next.block() == block::SMALL_DRIPLEAF.block())
        {
            break;
        }
        top.y += 1;
    }
    if top == pos {
        return false;
    }
    // Free the small plant without breaking its other half or losing its water.
    if small {
        for at in [pos, relative(pos, Direction::Up)] {
            let left = level.fluid_left_behind(level.block(at));
            level.set_block(at, left, flags::SEND | flags::NO_RESHAPE);
        }
    }
    while pos.y <= top.y {
        let base = if pos == top {
            block::BIG_DRIPLEAF
        } else {
            block::BIG_DRIPLEAF_STEM
        };
        let next = set(
            set(base, FACING, facing),
            WATERLOGGED,
            level.is_water_source(pos),
        );
        level.set_block(pos, next, flags::DEFAULT);
        pos.y += 1;
    }
    true
}
