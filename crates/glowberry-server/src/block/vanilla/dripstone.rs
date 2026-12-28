//! A stalactite gets independent rolls for dripping and growing at its top block.

use glowberry_data::{
    BlockState, block,
    property::{
        Direction, THICKNESS, Thickness, VERTICAL_DIRECTION, VerticalDirection, WATERLOGGED,
    },
    tags,
};
use glowberry_features::random::FeatureRandom;
use glowberry_protocol::packets::block::BlockPos;

use super::{cauldron, has, set};
use crate::block::{BlockWorld, Support, flags};

const REACH: i32 = 10;
// A growth roll per tick at the root. At the default tick speed this
// gives one attempt per five in-game days on average.
const GROWTH_CHANCE: f32 = 4096.0 / (3.0 * 5.0 * 24_000.0);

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

fn clear_path(pos: BlockPos, state: BlockState) -> bool {
    state.data().fluid.is_empty() && !super::blocks_centre(pos, state)
}

fn sample_drip(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState, chance: f32) {
    if chance >= 0.17578125 {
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
        if !clear_path(at, state) {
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
        if !clear_path(at, state) {
            return None;
        }
    }
    None
}

pub(super) fn tick(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState, seed: i64) {
    if !down(state) {
        return;
    }
    let mut random = FeatureRandom::new(seed);
    sample_drip(level, pos, state, random.next_f32());
    if random.next_f32() >= GROWTH_CHANCE
        || level.block(offset(pos, 1)) != block::DRIPSTONE_BLOCK
        || !level.is_water_source(offset(pos, 2))
    {
        return;
    }
    let Some(end) = find_tip(level, pos, state) else {
        return;
    };
    if pos.y - end.y >= 7 || level.is_water(end) {
        return;
    }
    let next = offset(end, -1);
    let gap = level.block(next);
    if gap == block::POINTED_DRIPSTONE {
        // A single shape update joins the other half of the seam.
        level.set_block(
            next,
            set(gap, THICKNESS, Thickness::TipMerge),
            flags::DEFAULT,
        );
    } else if gap.data().is_air() {
        if random.next_bool() {
            level.set_block(
                next,
                set(
                    block::POINTED_DRIPSTONE,
                    VERTICAL_DIRECTION,
                    VerticalDirection::Down,
                ),
                flags::DEFAULT,
            );
        } else {
            grow_floor(level, end);
        }
    }
}

fn grow_floor(level: &mut BlockWorld<'_>, end: BlockPos) {
    for depth in 1..=REACH {
        let at = offset(end, -depth);
        let here = level.block(at);
        if !here.data().fluid.is_empty() {
            return;
        }
        let floor = level.block(offset(at, -1));
        if here.data().is_air()
            && floor.data().fluid.is_empty()
            && (floor == block::POINTED_DRIPSTONE
                || level
                    .rules
                    .face_supports(floor, Direction::Up, Support::Full))
        {
            level.set_block(at, block::POINTED_DRIPSTONE, flags::DEFAULT);
            return;
        }
        if !clear_path(at, here) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_offsets_for_smoke_and_drips() {
        for (x, z, passes) in [(0, 0, true), (7, 9, false), (-8, 3, false), (15, -2, false)] {
            let stalk = BlockPos::new(x, 100, z);
            assert_eq!(clear_path(stalk, block::BAMBOO), passes);
            let smoke = crate::block::hive::smoke_from(offset(stalk, 1), |pos| match pos.y {
                100 => block::BAMBOO,
                98 => block::CAMPFIRE,
                _ => block::AIR,
            });
            assert_eq!(smoke, passes);
        }
    }
}
