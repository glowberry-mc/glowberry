//! Track geometry and velocity. The standard cart projects its position onto a
//! single segment per tick. The experiment spends the remaining distance on
//! successive segments and records their endpoints for the client.
use super::{Cart, Kind};
use crate::{
    block::{DirectionExt, rails, relative},
    entity::{
        mob::block_at,
        physics::{self, Terrain},
    },
};
use glowberry_data::{Aabb, BlockState, block, property::POWERED};
use glowberry_protocol::packets::{block::BlockPos, play::CartStep};
use smallvec::SmallVec;

const GRADE: f64 = 1. / 128.;
const EDGE: f64 = 1e-5_f32 as f64;

#[derive(Default)]
pub struct Passage {
    pub activator: Option<bool>,
    pub detectors: SmallVec<[BlockPos; 2]>,
    pub impact: bool,
    pub contacts: u8,
}

struct Track {
    at: BlockPos,
    state: BlockState,
    ends: [[f64; 3]; 2],
}

impl Track {
    fn under(world: &dyn Terrain, pos: [f64; 3], height: f64) -> Option<Self> {
        let here = block_at(pos);
        let below = BlockPos::new(here.x, here.y - 1, here.z);
        let at = if rails::is_rail(world.block(below)) {
            below
        } else {
            here
        };
        let state = world.block(at);
        if !rails::is_rail(state) {
            return None;
        }
        let ends = rails::ends(state).map(|side| {
            let [dx, _, dz] = side.step();
            [
                f64::from(at.x) + 0.5 * f64::from(dx + 1),
                f64::from(at.y) + height + f64::from(u8::from(rails::rise(state) == Some(side))),
                f64::from(at.z) + 0.5 * f64::from(dz + 1),
            ]
        });
        Some(Self { at, state, ends })
    }

    fn project(&self, p: [f64; 3]) -> [f64; 3] {
        let [a, b] = self.ends;
        let dx = b[0] - a[0];
        let dz = b[2] - a[2];
        let t = ((p[0] - a[0]) * dx + (p[2] - a[2]) * dz) / (dx * dx + dz * dz);
        std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
    }

    fn orient(&mut self, velocity: [f64; 3]) {
        let [a, b] = self.ends;
        if (b[0] - a[0]) * velocity[0] + (b[2] - a[2]) * velocity[2] < 0. {
            self.ends.swap(0, 1);
        }
    }

    fn visit(&self, path: &mut Passage) {
        if self.state.block() == block::ACTIVATOR_RAIL.block() {
            path.activator = self.state.get(POWERED);
        }
        if self.state.block() == block::DETECTOR_RAIL.block() {
            path.detectors.push(self.at);
        }
    }

    fn motor(&self, world: &dyn Terrain, direction: [f64; 2], speed: f64) -> f64 {
        if self.state.block() != block::POWERED_RAIL.block()
            || self.state.get(POWERED) != Some(true)
        {
            return speed;
        }
        if speed.abs() > 0.01 {
            return speed + speed.signum() * 0.06;
        }
        for side in rails::ends(self.state) {
            if world
                .block(relative(self.at, side))
                .data()
                .conducts_redstone()
            {
                let [dx, _, dz] = side.step();
                return -0.02 * (direction[0] * f64::from(dx) + direction[1] * f64::from(dz));
            }
        }
        speed
    }

    fn brake(&self, speed: f64) -> f64 {
        if self.state.block() == block::POWERED_RAIL.block()
            && self.state.get(POWERED) == Some(false)
        {
            if speed.abs() < 0.03 { 0. } else { speed * 0.5 }
        } else {
            speed
        }
    }
}

fn horizontal(v: [f64; 3]) -> f64 {
    v[0].hypot(v[2])
}

impl Cart {
    fn drag(&self, occupied: bool, improved: bool) -> f64 {
        if self.kind.storage().is_some() {
            return f64::from(0.98_f32 + f32::from(15 - self.signal().min(15)) * 0.001);
        }
        if occupied {
            0.997
        } else if improved {
            0.975
        } else {
            0.96
        }
    }

    fn engine(&mut self, speed: f64, dir: [f64; 2], vertical: f64) -> f64 {
        if self.kind != Kind::Furnace {
            return speed;
        }
        let force = horizontal(self.push).hypot(self.push[1]);
        if force < 1e-4 {
            return speed * 0.98;
        }
        if speed.abs() > 0.0001 {
            // Redirect the thrust without losing its length on each tick.
            let scale = force / speed.hypot(vertical);
            self.push = [
                dir[0] * speed * scale,
                vertical * scale,
                dir[1] * speed * scale,
            ];
        }
        0.8 * speed + self.push[0] * dir[0] + self.push[2] * dir[1]
    }

    fn step(&mut self, start: [f64; 3], cap: f64) {
        let weight = (0..3)
            .map(|i| (self.pos[i] - start[i]).powi(2))
            .sum::<f64>()
            .sqrt();
        let last = self
            .sync
            .steps
            .last()
            .map_or(self.sync.velocity, |s| s.velocity);
        if weight > 1e-7 || self.velocity == [0.; 3] && last != [0.; 3] {
            self.sync.steps.push(CartStep {
                position: self.pos,
                velocity: self.velocity,
                rotation: self.rotation,
                weight: if weight > 1e-7 {
                    weight.min(cap) as f32
                } else {
                    1.
                },
            });
        }
    }

    pub fn advance(
        &mut self,
        world: &dyn Terrain,
        limit: Option<f64>,
        occupied: bool,
        obstacles: &[Aabb],
    ) -> Passage {
        let mut path = Passage::default();
        let start = self.pos;
        let improved = limit.is_some();
        let water = physics::in_water(world, start);
        let cap = limit.unwrap_or(0.4)
            * if self.kind == Kind::Furnace { 0.5 } else { 1. }
            * if water { 0.5 } else { 1. };
        let gravity = if self.saved.no_gravity {
            0.
        } else if water {
            0.005
        } else {
            0.04
        };
        self.velocity[1] -= gravity;
        let height = if improved { 0.1 } else { 0.0625 };
        let Some(mut track) = Track::under(world, start, height) else {
            for i in [0, 2] {
                self.velocity[i] = self.velocity[i].clamp(-cap, cap);
            }
            if self.on_ground {
                self.velocity = self.velocity.map(|v| v * 0.5);
            }
            let moved = physics::collide(world, &self.bounds(), self.velocity);
            self.on_ground = moved.collided[1] && self.velocity[1] < 0.;
            path.impact = moved.collided[0] || moved.collided[2];
            for i in 0..3 {
                self.pos[i] += moved.delta[i];
                if moved.collided[i] {
                    self.velocity[i] = 0.;
                }
                if !self.on_ground {
                    self.velocity[i] *= 0.95;
                }
            }
            if improved {
                self.step(start, cap);
            }
            self.first = false;
            return path;
        };
        let ejecting = improved
            && track.state.block() == block::ACTIVATOR_RAIL.block()
            && track.state.get(POWERED) == Some(true);
        let drag = self.drag(occupied && !ejecting, improved) * if water { 0.95 } else { 1. };
        let grade = if water { GRADE * 0.2 } else { GRADE };
        self.on_ground = false;
        if improved {
            if self.first {
                self.pos = track.project(start);
                self.step(start, cap);
            }
            let mut remaining = 0.;
            let mut sloped = false;
            let mut boosted = false;
            let mut braked = false;
            // Even the maximum game rule covers fewer than 72 half-diagonals.
            for segment in 0..80 {
                track.visit(&mut path);
                track.orient(self.velocity);
                let [a, b] = track.ends;
                let rise = b[1] - a[1];
                let prior = horizontal(self.velocity);
                let mut speed = prior;
                if !sloped && rise != 0. {
                    speed -= grade * rise;
                    sloped = true;
                }
                let mut end = b;
                let outward = rails::ends(track.state)
                    .into_iter()
                    .find(|face| {
                        let [dx, _, dz] = face.step();
                        (b[0] - f64::from(track.at.x) - 0.5) * f64::from(dx)
                            + (b[2] - f64::from(track.at.z) - 0.5) * f64::from(dz)
                            > 0.
                    })
                    .unwrap()
                    .step();
                for i in [0, 2] {
                    end[i] += EDGE * f64::from(outward[i]);
                }
                let delta = std::array::from_fn(|i| end[i] - self.pos[i]);
                let length = horizontal(delta);
                if length < 1e-9 {
                    break;
                }
                let dir = [delta[0] / length, delta[2] / length];
                if !braked {
                    let slower = track.brake(speed);
                    braked = slower != speed;
                    speed = slower;
                }
                if segment == 0 {
                    speed = (self.engine(speed, dir, 0.) * drag).clamp(-cap, cap);
                }
                if !boosted {
                    let faster = track.motor(world, dir, speed);
                    boosted = faster != speed;
                    speed = faster;
                }
                remaining += speed.abs() - prior;
                if segment == 0 {
                    remaining = speed.abs();
                }
                if speed < 0. {
                    self.velocity = [dir[0] * speed, 0., dir[1] * speed];
                    continue;
                }
                if remaining < 1e-7 {
                    self.velocity = [0.; 3];
                    if prior > 0. {
                        self.step(self.pos, cap);
                    }
                    break;
                }
                let from = self.pos;
                let amount = remaining.min(length);
                let mut movement = [dir[0] * amount, rise * amount, dir[1] * amount];
                let mut bounds = self.bounds();
                if rise != 0. {
                    bounds.min[1] = a[1].max(b[1]);
                    bounds.max[1] = bounds.min[1] + 0.7;
                }
                let clipped = physics::collide(world, &bounds, [movement[0], 0., movement[2]]);
                for i in [0, 2] {
                    movement[i] = physics::clip(obstacles, &bounds, i, clipped.delta[i]);
                }
                if [0, 2].iter().any(|&i| movement[i] != clipped.delta[i]) {
                    path.contacts += 1;
                }
                let actual = horizontal(movement);
                path.impact |= actual + 1e-8 < amount;
                if actual < 1e-7 {
                    self.velocity = [0.; 3];
                    self.step(from, cap);
                    break;
                }
                self.velocity = [dir[0] * speed, rise * speed, dir[1] * speed];
                self.pos = std::array::from_fn(|i| from[i] + movement[i]);
                if amount == length && !path.impact {
                    self.pos = end;
                }
                let mut yaw = (-dir[1].atan2(dir[0]).to_degrees()) as f32;
                self.flipped = (yaw - self.rotation[0] + 90.).rem_euclid(360.) >= 180.;
                if self.flipped {
                    yaw += 180.;
                }
                self.rotation = [
                    yaw.rem_euclid(360.),
                    (if self.flipped { 45. } else { -45. }) * rise as f32,
                ];
                self.step(from, cap);
                remaining -= amount;
                if remaining < 1e-7 {
                    break;
                }
                let Some(next) = Track::under(world, self.pos, height) else {
                    break;
                };
                track = next;
            }
        } else {
            track.visit(&mut path);
            if let Some(up) = rails::rise(track.state) {
                let [dx, _, dz] = up.step();
                self.velocity[0] -= grade * f64::from(dx);
                self.velocity[2] -= grade * f64::from(dz);
            }
            track.orient(self.velocity);
            let [a, b] = track.ends;
            let span = (b[0] - a[0]).hypot(b[2] - a[2]);
            let dir = [(b[0] - a[0]) / span, (b[2] - a[2]) / span];
            let speed = track.brake(horizontal(self.velocity).min(2.));
            let step = if occupied { speed * 0.75 } else { speed };
            let [dx, dz] = dir.map(|v| (v * step).clamp(-cap, cap));
            self.pos = track.project(start);
            let y = self.pos[1];
            self.pos[1] = a[1].max(b[1]);
            let moved = physics::collide(world, &self.bounds(), [dx, 0., dz]);
            path.impact = moved.collided[0] || moved.collided[2];
            let bounds = self.bounds();
            for axis in [0, 2] {
                let delta = physics::clip(obstacles, &bounds, axis, moved.delta[axis]);
                path.impact |= delta != moved.delta[axis];
                self.pos[axis] += delta;
            }
            let mut speed =
                self.engine(if path.impact { 0. } else { speed }, dir, self.velocity[1]) * drag;
            let mut forward = dir;
            if let Some(next) = Track::under(world, self.pos, height) {
                self.pos[1] = next.project(self.pos)[1];
                speed += (y - self.pos[1]) * 0.05;
                if track.at != next.at {
                    forward = [
                        f64::from(next.at.x - track.at.x),
                        f64::from(next.at.z - track.at.z),
                    ];
                }
            }
            speed = track.motor(world, forward, speed);
            self.velocity = [speed * forward[0], 0., speed * forward[1]];
            let (x, z) = (self.pos[0] - start[0], self.pos[2] - start[2]);
            if x * x + z * z > 0.001 {
                let yaw = z.atan2(x).to_degrees() as f32;
                self.flipped = (yaw - self.rotation[0] + 90.).rem_euclid(360.) < 180.;
                self.rotation = [if self.flipped { yaw } else { yaw + 180. }, 0.];
            }
        }
        self.first = false;
        path
    }
}
