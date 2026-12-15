//! A book is shared by every open screen. Only a real page change starts
//! a pulse. Repeated turns during it share the already scheduled tick.

use crate::block::Host;
use glowberry_data::{
    BlockState,
    property::{Direction, POWERED},
};
use glowberry_protocol::packets::block::BlockPos;

use super::{Behaviour, BlockWorld, flags, relative, set};
impl<W: Host> Behaviour<W> {
    pub const LECTERN: Self = Behaviour {
        power: |_, _, state, _| super::redstone::switch_power(state),
        strong_power: |_, _, state, towards| {
            if towards == Direction::Down {
                super::redstone::switch_power(state)
            } else {
                0
            }
        },
        scheduled_tick: |level, pos, state| {
            if state.get(POWERED) == Some(true) {
                write(level, pos, set(state, POWERED, false));
            }
        },
        after_replacement: |level, pos, state, moved| {
            if !moved && state.get(POWERED) == Some(true) {
                level.notify_neighbours(relative(pos, Direction::Down), state.block());
            }
        },
        ..Behaviour::HORIZONTAL_AWAY
    };
}

pub fn write<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    level.set_block(pos, state, flags::DEFAULT);
    level.notify_neighbours(relative(pos, Direction::Down), state.block());
}
