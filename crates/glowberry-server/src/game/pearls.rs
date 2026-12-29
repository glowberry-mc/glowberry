//! A player owns their pearls across dimensions. Live tickets follow the
//! entity. A kill during a freeze can leave a ticket until game time advances.

use glowberry_anvil::PlayerData;
use glowberry_nbt::{Compound, Tag};

use super::{Game, Player};
use crate::{
    entity::{Entities, fireball::Fireball, saved},
    vitals::DamageKind,
    world::{Dimension, View, World, chunk::ChunkPos},
};

/// The ticket follows the pearl. Collision checks can also need chunks
/// beyond its neighbours when a single step crosses several boundaries.
#[derive(Clone, Copy)]
pub(super) struct Ticket {
    start: ChunkPos,
    end: ChunkPos,
}

impl Ticket {
    pub(super) fn new(pearl: &Fireball) -> Self {
        let [x, _, z] = pearl.pos;
        let [vx, _, vz] = pearl.velocity;
        // Drag can only shorten the horizontal step.
        Self {
            start: ChunkPos::containing(x, z),
            end: ChunkPos::containing(x + vx, z + vz),
        }
    }

    /// The first step and entering a new chunk both renew the ticket.
    /// Its clock runs independently of the saturating projectile age.
    pub(super) fn advance(self, pearl: &mut Fireball) -> bool {
        let next = Self::new(pearl);
        pearl.pearl_renewal = if self.start != next.start || pearl.pearl_renewal <= 1 {
            39
        } else {
            pearl.pearl_renewal - 1
        };
        self.load_view() != next.load_view()
    }

    fn square(self) -> View {
        View {
            center: self.start,
            radius: 1,
        }
    }

    fn path(self) -> [std::ops::RangeInclusive<i32>; 2] {
        [
            self.start.x.min(self.end.x)..=self.start.x.max(self.end.x),
            self.start.z.min(self.end.z)..=self.start.z.max(self.end.z),
        ]
    }

    pub(super) fn prepare(self, world: &mut World) -> bool {
        let square = self.square();
        for pos in square.chunks() {
            world.chunk(pos);
        }
        let mut ready = true;
        let [xs, zs] = self.path();
        for x in xs {
            for z in zs.clone() {
                let pos = ChunkPos { x, z };
                if !square.contains(pos) {
                    world.chunk(pos);
                }
                ready &= world.has_entity_chunk(pos);
            }
        }
        ready
    }

    /// The IO thread cancels pending reads outside the views. Give it one
    /// view covering the square and the step, even for a fast diagonal.
    pub(super) fn load_view(self) -> View {
        let mut view = self.square();
        if !view.contains(self.end) {
            view.radius = (self.end.x - self.start.x).abs() + (self.end.z - self.start.z).abs();
        }
        view
    }
}

impl Entities {
    pub(super) fn held_by_pearl(&self, pos: ChunkPos) -> bool {
        self.pearl_holds.iter().any(|&(center, _)| center == pos)
            || self.player_pearls().any(|pearl| {
                let ticket = Ticket::new(pearl);
                let [xs, zs] = ticket.path();
                ticket.square().contains(pos) || (xs.contains(&pos.x) && zs.contains(&pos.z))
            })
    }
}

impl Game {
    pub(super) fn retire_pearl(&mut self, slot: crate::entity::Slot) {
        self.views_changed = true;
        let pearl = self.entities.fireball(slot);
        if !self.pace.frozen() || !pearl.player_pearl || pearl.pearl_renewal == 0 {
            return;
        }
        // A fresh ticket survives 41 more steps, two beyond renewal.
        let center = Ticket::new(pearl).start;
        let expires = self
            .world
            .game_time()
            .saturating_add(i64::from(pearl.pearl_renewal) + 2);
        let holds = &mut self.entities.pearl_holds;
        if let Some((_, end)) = holds.iter_mut().find(|(pos, _)| *pos == center) {
            *end = (*end).max(expires);
        } else {
            if holds.len() == 64 {
                holds.remove(0);
            }
            holds.push((center, expires));
        }
    }

    pub(super) fn land_pearl(&mut self, owner: u128, pos: [f64; 3]) {
        let here = self.dimension();
        let Some((conn, from)) = self
            .all_players()
            .find(|p| {
                p.uuid.as_u128() == owner
                    && !p.vitals.is_dead()
                    && p.sleep.bed.is_none()
                    && !p.credits_pending
            })
            .map(|p| (p.conn, p.position))
        else {
            return;
        };
        // The mite appears at the owner's old coordinates in the pearl's world.
        if self
            .world
            .game_rules()
            .get_bool("minecraft:spawn_mobs", true)
            && self.rng.next_f32() < 0.05
        {
            let _ = self.summon("minecraft:endermite", from, Compound::new());
        }
        let index = self.locate(conn).expect("online pearl owner");
        self.players[index].vitals.fall_distance = 0.0;
        let index = if self.dimension() != here {
            self.change_dimension(index, here, pos, None, false)
        } else {
            let player = &self.players[index];
            self.teleport_player(
                index,
                pos,
                [player.yaw, player.pitch],
                [false, false, false, true, true],
            );
            index
        };
        // Sculk only hears the pearl itself land.
        self.entity_sound_from("minecraft:entity.player.teleport", pos, 1.0, 1.0, 7);
        self.hurt(index, DamageKind::EnderPearl, 5.0);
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
                let mut nbt = entities
                    .pearl_tree(pearl, false)
                    .into_disk_nbt()
                    .expect("live pearl tree");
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
            let Some((dimension, mut pearl, passengers)) = tag.as_compound().and_then(|entry| {
                let dimension = Dimension::from_id(entry.str("ender_pearl_dimension")?)?;
                let (pearl, passengers) = saved::read_pearl(entry, self.world.mob_registry())?;
                (pearl.pos[0].abs().max(pearl.pos[2].abs()) <= super::WORLD_BORDER)
                    .then_some((dimension, pearl, passengers))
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
            if self
                .entity_sets()
                .any(|(_, _, entities)| entities.live_uuids().any(|id| id == pearl.uuid))
            {
                continue;
            }
            self.enter(dimension);
            pearl.owner = player.uuid.as_u128();
            pearl.owner_id = player.entity_id;
            pearl.player_pearl = true;
            self.views_changed = true;
            pearl.id = self.next_entity_id;
            self.next_entity_id += 1;
            let root = self.entities.add_fireball(pearl);
            // Logout leaves the riders in the world. Only restore a saved
            // passenger when its UUID did not come back with the chunk.
            for child in passengers {
                let elsewhere = self.parked.iter().any(|other| {
                    other
                        .entities
                        .live_uuids()
                        .any(|id| child.contains_uuid(id))
                });
                if !elsewhere && self.tree_uuids_available(&child) {
                    self.world.homes().returned_mount(&child);
                    let id = self.next_entity_id;
                    self.next_entity_id += 1;
                    let rider = self.install_tree(child, id);
                    self.entities.mount(root, rider);
                }
            }
        }
        if !inactive.is_empty() {
            data.data.insert("ender_pearls", inactive);
        }
        self.enter(here);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renewal_starts_on_first_step_and_restarts_on_chunk_crossing() {
        let mut pearl = Fireball::new(1, [0.; 3], [0.; 3]);
        let ticket = Ticket::new(&pearl);
        for remaining in (1..=39).rev() {
            assert!(!ticket.advance(&mut pearl));
            assert_eq!(pearl.pearl_renewal, remaining);
        }
        assert!(!ticket.advance(&mut pearl));
        assert_eq!(pearl.pearl_renewal, 39);
        ticket.advance(&mut pearl);
        pearl.pos[0] = 16.;
        assert!(ticket.advance(&mut pearl));
        assert_eq!(pearl.pearl_renewal, 39);
    }
}
