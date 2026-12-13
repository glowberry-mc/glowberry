//! A dripleaf keeps its whole tilt cycle in the leaf and a pending block tick.

use glowberry_data::{
    BlockState, block,
    property::{Direction, DripleafTilt, FACING, TILT, WATERLOGGED},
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

pub(super) fn stand(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState, height: f64) {
    if height > 0.6875 && state.get(TILT) == Some(DripleafTilt::None) && !level.is_powered(pos) {
        tilt(level, pos, state, DripleafTilt::Unstable);
    }
}

pub(super) fn power(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
    if state.get(TILT) != Some(DripleafTilt::None) && level.is_powered(pos) {
        tilt(level, pos, state, DripleafTilt::None);
    }
}

pub(super) fn hit(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
    tilt(level, pos, state, DripleafTilt::Full);
}

pub(super) fn tick(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
    use DripleafTilt::*;
    let next = match state.get(TILT).unwrap() {
        None => return,
        _ if level.is_powered(pos) => None,
        Unstable => Partial,
        Partial => Full,
        Full => None,
    };
    tilt(level, pos, state, next);
}

fn tilt(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState, next: DripleafTilt) {
    level.set_block(pos, set(state, TILT, next), flags::SEND);
    if next != DripleafTilt::Unstable {
        let sound = if next == DripleafTilt::None {
            "minecraft:block.big_dripleaf.tilt_up"
        } else {
            "minecraft:block.big_dripleaf.tilt_down"
        };
        let pitch = level
            .world_mut()
            .map_or(1.0, |w| 0.8 + w.rng.next_f32() * 0.4);
        level.play_sound(None, pos, sound, 1.0, pitch);
    }
    match next {
        DripleafTilt::None => {}
        DripleafTilt::Unstable | DripleafTilt::Partial => level.schedule_tick(pos, 10),
        DripleafTilt::Full => level.schedule_tick(pos, 100),
    }
}
