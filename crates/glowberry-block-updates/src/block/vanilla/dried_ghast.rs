//! Dried ghasts soak in water or dry out again a stage at a time. A random
//! tick starts each stage, so a dry one at rest costs nothing.

use glowberry_data::{
    BlockState, block, game_event,
    property::{Direction, FACING, HYDRATION, WATERLOGGED},
};

use super::Behaviour;
use crate::block::{Effect, Host, flags};

const STAGE: u32 = 5000;
/// The last of the stages, after which water brings it to life.
const SOAKED: u8 = 3;

const SOAKING: &str = "minecraft:block.dried_ghast.place_in_water";

fn wet(state: BlockState) -> bool {
    state.get(WATERLOGGED) == Some(true)
}

impl<W: Host> Behaviour<W> {
    pub const DRIED_GHAST: Self = Behaviour {
        after_place: |level, pos, state| {
            let sound = if wet(state) {
                SOAKING
            } else {
                "minecraft:block.dried_ghast.place"
            };
            level.play_sound(None, pos, sound, 1., 1.);
        },
        waterlogged: |level, pos| level.play_sound(None, pos, SOAKING, 1., 1.),
        random_tick: |level, pos, state, _| {
            if wet(state) || state.get(HYDRATION) != Some(0) {
                // A stage already under way keeps its time.
                level.schedule_tick(pos, STAGE);
            }
        },
        scheduled_tick: |level, pos, state| {
            let stage = state.get(HYDRATION).unwrap_or(0);
            if !wet(state) {
                if let Some(drier) = stage.checked_sub(1).and_then(|s| state.with(HYDRATION, s)) {
                    level.set_block(pos, drier, flags::DEFAULT);
                    level.emit_game_event(pos, game_event::BLOCK_CHANGE, drier);
                }
                return;
            }
            if stage < SOAKED
                && let Some(wetter) = state.with(HYDRATION, stage + 1)
            {
                let sound = "minecraft:block.dried_ghast.transition";
                level.play_sound(None, pos, sound, 1., 1.);
                level.set_block(pos, wetter, flags::DEFAULT);
                level.emit_game_event(pos, game_event::BLOCK_CHANGE, wetter);
                return;
            }
            level.set_block(pos, block::WATER, flags::DEFAULT);
            level.emit(Effect::Hatch {
                pos,
                young: "minecraft:happy_ghast",
                count: 1,
                yaw: Some(match state.get(FACING) {
                    Some(Direction::North) => 180.,
                    Some(Direction::West) => 90.,
                    Some(Direction::East) => -90.,
                    _ => 0.,
                }),
            });
        },
        ..Self::HORIZONTAL_AWAY
    };
}
