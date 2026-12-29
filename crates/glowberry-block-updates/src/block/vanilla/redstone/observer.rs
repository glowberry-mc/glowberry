//! Observers: a change in front gives a two tick pulse out of the back,
//! two ticks later.

use crate::block::Host;
use glowberry_data::{
    BlockState,
    property::{Direction, FACING, POWERED},
};
use glowberry_protocol::packets::block::BlockPos;

use super::super::set;
use crate::block::{Behaviour, BlockWorld, DirectionExt, flags, relative};

impl<W: Host> Behaviour<W> {
    pub const OBSERVER: Self = Behaviour {
        schedule_neighbour_ticks: |level, change| {
            let state = change.state;
            if change.direction == facing(state)
                && state.get(POWERED) == Some(false)
                && !level.has_tick(change.pos, state.block())
            {
                level.schedule_shape_tick(change, 2);
            }
        },
        scheduled_tick: |level, pos, state| {
            if state.get(POWERED) == Some(true) {
                level.set_block(pos, set(state, POWERED, false), flags::SEND);
            } else {
                level.set_block(pos, set(state, POWERED, true), flags::SEND);
                level.schedule_tick(pos, 2);
            }
            notify_behind(level, pos, state);
        },
        // One set down mid-pulse, with the tick that would end it lost, ends it.
        on_write: |level, pos, state, old| {
            if old.block() != state.block()
                && state.get(POWERED) == Some(true)
                && !level.has_tick(pos, state.block())
            {
                let off = set(state, POWERED, false);
                level.set_block(pos, off, flags::SEND | flags::NO_RESHAPE);
                notify_behind(level, pos, off);
            }
        },
        after_replacement: |level, pos, state, _| {
            if state.get(POWERED) == Some(true) && level.has_tick(pos, state.block()) {
                notify_behind(level, pos, state);
            }
        },
        power: output,
        strong_power: output,
        ..Self::LOOKING
    };
}

fn facing(state: BlockState) -> Direction {
    state.get(FACING).unwrap_or(Direction::South)
}

fn output<W: Host>(
    _: &BlockWorld<'_, W>,
    _: BlockPos,
    state: BlockState,
    towards: Direction,
) -> u8 {
    if state.get(POWERED) == Some(true) && towards == facing(state).opposite() {
        15
    } else {
        0
    }
}

/// Tells the block the observer powers, and that block's other neighbours.
fn notify_behind<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    let facing = facing(state);
    let behind = relative(pos, facing.opposite());
    let frame = level.rules.experimental.then(|| {
        let out = facing.opposite();
        level
            .draw_frame(
                behind,
                state.block(),
                crate::block::orientation::Start::Output(out),
            )
            .turn(out)
    });
    level.directed(behind, state.block(), frame);
    level.fan(behind, state.block(), Some(facing), frame);
}
