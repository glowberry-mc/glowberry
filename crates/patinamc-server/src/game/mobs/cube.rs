//! The goal of a hopping cube: wander on a random heading, or face a
//! target, jump every so often and push forward while in the air. It
//! hurts any player it touches, whether or not it has them as a target.

use super::{
    Game, Pursuit, Slot, Target, distance_squared,
    hostile::{attackable, melee_reach},
};
use crate::{
    entity::mob::{approach_angle, heading, vanilla::magma_cube},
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
    pub(super) fn hop_goal(&mut self, slot: Slot, target: Option<usize>) -> Option<Target> {
        let wet = {
            let [x, y, z] = self.entities.mob(slot).pos;
            crate::entity::physics::in_water(&self.world, [x, y + 0.05, z])
        };
        let mob = self.entities.mob_mut(slot);
        let size = magma_cube::size(mob);

        // Landing squelches. It's noted a tick late, where vanilla does it as it lands.
        let grounded = mob.on_ground;
        let landed = grounded && !magma_cube::was_on_ground(mob);
        magma_cube::set_was_on_ground(mob, grounded);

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
            magma_cube::set_heading_degrees(mob, mob.yaw.rem_euclid(360.0).round() as u16 % 360);
        } else if grounded || wet {
            let timer = magma_cube::wander_timer(mob);
            if timer <= 1 {
                magma_cube::set_wander_timer(mob, 40 + self.rng.below(60) as u8);
                magma_cube::set_heading_degrees(mob, self.rng.below(360) as u16);
            } else {
                magma_cube::set_wander_timer(mob, timer - 1);
            }
        }
        mob.yaw = approach_angle(mob.yaw, f32::from(magma_cube::heading_degrees(mob)), 90.0);
        mob.head_yaw = mob.yaw;

        // The jump delay counts down on the ground, and a jump takes a
        // fresh one that is a third as long when chasing.
        let pace = if wet { WET_PACE } else { 1.0 };
        let mut speed = mob.speed() * pace;
        let mut jumped = false;
        if grounded {
            let delay = magma_cube::jump_delay(mob);
            if delay == 0 {
                let fresh = magma_cube::next_jump_delay(&mut self.rng, target.is_some());
                magma_cube::set_jump_delay(mob, fresh);
                let boost = f64::from(mob.effects.level("minecraft:jump_boost"));
                mob.vel[1] = 0.42 + 0.1 * boost + f64::from(size) * 0.1;
                jumped = true;
            } else {
                magma_cube::set_jump_delay(mob, delay - 1);
                speed = 0.0;
            }
        }
        let pos = mob.pos;
        let yaw = mob.yaw;
        let silent = mob.flags.silent();
        if (landed || jumped) && !silent {
            let volume = 0.4 * size as f32;
            let jitter = self.rng.next_f32() - self.rng.next_f32();
            if jumped {
                let pitch = (jitter * 0.2 + 1.0) * if size <= 1 { 1.4 } else { 0.8 };
                self.entity_sound_from("minecraft:entity.magma_cube.jump", pos, volume, pitch, 5);
            } else {
                let name = if size <= 1 {
                    "minecraft:entity.magma_cube.squish_small"
                } else {
                    "minecraft:entity.magma_cube.squish"
                };
                self.entity_sound_from(name, pos, volume, (jitter * 0.2 + 1.0) / 0.8, 5);
            }
        }
        self.bite_touching_players(slot);
        Some(Target {
            feet: pos,
            eyes: None,
            pursuit: Some(Pursuit::Hop { yaw, speed }),
        })
    }

    /// Every player within a hand of the cube, with nothing solid between,
    /// takes a bite. The player's own hurt cooldown spaces them out.
    fn bite_touching_players(&mut self, slot: Slot) {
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
        let (id, pos, bite) = (mob.id, mob.pos, magma_cube::bite(mob));
        for index in touching {
            let damage = super::hostile::mob_damage(bite, self.world.difficulty());
            if self.hurt_from(index, DamageKind::MobAttack, damage, Some((id, pos))) {
                let pitch = (self.rng.next_f32() - self.rng.next_f32()) * 0.2 + 1.0;
                self.entity_sound_from("minecraft:entity.slime.attack", pos, 1.0, pitch, 5);
            }
        }
    }
}
