//! Redstone wire's power. Its shape is in `attachments`.
//!
//! A wire holds the strongest power its neighbours offer, or one less than
//! the strongest wire it connects to. When its level changes it tells its
//! neighbours and theirs, in the order vanilla's hash set happens to give.

use crate::block::Host;
use glowberry_data::{
    BlockState, block,
    property::{Direction, POWER},
};
use glowberry_protocol::packets::block::BlockPos;

use super::super::{face_side, wire_base, wire_shape};
use crate::block::{
    Behaviour, BlockWorld, DirectionExt, Effect, flags,
    redstone::{POWER_ORDER, SIDES, Wires, java_set_order},
    relative,
};

#[cfg(test)]
mod tests;

impl<W: Host> Behaviour<W> {
    pub const WIRE: Self = Behaviour {
        interact: |level, pos, state, actor| {
            if !actor.may_build {
                return false;
            }
            let arms = SIDES
                .into_iter()
                .filter(|&side| state.get_str(face_side(side)) != Some("none"))
                .count();
            if arms != 0 && arms != 4 {
                return false;
            }
            let next = wire_shape(level, pos, state, arms == 4);
            if next == state {
                return false;
            }
            level.set_block(pos, next, flags::DEFAULT);
            for side in SIDES {
                let at = relative(pos, side);
                if state.get_str(face_side(side)) != next.get_str(face_side(side))
                    && level.block(at).data().conducts_redstone()
                {
                    level.notify_neighbours_except(at, side.opposite(), state.block());
                }
            }
            true
        },
        neighbour_changed: |level, pos, state| {
            // Most updates reach a wire that nothing has changed for.
            if level.wire_settled(pos) {
                return;
            }
            let base = level.block(relative(pos, Direction::Down));
            if wire_base(level, base) {
                let before = level.wire_clock();
                let changed = update_power(level, pos, state, base);
                level.settle_wire(pos, before, changed);
            } else {
                level.effects.push(Effect::Drops { pos, state });
                level.set_block(pos, block::AIR, flags::DEFAULT);
            }
        },
        on_write: |level, pos, state, old| {
            if old.block() == state.block() {
                return;
            }
            let base = level.block(relative(pos, Direction::Down));
            update_power(level, pos, state, base);
            for direction in [Direction::Down, Direction::Up] {
                level.notify_neighbours(relative(pos, direction), state.block());
            }
            notify_neighbouring_wires(level, pos);
        },
        after_replacement: |level, pos, state, moved| {
            if moved {
                return;
            }
            for direction in POWER_ORDER {
                level.notify_neighbours(relative(pos, direction), state.block());
            }
            let base = level.block(relative(pos, Direction::Down));
            update_power(level, pos, state, base);
            notify_neighbouring_wires(level, pos);
        },
        reshape_diagonals,
        power,
        strong_power: power,
        ..Self::WIRE_SHAPE
    };
}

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
fn target_power<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, base: BlockState) -> u8 {
    // A conducting base reads the same four blocks a wire can step down to.
    // Keep both rows in POWER_ORDER for this calculation only.
    let mut below = [None; 6];
    let mut from_blocks = level.power_given_with(
        relative(pos, Direction::Down),
        base,
        Direction::Up,
        Wires::Ignore,
        |i, state| below[i] = Some(state),
    );
    if from_blocks >= 15 {
        return from_blocks;
    }
    let mut around = [base; 6];
    for (i, direction) in POWER_ORDER.into_iter().enumerate().skip(1) {
        let at = relative(pos, direction);
        around[i] = level.block(at);
        let power = level.power_given(at, around[i], direction.opposite(), Wires::Ignore);
        from_blocks = from_blocks.max(power);
        if from_blocks >= 15 {
            return from_blocks;
        }
    }
    let covered = around[1].data().conducts_redstone();
    let mut from_wires = 0;
    for (i, side) in POWER_ORDER.into_iter().enumerate().skip(2) {
        let at = relative(pos, side);
        let state = around[i];
        from_wires = from_wires.max(wire_power(state));
        // Wire climbs a step unless something solid sits on this wire, and
        // drops down one unless the block beside is in the way.
        if state.data().conducts_redstone() {
            if !covered {
                from_wires = from_wires.max(wire_power(level.block(relative(at, Direction::Up))));
            }
        } else {
            let step = below[i].unwrap_or_else(|| level.block(relative(at, Direction::Down)));
            from_wires = from_wires.max(wire_power(step));
        }
    }
    from_blocks.max(from_wires.saturating_sub(1))
}

/// The wire and its six neighbours in the order vanilla notifies around
/// them in, which is that of a Java `HashSet`.
fn notify_order(pos: BlockPos) -> [BlockPos; 7] {
    let mut order = [pos; 7];
    for (slot, direction) in order[1..].iter_mut().zip(POWER_ORDER) {
        *slot = relative(pos, direction);
    }
    java_set_order(&mut order, |&pos| pos);
    order
}

/// Brings the wire to the level it should hold and says whether that is new.
fn update_power<W: Host>(
    level: &mut BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
    base: BlockState,
) -> bool {
    let target = target_power(level, pos, base);
    if state.get(POWER) == Some(target) {
        return false;
    }
    if level.block(pos) == state
        && let Some(powered) = state.with(POWER, target)
    {
        level.set_block(pos, powered, flags::SEND);
    }
    for at in notify_order(pos) {
        level.notify_neighbours(at, state.block());
    }
    true
}

/// A wire that came or went changes which way its neighbours point, and so
/// what they power.
fn notify_neighbouring_wires<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos) {
    for side in SIDES {
        notify_around_wire(level, relative(pos, side));
    }
    for side in SIDES {
        let at = relative(pos, side);
        let vertical = if level.block(at).data().conducts_redstone() {
            Direction::Up
        } else {
            Direction::Down
        };
        notify_around_wire(level, relative(at, vertical));
    }
}

fn notify_around_wire<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos) {
    if !is_wire(level.block(pos)) {
        return;
    }
    let wire = block::REDSTONE_WIRE.block();
    level.notify_neighbours(pos, wire);
    for direction in POWER_ORDER {
        level.notify_neighbours(relative(pos, direction), wire);
    }
}

/// Wires a step up or down from a connected side reshape too: no shape
/// update reaches them otherwise.
fn reshape_diagonals<W: Host>(
    level: &mut BlockWorld<'_, W>,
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
fn power<W: Host>(
    level: &BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
    towards: Direction,
) -> u8 {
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
