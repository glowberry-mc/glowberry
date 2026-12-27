//! Drain connected water in face order. Each removal immediately updates
//! neighbours, including the sponge itself while it is still dry.

use crate::block::Host;
use std::collections::VecDeque;

use glowberry_data::{BlockState, block, property::WATERLOGGED};
use glowberry_protocol::packets::block::{BlockPos, DIRECTIONS_3D};

use super::{Behaviour, BlockWorld, flags, relative};
use crate::block::Effect;

impl<W: Host> Behaviour<W> {
    pub const SPONGE: Self = Behaviour {
        on_write: |level, pos, state, _| absorb(level, pos, state),
        neighbour_changed: absorb,
        ..Behaviour::DEFAULT
    };
}

impl<W: Host> Behaviour<W> {
    pub const WET_SPONGE: Self = Behaviour {
        on_write: |level, pos, _, _| {
            if level.blocks().water_evaporates() {
                level.set_block(pos, block::SPONGE, flags::DEFAULT);
                level.level_event(None, 2009, pos, 0);
                let pitch = level
                    .block_random()
                    .map_or(0.7, |rng| 0.7 * (1.0 + 0.2 * W::block_pitch_draw(rng)));
                level.play_sound(None, pos, "minecraft:block.wet_sponge.dries", 1.0, pitch);
            }
        },
        ..Behaviour::DEFAULT
    };
}

fn absorb<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, _: BlockState) {
    let mut queue = VecDeque::from([(pos, 0)]);
    let mut drained = 0;
    'search: while let Some((at, distance)) = queue.pop_front() {
        for face in DIRECTIONS_3D {
            let next = relative(at, face);
            let state = level.block(next);
            if !state.data().fluid.is_water() {
                continue;
            }
            let dry = if let Some(dry) = state.with(WATERLOGGED, false) {
                dry
            } else if state.block() == block::WATER.block()
                || state.block() == block::BUBBLE_COLUMN.block()
            {
                block::AIR
            } else if matches!(
                state.block().name(),
                "minecraft:kelp"
                    | "minecraft:kelp_plant"
                    | "minecraft:seagrass"
                    | "minecraft:tall_seagrass"
            ) {
                level.effects.push(Effect::Drops { pos: next, state });
                block::AIR
            } else {
                continue;
            };
            if level.set_block(next, dry, flags::DEFAULT) {
                if dry != block::AIR && !super::survives(level, next, dry) {
                    level.break_unsupported(next);
                }
                drained += 1;
                if drained == 64 {
                    break 'search;
                }
                if distance < 5 {
                    queue.push_back((next, distance + 1));
                }
            }
        }
    }
    if drained != 0 {
        // Only the drained blocks notify neighbours.
        level.set_block(pos, block::WET_SPONGE, flags::SEND);
        level.play_sound(None, pos, "minecraft:block.sponge.absorb", 1.0, 1.0);
    }
}
