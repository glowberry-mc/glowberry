//! Note blocks: the block underneath picks the instrument, and a rising
//! edge of power plays the note through a block event.

use crate::block::Host;
use glowberry_data::{
    BlockState, Instrument, SoundEventId,
    property::{Direction, NOTE, POWERED},
};
use glowberry_protocol::packets::block::{BlockPos, Sound};

use super::super::set;
use crate::block::{Behaviour, BlockWorld, DirectionExt, Effect, flags, interact::Actor, relative};

impl<W: Host> Behaviour<W> {
    pub const NOTE_BLOCK: Self = Behaviour {
        placement: |context, block| {
            Some(with_instrument(
                context.level,
                context.pos(),
                block.default_state(),
            ))
        },
        reshape: |level, change| {
            if change.direction.is_horizontal() {
                change.state
            } else {
                with_instrument(level, change.pos, change.state)
            }
        },
        neighbour_changed: |level, pos, state| {
            let powered = level.is_powered(pos);
            if state.get(POWERED) == Some(powered) {
                return;
            }
            if powered {
                play(level, pos, state);
            }
            level.set_block(pos, set(state, POWERED, powered), flags::DEFAULT);
        },
        interact: tune,
        attack: play,
        block_event: |level, pos, state, _, _| {
            let instrument = instrument(state);
            let pitch = match state.get(NOTE) {
                Some(note) if instrument.tunable => {
                    2f64.powf((f64::from(note) - 12.0) / 12.0) as f32
                }
                _ => 1.0,
            };
            // A player's head has no sound but the one it was given.
            if instrument.name == "custom_head" {
                return play_head(level, pos);
            }
            level.play_sound_as(pos, instrument.sound, Sound::RECORDS, 3.0, pitch);
            true
        },
        ..Behaviour::DEFAULT
    };
}

fn harp() -> &'static Instrument {
    Instrument::from_name("harp").expect("vanilla has a harp")
}

fn instrument(state: BlockState) -> &'static Instrument {
    state
        .get_str("instrument")
        .and_then(Instrument::from_name)
        .unwrap_or_else(harp)
}

/// A mob head on top wins; otherwise the block underneath decides.
fn with_instrument<W: Host>(
    level: &BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
) -> BlockState {
    let above = level
        .block(relative(pos, Direction::Up))
        .block()
        .data()
        .instrument();
    let instrument = if above.works_above {
        above
    } else {
        let below = level
            .block(relative(pos, Direction::Down))
            .block()
            .data()
            .instrument();
        // A head only counts on top.
        if below.works_above { harp() } else { below }
    };
    state
        .with_str("instrument", instrument.name)
        .unwrap_or(state)
}

/// Plays the note, unless something sits on the block and muffles it.
fn play<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    let open = level.block(relative(pos, Direction::Up)).data().is_air();
    if open || instrument(state).works_above {
        level.emit_game_event(pos, glowberry_data::game_event::NOTE_BLOCK_PLAY, state);
        level.queue_block_event(pos, 0, 0);
    }
}

/// Plays what the head on top holds. Clients hear of the note only if there is
/// a sound.
fn play_head<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos) -> bool {
    let above = relative(pos, Direction::Up);
    let Some(name) = level.world().and_then(|world| world.head_sound(above)) else {
        return false;
    };
    let name = match name.contains(':') {
        true => name.into(),
        false => format!("minecraft:{name}").into_boxed_str(),
    };
    match SoundEventId::from_name(&name) {
        Some(sound) => level.play_sound_as(pos, sound, Sound::RECORDS, 3.0, 1.0),
        None => level.emit(Effect::NamedNote { pos, name }),
    }
    true
}

fn tune<W: Host>(
    level: &mut BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
    actor: &Actor<'_>,
) -> bool {
    let Some(note) = state.get(NOTE) else {
        return false;
    };
    let tuned = set(state, NOTE, (note + 1) % 25);
    level.set_block(pos, tuned, flags::DEFAULT);
    play(level, pos, tuned);
    actor.award(level, glowberry_data::custom_stat::TUNE_NOTEBLOCK);
    true
}
