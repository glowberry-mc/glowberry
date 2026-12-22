//! A shriek lasts 90 ticks. What answers it is up to the host.
use super::super::{schedule_water, set, waterlog};
use crate::block::{Behaviour, BlockWorld, Effect, Host, flags};
use glowberry_data::{BlockState, game_event, property::SHRIEKING};
use glowberry_protocol::packets::block::BlockPos;

const SHRIEK: u32 = 90;
/// Clients play the sound and the rings for this.
const EVENT: i32 = 3007;

impl<W: Host> Behaviour<W> {
    pub const SHRIEKER: Self = Behaviour {
        placement: |context, block| Some(waterlog(context, block.default_state())),
        schedule_neighbour_ticks: schedule_water,
        scheduled_tick: |level, pos, state| {
            if state.get(SHRIEKING) == Some(true) {
                level.set_block(pos, set(state, SHRIEKING, false), flags::DEFAULT);
                level.emit(Effect::Shrieked(pos));
            }
        },
        ..Self::DEFAULT
    };
}

impl<W: Host> BlockWorld<'_, W> {
    pub fn shriek(&mut self, pos: BlockPos, state: BlockState) {
        self.set_block(pos, set(state, SHRIEKING, true), flags::SEND);
        self.schedule_tick(pos, SHRIEK);
        self.level_event(None, EVENT, pos, 0);
        self.emit_game_event(pos, game_event::SHRIEK, state);
    }
}
