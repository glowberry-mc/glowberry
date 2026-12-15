//! Target blocks: a projectile's hit gives a signal for a moment, stronger
//! the nearer it lands to the centre of the face.

use crate::block::Host;
use glowberry_data::{BlockState, property::POWER};
use glowberry_protocol::packets::block::BlockPos;

use super::super::set;
use crate::block::{Behaviour, BlockWorld, flags};

impl<W: Host> Behaviour<W> {
    pub const TARGET: Self = Behaviour {
        scheduled_tick: |level, pos, state| {
            if state.get(POWER) != Some(0) {
                level.set_block(pos, set(state, POWER, 0), flags::DEFAULT);
            }
        },
        // One set down still lit, with the tick that would end it lost, goes out.
        on_write: |level, pos, state, old| {
            if old.block() != state.block()
                && state.get(POWER) != Some(0)
                && !level.has_tick(pos, state.block())
            {
                let off = set(state, POWER, 0);
                level.set_block(pos, off, flags::SEND | flags::NO_RESHAPE);
            }
        },
        power: |_, _, state, _| state.get(POWER).unwrap_or(0),
        ..Behaviour::DEFAULT
    };
}

pub fn is_target(state: BlockState) -> bool {
    state.block().name() == "minecraft:target"
}

/// A projectile struck the target at `point` and lights it for `ticks`.
pub fn hit<W: Host>(
    level: &mut BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
    point: [f64; 3],
    ticks: u32,
) -> u8 {
    let off_centre: [f64; 3] = std::array::from_fn(|axis| {
        (point[axis] - f64::from([pos.x, pos.y, pos.z][axis]) - 0.5).abs()
    });
    // The axis the point sits at the edge of is the face that was hit; how
    // far out it landed is measured across the other two.
    let face = (0..3)
        .max_by(|&a, &b| off_centre[a].total_cmp(&off_centre[b]))
        .unwrap_or(1);
    let miss = (0..3)
        .filter(|&axis| axis != face)
        .map(|axis| off_centre[axis])
        .fold(0.0, f64::max);
    let power = (15.0 * ((0.5 - miss) / 0.5).clamp(0.0, 1.0))
        .ceil()
        .max(1.0) as u8;
    // A second projectile scores its own hit without changing the pulse.
    if !level.has_tick(pos, state.block()) {
        level.set_block(pos, set(state, POWER, power), flags::DEFAULT);
        level.schedule_tick(pos, ticks);
    }
    power
}
