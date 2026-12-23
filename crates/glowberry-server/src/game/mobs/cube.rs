//! The goal of a hopping cube: wander on a random heading, or face
//! whatever it is after, jump every so often and push forward while in the air. It
//! can hurt any player it touches, even if it has another target.

use super::{
    Game, Mob, Pursuit, Slot, Target, distance_squared,
    hostile::{attackable, melee_reach},
};
use crate::{
    entity::mob::{Hop, TravelFluid, approach_angle, heading, vanilla::cube},
    game::ray::Ray,
    vitals::DamageKind,
};

fn category(mob: &Mob) -> i32 {
    if mob.ty.hostile.is_some() { 5 } else { 6 }
}

/// Reach inside which a touch counts, past the body's own box.
const BITE_REACH: f64 = 0.828_285_648_512_600_4;
/// A hop in the water or in lava pushes harder.
const WET_PACE: f64 = 1.2;

/// Somewhere a cube hops to.
pub(super) struct Aim {
    pub pos: [f64; 3],
    /// Whether it turns that way this tick.
    pub turns: bool,
    /// Waits a third as long between hops.
    pub eager: bool,
    /// Close enough to stop pushing, though it goes on hopping.
    pub arrived: bool,
}

impl Game {
    /// One tick of the goal for the cube in `slot`.
    pub(super) fn hop_goal(&mut self, slot: Slot, aim: Option<Aim>, hop: &Hop) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        let size = cube::size(mob);
        let bite = hop.bite(mob);
        let grounded = mob.on_ground;
        let fluid = mob.travel_fluid(&self.world);
        let wet = fluid.is_some();

        // Facing a target turns 10 degrees a tick. Otherwise a new random
        // heading is picked every 40 to 99 ticks, but only while it stands
        // on something or swims. The move control then turns towards the
        // heading at up to 90 degrees a tick.
        if let Some(aim) = &aim {
            if aim.turns {
                let [dx, dz] = [0, 2].map(|axis| aim.pos[axis] - mob.pos[axis]);
                mob.yaw = approach_angle(mob.yaw, heading(dx, dz), 10.0);
                cube::set_heading_degrees(mob, mob.yaw.rem_euclid(360.0).round() as u16 % 360);
            }
        } else if grounded || wet || mob.ticks == 0 {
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

        // Swimming pushes every tick. On land the goal runs every other
        // tick, including the full wait between landing and the next hop.
        let mut jumped = false;
        let speed = if let Some(fluid) = fluid {
            // Water already gets its kick in Mob::steer.
            if matches!(fluid, TravelFluid::Lava { .. }) {
                if mob.vel[1].abs() < 0.003 {
                    mob.vel[1] = 0.0;
                }
                if self.rng.below(5) != 0 {
                    mob.vel[1] = hop.lava_jump.map_or(mob.vel[1] + 0.04, |(base, step)| {
                        base + f64::from(size) * step
                    });
                }
            }
            mob.speed() * WET_PACE
        } else if !mob.goal_update() {
            0.0
        } else if !grounded {
            mob.speed()
        } else if let Some(left) = cube::jump_delay(mob).checked_sub(1) {
            cube::set_jump_delay(mob, left);
            0.0
        } else {
            let eager = aim.as_ref().is_some_and(|aim| aim.eager);
            let fresh = hop.next_jump_delay(&mut self.rng, eager);
            cube::set_jump_delay(mob, fresh);
            let boost = f64::from(mob.effects.level("minecraft:jump_boost"));
            mob.vel[1] = 0.42 + 0.1 * boost + f64::from(size) * hop.jump_per_size;
            mob.sync.mark_urgent();
            jumped = true;
            mob.speed()
        };
        let speed = if aim.is_some_and(|aim| aim.arrived) {
            0.0
        } else {
            speed
        };
        let source = category(mob);
        let pos = mob.pos;
        let yaw = mob.yaw;
        if jumped && !mob.flags.silent() {
            let pitch = cube::jump_pitch(size, &mut self.rng);
            self.entity_sound_from(
                hop.jump[usize::from(size > 1)],
                pos,
                0.4 * size as f32,
                pitch,
                source,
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
            let source = category(mob);
            let sound = if size > 1 && mob.ballast().is_some() {
                hop.laden_land
            } else {
                hop.land[usize::from(size > 1)]
            };
            let pitch = ((self.rng.next_f32() - self.rng.next_f32()) * 0.2 + 1.0) / 0.8;
            self.entity_sound_from(sound, pos, 0.4 * size as f32, pitch, source);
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
            if self.hurt_from(index, DamageKind::MobAttack, bite, Some((id, pos))) && !silent {
                let pitch = (self.rng.next_f32() - self.rng.next_f32()) * 0.2 + 1.0;
                self.entity_sound_from("minecraft:entity.slime.attack", pos, 1.0, pitch, 5);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        game::entity_chunks::tests::{TestWorld, load, open_game},
        rng::Rng,
        world::chunk::ChunkPos,
    };
    use glowberry_anvil::Difficulty;
    use glowberry_data::block;
    use glowberry_nbt::Compound;
    use glowberry_protocol::packets::block::BlockPos;
    use uuid::Uuid;

    fn setup() -> (TestWorld, Game) {
        let dir = TestWorld(std::env::temp_dir().join(format!("glowberry-hop-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        game.world.set_difficulty(Difficulty::Normal);
        load(&mut game, ChunkPos { x: 0, z: 0 });
        (dir, game)
    }

    #[test]
    fn the_full_jump_delay_runs_on_grounded_goal_updates() {
        let (_dir, mut game) = setup();
        game.rng = Rng::seeded(42);
        for kind in ["minecraft:slime", "minecraft:magma_cube"] {
            game.summon(kind, [8.5, -60.0, 8.5], Compound::new().with("Size", 3))
                .unwrap();
            let slot = game.entities.at(game.entities.len() - 1);
            game.entities.mob_mut(slot).on_ground = true;
            game.tick_mob(slot, 0);
            let delay = u32::from(cube::jump_delay(game.entities.mob(slot)));
            assert!(delay > 0);

            let mut pause = 0;
            for _ in 0..270 {
                let grounded = game.entities.mob(slot).on_ground;
                game.tick_mob(slot, 0);
                if grounded {
                    if !game.entities.mob(slot).on_ground {
                        break;
                    }
                    pause += 1;
                }
            }
            // Landing between goal updates adds a tick to the probe's pause.
            assert!(
                (2 * delay..=2 * delay + 1).contains(&pause),
                "{kind} {delay} {pause}"
            );
        }
        game.world.shutdown();
    }

    #[test]
    fn lava_kicks_and_drag_match_the_mob_probe() {
        let (_dir, mut game) = setup();
        for y in -60..=-59 {
            game.world.set_block(BlockPos::new(8, y, 8), block::LAVA);
        }
        // Height gained on a kick and the vertical speed left for the next tick.
        for (kind, size, y, rise, carry, health) in [
            ("slime", 4, -60.0, 0.04, 0.0, 12.0),
            ("slime", 4, -58.4, 0.04, 0.007, 12.0),
            ("magma_cube", 4, -60.0, 0.42, 0.19, 16.0),
            ("magma_cube", 4, -58.4, 0.42, 0.311, 16.0),
            ("magma_cube", 1, -58.4, 0.27, 0.115, 1.0),
        ] {
            game.rng = Rng::seeded(42);
            let pos = [8.5, y, 8.5];
            game.summon(
                &format!("minecraft:{kind}"),
                pos,
                Compound::new().with("Size", size - 1),
            )
            .unwrap();
            let slot = game.entities.at(game.entities.len() - 1);
            game.entities.mob_mut(slot).on_ground = y == -60.0;
            game.tick_mob(slot, 0);
            let mob = game.entities.mob(slot);
            assert!((mob.pos[1] - y - rise).abs() < 1e-6, "{kind} {:?}", mob.pos);
            assert!((mob.vel[1] - carry).abs() < 1e-6, "{kind} {:?}", mob.vel);
            let stride = (mob.pos[0] - pos[0]).hypot(mob.pos[2] - pos[2]);
            let speed = mob.vel[0].hypot(mob.vel[2]);
            assert!((stride - if size == 1 { 0.0072 } else { 0.0144 }).abs() < 1e-6);
            assert!((speed - stride * 0.5).abs() < 1e-6);
            assert_eq!(mob.health, health);
            assert_eq!(mob.fire > 0, kind == "slime");
        }
        game.world.shutdown();
    }
}
