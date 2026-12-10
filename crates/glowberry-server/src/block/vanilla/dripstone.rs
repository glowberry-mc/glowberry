//! A drip is sampled at the top block of a stalactite and lands in a scheduled cauldron tick.

use glowberry_data::{
    BlockState, block,
    property::{THICKNESS, Thickness, VERTICAL_DIRECTION, VerticalDirection, WATERLOGGED},
    tags,
};
use glowberry_protocol::packets::block::BlockPos;

use super::{cauldron, has};
use crate::{
    block::{BlockWorld, flags},
    rng::Rng,
};

const REACH: i32 = 10;

fn down(state: BlockState) -> bool {
    state.get(VERTICAL_DIRECTION) == Some(VerticalDirection::Down)
}

fn tip(state: BlockState) -> bool {
    has(tags::block::SPELEOTHEMS, state)
        && state.block() != block::ICICLE.block()
        && down(state)
        && state.get(THICKNESS) == Some(Thickness::Tip)
}

fn find_tip(level: &BlockWorld<'_>, pos: BlockPos, block: BlockState) -> Option<BlockPos> {
    for distance in 0..=REACH {
        let at = offset(pos, -distance);
        let state = level.block(at);
        if tip(state) {
            return Some(at);
        }
        if state.block() != block.block() || !down(state) {
            break;
        }
    }
    None
}

fn offset(pos: BlockPos, dy: i32) -> BlockPos {
    BlockPos::new(pos.x, pos.y + dy, pos.z)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Water,
    Lava,
    Mud,
}

/// The fluid or mud directly above the block supporting the stalactite.
fn source(level: &BlockWorld<'_>, pos: BlockPos) -> Option<Source> {
    let state = level.block(pos);
    if state == block::MUD && !level.blocks().water_evaporates() {
        return Some(Source::Mud);
    }
    let fluid = state.data().fluid;
    if !fluid.is_source() {
        return None;
    }
    if fluid.is_water() {
        Some(Source::Water)
    } else if fluid.is_lava() {
        Some(Source::Lava)
    } else {
        None
    }
}

fn clear_path(state: BlockState) -> bool {
    let data = state.data();
    data.fluid.is_empty()
        && !data.collision.boxes().iter().any(|bounds| {
            [0, 2]
                .into_iter()
                .all(|axis| bounds.min[axis] < 0.625 && bounds.max[axis] > 0.375)
                && bounds.min[1] < 1.0
                && bounds.max[1] > 0.0
        })
}

pub(super) fn sample_drip(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    rng: &mut Rng,
) {
    let chance = rng.next_f32();
    if chance >= 0.17578125 || !down(state) {
        return;
    }
    let support = offset(pos, 1);
    if level.block(support).block() == state.block() {
        return;
    }
    let source_pos = offset(support, 1);
    let Some(source) = source(level, source_pos) else {
        return;
    };
    let lava = source == Source::Lava;
    if lava && chance >= 0.05859375 {
        return;
    }
    let Some(tip_pos) = find_tip(level, pos, state) else {
        return;
    };
    if source == Source::Mud {
        level.set_block(source_pos, block::CLAY, flags::DEFAULT);
        level.level_event(None, 1504, tip_pos, 0);
        return;
    }
    for distance in 1..=REACH {
        let at = offset(tip_pos, -distance);
        let state = level.block(at);
        if cauldron::accepts_drip(state, lava) {
            level.level_event(None, 1504, tip_pos, 0);
            level.schedule_tick(at, 50 + distance as u32);
            break;
        }
        if !clear_path(state) {
            break;
        }
    }
}

pub fn drip_above(level: &BlockWorld<'_>, cauldron: BlockPos) -> Option<bool> {
    for distance in 1..=REACH {
        let at = offset(cauldron, distance);
        let state = level.block(at);
        if tip(state) && state.get(WATERLOGGED) == Some(false) {
            for height in 1..=REACH {
                let above = offset(at, height);
                let next = level.block(above);
                if next.block() != state.block() {
                    return source(level, offset(above, 1)).map(|kind| kind == Source::Lava);
                }
                if !down(next) {
                    break;
                }
            }
            return None;
        }
        if !clear_path(state) {
            return None;
        }
    }
    None
}
