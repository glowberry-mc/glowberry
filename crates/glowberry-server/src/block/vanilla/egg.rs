//! Turtle eggs crack on sand, mostly in the last hour before dawn.

use super::{Behaviour, BlockWorld, flags};
use crate::block::Effect;
use glowberry_data::{
    BlockState, block,
    property::{EGGS, HATCH},
    tags,
};
use glowberry_protocol::packets::block::{BlockPos, LevelEvent};

pub(in crate::block::vanilla) static EGG: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::TurtleEgg,
    random_tick: |level, pos, state, rng| {
        let Some(world) = level.world() else {
            return;
        };
        let certain = !world.dimension().has_fixed_time()
            && glowberry_block_updates::sky::eggs_ripen(world.day_time());
        if !on_sand(level, pos) || !(certain || rng.below(500) == 0) {
            return;
        }
        let pitch = 0.9 + rng.next_f32() * 0.2;
        let stage = state.get(HATCH).unwrap_or(0);
        if let Some(cracked) = state.with(HATCH, stage + 1).filter(|_| stage < 2) {
            level.play_sound(None, pos, "minecraft:entity.turtle.egg_crack", 0.7, pitch);
            level.set_block(pos, cracked, flags::SEND);
            return;
        }
        level.play_sound(None, pos, "minecraft:entity.turtle.egg_hatch", 0.7, pitch);
        level.set_block(pos, block::AIR, flags::DEFAULT);
        level.emit(Effect::Hatch {
            pos,
            young: "minecraft:turtle",
            count: state.get(EGGS).unwrap_or(1),
            yaw: None,
        });
    },
    ..Behaviour::TURTLE_EGG
};

fn on_sand(level: &BlockWorld<'_>, pos: BlockPos) -> bool {
    let below = level.block(BlockPos::new(pos.x, pos.y - 1, pos.z));
    tags::block::SAND.contains(below.block().0)
}

/// Loses one egg under somebody's feet. The rest of the clutch survives.
pub fn trample(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
    let eggs = state.get(EGGS).unwrap_or(1);
    let left = state.with(EGGS, eggs.saturating_sub(1));
    crack(level, pos, left.filter(|_| eggs > 1).unwrap_or(block::AIR));
    level.level_event(None, LevelEvent::DESTROY_BLOCK, pos, i32::from(state.id()));
}

/// The whole clutch goes at once.
pub fn crush(level: &mut BlockWorld<'_>, pos: BlockPos) {
    crack(level, pos, block::AIR);
}

fn crack(level: &mut BlockWorld<'_>, pos: BlockPos, left: BlockState) {
    let pitch = 0.9 + level.world_mut().map_or(0.5, |w| w.rng.next_f32()) * 0.2;
    level.play_sound(None, pos, "minecraft:entity.turtle.egg_break", 0.7, pitch);
    level.set_block(pos, left, flags::DEFAULT);
}
