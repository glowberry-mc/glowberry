//! A player owns their pearls across dimensions. The entity pool is also
//! the ticket list, so a discarded pearl cannot leave chunks pinned.

use glowberry_anvil::PlayerData;
use glowberry_nbt::{Compound, Tag};

use super::{Game, Player};
use crate::{
    entity::{
        Slot,
        fireball::{Fireball, PearlTicket},
        saved,
    },
    vitals::DamageKind,
    world::{Dimension, View, chunk::ChunkPos},
};

// A tighter limit than vanilla. A ticket always covers nine chunks, even
// when the pearl is travelling too fast for a square centred on its origin.
const PER_OWNER: usize = 4;
const PER_DIMENSION: usize = 16;

fn path(pearl: &Fireball) -> (ChunkPos, ChunkPos) {
    let [x, _, z] = pearl.pos;
    let [vx, _, vz] = pearl.velocity;
    // Drag can only shorten the horizontal step.
    (
        ChunkPos::containing(x, z),
        ChunkPos::containing(x + vx, z + vz),
    )
}

pub(super) fn ticket(pearl: &Fireball) -> Option<View> {
    if pearl.pearl_ticket != Some(PearlTicket::Held) || pearl.removed {
        return None;
    }
    let (start, end) = path(pearl);
    Some(View {
        center: ChunkPos {
            x: start.x + (end.x - start.x) / 2,
            z: start.z + (end.z - start.z) / 2,
        },
        radius: 1,
    })
}

impl Game {
    pub(super) fn pearl_views(&self) -> impl Iterator<Item = View> {
        self.entities.player_pearls().filter_map(ticket)
    }

    /// Fill vacancies once per tick. Existing tickets keep priority, including
    /// those held by a player's pearls in other dimensions.
    pub(super) fn assign_pearl_tickets(&mut self) {
        if !self
            .entities
            .player_pearls()
            .any(|p| p.pearl_ticket == Some(PearlTicket::Waiting))
        {
            return;
        }
        let mut owners = [0; PER_DIMENSION * Dimension::ALL.len()];
        let mut held = 0;
        let mut local = 0;
        for (dimension, _, entities) in self.entity_sets() {
            for p in entities
                .player_pearls()
                .filter(|p| p.pearl_ticket == Some(PearlTicket::Held))
            {
                owners[held] = p.owner;
                held += 1;
                local += usize::from(dimension == self.dimension());
            }
        }
        for pearl in self.entities.player_pearls_mut() {
            if local == PER_DIMENSION {
                break;
            }
            if pearl.pearl_ticket == Some(PearlTicket::Waiting)
                && owners[..held]
                    .iter()
                    .filter(|&&owner| owner == pearl.owner)
                    .count()
                    < PER_OWNER
            {
                pearl.pearl_ticket = Some(PearlTicket::Held);
                owners[held] = pearl.owner;
                held += 1;
                local += 1;
                self.views_changed = true;
            }
        }
    }

    /// Wait across ticks for the whole path, including intermediate chunks.
    /// Pearls without a ticket can still fly in already loaded chunks.
    pub(super) fn prepare_pearl(&mut self, slot: Slot) -> bool {
        let pearl = self.entities.fireball_mut(slot);
        if pearl.pearl_ticket.is_none() {
            return true;
        }
        // Keep even an injected high velocity inside a single 3 by 3 ticket.
        // Normal throws, inherited movement and saved velocities are below this.
        let speed = pearl.velocity[0].abs().max(pearl.velocity[2].abs());
        if speed > 32.0 {
            pearl.velocity = pearl.velocity.map(|v| v * (32.0 / speed));
        }
        let (start, end) = path(pearl);
        if let Some(view) = ticket(pearl) {
            for pos in view.chunks() {
                self.world.chunk(pos);
            }
        }
        (start.x.min(end.x)..=start.x.max(end.x)).all(|x| {
            (start.z.min(end.z)..=start.z.max(end.z))
                .all(|z| self.world.has_entity_chunk(ChunkPos { x, z }))
        })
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
            pearl.pearl_ticket = Some(PearlTicket::Waiting);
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
