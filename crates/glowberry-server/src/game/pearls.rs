//! A player owns their pearls across dimensions. The entity pool is also
//! the ticket list, so a discarded pearl cannot leave chunks pinned.

use glowberry_anvil::PlayerData;
use glowberry_nbt::{Compound, Tag};

use super::{Game, Player};
use crate::{
    entity::{Slot, fireball::Fireball, saved},
    vitals::DamageKind,
    world::{Dimension, View, chunk::ChunkPos},
};

fn ticket(pearl: &Fireball) -> View {
    View {
        center: ChunkPos::containing(pearl.pos[0], pearl.pos[2]),
        radius: 1,
    }
}

impl Game {
    pub(super) fn pearl_views(&self) -> impl Iterator<Item = View> {
        self.entities.player_pearls().map(ticket)
    }

    /// Request a moving 3 by 3 square. Pause at the boundary while the
    /// destination is in flight, without blocking the game thread on IO.
    pub(super) fn prepare_pearl(&mut self, slot: Slot) -> bool {
        let pearl = self.entities.fireball(slot);
        if !pearl.player_pearl {
            return true;
        }
        let view = ticket(pearl);
        let next = ChunkPos::containing(
            pearl.pos[0] + pearl.velocity[0],
            pearl.pos[2] + pearl.velocity[2],
        );
        for pos in view.chunks() {
            self.world.chunk(pos);
        }
        self.world.has_entity_chunk(view.center) && self.world.has_entity_chunk(next)
    }

    pub(super) fn land_pearl(&mut self, owner: u128, pos: [f64; 3]) {
        let here = self.dimension();
        let Some(conn) = self
            .all_players()
            .find(|p| {
                p.uuid.as_u128() == owner
                    && !p.vitals.is_dead()
                    && p.sleep.bed.is_none()
                    && !p.credits_pending
            })
            .map(|p| p.conn)
        else {
            return;
        };
        let index = self.locate(conn).expect("online pearl owner");
        let player = &self.players[index];
        let rotation = [player.yaw, player.pitch];
        let from = player.position;
        if self
            .world
            .game_rules()
            .get_bool("minecraft:spawn_mobs", true)
            && self.rng.next_f32() < 0.05
        {
            let _ = self.summon("minecraft:endermite", from, Compound::new());
        }
        let index = if self.dimension() != here {
            self.change_dimension(index, here, pos, rotation, true)
        } else {
            self.teleport_player(index, pos, rotation, [false; 5]);
            index
        };
        let player = &mut self.players[index];
        player.vitals.fall_distance = 0.0;
        player.on_ground = false;
        self.entity_sound_from("minecraft:entity.player.teleport", pos, 1.0, 1.0, 7);
        if self
            .world
            .game_rules()
            .get_bool("minecraft:fall_damage", true)
        {
            self.hurt(index, DamageKind::EnderPearl, 5.0);
        }
    }

    pub(super) fn save_pearls(&self, owner: u128, data: &mut PlayerData) {
        let mut entries = data
            .data
            .remove("ender_pearls")
            .and_then(Tag::into_list)
            .map(Vec::from)
            .unwrap_or_default();
        for (dimension, _, entities) in self.entity_sets() {
            for pearl in entities
                .player_pearls()
                .filter(|pearl| pearl.owner == owner)
            {
                let mut nbt = saved::write_fireball(pearl.clone());
                nbt.insert("ender_pearl_dimension", dimension.id());
                entries.push(Tag::compound(nbt));
            }
        }
        if !entries.is_empty() {
            data.data.insert("ender_pearls", entries);
        }
    }

    pub(super) fn restore_pearls(&mut self, player: &mut Player) {
        let Some(data) = &mut player.data else {
            return;
        };
        let Some(entries) = data.data.remove("ender_pearls").and_then(Tag::into_list) else {
            return;
        };
        let here = self.dimension();
        let mut inactive = Vec::new();
        for tag in entries {
            // Preserve entries from disabled or unknown dimensions, just like other unmodelled player data.
            let Some((dimension, mut pearl)) = tag.as_compound().and_then(|entry| {
                let dimension = Dimension::from_id(entry.str("ender_pearl_dimension")?)?;
                let pearl = saved::read_pearl(entry)?;
                (pearl.pos[0].abs().max(pearl.pos[2].abs()) <= super::WORLD_BORDER)
                    .then_some((dimension, pearl))
            }) else {
                inactive.push(tag);
                continue;
            };
            if player.vitals.is_dead()
                && self
                    .world
                    .game_rules()
                    .get_bool("minecraft:ender_pearls_vanish_on_death", true)
            {
                continue;
            }
            self.enter(dimension);
            pearl.owner = player.uuid.as_u128();
            pearl.owner_id = player.entity_id;
            pearl.player_pearl = true;
            pearl.id = self.next_entity_id;
            self.next_entity_id += 1;
            self.entities.add_fireball(pearl);
        }
        if !inactive.is_empty() {
            data.data.insert("ender_pearls", inactive);
        }
        self.enter(here);
    }
}
