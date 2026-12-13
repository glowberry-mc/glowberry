//! Families made of two blocks that live and die together: doors, tall
//! plants and beds.

use glowberry_data::{
    BlockState, block,
    property::{
        DOUBLE_BLOCK_HALF, Direction, FACING, HINGE, Hinge, OCCUPIED, PART, Part, TallHalf,
        WATERLOGGED,
    },
};
use std::cmp::Ordering;

use glowberry_protocol::packets::block::{BlockPos, LevelEvent};

use super::{Behaviour, VEGETATION, redstone, set, toggle_open, unless};
use crate::block::{
    Actor, BlockWorld, DirectionExt, Placing, Support, level::flags, relative, shape::is_full_block,
};

fn half(state: BlockState) -> TallHalf {
    state.get(DOUBLE_BLOCK_HALF).unwrap_or(TallHalf::Lower)
}

/// Room for an upper half: below the build limit, with a replaceable block above.
pub(super) fn room_above(context: &Placing<'_, '_>) -> bool {
    let pos = context.pos();
    let above = context.block(relative(pos, Direction::Up));
    pos.y < context.level.max_y()
        && (context.level.rules.behaviour(above).replaceable)(context, above)
}

/// Remove a paired part before the clicked block so normal neighbour updates
/// can take care of anything it held up.
fn remove_companion(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    clicked: BlockState,
    expected_part: impl FnOnce(BlockState) -> bool,
    actor: &Actor<'_>,
) {
    let companion = level.block(pos);
    if companion.block() != clicked.block() || !expected_part(companion) {
        return;
    }
    let remains = level.fluid_left_behind(companion);
    level.set_block(pos, remains, flags::DEFAULT | flags::NO_DROPS);
    level.level_event(
        Some(actor.entity_id),
        LevelEvent::DESTROY_BLOCK,
        pos,
        i32::from(companion.id()),
    );
}

/// Clears the lower half when the upper half is broken without drops, so the
/// lower one can't drop on its own. Otherwise the neighbour update breaks it
/// and its loot drops as usual.
fn break_lower_without_drops(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    clicked: BlockState,
    actor: &Actor<'_>,
    no_drops: bool,
) {
    if no_drops && half(clicked) == TallHalf::Upper {
        remove_companion(
            level,
            relative(pos, Direction::Down),
            clicked,
            |part| half(part) == TallHalf::Lower,
            actor,
        );
    }
}

/// Whether the held item gets drops from `state`, as survival digging checks.
fn harvests(actor: &Actor<'_>, state: BlockState) -> bool {
    !state.data().needs_harvest_tool()
        || (!actor.main_hand.is_empty()
            && actor
                .main_hand
                .item()
                .tool()
                .is_some_and(|tool| tool.can_harvest(state.block())))
}

/// Which side a new door hangs on: the side with more wall, else away from
/// a door beside it (so the two make a pair), else the side of the door the
/// player clicked nearer.
fn hinge(context: &Placing<'_, '_>) -> Hinge {
    let level = context.level;
    let pos = context.pos();
    let facing = context.look_horizontal();
    let (left, right) = (facing.counter_clockwise(), facing.clockwise());
    let walls_on = |side| {
        [pos, relative(pos, Direction::Up)]
            .into_iter()
            .filter(|&at| is_full_block(level.block(relative(at, side)).data().collision.boxes()))
            .count()
    };
    let lower_door_on = |side| {
        let state = level.block(relative(pos, side));
        level.rules.is(state, &DOOR) && half(state) == TallHalf::Lower
    };
    let walls = walls_on(right).cmp(&walls_on(left));
    let doors = (lower_door_on(left), lower_door_on(right));
    match (walls, doors) {
        (Ordering::Greater, _) | (_, (true, false)) => Hinge::Right,
        (Ordering::Less, _) | (_, (false, true)) => Hinge::Left,
        _ => {
            // How far the click lands towards the player's left, from the middle.
            let [x, _, z] = context.hit.location();
            let [left_x, _, left_z] = left.step();
            let offset = (x - f64::from(pos.x) - 0.5) * f64::from(left_x)
                + (z - f64::from(pos.z) - 0.5) * f64::from(left_z);
            if offset >= 0.0 {
                Hinge::Left
            } else {
                Hinge::Right
            }
        }
    }
}

/// Doors: a lower half on something sturdy, and an upper half that
/// mirrors it. Power at either half opens both.
pub static DOOR: Behaviour = Behaviour {
    interact: toggle_open,
    neighbour_changed: redstone::door_changed,
    placement: |context, block| {
        if !room_above(context) {
            return None;
        }
        let state = set(block.default_state(), FACING, context.look_horizontal());
        let state = set(
            set(state, HINGE, hinge(context)),
            DOUBLE_BLOCK_HALF,
            TallHalf::Lower,
        );
        let powered = redstone::door_powered(context.level, context.pos(), state);
        Some(redstone::placed(state, powered))
    },
    supported: |level, pos, state| {
        let below = level.block(relative(pos, Direction::Down));
        match half(state) {
            TallHalf::Lower => level
                .rules
                .face_supports(below, Direction::Up, Support::Full),
            TallHalf::Upper => below.block() == state.block(),
        }
    },
    reshape: |level, update| {
        let lower = half(update.state) == TallHalf::Lower;
        let towards_other_half = update.direction
            == if lower {
                Direction::Up
            } else {
                Direction::Down
            };
        if towards_other_half {
            let other = update.neighbour;
            return if level.rules.is(other, &DOOR) && half(other) != half(update.state) {
                set(other, DOUBLE_BLOCK_HALF, half(update.state))
            } else {
                block::AIR
            };
        }
        let survives = !(lower && update.direction == Direction::Down)
            || (DOOR.supported)(level, update.pos, update.state);
        unless(survives, update.state)
    },
    after_place: |level, pos, state| {
        let upper = set(state, DOUBLE_BLOCK_HALF, TallHalf::Upper);
        level.set_block(relative(pos, Direction::Up), upper, flags::DEFAULT);
    },
    // No vanilla door needs a tool, but one that does drops nothing from
    // either half when broken without it.
    before_break: |level, pos, state, actor| {
        let no_drops = actor.creative || !harvests(actor, state);
        break_lower_without_drops(level, pos, state, actor, no_drops);
    },
    ..Behaviour::DEFAULT
};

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
