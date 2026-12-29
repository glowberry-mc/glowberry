//! Displays, interactions, markers, lightning and leash knots.
//! They answer clicks and commands, and tell players what changed.
use bytes::Bytes;
use glowberry_data::{EntityTypeId, game_event};
use glowberry_nbt::Tag;
use glowberry_protocol::{
    encode,
    packets::{
        block::Hand,
        play::{self, EntityData, GameMode},
    },
};
use smallvec::SmallVec;

use super::{
    Game, Player,
    advancements::Event,
    bows::hand_slot,
    commands::{Origin, resolve_words},
    items::{moved, step_packet},
};
use crate::entity::{
    PROPS, Slot,
    prop::{Click, Kind, Prop, flag},
};

/// The metadata in the slots `wanted` picks by number and by whether a
/// client would assume the value anyway.
fn metadata(prop: &Prop, wanted: impl Fn(u8, bool) -> bool) -> Option<Bytes> {
    prop.metadata(|values| {
        let values: SmallVec<[(u8, EntityData); 24]> = values
            .iter()
            .filter(|(slot, _, plain)| wanted(*slot, *plain))
            .map(|&(slot, value, _)| (slot, value))
            .collect();
        (!values.is_empty()).then(|| {
            encode(&play::SetEntityData {
                entity_id: prop.id,
                values: &values,
            })
        })
    })
}

pub(super) fn pairing(prop: &Prop) -> SmallVec<[Bytes; 3]> {
    let [yaw, pitch] = prop.rotation;
    let kind = EntityTypeId::from_name(prop.name()).expect("vanilla entity type");
    let mut packets = smallvec::smallvec![encode(&play::AddEntity {
        entity_id: prop.id,
        uuid: uuid::Uuid::from_u128(prop.uuid),
        kind: i32::from(kind.0),
        position: match prop.kind {
            Kind::Knot { .. } => prop.pos.map(f64::floor),
            _ => prop.sent_pos(),
        },
        yaw,
        pitch,
        head_yaw: 0.0,
        data: 0,
        velocity: prop.velocity(),
    })];
    packets.extend(metadata(prop, |_, plain| !plain));
    if prop.temporary() {
        // Both send a ground update immediately after spawning.
        packets.push(encode(&play::MoveEntityPos {
            entity_id: prop.id,
            delta: play::PositionDelta::Linear([0; 3]),
            on_ground: prop.is(flag::GROUNDED),
        }));
    }
    packets
}

impl Game {
    /// Puts one in the world, once what it says has been worked out. Text
    /// that makes no sense shows nothing, and is kept for whoever can read it.
    pub(super) fn install_prop(&mut self, mut prop: Prop) -> Slot {
        if let Kind::Lightning { visual } = prop.kind {
            return self.install_bolt(prop, visual, None);
        }
        let words = prop
            .words_mut()
            .filter(|words| words.text.as_str().is_none());
        let Some(text) = words.map(|words| std::mem::replace(&mut words.text, Tag::string("")))
        else {
            return self.entities.add_prop(prop);
        };
        let id = prop.id;
        let slot = self.entities.add_prop(prop);
        let said = resolve_words(self, Origin::Arriving(id), text.clone());
        let prop = self.entities.prop_mut(slot);
        match said {
            Some(said) => prop.say(said),
            None => prop.keep("text", text),
        }
        slot
    }

    /// Text that makes no sense is only kept from a save. A command's own is
    /// gone, for all it has just summoned from `first` on.
    pub(super) fn forget_nonsense(&mut self, first: i32) {
        for id in first..self.next_entity_id {
            if let Some(slot) = self.entities.by_id(id)
                && slot.pool() == PROPS
                && self.entities.prop(slot).kept("text").is_some()
            {
                self.entities.prop_mut(slot).lose("text");
            }
        }
    }

    pub(super) fn tick_prop(&mut self, slot: Slot) {
        let prop = self.entities.prop_mut(slot);
        let Kind::Knot { age } = &mut prop.kind else {
            return;
        };
        let pos = crate::entity::mob::block_at(prop.pos);
        if !self
            .world
            .has_entity_chunk(crate::world::chunk::ChunkPos::of_block(pos))
        {
            return;
        }
        *age += 1;
        if *age == 101 {
            *age = 0;
            if !glowberry_data::tags::block::FENCES.contains(self.world.block(pos).block().0) {
                let id = prop.id;
                self.break_knot(id);
            }
        }
    }

    /// Takes one out of the world on command.
    pub(super) fn end_prop(&mut self, slot: Slot) {
        if self.entities.removed(slot) {
            return;
        }
        let (id, _, pos) = self.entities.identity(slot);
        self.entities.prop_mut(slot).set(flag::REMOVED, true);
        self.unseat(id);
        self.eject_vehicle(id);
        self.world
            .game_event(&self.rules, game_event::ENTITY_DIE, pos, false, None);
    }

    /// Handles a hit on one. Returns false if `id` isn't one.
    pub(super) fn hit_prop(&mut self, index: usize, id: i32) -> bool {
        let Some(slot) = self.entities.by_id(id).filter(|s| s.pool() == PROPS) else {
            return false;
        };
        let now = self.world.game_time();
        let player = &mut self.players[index];
        let prop = self.entities.prop_mut(slot);
        if prop.is_part() {
            return false;
        }
        // A hit reaches the exact boundary. A use must be inside it.
        if prop.is(flag::REMOVED) || !player.attack_reaches(prop.bounds()) {
            return true;
        }
        player.update_attack_item(self.ticks);
        player.last_attack = Some(self.ticks);
        let pos = player.position;
        let heard = match &mut prop.kind {
            Kind::Interaction {
                response, clicks, ..
            } => {
                clicks.get_or_insert_default().hit = click(player, now);
                let heard = *response;
                self.attack_criteria(
                    index,
                    super::advancements::Victim::Entity(slot),
                    "minecraft:player_attack",
                    None,
                    1.0,
                    false,
                );
                heard
            }
            _ => true,
        };
        if heard {
            self.dull_thud(pos);
        }
        true
    }

    /// Handles a click on one. Returns false if `id` isn't one.
    pub(super) fn use_prop(&mut self, index: usize, id: i32, hand: Hand) -> bool {
        let Some(slot) = self.entities.by_id(id).filter(|s| s.pool() == PROPS) else {
            return false;
        };
        if self.entities.prop(slot).is_part() {
            return false;
        }
        if self.entities.is_knot(slot) {
            return self.use_knot(index, id, false);
        }
        let now = self.world.game_time();
        let player = &self.players[index];
        let prop = self.entities.prop_mut(slot);
        if prop.is(flag::REMOVED)
            || player.game_mode == GameMode::Spectator
            || player.vitals.is_dead()
            || !player.reaches(prop.bounds())
        {
            return true;
        }
        let Kind::Interaction { clicks, .. } = &mut prop.kind else {
            return true;
        };
        clicks.get_or_insert_default().used = click(player, now);
        let held = player.inventory.slot(hand_slot(player, hand)).clone();
        self.trigger(
            index,
            "minecraft:player_interacted_with_entity",
            Event {
                item: Some(&held),
                mob: Some(slot),
                ..Default::default()
            },
        );
        true
    }

    /// Tells viewers what has changed. One at rest has nothing to say.
    pub(super) fn sync_prop(&mut self, slot: Slot, has_viewers: bool) {
        let now = self.world.game_time().rem_euclid(3) as u8 + 1;
        let prop = self.entities.prop_mut(slot);
        let phase = (prop.flags & flag::PHASE) >> flag::PHASE_SHIFT;
        if phase == 0 {
            prop.flags |= now << flag::PHASE_SHIFT;
        }
        let ground = prop.is(flag::GROUNDED);
        let landed = ground != prop.is(flag::SENT_GROUNDED);
        let angles = prop.rotation.map(play::pack_angle);
        let turned = angles != prop.sent_angles;
        let riding = prop.vehicle != 0;
        let left = !riding && prop.is(flag::RODE);
        let pushed = prop.is(flag::PUSHED);
        let news = prop.dirty != 0 || pushed;
        if !(news || landed || turned || left || prop.has_moved()) {
            return;
        }
        // Interactions move on screen every third tick, or along with
        // anything else there is to tell.
        if has_viewers && !prop.is_display() && !news && phase != 0 && phase != now {
            return;
        }
        let mut updates = SmallVec::<[Bytes; 3]>::new();
        if has_viewers {
            let velocity = prop.velocity();
            if pushed && !riding {
                updates.push(encode(&play::SetEntityMotion {
                    entity_id: prop.id,
                    velocity,
                }));
            }
            // A client seats a rider by itself, so only which way it faces
            // is news.
            let from = if riding { prop.pos } else { prop.sent_pos() };
            let to = if prop.is_lost() { from } else { prop.pos };
            updates.extend(step_packet(
                prop.id,
                [from, to],
                [prop.rotation[0], prop.rotation[1], 0.0],
                turned,
                ground,
                !riding && (landed || left),
            ));
            let dirty = prop.dirty;
            updates.extend(metadata(prop, |slot, _| dirty & 1 << slot != 0));
        }
        prop.dirty = 0;
        prop.sent_angles = angles;
        prop.set(flag::PUSHED, false);
        prop.set(flag::SENT_GROUNDED, ground);
        prop.set(flag::RODE, riding);
        // A step too small to send still counts towards the next one.
        if !has_viewers || landed || left || moved(prop.sent_pos(), prop.pos) {
            prop.sync_pos();
        }
        let id = prop.id;
        for body in updates {
            self.broadcast_entity(id, body);
        }
    }
}

fn click(player: &Player, now: i64) -> Click {
    Some((player.uuid.as_u128(), now))
}
