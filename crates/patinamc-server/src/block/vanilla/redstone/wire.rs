//! Redstone wire's power. Its shape is in `attachments`.
//!
//! A wire holds the strongest power its neighbours offer, or one less than
//! the strongest wire it connects to. When its level changes it tells its
//! neighbours and theirs, in the order vanilla's hash set happens to give.

use patinamc_data::{
    BlockState, block,
    property::{Direction, POWER},
};
use patinamc_protocol::packets::block::BlockPos;

use super::super::attachments::{WIRE as SHAPE, face_side, wire_base, wire_shape};
use crate::block::{
    Behaviour, BlockWorld, DirectionExt, Effect, flags,
    redstone::{POWER_ORDER, SIDES, Wires},
    relative,
};

pub static WIRE: Behaviour = Behaviour {
    neighbour_changed: |level, pos, state| {
        if wire_base(level, pos) {
            update_power(level, pos, state);
        } else {
            level.effects.push(Effect::Drops { pos, state });
            level.set_block(pos, block::AIR, flags::DEFAULT);
        }
    },
    on_write: |level, pos, state, old| {
        if old.block() == state.block() {
            return;
        }
        update_power(level, pos, state);
        for direction in [Direction::Down, Direction::Up] {
            level.notify_neighbours(relative(pos, direction));
        }
        notify_neighbouring_wires(level, pos);
    },
        if moved {
            return;
        }
        for direction in POWER_ORDER {
            level.notify_neighbours(relative(pos, direction));
        }
        update_power(level, pos, state);
        notify_neighbouring_wires(level, pos);
    },
    reshape_diagonals,
    power,
    strong_power: power,
    ..SHAPE
};

fn is_wire(state: BlockState) -> bool {
    state.block() == block::REDSTONE_WIRE.block()
}

fn wire_power(state: BlockState) -> u8 {
    if is_wire(state) {
        state.get(POWER).unwrap_or(0)
    } else {
        0
    }
}

/// The level the wire at `pos` should hold.
fn target_power(level: &BlockWorld<'_>, pos: BlockPos) -> u8 {
    let from_blocks = level.best_power(pos, Wires::Ignore);
    if from_blocks >= 15 {
        return from_blocks;
    }
    let covered = level
        .block(relative(pos, Direction::Up))
        .data()
    let mut from_wires = 0;
    for side in SIDES {
        let at = relative(pos, side);
        let state = level.block(at);
        from_wires = from_wires.max(wire_power(state));
        // Wire climbs a step unless something solid sits on this wire, and
        // drops down one unless the block beside is in the way.
            if !covered {
                from_wires = from_wires.max(wire_power(level.block(relative(at, Direction::Up))));
            }
        } else {
            from_wires = from_wires.max(wire_power(level.block(relative(at, Direction::Down))));
        }
    }
    from_blocks.max(from_wires.saturating_sub(1))
}

/// The wire and its six neighbours in the order Java's `HashSet` iterates
/// them, which is the order vanilla notifies around them in. Redstone
/// builds depend on it, so it is reproduced exactly: 16 buckets by the
/// spread hash, insertion order within a bucket.
fn notify_order(pos: BlockPos) -> [BlockPos; 7] {
    let mut order = [pos; 7];
    for (slot, direction) in order[1..].iter_mut().zip(POWER_ORDER) {
        *slot = relative(pos, direction);
    }
    let bucket = |pos: &BlockPos| {
        let hash = pos
            .z
            .wrapping_mul(31)
            .wrapping_add(pos.y)
            .wrapping_mul(31)
            .wrapping_add(pos.x) as u32;
        (hash ^ (hash >> 16)) & 15
    };
    // Seven entries: an insertion sort is stable and allocates nothing.
    for i in 1..order.len() {
        let mut j = i;
        while j > 0 && bucket(&order[j - 1]) > bucket(&order[j]) {
            order.swap(j - 1, j);
            j -= 1;
        }
    }
    order
}

fn update_power(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
    let target = target_power(level, pos);
    if state.get(POWER) == Some(target) {
        return;
    }
    if level.block(pos) == state
        && let Some(powered) = state.with(POWER, target)
    {
        level.set_block(pos, powered, flags::SEND);
    }
    for at in notify_order(pos) {
        level.notify_neighbours(at);
    }
}

/// A wire that came or went changes which way its neighbours point, and so
/// what they power.
fn notify_neighbouring_wires(level: &mut BlockWorld<'_>, pos: BlockPos) {
    for side in SIDES {
        notify_around_wire(level, relative(pos, side));
    }
    for side in SIDES {
        let at = relative(pos, side);
            Direction::Up
        } else {
            Direction::Down
        };
        notify_around_wire(level, relative(at, vertical));
    }
}

fn notify_around_wire(level: &mut BlockWorld<'_>, pos: BlockPos) {
    if !is_wire(level.block(pos)) {
        return;
    }
    level.notify_neighbours(pos);
    for direction in POWER_ORDER {
        level.notify_neighbours(relative(pos, direction));
    }
}

/// Wires a step up or down from a connected side reshape too: no shape
/// update reaches them otherwise.
fn reshape_diagonals(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    flags: u32,
    limit: u32,
) {
    for side in SIDES {
        if state.get_str(face_side(side)) == Some("none") {
            continue;
        }
        let beside = relative(pos, side);
        if is_wire(level.block(beside)) {
            continue;
        }
        for vertical in [Direction::Down, Direction::Up] {
            let at = relative(beside, vertical);
            if is_wire(level.block(at)) {
                let towards = side.opposite();
                let neighbour = level.block(relative(at, towards));
                level.notify_shape(at, towards, neighbour, flags, limit);
            }
        }
    }
}

/// Wire powers the block under it, and sideways only where it points.
fn power(level: &BlockWorld<'_>, pos: BlockPos, state: BlockState, towards: Direction) -> u8 {
    let power = state.get(POWER).unwrap_or(0);
    if power == 0 || towards == Direction::Up {
        return 0;
    }
    if towards == Direction::Down {
        return power;
    }
    let dot = SIDES
        .into_iter()
        .all(|side| state.get_str(face_side(side)) == Some("none"));
    let shape = wire_shape(level, pos, state, dot);
    if shape.get_str(face_side(towards)) == Some("none") {
        0
    } else {
        power
    }
}
