//! Pressure plates: pressed by what stands on them, and checked again every
//! so often until it has gone.

use crate::block::Host;
use glowberry_data::{
    Aabb, BlockState,
    property::{Direction, POWER, POWERED},
};
use glowberry_protocol::packets::block::BlockPos;

use crate::block::{Behaviour, BlockWorld, Felt, flags, relative};

impl<W: Host> Behaviour<W> {
    pub const PLATE: Self = Behaviour {
        scheduled_tick: |level, pos, state| {
            if signal(state) > 0 {
                check(level, pos, state);
            }
        },
        after_replacement: |level, pos, state, moved| {
            if !moved && signal(state) > 0 {
                notify(level, pos, state);
            }
        },
        power: |_, _, state, _| signal(state),
        strong_power: |_, _, state, towards| {
            if towards == Direction::Down {
                signal(state)
            } else {
                0
            }
        },
        ..Self::PRESSURE_PLATE
    };
}

pub fn is_plate(state: BlockState) -> bool {
    state.block().name().ends_with("_pressure_plate")
}

fn signal(state: BlockState) -> u8 {
    match state.get(POWER) {
        Some(power) => power,
        None => 15 * u8::from(state.get(POWERED) == Some(true)),
    }
}

/// The most entities a weighted plate tells apart.
fn capacity(state: BlockState) -> Option<u32> {
    match state.block().name() {
        "minecraft:light_weighted_pressure_plate" => Some(15),
        "minecraft:heavy_weighted_pressure_plate" => Some(150),
        _ => None,
    }
}

/// Stone plates only feel players and mobs.
fn living_only(state: BlockState) -> bool {
    matches!(
        state.block().name(),
        "minecraft:stone_pressure_plate" | "minecraft:polished_blackstone_pressure_plate"
    )
}

fn sound_set(state: BlockState) -> &'static str {
    let name = state.block().name();
    if capacity(state).is_some() {
        "metal"
    } else if living_only(state) {
        "stone"
    } else if name.contains("bamboo") {
        "bamboo_wood"
    } else if name.contains("cherry") {
        "cherry_wood"
    } else if name.contains("crimson") || name.contains("warped") {
        "nether_wood"
    } else {
        "wooden"
    }
}

/// The signal for what is on the plate now.
fn measure<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, state: BlockState) -> u8 {
    let [x, y, z] = [pos.x, pos.y, pos.z].map(f64::from);
    let area = Aabb {
        min: [x + 0.0625, y, z + 0.0625],
        max: [x + 0.9375, y + 0.25, z + 0.9375],
    };
    match capacity(state) {
        Some(capacity) => {
            let count = level.entities_in(&area, Felt::Anything).min(capacity);
            (count * 15).div_ceil(capacity) as u8
        }
        None => {
            let felt = match living_only(state) {
                true => Felt::Living,
                false => Felt::Anything,
            };
            15 * u8::from(level.entities_in(&area, felt) > 0)
        }
    }
}

fn notify<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    level.notify_neighbours(pos, state.block());
    level.notify_neighbours(relative(pos, Direction::Down), state.block());
}

/// Something is inside the plate's block: an idle plate looks at once.
pub fn stepped_on<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    if signal(state) == 0 {
        check(level, pos, state);
    }
}

fn check<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    let before = signal(state);
    let now = measure(level, pos, state);
    if now != before {
        let next = match state.with(POWER, now) {
            Some(next) => next,
            None => state.with(POWERED, now > 0).unwrap_or(state),
        };
        level.set_block(pos, next, flags::SEND);
        notify(level, pos, state);
    }
    if (now > 0) != (before > 0) {
        use glowberry_data::game_event::{BLOCK_ACTIVATE, BLOCK_DEACTIVATE};
        level.emit_game_event(
            pos,
            if now > 0 {
                BLOCK_ACTIVATE
            } else {
                BLOCK_DEACTIVATE
            },
            state,
        );
        let click = if now > 0 { "click_on" } else { "click_off" };
        let sound = format!(
            "minecraft:block.{}_pressure_plate.{click}",
            sound_set(state)
        );
        level.play_sound(None, pos, &sound, 1.0, 1.0);
    }
    if now > 0 {
        let delay = if capacity(state).is_some() { 10 } else { 20 };
        level.schedule_tick(pos, delay);
    }
}
