use super::*;
use crate::{
    entity::{item::BLOCK_DROP_DELAY, mob::block_at},
    game::{
        mobs::{distance_squared, hostile::visible_range},
        ray::Ray,
        tables::Stage,
        villagers::breeding::eye,
    },
    world::raids::block_distance,
};

impl Game {
    /// An interrupted approach starts afresh, but keeps the wait already served.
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
                    && distance <= visible_range(p, 16., mob.type_id).max(2.).powi(2)
                    && !Ray::between(eyes, p.actor().eye_position()).hits_collision(&self.world))
                .then_some((distance, p.position))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let mob = self.entities.mob_mut(slot);
        let from = block_at(mob.pos);
        let brain = &mut mob.villager_mut()?.brain;
        let Some((distance, to)) = hero else {
            brain.gift_approach = 0;
            return None;
        };
        let delay = brain.gift_delay;
        if delay != 1 {
            // The player sensor has a random phase in its 20 tick period.
            brain.gift_delay = if delay == 0 {
                600 + self.rng.below(20) as u16
            } else {
                delay - 1
            };
            return None;
        }
        brain.gift_approach += 1;
        let near = block_distance(from, block_at(to)) < 25;
        if brain.gift_approach <= 21 || !near && brain.gift_approach < 100 {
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
        brain.gift_delay = 600 + self.rng.below(6001) as u16;
        brain.gift_approach = 0;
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
