//! A dripleaf keeps its whole tilt cycle in the leaf and a pending block tick.

use crate::block::Host;
use glowberry_data::{
    BlockState,
    property::{DripleafTilt, TILT},
};

use glowberry_protocol::packets::block::BlockPos;

use super::{BlockWorld, flags, set};

pub(super) fn stand<W: Host>(
    level: &mut BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
    height: f64,
) {
    if height > 0.6875 && state.get(TILT) == Some(DripleafTilt::None) && !level.is_powered(pos) {
        tilt(level, pos, state, DripleafTilt::Unstable);
    }
}

pub(super) fn power<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    if state.get(TILT) != Some(DripleafTilt::None) && level.is_powered(pos) {
        tilt(level, pos, state, DripleafTilt::None);
    }
}

pub(super) fn hit<W: Host>(
    level: &mut BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
    _hit: crate::block::ProjectileHit,
) {
    tilt(level, pos, state, DripleafTilt::Full);
}

pub(super) fn tick<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    use DripleafTilt::*;
    let next = match state.get(TILT).unwrap() {
        None => return,
        _ if level.is_powered(pos) => None,
        Unstable => Partial,
        Partial => Full,
        Full => None,
    };
    tilt(level, pos, state, next);
}

fn tilt<W: Host>(
    level: &mut BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
    next: DripleafTilt,
) {
    level.set_block(pos, set(state, TILT, next), flags::SEND);
    if next != DripleafTilt::Unstable {
        let sound = if next == DripleafTilt::None {
            "minecraft:block.big_dripleaf.tilt_up"
        } else {
            "minecraft:block.big_dripleaf.tilt_down"
        };
        let pitch = level
            .world_mut()
            .map_or(1.0, |w| 0.8 + w.sound_pitch_draw() * 0.4);
        level.play_sound(None, pos, sound, 1.0, pitch);
        level.emit_machine_event(pos, glowberry_data::game_event::BLOCK_CHANGE);
    }
    match next {
        DripleafTilt::None => {}
        DripleafTilt::Unstable | DripleafTilt::Partial => level.schedule_tick(pos, 10),
        DripleafTilt::Full => level.schedule_tick(pos, 100),
    }
}
