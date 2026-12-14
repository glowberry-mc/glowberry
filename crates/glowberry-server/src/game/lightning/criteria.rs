//! A villager struck on an earlier flash cannot be a protected bystander.

use super::{Bolt, Game, intersects};
use crate::game::advancements::Event;
use glowberry_data::Aabb;

impl Game {
    pub(super) fn lightning_criteria(&mut self, bolt: &Bolt) {
        if bolt.fires != 0 {
            return;
        }
        let [x, y, z] = bolt.position;
        let area = Aabb {
            min: [x - 15., y - 15., z - 15.],
            max: [x + 15., y + 21., z + 15.],
        };
        let mut protected = false;
        self.entities.visit_sections(&area, |slot| {
            if slot.is_mob() {
                let mob = self.entities.mob(slot);
                protected |= mob.villager().is_some()
                    && mob.health > 0.0
                    && !bolt.hit.contains(&mob.id)
                    && intersects(&area, &mob.bbox());
            }
        });
        if !protected {
            return;
        }
        for i in 0..self.players.len() {
            self.trigger(
                i,
                "minecraft:lightning_strike",
                Event {
                    entity: Some("minecraft:villager"),
                    position: Some(bolt.position),
                    count: Some(0),
                    ..Default::default()
                },
            );
        }
    }

    pub(super) fn channelled_villager(&mut self, id: i32) {
        if let Some(i) = self.players.iter().position(|p| p.entity_id == id) {
            self.trigger(
                i,
                "minecraft:channeled_lightning",
                Event {
                    victims: &["minecraft:villager"],
                    ..Default::default()
                },
            );
        }
    }
}
