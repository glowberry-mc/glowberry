//! Springs of potent sulphur as the update engine sees them: what the water
//! above and the heat below make of one. The host keeps the time and moves
//! whatever is in the way.
//!
//! Written against the `springs` scripts of `tools/mob-probe`.

use glowberry_data::{
    BlockState, block,
    property::{Direction, POTENT_SULFUR_STATE, SulfurVentPhase as Phase},
};
use glowberry_protocol::packets::block::BlockPos;

use super::set;
use crate::block::{Behaviour, BlockWorld, Host, relative};

pub fn phase(state: BlockState) -> Option<Phase> {
    state.get(POTENT_SULFUR_STATE)
}

/// Whether water is shooting up from it.
pub fn is_active(phase: Phase) -> bool {
    matches!(phase, Phase::Erupting | Phase::Continuous)
}

/// Whether it goes back and forth between waiting and erupting.
pub fn takes_turns(phase: Phase) -> bool {
    matches!(phase, Phase::Dormant | Phase::Erupting)
}

fn settled<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, state: BlockState) -> BlockState {
    let base = level.block(relative(pos, Direction::Down));
    let settled = if !level.is_water_source(relative(pos, Direction::Up)) {
        Phase::Dry
    } else if base == block::LAVA {
        Phase::Continuous
    } else if base == block::MAGMA_BLOCK {
        // An eruption under way sees itself out.
        phase(state)
            .filter(|&now| takes_turns(now))
            .unwrap_or(Phase::Dormant)
    } else {
        Phase::Wet
    };
    set(state, POTENT_SULFUR_STATE, settled)
}

impl<W: Host> Behaviour<W> {
    pub const POTENT_SULFUR: Self = Behaviour {
        placement: |context, block| {
            Some(settled(context.level, context.pos(), block.default_state()))
        },
        schedule_neighbour_ticks: |level, change| {
            let fresh = !phase(change.state).is_some_and(takes_turns)
                && phase(settled(level, change.pos, change.state)) == Some(Phase::Dormant);
            if fresh && let Some(world) = level.world_mut() {
                world.restart_spring(change.pos);
            }
        },
        reshape: |level, change| settled(level, change.pos, change.state),
        on_write: |level, pos, state, old| {
            let sound = match phase(state) {
                now if now == phase(old) => return,
                Some(Phase::Erupting) => "minecraft:block.potent_sulfur.geyser_eruption",
                Some(Phase::Continuous) => {
                    "minecraft:block.potent_sulfur.geyser_continuous_eruption"
                }
                _ => return,
            };
            level.play_sound(None, pos, sound, 1.0, 1.0);
            level.queue_block_event(pos, 0, 0);
        },
        block_event: |_, _, _, _, _| true,
        ..Behaviour::LIVE
    };
}
