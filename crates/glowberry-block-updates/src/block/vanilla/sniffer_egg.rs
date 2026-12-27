//! Sniffer eggs need no support. Each stage waits for a scheduled tick, half
//! as long on moss.

use glowberry_data::{
    block,
    property::{Direction, HATCH},
    tags,
};
use glowberry_protocol::packets::block::LevelEvent;

use super::{Behaviour, has};
use crate::block::{Effect, Host, flags, relative};

const STAGE: u32 = 8000;
const SPREAD: i32 = 300;
/// The last of the stages, after which it hatches.
const READY: u8 = 2;

impl<W: Host> Behaviour<W> {
    pub const SNIFFER_EGG: Self = Behaviour {
        on_write: |level, pos, _, _| {
            let floor = level.block(relative(pos, Direction::Down));
            let warm = has(tags::block::SNIFFER_EGG_HATCH_BOOST, floor);
            if warm {
                level.level_event(None, LevelEvent::EGG_WARMED, pos, 0);
            }
            if let Some(rng) = level.block_random() {
                let extra = W::block_roll(rng, SPREAD) as u32;
                // A tick already waiting is left as it is.
                level.schedule_tick(pos, if warm { STAGE / 2 } else { STAGE } + extra);
            }
        },
        scheduled_tick: |level, pos, state| {
            let stage = state.get(HATCH).unwrap_or(0);
            let pitch = level.block_random().map_or(1., |rng| {
                let draw = W::block_pitch_draw(rng);
                0.9 + draw * 0.2
            });
            let cracked = state.with(HATCH, stage + 1).filter(|_| stage < READY);
            if let Some(cracked) = cracked {
                let sound = "minecraft:block.sniffer_egg.crack";
                level.play_sound(None, pos, sound, 0.7, pitch);
                level.set_block(pos, cracked, flags::DEFAULT);
                level.emit_game_event(pos, glowberry_data::game_event::BLOCK_PLACE, cracked);
                return;
            }
            let sound = "minecraft:block.sniffer_egg.hatch";
            level.play_sound(None, pos, sound, 0.7, pitch);
            level.level_event(None, LevelEvent::DESTROY_BLOCK, pos, state.0.into());
            level.set_block(pos, block::AIR, flags::DEFAULT);
            level.emit_game_event(pos, glowberry_data::game_event::BLOCK_DESTROY, state);
            level.emit(Effect::Hatch {
                pos,
                young: "minecraft:sniffer",
                count: 1,
                yaw: None,
            });
        },
        ..Behaviour::LIVE
    };
}
