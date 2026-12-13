//! Growth and fertilisation of crops rooted in farmland.

use glowberry_data::{
    BlockState, block,
    property::{AGE, DOUBLE_BLOCK_HALF, Direction, FACING, MOISTURE, TallHalf},
};
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};

use super::{BlockWorld, flags, has, relative, set, upper};
use crate::{
    block::{HORIZONTAL, UseResult},
    rng::Rng,
};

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

pub(crate) fn bee_growth(level: &mut BlockWorld<'_>, pos: BlockPos) -> bool {
    let state = level.block(pos);
    if state.block() == block::PITCHER_CROP.block()
        || !glowberry_data::tags::block::BEE_GROWABLES.contains(state.block().0)
    {
        return false;
    }
    let berries = glowberry_data::property::BERRIES;
    if let Some(full) = state.get(berries) {
        return !full && level.set_block(pos, set(state, berries, true), flags::SEND);
    }
    if !can_grow(level, pos, state) {
        return false;
    }
    advance(level, pos, state, 1);
    true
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

pub(super) fn stem_tick(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    stem: BlockState,
    rng: &mut Rng,
) {
    if level.brightness(pos) < 9 || rng.below(growth_interval(level, pos, stem)) != 0 {
        return;
    }
    if stem.get(AGE) == Some(7) {
        fruit(level, pos, stem, rng.below(4));
    } else {
        super::grow_one(level, pos, stem);
    }
}

// A failed direction costs the whole attempt, even if another side is clear.
fn fruit(level: &mut BlockWorld<'_>, pos: BlockPos, stem: BlockState, side: u32) {
    let facing = HORIZONTAL[side as usize];
    let at = relative(pos, facing);
    if !level.block(at).data().is_air() {
        return;
    }
    let soil = super::below(level, at);
    let (produce, attached, valid) = if stem.block() == block::MELON_STEM.block() {
        (
            block::MELON,
            block::ATTACHED_MELON_STEM,
            tag!(SUPPORTS_MELON_STEM_FRUIT, soil),
        )
    } else {
        (
            block::PUMPKIN,
            block::ATTACHED_PUMPKIN_STEM,
            tag!(SUPPORTS_PUMPKIN_STEM_FRUIT, soil),
        )
    };
    if valid && level.set_block(at, produce, flags::DEFAULT) && level.block(pos) == stem {
        level.set_block(pos, set(attached, FACING, facing), flags::DEFAULT);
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
    // Reaching maturity with bone meal gives the stem a random tick immediately.
    if (plant.block() == block::MELON_STEM.block() || plant.block() == block::PUMPKIN_STEM.block())
        && level.block(pos).get(AGE) == Some(7)
        && level.brightness(pos) >= 9
    {
        let stem = level.block(pos);
        let interval = growth_interval(level, pos, stem);
        let rng = &mut level.world_mut()?.rng;
        if rng.below(interval) == 0 {
            let side = rng.below(4);
            fruit(level, pos, stem, side);
        }
    }
    Some(super::meal_used(level, clicked))
}
