use super::*;
use crate::{
    entity::{item::BLOCK_DROP_DELAY, mob::block_at},
    game::{mobs::distance_squared, ray::Ray, tables::Stage, villagers::breeding::eye},
    world::raids::block_distance,
};

impl Game {
    /// The first two type-owned bytes count down while a Hero is visible.
    /// The third counts the ticks spent approaching that player.
    pub(super) fn gift_goal(&mut self, slot: Slot) -> Option<Target> {
        let mob = self.entities.mob(slot);
        let eyes = eye(mob);
        let hero = self
            .players
            .iter()
            .filter(|p| {
                p.game_mode != play::GameMode::Spectator
                    && !p.vitals.is_dead()
                    && p.effects.level("minecraft:hero_of_the_village") > 0
            })
            .filter_map(|p| {
                let distance = distance_squared(p.position, mob.pos);
                (distance < 16. * 16.
                    && !Ray::between(eyes, p.actor().eye_position()).hits_collision(&self.world))
                .then_some((distance, p.position))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let mob = self.entities.mob_mut(slot);
        let Some((distance, to)) = hero else {
            mob.state[2] = 0;
            return None;
        };
        let delay = u16::from_ne_bytes([mob.state[0], mob.state[1]]);
        if delay != 1 {
            // The player sensor has a random phase in its 20 tick period.
            let left = if delay == 0 {
                600 + self.rng.below(20) as u16
            } else {
                delay - 1
            };
            mob.state[..2].copy_from_slice(&left.to_ne_bytes());
            return None;
        }
        mob.state[2] += 1;
        let near = block_distance(block_at(mob.pos), block_at(to)) < 25;
        if mob.state[2] <= 21 || !near && mob.state[2] < 100 {
            return Some(Target {
                feet: to,
                eyes: None,
                pursuit: Some(if near {
                    Pursuit::Hold
                } else {
                    Pursuit::Visit {
                        speed: 0.5,
                        close: 5.,
                    }
                }),
            });
        }
        let delay = 600 + self.rng.below(6001) as u16;
        mob.state[..2].copy_from_slice(&delay.to_ne_bytes());
        mob.state[2] = 0;
        if !near {
            return None;
        }
        let job = if mob.age < 0 {
            "baby"
        } else {
            match mob.villager()?.profession_name() {
                "minecraft:none" | "minecraft:nitwit" => "unemployed",
                name => name.strip_prefix("minecraft:")?,
            }
        };
        let table = format!("minecraft:gameplay/hero_of_the_village/{job}_gift");
        let uuid = mob.uuid.as_u128();
        let speed = 0.3 / distance.sqrt().max(1.0e-4);
        let velocity = std::array::from_fn(|i| (to[i] - mob.pos[i]) * speed);
        let stacks = crate::loot::entity_roll(
            &mut self.world,
            &table,
            self.entities.mob(slot),
            Stage::mob(&self.players, &self.entities, slot),
        );
        let [x, y, z] = eyes;
        for stack in stacks {
            self.spawn_item(
                [x, y - 0.3, z],
                velocity,
                stack,
                BLOCK_DROP_DELAY,
                Some(uuid),
            );
        }
        None
    }
}
