//! Daylight detectors: a signal from the sky light above, less what the
//! hour and the weather take, and scaled by how high the sun stands.

use std::f32::consts::{PI, TAU};

use patinamc_data::{
    BlockState, block,
    property::{INVERTED, POWER},
};
use patinamc_protocol::packets::block::BlockPos;

use super::super::set;
use crate::{
    block::{Behaviour, BlockWorld, flags},
    world::sky,
};

pub static DETECTOR: Behaviour = Behaviour {
    power: |_, _, state, _| state.get(POWER).unwrap_or(0),
    ..Behaviour::DEFAULT
};

pub fn is_detector(state: BlockState) -> bool {
    state.block() == block::DAYLIGHT_DETECTOR.block()
}

/// Reads the sky and sets the detector's signal to match.
pub fn measure(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
    let Some(world) = level.world() else {
        return;
    };
    let mut signal = i32::from(world.sky_light(pos)) - i32::from(world.sky_darken());
    if state.get(INVERTED) == Some(true) {
        signal = 15 - signal;
    } else if signal > 0 {
        // The sun counts for a little more than its true height: its angle
        // is pulled a fifth of the way back to noon first.
        let angle = sky::sun_angle(world.day_time());
        let noon = if angle < PI { 0.0 } else { TAU };
        let angle = angle + (noon - angle) * 0.2;
        signal = (signal as f32 * angle.cos()).round() as i32;
    }
    let signal = signal.clamp(0, 15) as u8;
    if state.get(POWER) != Some(signal) {
        level.set_block(pos, set(state, POWER, signal), flags::DEFAULT);
    }
}
