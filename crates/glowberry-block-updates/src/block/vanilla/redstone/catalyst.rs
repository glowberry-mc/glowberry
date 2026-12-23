//! A sculk catalyst blooms for eight ticks. What it does with a death is up to
//! the host.
use super::super::set;
use crate::block::{Behaviour, BlockWorld, Host, flags};
use glowberry_data::{BlockState, property::BLOOM};
use glowberry_protocol::packets::block::BlockPos;

const LASTS: u32 = 8;

impl<W: Host> Behaviour<W> {
    pub const CATALYST: Self = Behaviour {
        scheduled_tick: |level, pos, state| {
            if state.get(BLOOM) == Some(true) {
                level.set_block(pos, set(state, BLOOM, false), flags::DEFAULT);
            }
        },
        ..Self::DEFAULT
    };
}

impl<W: Host> BlockWorld<'_, W> {
    pub fn bloom(&mut self, pos: BlockPos, state: BlockState) {
        self.set_block(pos, set(state, BLOOM, true), flags::DEFAULT);
        self.schedule_tick(pos, LASTS);
    }
}
