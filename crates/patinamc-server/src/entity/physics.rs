//! Moving a box through the world's block collision shapes, as vanilla's
//! entity movement does for anything without step-up: each axis in turn,
//! Y first, then the larger horizontal one.

use patinamc_data::{Aabb, BlockState};
use patinamc_protocol::packets::block::BlockPos;
use smallvec::SmallVec;

use crate::world::chunk::ChunkPos;

/// Read access to blocks, so physics runs against the world or a test grid.
pub trait Terrain {
    fn block(&self, pos: BlockPos) -> BlockState;

    fn is_loaded(&self, _pos: ChunkPos) -> bool {
        true
    }

    fn navigation_revision(&self) -> u64 {
        0
    }
}

impl Terrain for crate::world::World {
    fn block(&self, pos: BlockPos) -> BlockState {
        crate::world::World::block(self, pos)
    }

    fn is_loaded(&self, pos: ChunkPos) -> bool {
        self.has_entity_chunk(pos)
    }

    fn navigation_revision(&self) -> u64 {
        crate::world::World::navigation_revision(self)
    }
}

/// The fluid in the block at `pos`: the height of its surface and whether
/// it is water (else lava).
pub fn fluid_at(terrain: &dyn Terrain, pos: BlockPos) -> Option<(f64, bool)> {
    let fluid = terrain.block(pos).data().fluid;
    if fluid.is_empty() {
        return None;
    }
    // Sources and falling fluid fill most of the block; flowing fluid less.
    let height = if fluid.is_source() || fluid.is_falling() {
        8.0 / 9.0
    } else {
        f64::from(fluid.amount()) / 9.0
    };
    let water = matches!(
        fluid.kind().name(),
        "minecraft:water" | "minecraft:flowing_water"
    );
    Some((f64::from(pos.y) + height, water))
}

/// Whether the point is under the surface of water.
pub fn in_water(terrain: &dyn Terrain, point: [f64; 3]) -> bool {
    let pos = BlockPos::new(
        point[0].floor() as i32,
        point[1].floor() as i32,
        point[2].floor() as i32,
    );
    fluid_at(terrain, pos).is_some_and(|(surface, water)| water && point[1] < surface)
}

/// Vanilla's tolerance when comparing a box with a shape.
const EPSILON: f64 = 1.0e-7;

/// How a move went.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moved {
    /// The movement actually made.
    pub delta: [f64; 3],
    /// Which axes ran into something.
    pub collided: [bool; 3],
}

impl Moved {
    /// Came down onto something.
    pub fn landed(&self, wanted_y: f64) -> bool {
        self.collided[1] && wanted_y < 0.0
    }
}

/// Every block collision box touching `area`, in world coordinates.
fn colliders(terrain: &dyn Terrain, area: &Aabb) -> SmallVec<[Aabb; 8]> {
    let lo = area.min.map(|v| (v - EPSILON).floor() as i32);
    // Fences and walls stick up past their block, so look one lower.
    let hi = area.max.map(|v| (v + EPSILON).floor() as i32);
    let mut boxes = SmallVec::new();
    for x in lo[0]..=hi[0] {
        for z in lo[2]..=hi[2] {
            for y in lo[1] - 1..=hi[1] {
                let state = terrain.block(BlockPos::new(x, y, z));
                let origin = [x, y, z].map(f64::from);
                for b in state.data().collision.boxes() {
                    let placed = Aabb {
                        min: std::array::from_fn(|i| b.min[i] + origin[i]),
                        max: std::array::from_fn(|i| b.max[i] + origin[i]),
                    };
                    if (0..3).all(|i| placed.max[i] > area.min[i] && placed.min[i] < area.max[i]) {
                        boxes.push(placed);
                    }
                }
            }
        }
    }
    boxes
}

/// How far `moving` can go along `axis` before hitting one of `boxes`.
fn clip(boxes: &[Aabb], moving: &Aabb, axis: usize, mut distance: f64) -> f64 {
    let others = [(axis + 1) % 3, (axis + 2) % 3];
    for b in boxes {
        let overlaps = others
            .iter()
            .all(|&i| b.max[i] - EPSILON > moving.min[i] && b.min[i] + EPSILON < moving.max[i]);
        if !overlaps {
            continue;
        }
        if distance > 0.0 && b.min[axis] >= moving.max[axis] - EPSILON {
            distance = distance.min(b.min[axis] - moving.max[axis]);
        } else if distance < 0.0 && b.max[axis] <= moving.min[axis] + EPSILON {
            distance = distance.max(b.max[axis] - moving.min[axis]);
        }
    }
    distance
}

fn shifted(b: &Aabb, axis: usize, by: f64) -> Aabb {
    let mut moved = *b;
    moved.min[axis] += by;
    moved.max[axis] += by;
    moved
}

/// Moves `bbox` by `delta` as far as the blocks allow.
pub fn collide(terrain: &dyn Terrain, bbox: &Aabb, delta: [f64; 3]) -> Moved {
    if delta == [0.0; 3] {
        return Moved {
            delta,
            collided: [false; 3],
        };
    }
    let swept = Aabb {
        min: std::array::from_fn(|i| bbox.min[i] + delta[i].min(0.0)),
        max: std::array::from_fn(|i| bbox.max[i] + delta[i].max(0.0)),
    };
    let boxes = colliders(terrain, &swept);
    // Y first, then whichever horizontal axis moves further, X on a tie.
    let order = if delta[0].abs() < delta[2].abs() {
        [1, 2, 0]
    } else {
        [1, 0, 2]
    };
    let mut moving = *bbox;
    let mut done = [0.0; 3];
    for axis in order {
        if delta[axis] == 0.0 {
            continue;
        }
        let allowed = clip(&boxes, &moving, axis, delta[axis]);
        moving = shifted(&moving, axis, allowed);
        done[axis] = allowed;
    }
    Moved {
        delta: done,
        collided: std::array::from_fn(|i| done[i] != delta[i]),
    }
}

/// Try a small step, clipping up before moving sideways, then settling down.
pub fn step_up(terrain: &dyn Terrain, bbox: &Aabb, delta: [f64; 3], height: f64) -> Moved {
    let mut raised = collide(terrain, bbox, [delta[0], height, delta[2]]);
    let stepped = Aabb {
        min: std::array::from_fn(|i| bbox.min[i] + raised.delta[i]),
        max: std::array::from_fn(|i| bbox.max[i] + raised.delta[i]),
    };
    let down = collide(
        terrain,
        &stepped,
        [0.0, delta[1].min(0.0) - raised.delta[1], 0.0],
    );
    raised.delta[1] += down.delta[1];
    raised.collided[1] = down.collided[1];
    raised
}

/// Whether any block collision box overlaps `bbox`.
pub fn is_stuck(terrain: &dyn Terrain, bbox: &Aabb) -> bool {
    let shrunk = Aabb {
        min: bbox.min.map(|v| v + EPSILON),
        max: bbox.max.map(|v| v - EPSILON),
    };
    !colliders(terrain, &shrunk).is_empty()
}

/// Whether the block's collision shape fills it entirely.
pub fn is_full_block(state: BlockState) -> bool {
    matches!(
        state.data().collision.boxes(),
        [b] if b.min == [0.0; 3] && b.max == [1.0; 3]
    )
}

#[cfg(test)]
pub mod tests {
    use std::collections::HashMap;

    use patinamc_data::block;

    use super::*;

    /// A few blocks in a sea of air.
    #[derive(Default)]
    pub struct Grid(pub HashMap<(i32, i32, i32), BlockState>);

    impl Terrain for Grid {
        fn block(&self, pos: BlockPos) -> BlockState {
            self.0
                .get(&(pos.x, pos.y, pos.z))
                .copied()
                .unwrap_or(block::AIR)
        }
    }

    impl Grid {
        /// A floor of `state` at `y`, 9 by 9 around the origin.
        pub fn floor(state: BlockState, y: i32) -> Self {
            let mut grid = Self::default();
            for x in -4..=4 {
                for z in -4..=4 {
                    grid.0.insert((x, y, z), state);
                }
            }
            grid
        }
    }

    #[test]
    fn falling_box_lands_on_the_floor() {
        let grid = Grid::floor(block::STONE, 63);
        let bbox = Aabb {
            min: [0.375, 64.5, 0.375],
            max: [0.625, 64.75, 0.625],
        };
        let moved = collide(&grid, &bbox, [0.0, -1.0, 0.0]);
        assert_eq!(moved.delta, [0.0, -0.5, 0.0]);
        assert!(moved.landed(-1.0));
        let wall = collide(&grid, &bbox, [0.0, -0.4, 0.0]);
        assert!(!wall.collided[1]);
    }
}
