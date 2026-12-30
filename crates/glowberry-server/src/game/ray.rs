//! Traverses a ray one block at a time and clips local shapes.

use glowberry_data::{Aabb, block as blocks, property::Direction};

use glowberry_protocol::packets::block::BlockPos;

use crate::{
    block::{self, Actor},
    entity::physics,
};

const UNIT_BOX: Aabb = Aabb {
    min: [0.0; 3],
    max: [1.0; 3],
};
const LOW_FACES: [Direction; 3] = [Direction::West, Direction::Down, Direction::North];
const HIGH_FACES: [Direction; 3] = [Direction::East, Direction::Up, Direction::South];

#[derive(PartialEq)]
enum Shape {
    Collision,
    Heavy,
    Selection,
    Visual,
    Vibration,
}

enum Fluids {
    Ignore,
    Sources,
    All,
}

pub(super) struct Ray {
    origin: [f64; 3],
    direction: [f64; 3],
    reach: f64,
}

/// Wool must cover all six slightly offset rays to silence an event.
pub(crate) fn vibration_blocked(
    world: &block::BlockView<'_>,
    from: [f64; 3],
    to: [f64; 3],
) -> bool {
    (0..6).all(|side| {
        let mut start = from;
        start[side / 2] += if side % 2 == 0 { 1e-5 } else { -1e-5 };
        Ray::between(start, to)
            .trace(world, Fluids::Ignore, Shape::Vibration)
            .is_some()
    })
}

impl Ray {
    pub(super) fn from_actor(actor: &Actor<'_>) -> Self {
        let (yaw_sin, yaw_cos) = f64::from(actor.yaw).to_radians().sin_cos();
        let (pitch_sin, pitch_cos) = f64::from(actor.pitch).to_radians().sin_cos();
        Self {
            origin: actor.eye_position(),
            direction: [-yaw_sin * pitch_cos, -pitch_sin, yaw_cos * pitch_cos],
            reach: actor.reach,
        }
    }

    pub(super) fn between(origin: [f64; 3], end: [f64; 3]) -> Self {
        Self {
            origin,
            direction: std::array::from_fn(|axis| end[axis] - origin[axis]),
            reach: 1.0,
        }
    }

    /// First exit from the border before a block hit. Shots from outside
    /// can travel back in, just like other entities.
    pub(super) fn border_exit(&self, bounds: [[f64; 2]; 2], mut until: f64) -> Option<[f64; 3]> {
        let mut exit = None;
        for (axis, [lo, hi]) in [0, 2].into_iter().zip(bounds) {
            let start = self.origin[axis];
            if start < lo || start > hi {
                return None;
            }
            let step = self.direction[axis];
            let edge = if step > 0. { hi } else { lo };
            if step != 0. && (edge - start).abs() < (step * until).abs() {
                until = (edge - start) / step;
                exit = Some((axis, if step > 0. { hi - 1e-5 } else { lo }));
            }
        }
        exit.map(|(axis, edge)| {
            let mut point = self.point(until);
            point[axis] = edge;
            point
        })
    }

    pub(super) fn hits_collision(&self, world: &block::BlockView<'_>) -> bool {
        self.trace(world, Fluids::Ignore, Shape::Collision)
            .is_some()
    }

    pub(super) fn obscured(&self, world: &block::BlockView<'_>) -> bool {
        self.trace(world, Fluids::Ignore, Shape::Visual).is_some()
    }

    /// Whether nothing but the block at `pos` stands in the way.
    pub(super) fn sees_block(&self, world: &block::BlockView<'_>, pos: BlockPos) -> bool {
        self.trace(world, Fluids::Ignore, Shape::Visual)
            .is_none_or(|(hit, ..)| hit == pos)
    }

    pub(super) fn target(
        &self,
        world: &block::BlockView<'_>,
        include_sources: bool,
    ) -> Option<(BlockPos, Direction)> {
        self.trace(
            world,
            if include_sources {
                Fluids::Sources
            } else {
                Fluids::Ignore
            },
            Shape::Selection,
        )
        .map(|(pos, face, _)| (pos, face))
    }

    /// Clip the selection ray at the first block before testing entities.
    pub(super) fn aimed_block(
        mut self,
        game: &super::Game,
        index: usize,
    ) -> Option<(BlockPos, Direction)> {
        let (pos, face, distance) = self.trace(&game.world, Fluids::Ignore, Shape::Selection)?;
        self.reach = distance;
        let end = self.point(distance);
        let area = Aabb {
            min: std::array::from_fn(|i| self.origin[i].min(end[i]) - 0.1),
            max: std::array::from_fn(|i| self.origin[i].max(end[i]) + 0.1),
        };
        let vehicle = game.players[index].controls.vehicle;
        let blocked = game
            .nearby(index, area)
            .into_iter()
            .any(|target| target.id(game) != vehicle && self.intersects(&target.bounds(game)));
        (!blocked).then_some((pos, face))
    }

    pub(super) fn boat_target(&self, world: &block::BlockView<'_>) -> Option<(BlockPos, [f64; 3])> {
        let (pos, _, distance) = self.trace(world, Fluids::All, Shape::Selection)?;
        Some((pos, self.point(distance)))
    }

    pub(super) fn collision(&self, world: &block::BlockView<'_>) -> Option<(BlockPos, f64)> {
        self.trace(world, Fluids::Ignore, Shape::Collision)
            .map(|(pos, _, time)| (pos, time))
    }

    /// A projectile starting against a face advances a thousandth of its
    /// step into the block before the impact is reported.
    pub(super) fn projectile_face(
        &self,
        world: &block::BlockView<'_>,
        fall: f64,
    ) -> Option<(BlockPos, Direction, f64)> {
        let shape = if fall > 2.5 {
            Shape::Heavy
        } else {
            Shape::Collision
        };
        self.trace(world, Fluids::Ignore, shape)
            .map(|(pos, face, time)| (pos, face, time.max(0.001)))
    }

    pub(super) fn point(&self, time: f64) -> [f64; 3] {
        std::array::from_fn(|axis| self.origin[axis] + self.direction[axis] * time)
    }

    pub(super) fn intersects(&self, bounds: &Aabb) -> bool {
        self.clip([0.0; 3], bounds).is_some()
    }

    pub(super) fn entry(&self, bounds: &Aabb) -> Option<f64> {
        let (time, _) = self.clip([0.0; 3], bounds)?;
        (time > 0.0).then_some(time)
    }

    /// Projectile hits allow a small overhang across each face.
    /// Expanding the whole box would also move the impact along the ray.
    pub(super) fn projectile_entry(&self, bounds: &Aabb) -> Option<f64> {
        const EDGE: f64 = 1e-7;
        let mut first = self.reach;
        for axis in 0..3 {
            let step = self.direction[axis];
            if step.abs() <= EDGE {
                continue;
            }
            let face = if step > 0.0 {
                bounds.min[axis]
            } else {
                bounds.max[axis]
            };
            let time = (face - self.origin[axis]) / step;
            if time > 0.0
                && time < first
                && (0..3).all(|i| {
                    let at = self.origin[i] + self.direction[i] * time;
                    i == axis || (bounds.min[i] - EDGE < at && at < bounds.max[i] + EDGE)
                })
            {
                first = time;
            }
        }
        (first < self.reach).then_some(first)
    }

    /// Where this first meets one of a block's boxes.
    pub(super) fn meets(&self, pos: BlockPos, boxes: &[Aabb]) -> Option<([f64; 3], Direction)> {
        let corner = [pos.x, pos.y, pos.z].map(f64::from);
        boxes
            .iter()
            .filter_map(|bounds| self.clip(corner, bounds))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(time, face)| (self.point(time), face))
    }

    fn trace(
        &self,
        world: &block::BlockView<'_>,
        fluids: Fluids,
        shape: Shape,
    ) -> Option<(BlockPos, Direction, f64)> {
        let mut cell = self.origin.map(|value| value.floor() as i32);
        let mut crossings = [f64::INFINITY; 3];
        let stride = self.direction.map(|step| step.abs().recip());
        let signs = self.direction.map(|step| if step < 0.0 { -1 } else { 1 });
        for axis in 0..3 {
            if self.direction[axis] != 0.0 {
                let boundary = cell[axis] + i32::from(signs[axis] > 0);
                crossings[axis] = (f64::from(boundary) - self.origin[axis]) / self.direction[axis];
            }
        }
        loop {
            let [x, y, z] = cell;
            let pos = BlockPos::new(x, y, z);
            let state = world.block(pos);
            let fluid = state.data().fluid;
            // The block data currently supplies collision boxes. Powder snow
            // has no ordinary collision but is fully selectable.
            let mut snow = UNIT_BOX;
            let mut boxes = if shape == Shape::Vibration {
                if glowberry_data::tags::block::OCCLUDES_VIBRATION_SIGNALS.contains(state.block().0)
                {
                    std::slice::from_ref(&UNIT_BOX)
                } else {
                    &[][..]
                }
            } else if shape == Shape::Visual {
                let name = state.block().name();
                if name.ends_with("glass")
                    || name.ends_with("glass_pane")
                    || name.ends_with("_bars")
                    || name.ends_with("copper_grate")
                {
                    &[][..]
                } else if matches!(state, blocks::MUD | blocks::SOUL_SAND) {
                    std::slice::from_ref(&UNIT_BOX)
                } else if state.block() == blocks::SNOW.block() {
                    snow.max[1] =
                        f64::from(state.get(glowberry_data::property::LAYERS).unwrap()) / 8.;
                    std::slice::from_ref(&snow)
                } else {
                    state.data().collision.boxes()
                }
            } else if shape == Shape::Heavy
                && world
                    .world()
                    .is_some_and(|w| w.block_rules.landing(state) == block::LandingRule::Powder)
            {
                snow.max[1] = f64::from(0.9_f32);
                std::slice::from_ref(&snow)
            } else if shape == Shape::Selection && state == blocks::POWDER_SNOW {
                std::slice::from_ref(&UNIT_BOX)
            } else {
                state.data().collision.boxes()
            };
            let origin = cell.map(f64::from);
            let solid = if shape == Shape::Vibration {
                origin
            } else if shape == Shape::Selection
                && let Some(shifted) = state.data().shifted_outline_origin(cell)
            {
                boxes = state.outline().boxes();
                shifted
            } else {
                state.data().shape_origin(cell)
            };
            let mut best = boxes
                .iter()
                .filter_map(|bounds| {
                    let mut bounds = *bounds;
                    if shape == Shape::Visual
                        && glowberry_data::tags::block::FENCES.contains(state.block().0)
                    {
                        bounds.max[1] = 1.;
                    }
                    self.clip(solid, &bounds)
                })
                .min_by(|a, b| a.0.total_cmp(&b.0));
            if match fluids {
                Fluids::Ignore => false,
                Fluids::Sources => fluid.is_source(),
                Fluids::All => !fluid.is_empty(),
            } {
                let above = world
                    .block(block::relative(pos, Direction::Up))
                    .data()
                    .fluid;
                let mut shape = UNIT_BOX;
                shape.max[1] = f64::from(physics::fluid_level(fluid, above));
                if let Some(liquid) = self.clip(origin, &shape)
                    && best.is_none_or(|solid| liquid.0 < solid.0)
                {
                    best = Some(liquid);
                }
            }
            if let Some((time, face)) = best {
                return Some((pos, face, time));
            }
            // Ties advance Z, then Y, then X, as on a grid edge in vanilla.
            let axis = (0..3)
                .rev()
                .min_by(|&a, &b| crossings[a].total_cmp(&crossings[b]))
                .unwrap();
            if crossings[axis] > self.reach {
                return None;
            }
            cell[axis] += signs[axis];
            crossings[axis] += stride[axis];
        }
    }

    fn clip(&self, block: [f64; 3], shape: &Aabb) -> Option<(f64, Direction)> {
        let mut entry = f64::NEG_INFINITY;
        let mut exit = self.reach;
        let mut face = Direction::Up;
        for axis in 0..3 {
            let low = block[axis] + shape.min[axis];
            let high = block[axis] + shape.max[axis];
            let eye = self.origin[axis];
            let velocity = self.direction[axis];
            if velocity == 0.0 {
                if eye < low || eye > high {
                    return None;
                }
                continue;
            }
            let a = (low - eye) / velocity;
            let b = (high - eye) / velocity;
            if a.min(b) > entry {
                entry = a.min(b);
                face = if velocity > 0.0 {
                    LOW_FACES[axis]
                } else {
                    HIGH_FACES[axis]
                };
            }
            exit = exit.min(a.max(b));
        }
        // Only just touching something at its very end isn't a hit.
        if exit <= 0.0 || entry > exit || entry >= self.reach {
            return None;
        }
        if entry < 0.0 {
            let axis = (0..3)
                .max_by(|&a, &b| self.direction[a].abs().total_cmp(&self.direction[b].abs()))
                .unwrap();
            face = if self.direction[axis] > 0.0 {
                LOW_FACES[axis]
            } else {
                HIGH_FACES[axis]
            };
        }
        Some((entry.max(0.0), face))
    }
}
