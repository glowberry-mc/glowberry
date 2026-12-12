//! The goal of a hopping cube: wander on a random heading, or face a
//! target, jump every so often and push forward while in the air. It
//! can hurt any player it touches, even if it has another target.

use super::{
    Game, Pursuit, Slot, Target, distance_squared,
    hostile::{attackable, melee_reach},
};
use crate::{
    entity::{
        mob::{Hop, approach_angle, block_at, heading, vanilla::cube},
        physics,
    },
    game::ray::Ray,
    vitals::DamageKind,
};

/// Reach inside which a touch counts, past the body's own box.
const BITE_REACH: f64 = 0.828_285_648_512_600_4;
/// A hop in the water or in lava pushes harder.
const WET_PACE: f64 = 1.2;

impl Game {
    /// One tick of the goal for the cube in `slot`, facing `target` (an
    /// index into the players) if it has one.
    pub(super) fn hop_goal(
        &mut self,
        slot: Slot,
        target: Option<usize>,
        hop: &Hop,
    ) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        let size = cube::size(mob);
        let bite = hop.bite(mob);
        let grounded = mob.on_ground;
        let [x, y, z] = mob.pos;
        let feet = [x, y + 0.05, z];
        let fluid = physics::fluid_at(&self.world, block_at(feet))
            .filter(|(surface, _)| *surface > feet[1]);
        let wet = fluid.is_some();

        // Facing a target turns 10 degrees a tick. Otherwise a new random
        // heading is picked every 40 to 99 ticks, but only while it stands
        // on something or swims. The move control then turns towards the
        // heading at up to 90 degrees a tick.
        if let Some(index) = target {
            let player = &self.players[index];
            let [dx, dz] = [
                player.position[0] - mob.pos[0],
                player.position[2] - mob.pos[2],
            ];
            mob.yaw = approach_angle(mob.yaw, heading(dx, dz), 10.0);
            cube::set_heading_degrees(mob, mob.yaw.rem_euclid(360.0).round() as u16 % 360);
        } else if grounded || wet {
            let timer = cube::wander_timer(mob);
            if timer <= 1 {
                cube::set_wander_timer(mob, 40 + self.rng.below(60) as u8);
                cube::set_heading_degrees(mob, self.rng.below(360) as u16);
            } else {
                cube::set_wander_timer(mob, timer - 1);
            }
        }
        mob.yaw = approach_angle(mob.yaw, f32::from(cube::heading_degrees(mob)), 90.0);
        mob.head_yaw = mob.yaw;

        // The jump delay counts down on the ground, and a jump takes a
        // fresh one that is a third as long when chasing.
        let pace = if wet { WET_PACE } else { 1.0 };
        let mut speed = mob.speed() * pace;
        let mut jumped = false;
        // Water uses the shared swimming impulse in Mob::steer. Only magma
        // cubes have a stronger, size-dependent kick in lava.
        if let Some((_, false)) = fluid {
            if self.rng.below(5) != 0 {
                mob.vel[1] = hop.lava_jump.map_or(mob.vel[1] + 0.04, |(base, step)| {
                    base + f64::from(size) * step
                });
            }
        } else if grounded && !wet {
            let delay = cube::jump_delay(mob).saturating_sub(1);
            if delay == 0 {
                let fresh = hop.next_jump_delay(&mut self.rng, target.is_some() && bite.is_some());
                cube::set_jump_delay(mob, fresh);
                let boost = f64::from(mob.effects.level("minecraft:jump_boost"));
                mob.vel[1] = 0.42 + 0.1 * boost + f64::from(size) * hop.jump_per_size;
                mob.sync.mark_urgent();
                jumped = true;
            } else {
                cube::set_jump_delay(mob, delay);
                speed = 0.0;
            }
        }
        let pos = mob.pos;
        let yaw = mob.yaw;
        if jumped && !mob.flags.silent() {
            let pitch = cube::pitch(size, &mut self.rng);
            self.entity_sound_from(
                hop.jump[usize::from(size > 1)],
                pos,
                0.4 * size as f32,
                pitch,
                5,
            );
        }
        if let Some(damage) = bite {
            self.bite_touching_players(slot, damage);
        }
        Some(Target {
            feet: pos,
            eyes: None,
            pursuit: Some(Pursuit::Hop { yaw, speed }),
        })
    }

    /// The client draws slime or flame particles from the synchronised
    /// ground transition and size. Only the squish is a server sound.
    pub(super) fn cube_landing(&mut self, slot: Slot, hop: &Hop) {
        let mob = self.entities.mob_mut(slot);
        if cube::was_on_ground(mob) == mob.on_ground {
            return;
        }
        cube::set_was_on_ground(mob, mob.on_ground);
        if !mob.on_ground {
            return;
        }
        mob.sync.mark_urgent();
        if !mob.flags.silent() {
            let size = cube::size(mob);
            let pos = mob.pos;
            let pitch = ((self.rng.next_f32() - self.rng.next_f32()) * 0.2 + 1.0) / 0.8;
            self.entity_sound_from(
                hop.land[usize::from(size > 1)],
                pos,
                0.4 * size as f32,
                pitch,
                5,
            );
        }
    }

    /// Every player within a hand of the cube, with nothing solid between,
    /// takes a bite. The player's own hurt cooldown spaces them out.
    fn bite_touching_players(&mut self, slot: Slot, bite: f32) {
        let mob = self.entities.mob(slot);
        let [x, y, z] = mob.pos;
        let eyes = [x, y + mob.dimensions()[2], z];
        let touching: Vec<usize> = self
            .players
            .iter()
            .enumerate()
            .filter(|(_, player)| {
                attackable(player)
                    && distance_squared(mob.pos, player.position) < 64.0
                    && melee_reach(mob.bbox(), player.hitbox(), BITE_REACH)
                    && !Ray::between(eyes, player.actor().eye_position())
                        .hits_collision(&self.world)
            })
            .map(|(index, _)| index)
            .collect();
        if touching.is_empty() {
            return;
        }
        let (id, pos, silent) = (mob.id, mob.pos, mob.flags.silent());
        for index in touching {
            let damage = super::hostile::mob_damage(bite, self.world.difficulty());
            if self.hurt_from(index, DamageKind::MobAttack, damage, Some((id, pos))) && !silent {
                let pitch = (self.rng.next_f32() - self.rng.next_f32()) * 0.2 + 1.0;
                self.entity_sound_from("minecraft:entity.slime.attack", pos, 1.0, pitch, 5);
            }
        }
    }
}
