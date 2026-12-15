//! Power sources and consumers with one rule each: the redstone block, the
//! lamp, levers and buttons.

use glowberry_data::{
    BlockState, SoundEventId,
    property::{LIT, POWERED},
};
use glowberry_protocol::packets::block::{BlockPos, Sound};

use super::super::{attached::holder_direction, set};
use crate::block::{Behaviour, BlockWorld, Effect, flags, relative};

pub static REDSTONE_BLOCK: Behaviour = Behaviour {
    power: |_, _, _, _| 15,
    ..Behaviour::DEFAULT
};

/// Lamps light at once and go out four ticks after losing power, which
/// hides flicker.
pub static LAMP: Behaviour = Behaviour {
    placement: |context, block| {
        Some(set(
            block.default_state(),
            LIT,
            context.level.is_powered(context.pos()),
        ))
    },
    neighbour_changed: |level, pos, state| {
        let lit = state.get(LIT) == Some(true);
        if lit == level.is_powered(pos) {
            return;
        }
        if lit {
            level.schedule_tick(pos, 4);
        } else {
            level.set_block(pos, set(state, LIT, true), flags::SEND);
        }
    },
    scheduled_tick: |level, pos, state| {
        if state.get(LIT) == Some(true) && !level.is_powered(pos) {
            level.set_block(pos, set(state, LIT, false), flags::SEND);
        }
    },
    ..Behaviour::DEFAULT
};

/// TNT lights when powered: the block goes and primed TNT takes its place.
pub static TNT: Behaviour = Behaviour {
    on_write: |level, pos, state, old| {
        if old.block() != state.block() && level.is_powered(pos) {
            ignite(level, pos);
        }
    },
    neighbour_changed: |level, pos, _| {
        if level.is_powered(pos) {
            ignite(level, pos);
        }
    },
    ..Behaviour::DEFAULT
};

pub fn ignite(level: &mut BlockWorld<'_>, pos: BlockPos) {
    if prime(level, pos, None) {
        level.set_block(pos, glowberry_data::block::AIR, flags::DEFAULT);
    }
}

/// Starts primed TNT in the block space at `pos`, unless the rules forbid it.
pub fn prime(level: &mut BlockWorld<'_>, pos: BlockPos, cause_id: Option<i32>) -> bool {
    let explodes = level
        .world()
        .is_none_or(|world| world.game_rules().get_bool("minecraft:tnt_explodes", true));
    if !explodes {
        return false;
    }
    // The initial hop is drawn during the block tick, before the next
    // neighbour burns, even though the entity joins after the batch.
    use glowberry_terrain::random::Rng;
    let angle = level
        .block_random()
        .map_or(0.0, |random| random.next_double() * std::f64::consts::TAU);
    level.effects.push(Effect::PrimeTnt {
        pos,
        angle,
        cause_id,
    });
    // The hiss comes from the entity, which starts at the block's floor.
    if let Some(sound) = SoundEventId::from_name("minecraft:entity.tnt.primed") {
        level.emit(Effect::Sound {
            except: None,
            sound: Sound {
                sound,
                source: Sound::BLOCKS,
                position: [
                    f64::from(pos.x) + 0.5,
                    f64::from(pos.y),
                    f64::from(pos.z) + 0.5,
                ],
                volume: 1.0,
                pitch: 1.0,
                seed: 0,
            },
        });
    }
    true
}

/// A lever or button powers its neighbours, and strongly the block it is
/// mounted on.
pub fn switch_power(state: BlockState) -> u8 {
    if state.get(POWERED) == Some(true) {
        15
    } else {
        0
    }
}

pub fn switch_strong_power(state: BlockState, towards: glowberry_data::property::Direction) -> u8 {
    if towards == holder_direction(state) {
        switch_power(state)
    } else {
        0
    }
}

/// A switch that changed tells its own neighbours and those of the block it
/// is mounted on, which it powers strongly.
pub fn notify_switch(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
    level.notify_neighbours(pos, state.block());
    level.notify_neighbours(relative(pos, holder_direction(state)), state.block());
}

pub fn switch_removed(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState, moved: bool) {
    if !moved && state.get(POWERED) == Some(true) {
        notify_switch(level, pos, state);
    }
}
