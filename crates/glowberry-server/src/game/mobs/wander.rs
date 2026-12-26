//! Strolls for the mobs that keep their own time, and pick where to go
//! themselves.
use super::*;
use crate::entity::mob::{
    approach_angle, block_at, heading,
    navigation::{Errand, Step},
};

/// How far from the other end of its lead a mob will go.
const TETHER: f64 = 5.;

fn below(at: BlockPos) -> BlockPos {
    BlockPos::new(at.x, at.y - 1, at.z)
}

/// Follows the route it has at `speed`, or stays where it is without one.
pub(super) fn walk(mob: &Mob, speed: f32) -> Target {
    let Some(to) = mob.path_target() else {
        return Target {
            feet: mob.pos,
            eyes: None,
            pursuit: Some(Pursuit::Hold),
        };
    };
    let [x, y, z] = [to.x, to.y, to.z].map(f64::from);
    Target {
        feet: [x + 0.5, y, z + 0.5],
        eyes: None,
        pursuit: Some(Pursuit::Visit { speed, close: 0. }),
    }
}

/// Turns towards its next step. A mob with a step hook moves the way it
/// faces, so a sharp corner takes it wide.
pub(super) fn face(mob: &mut Mob, step: &Step) {
    let [dx, dz] = [0, 2].map(|i| step.point[i] - mob.pos[i]);
    if dx * dx + dz * dz > 2.5e-7 {
        mob.yaw = approach_angle(mob.yaw, heading(dx, dz), 90.);
    }
}

impl Game {
    /// Ten guesses at somewhere to go, grass before anything else.
    pub(super) fn stroll_place(&mut self, slot: Slot, [across, up]: [i64; 2]) -> Option<BlockPos> {
        let mob = self.entities.mob(slot);
        let from = block_at(mob.pos);
        let post = self.lead_post(slot);
        let mut other = None;
        for _ in 0..10 {
            let [x, y, z] = [across, up, across].map(|n| self.rng.between(-n, n) as i32);
            let guess = BlockPos::new(from.x + x, from.y + y, from.z + z);
            let found = self.pathfinder.surfaces(&self.world, mob, guess);
            let Some(at) = found.filter(|at| i64::from(at.y.abs_diff(from.y)) <= up) else {
                continue;
            };
            let feet = [at.x, at.y, at.z].map(|n| f64::from(n) + 0.5);
            if post.is_some_and(|post| distance_squared(post, feet) > TETHER * TETHER) {
                continue;
            }
            if self.world.block(below(at)).block() == glowberry_data::block::GRASS_BLOCK.block() {
                return Some(at);
            }
            other = other.or(Some(at));
        }
        other
    }

    /// Ten guesses at somewhere on the far side of whoever is at `from`.
    pub(super) fn escape_from(
        &mut self,
        slot: Slot,
        from: [f64; 3],
        [across, up]: [i32; 2],
    ) -> Option<BlockPos> {
        let mob = self.entities.mob(slot);
        let (pos, start) = (mob.pos, block_at(mob.pos));
        let away = (pos[2] - from[2]).atan2(pos[0] - from[0]);
        (0..10).find_map(|_| {
            let angle = away + (self.rng.next_f64() - 0.5) * std::f64::consts::PI;
            let far = self.rng.next_f64().sqrt() * f64::from(across) * std::f64::consts::SQRT_2;
            let [x, z] = [angle.cos() * far, angle.sin() * far].map(|n| n.floor() as i32);
            let y = self.rng.between(-i64::from(up), up.into()) as i32;
            if x.abs() > across || z.abs() > across {
                return None;
            }
            let guess = BlockPos::new(start.x + x, start.y + y, start.z + z);
            let at = self.pathfinder.surfaces(&self.world, mob, guess)?;
            let feet = [at.x, at.y, at.z].map(|n| f64::from(n) + 0.5);
            let farther = distance_squared(feet, from) >= distance_squared(pos, from);
            (farther && (at.y - start.y).abs() <= up).then_some(at)
        })
    }

    pub(super) fn sets_off(&mut self, slot: Slot, to: BlockPos, errand: Errand) -> bool {
        let mob = self.entities.mob_mut(slot);
        mob.set_off(&self.world, &mut self.pathfinder, to, errand)
    }
}
