//! Commands changing what an entity saves, and telling its viewers.

use bytes::Bytes;
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    Text, encode,
    item::ItemStack,
    packets::play::{self, EntityData},
};
use smallvec::SmallVec;

use super::{
    Game,
    commands::{Origin, resolve_words},
    effects::AttributeUpdate,
    items::pairing_of,
    stands,
};
use crate::{
    effects::EffectId,
    entity::{
        ARROWS, BOATS, BOBBERS, CARTS, CRYSTALS, CUSHIONS, Entities, FIREBALLS, FRAMES, ITEMS,
        LARGE_FIREBALLS, ORBS, PAINTINGS, PEARLS, PROPS, ROCKETS, STANDS, Slot, TNT, edit::Edited,
        fireball::Blast, riding::Vehicle,
    },
};

const GLOWING: u8 = 64;

/// The part of an entity's look that every kind has.
#[derive(Default, PartialEq)]
struct Common {
    flags: u8,
    air: i32,
    name: Option<Tag>,
    named: bool,
    silent: bool,
    floats: bool,
    frozen: i32,
    display: Option<glowberry_data::BlockState>,
}

impl Common {
    /// Mobs, stands and displays send most of this themselves.
    fn of(entities: &Entities, slot: Slot) -> Self {
        let frozen = |ticks| Self {
            frozen: ticks,
            ..Self::default()
        };
        match slot.pool() {
            STANDS | PROPS | BOBBERS => return Self::default(),
            _ if slot.is_mob() => return frozen(i32::from(entities.mob(slot).frozen_ticks)),
            _ => {}
        }
        let (_, extra) = entities.saved_fields(slot);
        let on = |key| extra.is_some_and(|data| data.bool(key) == Some(true));
        let burning = on("HasVisualFire")
            || match slot.pool() {
                ITEMS => entities.item(slot).saved.fire_visible,
                ORBS => entities.orb(slot).saved.fire_visible,
                BOATS => entities.boat(slot).cargo.saved.fire_visible,
                ARROWS => entities.arrow(slot).fire_visible,
                FIREBALLS | LARGE_FIREBALLS => {
                    let ball = entities.fireball(slot);
                    !ball.guided()
                        && ball.thrown().is_none()
                        && ball
                            .blast()
                            .is_none_or(|blast| matches!(blast, Blast::Fireball(_)))
                }
                _ => false,
            };
        let unseen = slot.pool() == FRAMES && entities.frame(slot).invisible;
        Self {
            display: match slot.pool() {
                CARTS => extra.and_then(|data| data.get("DisplayState")),
                TNT => extra.and_then(|data| data.get("block_state")),
                _ => None,
            }
            .and_then(crate::entity::saved::read_state),
            flags: u8::from(burning)
                | u8::from(unseen) << 5
                | if on("Glowing") { GLOWING } else { 0 },
            air: extra.and_then(|data| data.int("Air")).unwrap_or(300),
            name: extra.and_then(|data| data.get("CustomName")).cloned(),
            named: on("CustomNameVisible"),
            silent: on("Silent"),
            floats: entities.floats(slot),
            frozen: extra.and_then(|data| data.int("TicksFrozen")).unwrap_or(0),
        }
    }

    /// Tells a viewer who thinks it looks like `before`.
    fn update(
        &self,
        id: i32,
        slot: Slot,
        before: &Self,
        rocket: Option<&ItemStack>,
    ) -> Option<Bytes> {
        let name = self.name.clone().map(Text::from_nbt);
        let mut values = SmallVec::<[(u8, EntityData); 7]>::new();
        let mut put = |slot, value, same: bool| {
            if !same {
                values.push((slot, value));
            }
        };
        let flags = EntityData::Byte(self.flags);
        put(play::ENTITY_SHARED_FLAGS, flags, self.flags == before.flags);
        let air = EntityData::VarInt(self.air);
        put(play::ENTITY_AIR_SUPPLY, air, self.air == before.air);
        let title = EntityData::OptionalText(name.as_ref());
        put(play::ENTITY_CUSTOM_NAME, title, self.name == before.name);
        let named = EntityData::Bool(self.named);
        put(
            play::ENTITY_CUSTOM_NAME_VISIBLE,
            named,
            self.named == before.named,
        );
        let silent = EntityData::Bool(self.silent);
        put(play::ENTITY_SILENT, silent, self.silent == before.silent);
        let floats = EntityData::Bool(self.floats);
        put(
            play::ENTITY_NO_GRAVITY,
            floats,
            self.floats == before.floats,
        );
        let frozen = EntityData::VarInt(self.frozen);
        put(
            play::ENTITY_TICKS_FROZEN,
            frozen,
            self.frozen == before.frozen,
        );
        if let Some(stack) = rocket {
            values.push((play::THROWN_ITEM, EntityData::ItemStack(stack)));
        }
        if self.display != before.display {
            let state = self.display.map(|s| u32::from(s.0));
            values.push(match slot.pool() {
                CARTS => (11, EntityData::OptionalBlockState(state)),
                TNT => (
                    9,
                    EntityData::BlockState(
                        state.unwrap_or(u32::from(glowberry_data::block::TNT.0)),
                    ),
                ),
                _ => unreachable!(),
            });
        }
        (!values.is_empty()).then(|| {
            encode(&play::SetEntityData {
                entity_id: id,
                values: &values,
            })
        })
    }
}

/// Everything a player is sent when an entity comes into view.
pub(super) fn introduce(entities: &Entities, slot: Slot, kinds: [i32; 2]) -> SmallVec<[Bytes; 3]> {
    let mut packets = pairing_of(entities, slot, kinds);
    // Few entities carry a name or the like, and mobs send their own.
    if !slot.is_mob() && entities.saved_fields(slot).1.is_some() {
        let look = Common::of(entities, slot);
        let plain = Common {
            // Its own packets have these.
            flags: look.flags & !GLOWING,
            floats: look.floats,
            air: if look.air == 0 { 0 } else { 300 },
            ..Common::default()
        };
        packets.extend(look.update(entities.identity(slot).0, slot, &plain, None));
    }
    packets
}

/// What viewers have been told of an entity, to find what an edit changed.
struct Look {
    common: Common,
    own: SmallVec<[Bytes; 3]>,
    gear: SmallVec<[u8; 8]>,
    effects: SmallVec<[EffectId; 4]>,
    velocity: Option<[f64; 3]>,
}

impl Look {
    fn of(entities: &Entities, slot: Slot, kinds: [i32; 2]) -> Self {
        let own = match slot.pool() {
            STANDS => {
                let stand = entities.stand(slot);
                let mut own = stands::pairing(stand);
                own[1] = stands::metadata(stand, stands::Look::Everything);
                own.remove(0);
                own
            }
            FIREBALLS | LARGE_FIREBALLS => {
                super::fireballs::metadata(entities.fireball(slot), true)
                    .into_iter()
                    .collect()
            }
            CRYSTALS => super::crystals::metadata(entities.crystal(slot), true)
                .into_iter()
                .collect(),
            PAINTINGS => super::paintings::metadata(entities.painting(slot), true)
                .into_iter()
                .collect(),
            CUSHIONS => super::cushions::metadata(entities.cushion(slot), true)
                .into_iter()
                .collect(),
            // These notice for themselves.
            PROPS => SmallVec::new(),
            _ => {
                let mut own = pairing_of(entities, slot, kinds);
                own.remove(0);
                own
            }
        };
        let (gear, effects) = match slot.pool() {
            STANDS => {
                let stand = entities.stand(slot);
                let gear = stand.gear().map(|(slot, _)| slot as u8).collect();
                (gear, SmallVec::new())
            }
            _ if slot.is_mob() => {
                let mob = entities.mob(slot);
                let gear = mob.equipped().map(|(slot, ..)| slot).collect();
                (gear, mob.effects.iter().map(|effect| effect.id).collect())
            }
            _ => Default::default(),
        };
        Self {
            common: Common::of(entities, slot),
            own,
            gear,
            effects,
            velocity: entities.thrown_velocity(slot),
        }
    }
}

impl Game {
    /// Has an entity take on its saved data as a command has changed it.
    /// Returns false if the command fails, which as in vanilla can leave it
    /// half done.
    pub(super) fn edit_entity(&mut self, slot: Slot, mut data: Compound) -> bool {
        let (id, _, pos) = self.entities.identity(slot);
        let origin = Origin::Branch(pos, Some(id));
        // A name that isn't text counts as none. It is kept as it was given.
        if let Some(name) = data.get("CustomName")
            && self
                .entities
                .saved_fields(slot)
                .1
                .and_then(|d| d.get("CustomName"))
                != Some(name)
            && resolve_words(self, origin, name.clone()).is_none()
        {
            data.remove("CustomName");
        }
        let words = (slot.pool() == PROPS && self.entities.prop_mut(slot).words_mut().is_some())
            .then(|| data.remove("text"))
            .flatten()
            .filter(|tag| matches!(tag, Tag::String(_) | Tag::List(_) | Tag::Compound(_)));

        let kinds = [self.item_entity_type, self.orb_entity_type];
        let seen = self.players.iter().any(|p| p.tracking.contains(&id));
        let before = seen.then(|| Look::of(&self.entities, slot, kinds));
        let tracked_motion = before
            .as_ref()
            .is_some_and(|look| look.velocity.is_none())
            .then(|| self.entities.velocity(slot));
        let frame = (slot.pool() == FRAMES).then(|| self.entities.frame(slot).clone());
        let homes = self.entities.villager_places(slot);
        let listed = |entities: &Entities| {
            let extra = entities.saved_fields(slot).1;
            extra.and_then(|data| data.get("attributes")).cloned()
        };
        let attributes = listed(&self.entities);

        let now = self.world.game_time();
        let mobs = self.world.mob_registry();
        let Some(edited) = self.entities.rewrite(slot, data, mobs, now) else {
            return false;
        };
        let Edited::Kept { moved, lead } = edited else {
            if matches!(edited, Edited::Gone) {
                return true;
            }
            // A failed position read still applies motion and metadata. Keep
            // the last finite position as the viewer's movement base.
            if let Some(before) = before {
                if let Some(previous) = tracked_motion {
                    let velocity = self.entities.velocity(slot);
                    if velocity != previous {
                        self.broadcast_entity(
                            id,
                            encode(&play::SetEntityMotion {
                                entity_id: id,
                                velocity,
                            }),
                        );
                    }
                }
                self.show_edit(slot, before, kinds);
            }
            return false;
        };
        if let Some(target) = lead {
            self.retie(slot, target);
        }
        if let Some(frame) = frame {
            self.frame_told(slot);
            // A map it still shows puts its marker back when it is next sent.
            self.world.maps().remove_frame(&frame);
        }
        if let Some(homes) = homes {
            self.check_villager_places(slot, homes);
        }
        if let Some(said) = words.and_then(|words| {
            let pos = self.entities.identity(slot).2;
            resolve_words(self, Origin::Branch(pos, Some(id)), words)
        }) {
            self.entities.prop_mut(slot).say(said);
        }
        // A rider stays in its seat wherever its own data says it is.
        let mount = self.entities.parent(slot).filter(|&id| id != 0);
        if let Some(vehicle) = mount
            .and_then(|id| self.entities.by_id(id))
            .and_then(Vehicle::of)
        {
            self.entities.position_rider(vehicle, slot, false);
        }
        if moved {
            self.views_changed |= slot.pool() == PEARLS;
            self.show_put(slot);
            self.seat_riders(id, None);
        }
        if let Some(before) = before {
            self.show_edit(slot, before, kinds);
        }
        let edited = listed(&self.entities);
        if attributes != edited {
            self.attributes_edited(slot, attributes, edited);
        }
        true
    }

    fn show_edit(&self, slot: Slot, before: Look, kinds: [i32; 2]) {
        let id = self.entities.identity(slot).0;
        let after = Look::of(&self.entities, slot, kinds);
        // Reloading a fireball repeats its item even on a power-only edit.
        let repeat_item = matches!(slot.pool(), FIREBALLS | LARGE_FIREBALLS)
            && self.entities.fireball(slot).holds_item();
        for body in &after.own {
            if repeat_item || !before.own.contains(body) {
                self.broadcast_entity(id, body.clone());
            }
        }
        // Reloading a rocket repeats the stack even when only its lifetime
        // changed. A different stack already went out with its own metadata.
        let rocket = (slot.pool() == ROCKETS && before.own == after.own).then(|| {
            let ball = self.entities.fireball(slot);
            ball.stack(ball.thrown().expect("rocket"))
        });
        if let Some(body) = after
            .common
            .update(id, slot, &before.common, rocket.as_ref())
        {
            self.broadcast_entity(id, body);
        }
        let bare: SmallVec<[(u8, ItemStack); 8]> = before
            .gear
            .iter()
            .filter(|slot| !after.gear.contains(slot))
            .map(|&slot| (slot, ItemStack::EMPTY))
            .collect();
        if !bare.is_empty() {
            self.broadcast_entity(
                id,
                encode(&play::SetEquipment {
                    entity_id: id,
                    slots: &bare,
                }),
            );
        }
        for &effect in &before.effects {
            if !after.effects.contains(&effect) {
                let update = AttributeUpdate::Effect(effect);
                self.entities
                    .mob(slot)
                    .effect_attributes(update, |body| self.broadcast_entity(id, body));
            }
        }
        if let Some(velocity) = after.velocity
            && before.velocity != after.velocity
        {
            // A moving fireball reports its accelerated velocity on its
            // next tracking update. A stop still needs a final zero.
            if velocity != [0.; 3]
                && matches!(slot.pool(), FIREBALLS | LARGE_FIREBALLS)
                && !self.entities.is_guided(slot)
            {
                return;
            }
            self.broadcast_projectile_motion(slot, id, velocity);
        }
    }
}
