//! Growth and fertilisation of crops rooted in farmland.

use glowberry_data::{
    BlockState, block,
    property::{AGE, DOUBLE_BLOCK_HALF, Direction, MOISTURE, TallHalf},
};
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};

use super::{BlockWorld, flags, has, relative, set, upper};
use crate::{block::UseResult, rng::Rng};

/// Count the field in quarter points so a neighbour is worth exactly
/// a quarter of the soil directly below the plant.
fn growth_interval(level: &BlockWorld<'_>, pos: BlockPos, crop: BlockState) -> u32 {
    let mut points = 4;
    let mut row = false;
    let mut column = false;
    let mut diagonal = false;
    for x in -1..=1 {
        for z in -1..=1 {
            let at = BlockPos::new(pos.x + x, pos.y, pos.z + z);
            let soil = super::below(level, at);
            if tag!(GROWS_CROPS, soil) {
                let value = if soil.get(MOISTURE).unwrap_or(0) > 0 {
                    3
                } else {
                    1
                };
                points += if at == pos { 4 * value } else { value };
            }
            if at != pos && level.block(at).block() == crop.block() {
                match (x, z) {
                    (0, _) => column = true,
                    (_, 0) => row = true,
                    _ => diagonal = true,
                }
            }
        }
    }
    // A straight row keeps its full rate. Crossing rows or a matching
    // diagonal halve the field's contribution, including its base point.
    let crowded = diagonal || (row && column);
    let numerator = if crowded { 200 } else { 100 };
    1 + numerator / points
}

fn can_grow(level: &BlockWorld<'_>, pos: BlockPos, state: BlockState) -> bool {
    if state.block() == block::TORCHFLOWER_CROP.block() {
        return true;
    }
    let age = state.get(AGE).unwrap();
    if age >= state.block().max_value(AGE).unwrap() {
        return false;
    }
    if state.block() == block::PITCHER_CROP.block() {
        if upper(state) || level.brightness(pos) < 8 {
            return false;
        }
        let above = relative(pos, Direction::Up);
        let top = level.block(above);
        return age < 2
            || (above.y <= level.max_y() && (top.data().is_air() || top.block() == state.block()));
    }
    true
}

fn advance(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState, gain: u8) {
    if gain == 0 {
        return;
    }
    let age = state.get(AGE).unwrap().saturating_add(gain);
    let next = if state.block() == block::TORCHFLOWER_CROP.block() && age == 2 {
        block::TORCHFLOWER
    } else {
        set(state, AGE, age.min(state.block().max_value(AGE).unwrap()))
    };
    level.set_block(pos, next, flags::SEND);
    if state.block() == block::PITCHER_CROP.block() && age >= 3 {
        let top = set(next, DOUBLE_BLOCK_HALF, TallHalf::Upper);
        level.set_block(relative(pos, Direction::Up), top, flags::SEND);
    }
}

pub(super) fn tick(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState, rng: &mut Rng) {
    if !can_grow(level, pos, state)
        || (state.block() != block::PITCHER_CROP.block() && level.brightness(pos) < 9)
    {
        return;
    }
    if (state.block() == block::BEETROOTS.block()
        || state.block() == block::TORCHFLOWER_CROP.block())
        && rng.below(3) == 0
    {
        return;
    }
    if rng.below(growth_interval(level, pos, state)) == 0 {
        advance(level, pos, state, 1);
    }
}

pub(super) fn fertilise(
    level: &mut BlockWorld<'_>,
    clicked: BlockPos,
    state: BlockState,
    item: &ItemStack,
) -> Option<UseResult> {
    if item.item().name() != "minecraft:bone_meal" {
        return None;
    }
    let pos = if upper(state) {
        relative(clicked, Direction::Down)
    } else {
        clicked
    };
    let plant = level.block(pos);
    if plant.block() != state.block() || !can_grow(level, pos, plant) {
        return None;
    }
    let gain = if plant.block() == block::PITCHER_CROP.block()
        || plant.block() == block::TORCHFLOWER_CROP.block()
    {
        1
    } else {
        let roll = level.world_mut()?.rng.below(4) as u8;
        if plant.block() == block::BEETROOTS.block() {
            u8::from(roll != 0)
        } else {
            2 + roll
        }
    };
    advance(level, pos, plant, gain);
    level.level_event(None, 1505, clicked, 0);
    Some(UseResult::Consumed)
}
