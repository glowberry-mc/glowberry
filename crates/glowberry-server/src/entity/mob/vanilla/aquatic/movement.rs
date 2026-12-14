//! Water paths use the shared bounded search. School members in sight of
//! their leader take a direct heading, with no individual route to store.

use super::*;
use crate::block::relative;
use glowberry_protocol::packets::block::DIRECTIONS_3D;
use navigation::{Destinations, Edges, Navigation, Step, View};

pub(super) struct Water;

fn open(view: &View<'_>, pos: BlockPos) -> bool {
    if !view.loaded(pos) {
        return false;
    }
    let state = view.terrain.block(pos).data();
    state.fluid.is_water() && state.collision.boxes().is_empty()
}

impl Navigation for Water {
    fn can_plan(&self, terrain: &dyn Terrain, mob: &Mob) -> bool {
        !species(mob).squid() && mob.travel_fluid(terrain).is_some()
    }

    fn start(&self, view: &mut View<'_>, mob: &Mob) -> Option<BlockPos> {
        self.project(view, block_at(mob.pos))
    }

    fn project(&self, view: &mut View<'_>, target: BlockPos) -> Option<BlockPos> {
        open(view, target).then_some(target)
    }

    fn edges(&self, view: &mut View<'_>, _: &Mob, from: BlockPos) -> Edges {
        DIRECTIONS_3D
            .into_iter()
            .filter_map(|face| {
                let next = relative(from, face);
                open(view, next).then_some((next, 0.0))
            })
            .collect()
    }

    fn waypoint(&self, _: &dyn Terrain, _: &Mob, at: BlockPos) -> [f64; 3] {
        [
            f64::from(at.x) + 0.5,
            f64::from(at.y) + 0.25,
            f64::from(at.z) + 0.5,
        ]
    }

    fn sample(&self, view: &mut View<'_>, mob: &Mob, rng: &mut Rng, _: bool) -> Destinations {
        let at = block_at(mob.pos);
        let mut points = Destinations::new();
        for _ in 0..10 {
            let pos = BlockPos::new(
                at.x + rng.between(-6, 6) as i32,
                at.y + rng.between(-3, 3) as i32,
                at.z + rng.between(-6, 6) as i32,
            );
            if open(view, pos) {
                points.push(pos);
            }
        }
        points
    }

    fn step_height(&self) -> f64 {
        0.6
    }
}

impl Species {
    pub fn steer(self, mob: &mut Mob, step: Option<Step>, wet: bool, rng: &mut Rng) -> bool {
        mob.panic_ticks = mob.panic_ticks.saturating_sub(1);
        if !wet {
            if mob.on_ground && (self.fish() || self == Tadpole) {
                mob.vel[1] += 0.4;
                mob.vel[0] += rng.between_f64(-0.05, 0.05);
                mob.vel[2] += rng.between_f64(-0.05, 0.05);
                mob.on_ground = false;
                return true;
            }
            return false;
        }
        if self.squid() || playing_dead(mob) {
            return false;
        }
        if self != Axolotl {
            mob.vel[1] += 0.005;
        }
        let Some(step) = step else { return false };
        let [x, y, z] = std::array::from_fn(|i| step.point[i] - mob.pos[i]);
        let horizontal = x.hypot(z);
        let distance = horizontal.hypot(y);
        if distance < 0.05 {
            return false;
        }
        mob.yaw = approach_angle(mob.yaw, heading(x, z), 45.0);
        mob.head_yaw = mob.yaw;
        mob.pitch = approach_angle(mob.pitch, -y.atan2(horizontal).to_degrees() as f32, 10.0);
        let (sin, cos) = f64::from(mob.yaw).to_radians().sin_cos();
        let thrust = step.speed * 0.02;
        mob.vel[0] -= sin * thrust * horizontal / distance;
        mob.vel[2] += cos * thrust * horizontal / distance;
        mob.vel[1] += thrust * y / distance;
        false
    }

    pub fn drift(self, mob: &mut Mob, rng: &mut Rng) {
        if !self.squid() {
            mob.vel = mob.vel.map(|v| v * 0.9);
            if self != Axolotl {
                mob.vel[1] -= 0.005;
            }
            return;
        }
        // Squid alternate a short stroke and a longer glide. The yaw and
        // pitch retain the swimming direction even at the end of the glide.
        let fleeing = mob.panicking();
        let phase = &mut mob.state[2];
        if *phase == 0 {
            *phase = 40 + rng.below(26) as u8;
            if mob.ticks == 1 || rng.below(2) == 0 || mob.on_ground {
                mob.yaw = rng.next_f32() * 360.0;
                mob.head_yaw = mob.yaw;
                mob.pitch = (rng.next_f32() - 0.5) * 60.0;
            }
        }
        *phase -= 1;
        if (25..32).contains(phase) || fleeing {
            let (sin, cos) = f64::from(mob.yaw).to_radians().sin_cos();
            let speed = if fleeing { 0.35 } else { 0.2 };
            mob.vel = [
                -sin * speed,
                -f64::from(mob.pitch).to_radians().sin() * speed,
                cos * speed,
            ];
        } else if *phase < 25 {
            mob.vel = mob.vel.map(|v| v * 0.9);
        }
    }
}
