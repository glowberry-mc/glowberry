use glowberry_block_updates::scheduled::TickStorage;
use glowberry_data::{
    BlockState, block,
    property::{AGE, Direction, THICKNESS, Thickness, VERTICAL_DIRECTION, VerticalDirection},
    tags,
};
use glowberry_protocol::packets::block::{BlockPos, LevelEvent};

use super::{Behaviour, BlockWorld, flags};
use crate::block::{Actor, relative};

pub(super) static POWDER_SNOW: Behaviour = Behaviour {
    interior_effect: Some(|_| {
        Some(crate::block::InsideEffect {
            shape: glowberry_data::Aabb {
                min: [0.; 3],
                max: [1.; 3],
            },
            action: crate::block::InsideAction::MeltOnShot(|level, pos| {
                if level
                    .world()
                    .is_none_or(|world| world.game_rules().get_bool("minecraft:mob_griefing", true))
                    && level.clear_block(pos)
                {
                    level.emit_break(pos, block::POWDER_SNOW);
                }
            }),
        })
    }),
    ..Behaviour::DEFAULT
};

pub static ICE: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Ice,
    after_break: mined,
    random_tick: |level, pos, state, _| {
        if level
            .world()
            .is_some_and(|world| world.block_light(pos) + state.data().light_block > 11)
        {
            let melted = if level.blocks().water_evaporates() {
                block::AIR
            } else {
                block::WATER
            };
            level.set_block(pos, melted, flags::DEFAULT);
        }
    },
    ..Behaviour::DEFAULT
};

pub static FROSTED_ICE: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::FrostedIce,
    after_break: mined,
    ..Behaviour::DEFAULT
};

/// Mining clears the ice first. Only supported ice leaves a source behind.
fn mined(level: &mut BlockWorld<'_>, pos: BlockPos, _: BlockState, actor: &Actor<'_>) {
    if level.blocks().water_evaporates()
        || crate::enchantments::list(actor.main_hand, false)
            .iter()
            .any(|e| tags::enchantment::PREVENTS_ICE_MELTING.contains(e.id as u32))
    {
        return;
    }
    let below = level.block(relative(pos, Direction::Down));
    if below.data().stops_movement()
        || below.block() == block::WATER.block()
        || below.block() == block::LAVA.block()
        || below.block() == block::BUBBLE_COLUMN.block()
    {
        level.set_block(pos, block::WATER, flags::DEFAULT);
    }
}

const CRACK_DELAY: u32 = 24;

pub(crate) fn upwards_icicle_tip(state: BlockState) -> bool {
    state.block() == block::ICICLE.block()
        && state.get(VERTICAL_DIRECTION) == Some(VerticalDirection::Up)
        && state.get(THICKNESS) == Some(Thickness::Tip)
}

pub(crate) fn crack_ice(level: &mut BlockWorld<'_>, pos: BlockPos) {
    let ice = block::BRITTLE_ICE.block();
    let state = level.block(pos);
    if state.block() != ice
        || level
            .blocks()
            .world()
            .is_some_and(|world| world.has_block_tick(pos, ice))
    {
        return;
    }
    if crack(level, pos, state) {
        for face in [
            Direction::Down,
            Direction::Up,
            Direction::North,
            Direction::South,
            Direction::West,
            Direction::East,
        ] {
            let at = relative(pos, face);
            let adjacent = level.block(at);
            if adjacent.block() == ice && !crack(level, at, adjacent) {
                level.schedule_tick(at, CRACK_DELAY);
            }
        }
    }
    level.schedule_tick_as(pos, ice, CRACK_DELAY, 0);
}

/// Returns true once the slab of ice breaks.
fn crack(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) -> bool {
    let age = state.get(AGE).unwrap();
    if let Some(next) = state.with(AGE, age + 1) {
        level.set_block(pos, next, flags::SEND);
        level.emit_machine_event(pos, glowberry_data::game_event::BLOCK_CHANGE);
        level.play_sound(None, pos, "minecraft:block.brittle_ice.crack", 1.0, 1.0);
        if age == 0 {
            level.level_event(None, 2014, pos, i32::from(state.id()));
        }
        false
    } else {
        level.level_event(None, LevelEvent::DESTROY_BLOCK, pos, i32::from(state.id()));
        level.clear_block(pos);
        level.emit_machine_event(pos, glowberry_data::game_event::BLOCK_DESTROY);
        true
    }
}
