//! Power sources and consumers with one rule each: the redstone block, the
//! lamp, levers and buttons.

use crate::block::{DirectionExt, Host};
use glowberry_data::{
    BlockState, SoundEventId,
    property::{Direction, ENABLED, FACING, LIT, POWERED},
};
use glowberry_protocol::packets::block::{BlockPos, Sound};

use super::super::{holder_direction, set};
use crate::block::{Behaviour, BlockWorld, Effect, flags, relative};

impl<W: Host> Behaviour<W> {
    pub const REDSTONE_BLOCK: Self = Behaviour {
        power: |_, _, _, _| 15,
        ..Behaviour::DEFAULT
    };

    /// Lamps light at once and go out four ticks after losing power, which
    /// hides flicker.
    pub const LAMP: Self = Behaviour {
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
    pub const TNT: Self = Behaviour {
        projectile_hit: Some(|level, pos, _, hit| {
            if hit.burning && hit.may_break && prime(level, pos, hit.shooter) {
                level.set_block(pos, glowberry_data::block::AIR, flags::DEFAULT);
            }
        }),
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
}

pub fn ignite<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos) {
    if prime(level, pos, None) {
        level.set_block(pos, glowberry_data::block::AIR, flags::DEFAULT);
    }
}

/// Starts primed TNT in the block space at `pos`, unless the rules forbid it.
pub fn prime<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, cause_id: Option<i32>) -> bool {
    let explodes = level.world().is_none_or(|world| world.tnt_explodes());
    if !explodes {
        return false;
    }
    // The initial hop is drawn during the block tick, before the next
    // neighbour burns, even though the entity joins after the batch.
    let angle = level.world_mut().map_or(0.0, W::tnt_angle);
    level.effects.push(Effect::PrimeTnt {
        pos,
        angle,
        cause_id,
    });
    // Nobody answers for what a neighbour's power or fire set off.
    let event = glowberry_data::game_event::PRIME_FUSE;
    if cause_id.is_some() {
        level.emit_game_event(pos, event, level.block(pos));
    } else {
        level.emit_machine_event(pos, event);
    }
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
pub fn notify_switch<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    let front = holder_direction(state);
    let frame = level
        .rules
        .experimental
        .then(|| crate::block::orientation::Frame {
            front,
            up: if front.is_horizontal() {
                Direction::Up
            } else {
                state.get(FACING).unwrap_or(Direction::North)
            },
        });
    level.fan(pos, state.block(), None, frame);
    level.fan(relative(pos, front), state.block(), None, frame);
}

pub fn switch_removed<W: Host>(
    level: &mut BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
    moved: bool,
) {
    if !moved && state.get(POWERED) == Some(true) {
        notify_switch(level, pos, state);
    }
}

const DELAY: u32 = 4;
impl<W: Host> Behaviour<W> {
    pub const DISPENSER: Self = Behaviour {
        neighbour_changed: |level, pos, state| {
            let powered = level.is_powered(pos) || level.is_powered(relative(pos, Direction::Up));
            let triggered = state.get_str("triggered") == Some("true");
            if powered == triggered {
                return;
            }
            if powered {
                level.schedule_tick(pos, DELAY);
            }
            let value = if powered { "true" } else { "false" };
            if let Some(next) = state.with_str("triggered", value) {
                level.set_block(pos, next, flags::SEND);
            }
        },
        scheduled_tick: W::dispense,
        ..Self::LOOKING_AWAY
    };

    pub const BULB: Self = Behaviour {
        comparator_output: |_, _, state, _| 15 * u8::from(state.get(LIT) == Some(true)),
        on_write: |level, pos, state, old| {
            if old.block() != state.block() {
                power(level, pos, state);
            }
        },
        neighbour_changed: power,
        ..Behaviour::DEFAULT
    };
}
fn power<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    let powered = level.is_powered(pos);
    if state.get(POWERED) == Some(powered) {
        return;
    }
    let mut next = set(state, POWERED, powered);
    if powered {
        let lit = state.get(LIT) != Some(true);
        next = set(next, LIT, lit);
        let sound = if lit {
            "minecraft:block.copper_bulb.turn_on"
        } else {
            "minecraft:block.copper_bulb.turn_off"
        };
        level.play_sound(None, pos, sound, 1.0, 1.0);
    }
    level.set_block(pos, next, flags::DEFAULT);
}

impl<W: Host> Behaviour<W> {
    /// Hoppers point into the block clicked, or down when clicked from above
    /// or below.
    pub const HOPPER: Self = Behaviour {
        placement: |context, block| {
            let into = match context.face().opposite() {
                Direction::Up => Direction::Down,
                into => into,
            };
            let enabled = !context.level.is_powered(context.pos());
            Some(set(
                set(block.default_state(), FACING, into),
                ENABLED,
                enabled,
            ))
        },
        neighbour_changed: super::hopper_changed,
        on_write: |level, pos, state, old| {
            if old.block() != state.block() {
                super::hopper_changed(level, pos, state);
            }
        },
        ..Behaviour::DEFAULT
    };
}

impl<W: Host> Behaviour<W> {
    pub const CRAFTER: Self = Behaviour {
        placement: |context, block| {
            use Direction::*;
            use glowberry_data::property::{FaceAlignment::*, ORIENTATION, TRIGGERED};
            let alignment = match (context.look_nearest().opposite(), context.look_horizontal()) {
                (North, _) => NorthUp,
                (South, _) => SouthUp,
                (West, _) => WestUp,
                (East, _) => EastUp,
                (Up, North) => UpNorth,
                (Up, South) => UpSouth,
                (Up, East) => UpEast,
                (Up, West) => UpWest,
                (Down, North) => DownSouth,
                (Down, South) => DownNorth,
                (Down, East) => DownWest,
                (Down, West) => DownEast,
                _ => unreachable!(),
            };
            let state = set(block.default_state(), ORIENTATION, alignment);
            Some(set(
                state,
                TRIGGERED,
                context.level.is_powered(context.pos()),
            ))
        },
        on_write: |level, pos, state, old| {
            if old.block() != state.block()
                && state.get(glowberry_data::property::TRIGGERED) == Some(true)
            {
                level.schedule_tick(pos, DELAY);
            }
        },
        neighbour_changed: |level, pos, state| {
            use glowberry_data::property::{CRAFTING, TRIGGERED};
            let powered = level.is_powered(pos);
            if state.get(TRIGGERED) == Some(powered) {
                return;
            }
            let mut next = set(state, TRIGGERED, powered);
            if powered {
                level.schedule_tick(pos, DELAY);
            } else {
                next = set(next, CRAFTING, false);
            }
            level.set_block(pos, next, flags::SEND);
        },
        scheduled_tick: W::dispense,
        ..Self::DEFAULT
    };
}
