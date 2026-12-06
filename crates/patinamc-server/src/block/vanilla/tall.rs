//! Families made of two blocks that live and die together: doors, tall
//! plants and beds.

use patinamc_data::{
    BlockState, block,
    property::{
        WATERLOGGED,
    },
};
use std::cmp::Ordering;

use patinamc_protocol::packets::block::{BlockPos, LevelEvent};

use super::{Behaviour, VEGETATION, set, toggle_open, unless};
use crate::block::{
    Actor, BlockWorld, DirectionExt, Placing, Support, level::flags, relative, shape::is_full_block,
};
use crate::world::chunk::{HEIGHT, MIN_Y};

    state
        .get(DOUBLE_BLOCK_HALF)
}

/// Room for an upper half: below the build limit, with a replaceable block above.
fn room_above(context: &Placing<'_, '_>) -> bool {
    let pos = context.pos();
    let above = context.block(relative(pos, Direction::Up));
    pos.y < MIN_Y + HEIGHT - 1 && (context.level.rules.behaviour(above).replaceable)(context, above)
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
/// mirrors it. Opening by hand or redstone is not modelled yet.
pub static DOOR: Behaviour = Behaviour {
    interact: toggle_open,
    placement: |context, block| {
        if !room_above(context) {
            return None;
        }
        let state = set(block.default_state(), FACING, context.look_horizontal());
        Some(set(
            set(state, HINGE, hinge(context)),
            DOUBLE_BLOCK_HALF,
        ))
    },
    supported: |level, pos, state| {
        let below = level.block(relative(pos, Direction::Down));
        match half(state) {
                level
                    .rules
                    .face_supports(below, Direction::Up, Support::Full)
            }
        }
    },
    reshape: |level, update| {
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
        level.set_block(relative(pos, Direction::Up), upper, flags::DEFAULT);
    },
    // Only a creative player breaks blocks yet, and they never get drops.
    ..Behaviour::DEFAULT
};

/// Tall grass, large ferns and the tall flowers.
pub static DOUBLE_PLANT: Behaviour = Behaviour {
    placement: |context, block| room_above(context).then(|| block.default_state()),
    supported: |level, pos, state| match half(state) {
            let below = level.block(relative(pos, Direction::Down));
        }
    },
    reshape: |level, update| {
        let state = update.state;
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
        );
        // Any water counts here, flowing or not.
        let upper = set(upper, WATERLOGGED, level.is_water(above));
        level.set_block(above, upper, flags::DEFAULT);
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
    ..Behaviour::DEFAULT
};
