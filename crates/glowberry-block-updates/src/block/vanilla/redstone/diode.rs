//! Repeaters and comparators: one way, with a delay.
//!
//! Both read the block behind them and power the one in front. A repeater
//! locks while another diode powers its side. A comparator weighs its back
//! against its sides, and reads containers instead of power where it can.

use crate::block::Host;
use glowberry_data::{
    BlockState, block,
    property::{COMPARATOR_MODE, Comparison, DELAY, Direction, FACING, LOCKED, POWER, POWERED},
};
use glowberry_protocol::packets::block::BlockPos;

use super::super::set;
use crate::block::{
    Behaviour, BlockWorld, DirectionExt, Effect, flags,
    redstone::{POWER_ORDER, Wires, is_diode, priority, side_input},
    relative,
};

impl<W: Host> Behaviour<W> {
    pub const REPEATER: Self = Behaviour {
        interact: super::switch::cycle_delay,
        placement: |context, block| {
            let state = (Self::DIODE.placement)(context, block)?;
            Some(set(
                state,
                LOCKED,
                locked(context.level, context.pos(), state),
            ))
        },
        after_place: |level, pos, state| {
            if input(level, pos, state) > 0 {
                level.schedule_tick(pos, 1);
            }
        },
        reshape: |level, change| {
            let state = (Self::DIODE.reshape)(level, change);
            if state != change.state {
                return state;
            }
            if change.direction.axis() != facing(state).axis() && change.direction.is_horizontal() {
                set(state, LOCKED, locked(level, change.pos, state))
            } else {
                state
            }
        },
        neighbour_changed: |level, pos, state| {
            if !stays(level, pos, state) {
                return;
            }
            // The answers don't depend on the order they are asked in, and most
            // repeaters that hear of a change have the input they had.
            let powered = state.get(POWERED) == Some(true);
            if powered == (input(level, pos, state) > 0) || locked(level, pos, state) {
                return;
            }
            if !level.tick_runs_now(pos, state.block()) {
                let priority = if faces_diode(level, pos, state) {
                    priority::EXTREMELY_HIGH
                } else if powered {
                    priority::VERY_HIGH
                } else {
                    priority::HIGH
                };
                level.schedule_tick_at(pos, repeater_delay(state), priority);
            }
        },
        scheduled_tick: |level, pos, state| {
            if locked(level, pos, state) {
                return;
            }
            let powered = state.get(POWERED) == Some(true);
            let should = input(level, pos, state) > 0;
            if powered && !should {
                level.set_block(pos, set(state, POWERED, false), flags::SEND);
            } else if !powered {
                level.set_block(pos, set(state, POWERED, true), flags::SEND);
                // A pulse shorter than the delay still comes out full length.
                if !should {
                    level.schedule_tick_at(pos, repeater_delay(state), priority::VERY_HIGH);
                }
            }
        },
        on_write: |level, pos, state, _| notify_front(level, pos, state),
        after_replacement: |level, pos, state, moved| {
            if !moved {
                notify_front(level, pos, state);
            }
        },
        power: |_, _, state, towards| {
            if state.get(POWERED) == Some(true) && towards == facing(state).opposite() {
                15
            } else {
                0
            }
        },
        strong_power: |level, pos, state, towards| {
            (Self::REPEATER.power)(level, pos, state, towards)
        },
        ..Self::DIODE
    };

    pub const COMPARATOR: Self = Behaviour {
        interact: super::switch::toggle_comparator,
        after_place: |level, pos, state| {
            if comparator_input(level, pos, state) > 0 {
                level.schedule_tick(pos, 1);
            }
        },
        neighbour_changed: |level, pos, state| {
            if stays(level, pos, state) {
                check_comparator(level, pos, state);
            }
        },
        scheduled_tick: refresh_output,
        on_write: |level, pos, state, old| {
            if old.block() != state.block()
                && let Some(world) = level.world_mut()
                && world.comparator(pos).is_none()
            {
                world.set_comparator(pos, 0);
            }
            notify_front(level, pos, state);
        },
        after_replacement: |level, pos, state, moved| {
            if !moved {
                notify_front(level, pos, state);
            }
        },
        power: |level, pos, state, towards| {
            if state.get(POWERED) == Some(true) && towards == facing(state).opposite() {
                stored_output(level, pos)
            } else {
                0
            }
        },
        strong_power: |level, pos, state, towards| {
            (Self::COMPARATOR.power)(level, pos, state, towards)
        },
        ..Self::DIODE
    };
}

/// The side the diode reads from. Its output leaves the other way.
fn facing(state: BlockState) -> Direction {
    state.get(FACING).unwrap_or(Direction::North)
}

fn repeater_delay(state: BlockState) -> u32 {
    u32::from(state.get(DELAY).unwrap_or(1)) * 2
}

/// Drops the diode if what holds it has gone, and tells those it powered.
/// Returns whether it is still there.
fn stays<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) -> bool {
    if (level.behaviour(state).supported)(level, pos, state) {
        return true;
    }
    level.effects.push(Effect::Drops { pos, state });
    level.set_block(pos, block::AIR, flags::DEFAULT);
    for direction in POWER_ORDER {
        level.notify_neighbours(relative(pos, direction), state.block());
    }
    false
}

/// The block in front hears, then its neighbours other than the diode.
fn notify_front<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    let back = facing(state);
    let front = relative(pos, back.opposite());
    let frame = level
        .rules
        .experimental
        .then_some(crate::block::orientation::Frame {
            up: Direction::Up,
            front: back.opposite(),
        });
    level.directed(front, state.block(), frame);
    level.fan(front, state.block(), Some(back), frame);
}

/// Power reaching the back of the diode. Wire counts even where it
/// wouldn't point at the diode.
fn input<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, state: BlockState) -> u8 {
    let back = facing(state);
    let behind = relative(pos, back);
    let power = level.power_from(behind, back.opposite(), Wires::Count);
    if power >= 15 {
        return power;
    }
    let source = level.block(behind);
    if source.block() == block::REDSTONE_WIRE.block() {
        power.max(source.get(POWER).unwrap_or(0))
    } else {
        power
    }
}

/// The stronger of the two side inputs.
fn side_power<W: Host>(
    level: &BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
    diodes_only: bool,
) -> u8 {
    let back = facing(state);
    [back.clockwise(), back.counter_clockwise()]
        .into_iter()
        .map(|side| side_input(level, relative(pos, side), side.opposite(), diodes_only))
        .max()
        .unwrap_or(0)
}

fn locked<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, state: BlockState) -> bool {
    side_power(level, pos, state, true) > 0
}

/// A diode feeding another diode's back or side runs first, so chains
/// settle in order.
fn faces_diode<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, state: BlockState) -> bool {
    let out = facing(state).opposite();
    let front = level.block(relative(pos, out));
    is_diode(front) && front.get(FACING) != Some(out)
}

fn stored_output<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos) -> u8 {
    level.world().and_then(|w| w.comparator(pos)).unwrap_or(0)
}

/// What a comparator reads behind it: a container's fullness where there is
/// one, directly or through one conductor, and power otherwise. A frame past
/// the conductor counts as a container, even while it is empty, and the
/// fuller of the two is read.
fn comparator_input<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, state: BlockState) -> u8 {
    let mut power = input(level, pos, state);
    let back = facing(state);
    let behind = relative(pos, back);
    let source = level.block(behind);
    if source.block().data().has_analog_output() {
        power = (level.behaviour(source).comparator_output)(level, behind, source, back);
    } else if power < 15 && source.data().conducts_redstone() {
        let beyond = relative(behind, back);
        let far = level.block(beyond);
        let held = far
            .block()
            .data()
            .has_analog_output()
            .then(|| (level.behaviour(far).comparator_output)(level, beyond, far, back));
        // Nothing is less than an empty one.
        power = held.max(level.frame_signal(beyond, back)).unwrap_or(power);
    }
    power
}

fn subtracts(state: BlockState) -> bool {
    state.get(COMPARATOR_MODE) == Some(Comparison::Subtract)
}

fn comparator_output<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, state: BlockState) -> u8 {
    let back = comparator_input(level, pos, state);
    if back == 0 {
        return 0;
    }
    let side = side_power(level, pos, state, false);
    if side > back {
        0
    } else if subtracts(state) {
        back - side
    } else {
        back
    }
}

fn comparator_on<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, state: BlockState) -> bool {
    let back = comparator_input(level, pos, state);
    if back == 0 {
        return false;
    }
    let side = side_power(level, pos, state, false);
    back > side || back == side && !subtracts(state)
}

fn check_comparator<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    if level.tick_runs_now(pos, state.block()) {
        return;
    }
    if comparator_output(level, pos, state) != stored_output(level, pos)
        || state.get(POWERED) != Some(comparator_on(level, pos, state))
    {
        let priority = if faces_diode(level, pos, state) {
            priority::HIGH
        } else {
            priority::NORMAL
        };
        level.schedule_tick_at(pos, 2, priority);
    }
}

pub fn refresh_output<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    let output = comparator_output(level, pos, state);
    let before = stored_output(level, pos);
    if let Some(world) = level.world_mut() {
        world.set_comparator(pos, output);
    }
    if before != output || !subtracts(state) {
        let on = comparator_on(level, pos, state);
        let powered = state.get(POWERED) == Some(true);
        if powered != on {
            level.set_block(pos, set(state, POWERED, on), flags::SEND);
        }
        notify_front(level, pos, state);
    }
}
