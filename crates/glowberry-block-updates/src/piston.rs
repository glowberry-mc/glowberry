//! Collision shapes in world coordinates during a piston stroke.
use glowberry_data::{
    Aabb, block,
    property::{EXTENDED, FACING, SHORT},
};
use glowberry_protocol::packets::block::BlockPos;

use glowberry_data::{BlockState, property::Direction};
/// The six directions as vanilla numbers them in NBT and block events.
pub const DIRECTION_IDS: [Direction; 6] = [
    Direction::Down,
    Direction::Up,
    Direction::North,
    Direction::South,
    Direction::West,
    Direction::East,
];

/// A block a piston is carrying into this position, or the piston's own
/// head or base on the way.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MovingBlock {
    /// What arrives.
    pub state: BlockState,
    /// The way the piston faces, which a retraction moves against.
    pub facing: Direction,
    pub extending: bool,
    /// Part of the piston itself rather than a block it moves.
    pub source: bool,
    /// Half blocks travelled so far. At two it arrives on its next tick.
    pub steps: u8,
    /// Progress at load or at the start of the most recent advance.
    pub saved_steps: u8,
    /// The game tick it last advanced on, as far as the low bits tell.
    pub ticked: u32,
}

use crate::block::DirectionExt;

impl MovingBlock {
    pub fn direction(self) -> (usize, f64) {
        let step = self.facing.step();
        let axis = step.iter().position(|&d| d != 0).unwrap();
        (
            axis,
            f64::from(step[axis]) * if self.extending { 1. } else { -1. },
        )
    }

    pub fn travelling(self, pos: BlockPos) -> impl Iterator<Item = Aabb> {
        let (axis, sign) = self.direction();
        let mut origin = [pos.x, pos.y, pos.z].map(f64::from);
        origin[axis] += sign * (f64::from(self.steps) * 0.5 - 1.);
        let state = if self.source {
            // The rod shortens as the head passes through the base.
            block::PISTON_HEAD
                .with(FACING, self.facing)
                .unwrap()
                .with(
                    SHORT,
                    if self.extending {
                        self.steps < 2
                    } else {
                        self.steps > 0
                    },
                )
                .unwrap()
        } else {
            self.state
        };
        state
            .data()
            .collision
            .boxes()
            .iter()
            .map(move |b| translate(b, origin))
    }

    pub fn collision(self, pos: BlockPos) -> impl Iterator<Item = Aabb> {
        let base = (self.source && !self.extending)
            .then(|| self.state.with(EXTENDED, true).unwrap_or(self.state));
        let origin = [pos.x, pos.y, pos.z].map(f64::from);
        base.into_iter()
            .flat_map(|s| s.data().collision.boxes())
            .map(move |b| translate(b, origin))
            .chain(self.travelling(pos))
    }
}

fn translate(b: &Aabb, origin: [f64; 3]) -> Aabb {
    Aabb {
        min: std::array::from_fn(|i| b.min[i] + origin[i]),
        max: std::array::from_fn(|i| b.max[i] + origin[i]),
    }
}
