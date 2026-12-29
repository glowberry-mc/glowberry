//! A lightning rod weakly powers all six sides and strongly powers its base.

use crate::block::Host;
use glowberry_data::{
    BlockState,
    property::{Axis, FACING, POWERED},
};
use glowberry_protocol::packets::block::BlockPos;

use super::{super::set, switch_power};
use crate::block::{Behaviour, BlockWorld, DirectionExt, flags, relative};

impl<W: Host> Behaviour<W> {
    pub const ROD: Self = Behaviour {
        power: |_, _, state, _| switch_power(state),
        strong_power: |_, _, state, towards| {
            if state.get(FACING) == Some(towards.opposite()) {
                switch_power(state)
            } else {
                0
            }
        },
        scheduled_tick: |level, pos, state| {
            level.set_block(pos, set(state, POWERED, false), flags::DEFAULT);
            notify_base(level, pos, state);
        },
        after_replacement: |level, pos, state, _| {
            if state.get(POWERED) == Some(true) {
                notify_base(level, pos, state);
            }
        },
        on_write: |level, pos, state, old| {
            if old.block() != state.block()
                && state.get(POWERED) == Some(true)
                && !level.has_tick(pos, state.block())
            {
                if glowberry_data::tags::block::LIGHTNING_RODS.contains(old.block().0)
                    && old.get(POWERED) == Some(true)
                {
                    level.schedule_tick(pos, 8);
                    return;
                }
                level.set_block(
                    pos,
                    set(state, POWERED, false),
                    flags::SEND | flags::NO_RESHAPE,
                );
            }
        },
        ..Self::CLICKED_FACE
    };
}

fn notify_base<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    let front = state.get(FACING).unwrap().opposite();
    let base = relative(pos, front);
    let frame = level.initial_frame(Some(front), None);
    level.fan(base, state.block(), None, frame);
}

pub fn strike_rod<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    level.set_block(pos, set(state, POWERED, true), flags::DEFAULT);
    notify_base(level, pos, state);
    level.schedule_tick(pos, 8);
    let axis = match state.get(FACING).unwrap().axis() {
        Axis::X => 0,
        Axis::Y => 1,
        Axis::Z => 2,
    };
    level.level_event(None, 3002, pos, axis);
}
