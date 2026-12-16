//! Ghast flight and the visible wind-up to a large fireball.

use glowberry_protocol::packets::block::LevelEvent;

use super::{Game, Slot, distance_squared};
use crate::{
    block::Effect,
    entity::{
        mob::{block_at, vanilla::ghast},
        physics,
    },
    game::ray::Ray,
    world::chunk::ChunkPos,
};

impl Game {
    pub(super) fn ghast_attack(&mut self, slot: Slot, target: Option<usize>) {
        let mob = self.entities.mob_mut(slot);
        let Some(index) = target else {
            ghast::set_charge(mob, 0);
            return;
        };
        let player = &self.players[index];
        let [x, y, z] = mob.pos;
        let [_, height, eyes] = mob.dimensions();
        let charge = ghast::charge(mob);
        if distance_squared(mob.pos, player.position) >= 64.0 * 64.0
            || Ray::between([x, y + eyes, z], player.actor().eye_position())
                .hits_collision(&self.world)
        {
            ghast::set_charge(mob, charge - i8::from(charge > 0));
            return;
        }

        let [px, py, pz] = player.position;
        let centre_y = (py + player.hitbox().max[1]) * 0.5;
        let yaw = (-(px - x)).atan2(pz - z);
        mob.yaw = yaw.to_degrees() as f32;
        mob.head_yaw = mob.yaw;
        let ticks = charge + 1;
        ghast::set_charge(mob, if ticks == 20 { -40 } else { ticks });
        let at = block_at(mob.pos);
        let owner = (mob.id, mob.uuid.as_u128());
        let power = ghast::blast_power(mob);
        let silent = mob.flags.silent();
        if matches!(ticks, 10 | 20) && !silent {
            self.apply_effects([Effect::Event {
                except: None,
                event: LevelEvent {
                    event: if ticks == 10 { 1015 } else { 1016 },
                    pos: at,
                    data: 0,
                    global: false,
                },
            }]);
        }
        if ticks == 20 {
            let origin = [
                x - yaw.sin() * 4.0,
                y + height * 0.5 + 0.5,
                z + yaw.cos() * 4.0,
            ];
            self.launch_large_fireball(
                owner,
                origin,
                [px - origin[0], centre_y - origin[1], pz - origin[2]],
                power,
            );
        }
    }

    pub(super) fn fly_ghast(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        if mob.no_ai || mob.health <= 0.0 {
            return;
        }
        if mob.goal_target == 0 && mob.vel[0].hypot(mob.vel[2]) > 0.0 {
            mob.yaw = (-mob.vel[0]).atan2(mob.vel[2]).to_degrees() as f32;
            mob.head_yaw = mob.yaw;
        }
        let pos = mob.pos;
        let refresh = mob.data::<ghast::Flight>().is_none_or(|flight| {
            let distance = distance_squared(pos, flight.destination);
            !(1.0..=3600.0).contains(&distance)
        });
        if refresh {
            let mut destination = pos.map(|v| v + f64::from((self.rng.next_f32() - 0.5) * 32.0));
            let at = block_at(destination);
            if self
                .world
                .loaded(ChunkPos::of_block(at))
                .is_some_and(|chunk| {
                    let top = chunk.height(2, (at.x & 15) as usize, (at.z & 15) as usize);
                    top < at.y && top > chunk.min_y()
                })
            {
                destination[1] = pos[1] - (destination[1] - pos[1]).abs();
            }
            if let Some(flight) = mob.data_mut::<ghast::Flight>() {
                flight.destination = destination;
            } else {
                mob.data = Some(Box::new(ghast::Flight {
                    destination,
                    next_push: 0,
                }));
            }
        }
        let flight = mob.data_mut::<ghast::Flight>().unwrap();
        if flight.next_push > 0 {
            flight.next_push -= 1;
            return;
        }
        let delta: [f64; 3] = std::array::from_fn(|axis| flight.destination[axis] - pos[axis]);
        let length = distance_squared(pos, flight.destination).sqrt();
        flight.next_push = self.rng.below(5) as u8 + 1;
        let bounds = mob.bbox();
        // Check the whole route using the ghast's body, not its line of sight.
        for step in 1..=length.ceil() as u32 {
            let fraction = (f64::from(step) / length).min(1.0);
            let area = glowberry_data::Aabb {
                min: std::array::from_fn(|i| bounds.min[i] + delta[i] * fraction),
                max: std::array::from_fn(|i| bounds.max[i] + delta[i] * fraction),
            };
            if physics::is_stuck(&self.world, &area) {
                mob.data_mut::<ghast::Flight>().unwrap().destination = pos;
                return;
            }
        }
        if length > 0.0 {
            let push = mob
                .registered_attribute("minecraft:flying_speed")
                .unwrap_or_default()
                * (5.0 / 3.0);
            for (speed, distance) in mob.vel.iter_mut().zip(delta) {
                *speed += distance / length * push;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use glowberry_anvil::gamerules::{RuleValue, find_rule};
    use glowberry_data::block;
    use glowberry_nbt::Compound;
    use uuid::Uuid;

    use super::*;
    use crate::{
        entity::LARGE_FIREBALLS,
        game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
    };

    #[test]
    fn returning_the_ghasts_fireball_kills_it_and_awards_experience() {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-ghast-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        let chunk = ChunkPos { x: 0, z: 0 };
        load(&mut game, chunk);
        game.world
            .set_difficulty(glowberry_anvil::Difficulty::Normal);
        game.world
            .set_game_rule(find_rule("mob_griefing").unwrap(), RuleValue::Bool(false));
        join_probe(&mut game, [3.5, 70.0, 8.5]);
        game.players[0].yaw = -90.0;
        game.summon(
            ghast::NAME,
            [12.5, 70.0, 8.5],
            Compound::new().with("NoAI", true),
        )
        .unwrap();
        let mob = game.entities.mob_slots().next().unwrap();
        let entity = game.entities.mob(mob);
        assert_eq!(entity.dimensions(), [4.0, 4.0, 2.6_f32.into()]);
        game.launch_large_fireball(
            (entity.id, entity.uuid.as_u128()),
            [5.5, 72.0, 8.5],
            [-1.0, 0.0, 0.0],
            1,
        );
        let shot = game
            .entities
            .all_slots()
            .find(|slot| slot.pool() == LARGE_FIREBALLS)
            .unwrap();
        let id = game.entities.fireball(shot).id;
        game.players[0].tracking.insert(id);
        game.players[0].awaiting_teleport = None;
        game.attack(0, id);
        assert_eq!(game.entities.fireball(shot).velocity[0], 1.0);
        let beside = block_at([10.5, 71.0, 8.5]);
        game.world.set_block(beside, block::NETHERRACK);
        for _ in 0..4 {
            game.tick_fireball(shot);
            assert_eq!(game.entities.mob(mob).health, 10.0);
        }
        game.tick_fireball(shot);
        assert_eq!(game.entities.mob(mob).health, 0.0);
        assert!((game.entities.fireball(shot).pos[0] - 10.35).abs() < 0.00001);
        assert_eq!(
            game.entities
                .orb_slots()
                .map(|slot| {
                    let orb = game.entities.orb(slot);
                    orb.points * orb.count
                })
                .sum::<i32>(),
            5
        );
        assert_eq!(game.world.block(beside), block::NETHERRACK);
        game.world.shutdown();
    }
}
