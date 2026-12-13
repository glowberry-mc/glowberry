//! The two vanilla lightning criteria. Like recipe unlocks, these last
//! for the session until the server stores advancement progress.

use glowberry_data::{Aabb, ItemId};
use glowberry_protocol::{
    Text,
    packets::play::{CompletedAdvancement, SystemChat},
};

use super::{Bolt, Game, intersects};
use crate::game::commands;

#[derive(Default)]
pub(in crate::game) struct Earned {
    pub(super) surge: bool,
    pub(super) channelled: bool,
}

impl Game {
    /// Check bystanders after the last flash. A villager hit earlier by
    /// this bolt cannot subsequently count as a protected bystander.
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
            let player = &mut self.players[i];
            let [px, py, pz] = player.position;
            if !player.storm_progress.surge
                && (px - x).powi(2) + (py - y).powi(2) + (pz - z).powi(2) <= 900.
            {
                player.storm_progress.surge = true;
                self.lightning_award(i, false);
            }
        }
    }

    pub(super) fn channelled_villager(&mut self, id: i32) {
        if let Some(i) = self.players.iter().position(|p| p.entity_id == id)
            && !self.players[i].storm_progress.channelled
        {
            self.players[i].storm_progress.channelled = true;
            self.lightning_award(i, true);
        }
    }

    fn lightning_award(&self, index: usize, channelled: bool) {
        let timestamp_ms = crate::host::system_time()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let award = if channelled {
            CompletedAdvancement {
                id: "minecraft:adventure/very_very_frightening",
                criterion: "struck_villager",
                title: "advancements.adventure.very_very_frightening.title",
                description: "advancements.adventure.very_very_frightening.description",
                icon: ItemId::from_name("trident").unwrap(),
                timestamp_ms,
            }
        } else {
            CompletedAdvancement {
                id: "minecraft:adventure/lightning_rod_with_villager_no_fire",
                criterion: "lightning_rod_with_villager_no_fire",
                title: "advancements.adventure.lightning_rod_with_villager_no_fire.title",
                description: "advancements.adventure.lightning_rod_with_villager_no_fire.description",
                icon: ItemId::from_name("lightning_rod").unwrap(),
                timestamp_ms,
            }
        };
        let player = &self.players[index];
        player.send(&award);
        if self
            .world
            .game_rules()
            .get_bool("minecraft:show_advancement_messages", true)
        {
            let title = Text::translate(award.title, []);
            let tooltip = title
                .clone()
                .color("green")
                .append(Text::plain("\n"))
                .append(Text::translate(award.description, []));
            let name = Text::translate("chat.square_brackets", [title.hover_text(tooltip).into()])
                .color("green");
            self.broadcast(&SystemChat {
                text: &Text::translate(
                    "chat.type.advancement.task",
                    [commands::display_name(player).into(), name.into()],
                ),
                overlay: false,
            });
        }
    }
}
