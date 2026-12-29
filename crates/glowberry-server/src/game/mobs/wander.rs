//! Strolls for the mobs that keep their own time, and pick where to go
//! themselves.
use super::*;
use crate::entity::mob::{
    approach_angle, block_at, heading,
    navigation::{Errand, Step},
};

/// A `Game::mills_about` clock above this counts down a walk up to somebody.
pub(super) const MEETING: u8 = 100;

/// How far from the other end of its lead a mob will go.
pub(super) const TETHER: f64 = 5.;

fn below(at: BlockPos) -> BlockPos {
    BlockPos::new(at.x, at.y - 1, at.z)
}

/// Stays where it is.
pub(super) fn stay(mob: &Mob) -> Target {
    Target {
        feet: mob.pos,
        eyes: None,
        pursuit: Some(Pursuit::Hold),
    }
}

/// Follows the route it has at `speed`, or stays where it is without one.
pub(super) fn walk(mob: &Mob, speed: f32) -> Target {
    let Some(to) = mob.path_target() else {
        return stay(mob);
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
    /// Returning to a pool is independent of the idle walk counter.
    pub(crate) fn seek_pool(&mut self, slot: Slot, target: Option<Target>) -> Option<Target> {
        let mob = self.entities.mob(slot);
        if mob.no_ai
            || mob.has_path()
            || mob.vehicle != 0
            || mob.panicking()
            || target.is_some_and(|t| t.pursuit.is_some())
        {
            return target;
        }
        let start = block_at(mob.pos);
        let pool = if mob.ty.hooks.lava_walker {
            let lava = crate::entity::physics::is_lava;
            if !mob.ticks.is_multiple_of(20) || lava(self.world.block(start)) {
                return target;
            }
            super::nearest(&self.world, start, [6, 2], lava, |at| {
                let above = BlockPos::new(at.x, at.y + 1, at.z);
                let dx = start.x - at.x;
                let dz = start.z - at.z;
                (at.y <= start.y && self.world.block(above).data().is_air())
                    .then_some(dx * dx + dz * dz + (start.y - at.y).pow(2))
            })
        } else {
            if !mob.goal_update()
                || self.world.sky_darken() >= 4
                || self.world.block(start).data().fluid.is_water()
            {
                return target;
            }
            // Daylight paths scatter across the pool, including the far
            // corners. A missed search retries on the next goal update.
            (0..10).find_map(|_| {
                let at = BlockPos::new(
                    start.x + self.rng.below(20) as i32 - 10,
                    start.y + self.rng.below(8) as i32 - 5,
                    start.z + self.rng.below(20) as i32 - 10,
                );
                let state = self.world.block(at).data();
                (state.fluid.is_water() && state.collision.boxes().is_empty()).then_some(at)
            })
        };
        if let Some(at) = pool {
            self.sets_off(slot, at, Errand::Stroll);
        }
        target
    }

    /// Strolls, goes up to somebody nearby or stands about for a bit. The
    /// caller keeps the clock this returns for its next turn.
    pub(super) fn mills_about(
        &mut self,
        slot: Slot,
        onlooker: Option<Target>,
        mut clock: u8,
        height: i64,
        rest: u8,
    ) -> (Target, u8) {
        let mob = self.entities.mob(slot);
        if clock > MEETING {
            clock -= 1;
            let near = onlooker.filter(|t| distance_squared(mob.pos, t.feet) > 9.);
            if let Some(friend) = near.filter(|_| clock > MEETING) {
                let pursuit = Some(Pursuit::Visit {
                    speed: 1.,
                    close: 3.,
                });
                return (Target { pursuit, ..friend }, clock);
            }
            clock = 0;
        }
        if clock > 0 {
            clock -= 1;
        } else {
            let whims = if onlooker.is_some() { 3 } else { 2 };
            let whim = self.rng.below(whims);
            let idle = !self.entities.mob(slot).has_path();
            let place = (whim == 0 && idle).then(|| self.stroll_place(slot, [10, height]));
            if let Some(to) = place.flatten() {
                self.sets_off(slot, to, Errand::Amble);
            } else if whim == 2 && idle {
                clock = MEETING + 100;
            } else {
                clock = rest + self.rng.below(u32::from(rest) + 1) as u8;
            }
        }
        let mob = self.entities.mob(slot);
        let mut target = walk(mob, 1.);
        if let Some(friend) = onlooker.filter(|_| !mob.has_path()) {
            target = Target {
                pursuit: target.pursuit,
                ..friend
            };
        }
        (target, clock)
    }

    /// Ten guesses at somewhere to go, grass before anything else.
    pub(in crate::game) fn stroll_place(
        &mut self,
        slot: Slot,
        [across, up]: [i64; 2],
    ) -> Option<BlockPos> {
        let mob = self.entities.mob(slot);
        let from = block_at(mob.pos);
        let post = self.lead_post(slot);
        let mut other = None;
        for _ in 0..10 {
            let [x, y, z] = [across, up, across].map(|n| self.rng.between(-n, n) as i32);
            let guess = BlockPos::new(from.x + x, from.y + y, from.z + z);
            let found = self.pathfinder.surfaces(&self.world, mob, guess, up as i32);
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
        rise: i32,
    ) -> Option<BlockPos> {
        let [across, up] = [16, 7];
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
            let at = self.pathfinder.surfaces(&self.world, mob, guess, rise)?;
            let feet = [at.x, at.y, at.z].map(|n| f64::from(n) + 0.5);
            let farther = distance_squared(feet, from) >= distance_squared(pos, from);
            (farther && (at.y - start.y).abs() <= up).then_some(at)
        })
    }

    /// The nearest player within `gaze` it might look at.
    pub(super) fn onlooker(&self, slot: Slot, gaze: f64) -> Option<Target> {
        let from = self.entities.mob(slot).pos;
        let away = |p: &&Player| distance_squared(from, p.position);
        let near = |p: &&Player| {
            !p.vitals.is_dead() && p.game_mode != GameMode::Spectator && away(p) <= gaze * gaze
        };
        let players = self.players.iter().filter(near);
        let player = players.min_by(|a, b| away(a).total_cmp(&away(b)))?;
        Some(Target {
            feet: player.position,
            eyes: Some(player.actor().eye_position()[1]),
            pursuit: None,
        })
    }

    /// Looks at a player for a while now and then. Returns the goal updates
    /// it goes on for, given how many were left.
    pub(super) fn glances(&mut self, slot: Slot, gaze: f64, left: u8) -> u8 {
        if left == 0 && self.rng.below(50) != 0 || self.onlooker(slot, gaze).is_none() {
            return 0;
        }
        match left {
            0 => 20 + self.rng.below(20) as u8,
            left => left - 1,
        }
    }

    pub(super) fn sets_off(&mut self, slot: Slot, to: BlockPos, errand: Errand) -> bool {
        let mob = self.entities.mob_mut(slot);
        mob.set_off(&self.world, &mut self.pathfinder, to, errand)
    }

    /// A noise it makes at its usual pitch.
    pub(super) fn plain_noise(&mut self, slot: Slot, sound: &str) {
        let mob = self.entities.mob(slot);
        if !mob.flags.silent() {
            self.entity_sound(sound, mob.pos, 1., 1.);
        }
    }
}
