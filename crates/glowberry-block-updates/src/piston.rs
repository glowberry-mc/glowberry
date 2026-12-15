//! Collision shapes in world coordinates during a piston stroke.
use glowberry_data::{
    Aabb, block,
    property::{EXTENDED, FACING, SHORT},
};
use glowberry_protocol::packets::block::BlockPos;

use super::MovingBlock;
use crate::block::DirectionExt;

impl MovingBlock {
    pub(crate) fn direction(self) -> (usize, f64) {
        let step = self.facing.step();
        let axis = step.iter().position(|&d| d != 0).unwrap();
        (
            axis,
            f64::from(step[axis]) * if self.extending { 1. } else { -1. },
        )
    }

    pub(crate) fn travelling(self, pos: BlockPos) -> impl Iterator<Item = Aabb> {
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

    pub(crate) fn collision(self, pos: BlockPos) -> impl Iterator<Item = Aabb> {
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
