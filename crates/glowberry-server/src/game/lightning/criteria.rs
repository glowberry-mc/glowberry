//! A victim of any flash is excluded from the bolt's final bystander list.

use super::{Bolt, Game, GameMode, SmallVec, intersects};
use crate::game::{advancements::Event, mobs::distance_squared};
use glowberry_data::Aabb;

impl Game {
    pub(super) fn lightning_bystanders(&self, bolt: &Bolt) -> SmallVec<[i32; 8]> {
        let [x, y, z] = bolt.position;
        let area = Aabb {
            min: [x - 15., y - 15., z - 15.],
            max: [x + 15., y + 21., z + 15.],
        };
        let mut bystanders = SmallVec::<[i32; 8]>::new();
        self.entities.visit_sections(&area, |slot| {
            let id = self.entities.identity(slot).0;
            if id != bolt.id
                && !self.entities.removed(slot)
                && !bolt.hit.contains(&id)
                && self
                    .entities
                    .bounds(slot)
                    .is_some_and(|bounds| intersects(&area, &bounds))
            {
                bystanders.push(id);
            }
        });
        for p in &self.players {
            if p.game_mode != GameMode::Spectator
                && !p.vitals.is_dead()
                && !bolt.hit.contains(&p.entity_id)
                && intersects(&area, &p.hitbox())
            {
                bystanders.push(p.entity_id);
            }
        }
        bystanders
    }

    pub(super) fn lightning_criteria(&mut self, bolt: &Bolt) {
        let bystanders = self.lightning_bystanders(bolt);
        for i in 0..self.players.len() {
            if distance_squared(self.players[i].position, bolt.position) >= 256. * 256. {
                continue;
            }
            self.trigger(
                i,
                "minecraft:lightning_strike",
                Event {
                    bystanders: &bystanders,
                    position: Some(bolt.position),
                    count: Some(i32::from(bolt.fires)),
                    ..Default::default()
                },
            );
        }
    }

    pub(super) fn channelled_lightning(&mut self, id: i32, struck: &[i32]) {
        if let Some(i) = self.players.iter().position(|p| p.entity_id == id) {
            self.trigger(
                i,
                "minecraft:channeled_lightning",
                Event {
                    struck,
                    ..Default::default()
                },
            );
        }
    }
}
