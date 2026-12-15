//! Families made of two blocks that live and die together: doors, tall
//! plants and beds.

use glowberry_data::{
    BlockState, block,
    property::{DOUBLE_BLOCK_HALF, Direction, FACING, OCCUPIED, PART, Part, TallHalf, WATERLOGGED},
};

use super::{Behaviour, VEGETATION, set, unless};
use crate::block::{DirectionExt, level::flags, relative};

pub(super) use super::redstone::doors::room_above;
use super::redstone::doors::{break_lower_without_drops, half, remove_companion};
pub static DOOR: Behaviour = Behaviour::DOOR;

/// Tall grass, large ferns and the tall flowers.
pub static DOUBLE_PLANT: Behaviour = Behaviour {
    use_item: super::plants::feed_plant,
    placement: |context, block| room_above(context).then(|| block.default_state()),
    supported: |level, pos, state| match half(state) {
        TallHalf::Lower => (VEGETATION.supported)(level, pos, state),
        TallHalf::Upper => {
            let below = level.block(relative(pos, Direction::Down));
            below.block() == state.block() && half(below) == TallHalf::Lower
        }
    },
    reshape: |level, update| {
        let state = update.state;
        let lower = half(state) == TallHalf::Lower;
        let towards_other_half = update.direction
            == if lower {
                Direction::Up
            } else {
                Direction::Down
            };
        let other_half_there =
            update.neighbour.block() == state.block() && half(update.neighbour) != half(state);
        if towards_other_half && !other_half_there {
            return block::AIR;
        }
        // Like any plant, gone as soon as it can't stay.
        unless((DOUBLE_PLANT.supported)(level, update.pos, state), state)
    },
    after_place: |level, pos, state| {
        let above = relative(pos, Direction::Up);
        let upper = set(
            state.block().default_state(),
            DOUBLE_BLOCK_HALF,
            TallHalf::Upper,
        );
        // Any water counts here, flowing or not.
        let upper = set(upper, WATERLOGGED, level.is_water(above));
        level.set_block(above, upper, flags::DEFAULT);
    },
    before_break: |level, pos, state, actor| {
        break_lower_without_drops(level, pos, state, actor, actor.creative);
    },
    ..Behaviour::DEFAULT
};

/// From one half of a bed towards the other.
fn other_half(state: BlockState) -> Direction {
    let facing = state.get(FACING).unwrap_or(Direction::North);
    if state.get(PART) == Some(Part::Foot) {
        facing
    } else {
        facing.opposite()
    }
}

/// Beds: the foot where the player clicks, the head beyond it.
/// World borders are not modelled, so the head always fits inside one.
pub static BED: Behaviour = Behaviour {
    placement: |context, block| {
        let facing = context.look_horizontal();
        let head = context.block(relative(context.pos(), facing));
        (context.level.rules.behaviour(head).replaceable)(context, head)
            .then(|| set(block.default_state(), FACING, facing))
    },
    reshape: |_, update| {
        if update.direction != other_half(update.state) {
            return update.state;
        }
        let other = update.neighbour;
        if other.block() == update.state.block() && other.get(PART) != update.state.get(PART) {
            set(update.state, OCCUPIED, other.get(OCCUPIED).unwrap_or(false))
        } else {
            block::AIR
        }
    },
    after_place: |level, pos, state| {
        let head = set(state, PART, Part::Head);
        level.set_block(relative(pos, other_half(state)), head, flags::DEFAULT);
    },
    // Only the head has loot, so in survival the neighbour update breaks it
    // and the bed drops. A creative player clears it first, without drops.
    before_break: |level, pos, state, actor| {
        if actor.creative && state.get(PART) == Some(Part::Foot) {
            remove_companion(
                level,
                relative(pos, other_half(state)),
                state,
                |part| part.get(PART) == Some(Part::Head),
                actor,
            );
        }
    },
    ..Behaviour::DEFAULT
};
