//! What an attribute comes to on a living entity, with its gear and effects,
//! and what happens when a command changes one.
use std::borrow::Cow;

use glowberry_data::{Aabb, StaticRegistry};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    encode,
    item::ItemStack,
    packets::play::{AttributeModifier, GameMode, UpdateAttributes},
};
use smallvec::SmallVec;

use super::{Game, Player, effects::Living, mobs::distance_to_box};
use crate::{
    effects::{Effects, freezing_slowdown},
    enchantments,
    entity::{
        STANDS, Slot,
        attributes::{self, Change},
    },
};

/// Attributes that clients have no use for, so vanilla never sends them.
#[rustfmt::skip]
const UNSENT: [&str; 8] = [
    "minecraft:attack_damage",
    "minecraft:attack_knockback",
    "minecraft:follow_range",
    "minecraft:knockback_resistance",
    "minecraft:spawn_reinforcements",
    "minecraft:tempt_range",
    "minecraft:waypoint_receive_range",
    "minecraft:waypoint_transmit_range",
];

/// A mob keeps this one in a field of its own until its list is needed.
const SPAWN_BONUS: &str = "minecraft:random_spawn_bonus";

/// One modifier and where it came from doesn't matter.
pub(super) struct Modifier {
    pub id: Cow<'static, str>,
    pub amount: f64,
    pub operation: i32,
    gear: Option<usize>,
}

impl Modifier {
    fn new(id: impl Into<Cow<'static, str>>, amount: f64, operation: i32) -> Self {
        Self {
            id: id.into(),
            amount,
            operation,
            gear: None,
        }
    }

    fn view(&self) -> AttributeModifier<'_> {
        AttributeModifier {
            id: &self.id,
            amount: self.amount,
            operation: self.operation,
        }
    }
}

impl From<AttributeModifier<'_>> for Modifier {
    fn from(modifier: AttributeModifier<'_>) -> Self {
        Self::new(modifier.id.to_owned(), modifier.amount, modifier.operation)
    }
}

type Modifiers = SmallVec<[Modifier; 4]>;

/// Modifiers in force on an entity, one for each id. Anything saved under an
/// id that gear or an effect brings is out of date.
#[derive(Default)]
struct Gathered(Modifiers);

impl Gathered {
    fn push(&mut self, modifier: Modifier) {
        if !self.0.iter().any(|known| known.id == modifier.id) {
            self.0.push(modifier);
        }
    }

    /// What a stack brings in a network equipment slot, from its own
    /// component or its item's.
    fn wear(&mut self, effects: &Effects, slot: usize, stack: &ItemStack, name: &str) {
        gear_modifiers(stack, slot, |attribute, id, amount, operation| {
            if attribute == name && !effects.gear_removed(name, Some(id)) {
                let mut modifier = Modifier::new(id.to_owned(), amount, operation);
                modifier.gear = Some(slot);
                self.push(modifier);
            }
        });
    }

    fn effects(&mut self, effects: &Effects, name: &str) {
        let id = registry().id_of(name).unwrap_or(usize::MAX as _);
        for modifier in effects.modifiers(id as u16) {
            self.push(modifier.into());
        }
    }

    fn slowed(&mut self, frozen_ticks: u8, name: &str) {
        if name == "minecraft:movement_speed" && frozen_ticks > 0 {
            let amount = freezing_slowdown(frozen_ticks);
            self.push(Modifier::new("minecraft:powder_snow", amount, 0));
        }
    }

    fn saved<'a>(&mut self, saved: impl Iterator<Item = AttributeModifier<'a>>) {
        for modifier in saved {
            self.push(modifier.into());
        }
    }
}

fn gear_modifiers(stack: &ItemStack, slot: usize, mut each: impl FnMut(&str, &str, f64, i32)) {
    if stack.is_empty() {
        return;
    }
    super::mobs::stack_modifiers(stack, slot, &mut each);
    for (name, id, operation, amount) in enchantments::equipment_modifiers(stack, 1 << slot) {
        each(name, id, amount, i32::from(operation));
    }
}

fn registry() -> &'static StaticRegistry {
    StaticRegistry::get("minecraft:attribute").expect("vanilla attributes")
}

/// The protocol registry has 40 attributes. A single mask also coalesces
/// both hands of a swap into one update per attribute.
#[derive(Clone, Copy, Default)]
pub(super) struct AttributeSet(u64);

impl AttributeSet {
    pub(super) fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub(super) fn insert(&mut self, name: &str) {
        if let Some(id) = registry().id_of(name) {
            self.0 |= 1u64 << id;
        }
    }

    pub(super) fn names(mut self) -> impl Iterator<Item = &'static str> {
        std::iter::from_fn(move || {
            if self.0 == 0 {
                return None;
            }
            let index = self.0.trailing_zeros() as usize;
            self.0 &= self.0 - 1;
            Some(registry().entries[index])
        })
    }
}

impl Player {
    pub(super) fn attribute_base(&self, name: &str) -> Option<f64> {
        let usual = if name == "minecraft:movement_speed" {
            f64::from(self.walk_speed)
        } else {
            attributes::player_base(name)?
        };
        let entry = attributes::entry(self.attributes.as_deref(), name);
        Some(entry.and_then(attributes::base).unwrap_or(usual))
    }

    /// Modifiers independent of the equipment slots.
    fn worn_in(&self, name: &str) -> Gathered {
        let mut all = Gathered::default();
        all.effects(&self.effects, name);
        all.slowed(self.frozen_ticks, name);
        for location in ["minecraft:movement_speed", "minecraft:movement_efficiency"] {
            if name == location {
                all.saved(self.location_modifiers(location));
            }
        }
        if name == "minecraft:movement_speed" && self.sprinting {
            all.push(Modifier::new("minecraft:sprinting", f64::from(0.3_f32), 2));
        }
        if self.game_mode == GameMode::Creative {
            match name {
                "minecraft:block_interaction_range" => {
                    all.push(Modifier::new("minecraft:creative_mode_block_range", 0.5, 0));
                }
                "minecraft:entity_interaction_range" => {
                    all.push(Modifier::new("minecraft:creative_mode_entity_range", 2., 0));
                }
                _ => {}
            }
        }
        all.saved(attributes::modifiers(attributes::entry(
            self.attributes.as_deref(),
            name,
        )));
        all
    }

    fn mark_gear(&self, stack: &ItemStack, slot: usize, changed: &mut AttributeSet) {
        gear_modifiers(stack, slot, |name, id, _, _| {
            if !UNSENT.contains(&name) && !self.effects.gear_removed(name, Some(id)) {
                changed.insert(name);
            }
        });
    }

    pub(super) fn gear_changed(&mut self, slot: usize, stack: &ItemStack) {
        let previous = &self.sent_equipment[slot];
        let replaced = !previous.same_kind(stack);
        let mut changed = AttributeSet::default();
        if replaced {
            self.mark_gear(previous, slot, &mut changed);
        }
        self.remove_gear_overrides(slot);
        if replaced {
            self.mark_gear(stack, slot, &mut changed);
        }
        self.pending_attributes.0 |= changed.0;
    }

    /// /clear can give the same stack back before equipment is synchronised.
    /// Remember which values to send even if the final stacks compare equal.
    pub(super) fn remove_gear_overrides(&mut self, slot: usize) {
        for modifier in self.effects.gear_changed(slot) {
            let name = modifier.attribute;
            self.pending_attributes.insert(name);
            if let Some(list) = &mut self.attributes {
                let base = attributes::player_base(name).unwrap_or_default();
                attributes::change_implicit(list, name, base, Change::Remove(&modifier.id));
                if list.is_empty() {
                    self.attributes = None;
                }
            }
        }
    }

    fn equipped_modifiers(&self, name: &str) -> Gathered {
        let mut all = Gathered::default();
        for (slot, stack) in self.equipment() {
            all.wear(&self.effects, usize::from(slot), &stack, name);
        }
        all.saved(self.worn_in(name).0.iter().map(Modifier::view));
        all
    }

    /// `usual` works out an attribute that nothing has changed, which is
    /// every one unless a command or a save says otherwise.
    pub(super) fn tuned(&self, name: &str, usual: impl FnOnce() -> f64) -> f64 {
        if attributes::entry(self.attributes.as_deref(), name).is_none() {
            return usual();
        }
        self.equipped_attribute(name)
    }

    /// Damage and attacks also need the full calculation after an item
    /// modifier was removed. Ordinary movement keeps its usual fast path.
    pub(super) fn combat_attribute(&self, name: &str, usual: impl FnOnce() -> f64) -> f64 {
        if self.effects.gear_removed(name, None) {
            self.equipped_attribute(name)
        } else {
            self.tuned(name, usual)
        }
    }

    fn equipped_attribute(&self, name: &str) -> f64 {
        let all = self.equipped_modifiers(name);
        let base = self.attribute_base(name).unwrap_or_default();
        attributes::value(name, base, || all.0.iter().map(Modifier::view))
    }

    pub(super) fn max_health(&self) -> f32 {
        self.tuned("minecraft:max_health", || {
            f64::from(self.effects.player_max_health())
        }) as f32
    }

    pub(super) fn max_absorption(&self) -> f32 {
        self.tuned("minecraft:max_absorption", || {
            f64::from(self.effects.absorption_cap(0.))
        }) as f32
    }

    pub(super) fn luck(&self) -> f32 {
        self.tuned("minecraft:luck", || f64::from(self.effects.luck())) as f32
    }

    /// See [`crate::vitals::Landing::damage`].
    pub(super) fn fall_care(&self) -> [f64; 2] {
        [
            self.tuned("minecraft:safe_fall_distance", || {
                crate::vitals::SAFE_FALL_DISTANCE
                    + f64::from(self.effects.level("minecraft:jump_boost"))
            }),
            self.tuned("minecraft:fall_damage_multiplier", || 1.),
        ]
    }

    pub(super) fn block_range(&self) -> f64 {
        self.tuned("minecraft:block_interaction_range", || {
            if self.game_mode == GameMode::Creative {
                5.
            } else {
                4.5
            }
        })
    }

    /// Three extra blocks allow for movement since the client saw the entity.
    pub(super) fn entity_reach(&self) -> f64 {
        let range = self.tuned("minecraft:entity_interaction_range", || {
            if self.game_mode == GameMode::Creative {
                5.
            } else {
                3.
            }
        });
        range + 3.
    }

    pub(super) fn reaches(&self, bounds: Aabb) -> bool {
        distance_to_box(self.actor().eye_position(), bounds) < self.entity_reach().powi(2)
    }

    pub(super) fn scale(&self) -> f32 {
        self.tuned("minecraft:scale", || 1.) as f32
    }

    /// Reads the saved list. The ability to walk fast has the say over the
    /// base of a player's speed when they join.
    pub(super) fn load_attributes(nbt: &Compound) -> Option<Box<Compound>> {
        let mut list = attributes::unusual(nbt)?;
        attributes::forget_base(&mut list, "minecraft:movement_speed");
        (!list.is_empty()).then_some(list)
    }

    /// Bases outlast a death. Modifiers don't, and nor does a speed.
    pub(super) fn respawn_attributes(&mut self) {
        self.sent_equipment = [ItemStack::EMPTY; 6];
        self.pending_attributes = AttributeSet::default();
        self.location_groups = 0;
        self.teleport_support = None;
        let Some(mut list) = self.attributes.take() else {
            return;
        };
        attributes::drop_modifiers(&mut list);
        attributes::forget_base(&mut list, "minecraft:movement_speed");
        self.attributes = (!list.is_empty()).then_some(list);
    }

    /// The client forgets its modifiers, but vanilla remembers which bases
    /// it has seen. Retained gear takes effect on the next equipment pass.
    pub(super) fn send_respawn_attributes(&self) {
        let mut bases = self.paired_attributes;
        bases.insert("minecraft:movement_speed");
        bases.insert("minecraft:block_interaction_range");
        bases.insert("minecraft:entity_interaction_range");
        for tag in self
            .attributes
            .iter()
            .flat_map(|nbt| nbt.list("attributes").unwrap_or_default())
        {
            if let Some(name) = tag.as_compound().and_then(|entry| entry.str("id")) {
                bases.insert(name);
            }
        }
        for name in bases.names() {
            if let Some(base) = self.attribute_base(name)
                && let Some(body) = packet(self.entity_id, name, base, &self.worn_in(name).0)
            {
                self.send_bytes(body);
            }
        }
    }

    /// Every attribute that differs from the usual, for this player's client
    /// or one that has just come into view.
    pub(super) fn changed_attributes(&self, mut send: impl FnMut(bytes::Bytes)) {
        for tag in self
            .attributes
            .iter()
            .flat_map(|nbt| nbt.list("attributes").unwrap_or_default())
        {
            if let Some(name) = tag.as_compound().and_then(|entry| entry.str("id"))
                && let Some(body) = self.attribute_packet(name)
            {
                send(body);
            }
        }
    }

    pub(super) fn attribute_packet(&self, name: &str) -> Option<bytes::Bytes> {
        packet(
            self.entity_id,
            name,
            self.attribute_base(name)?,
            &self.equipped_modifiers(name).0,
        )
    }
}

fn packet(entity_id: i32, name: &str, base: f64, modifiers: &[Modifier]) -> Option<bytes::Bytes> {
    if UNSENT.contains(&name) {
        return None;
    }
    let id = registry().id_of(name)? as i32;
    let modifiers: SmallVec<[_; 4]> = modifiers.iter().map(Modifier::view).collect();
    Some(encode(&UpdateAttributes {
        entity_id,
        attributes: &[(id, base, &modifiers)],
    }))
}

impl Living {
    /// Goes to the dimension an entity is in, if it is a living one.
    pub(super) fn enter(game: &mut Game, id: i32) -> Option<Self> {
        let find = |players: &[Player], pool: &crate::entity::Entities| {
            if let Some(index) = players.iter().position(|p| p.entity_id == id) {
                return Some(Self::Player(index));
            }
            let slot = pool.by_id(id)?;
            Self::of(slot)
        };
        let (dimension, target) = game
            .entity_sets()
            .find_map(|(dim, players, pool)| Some((dim, find(players, pool)?)))?;
        game.enter(dimension);
        Some(target)
    }

    fn of(slot: Slot) -> Option<Self> {
        if slot.is_mob() {
            Some(Self::Mob(slot))
        } else {
            (slot.pool() == STANDS).then_some(Self::Stand(slot))
        }
    }

    /// Removing a transient modifier leaves its item or effect in place.
    pub(super) fn remove_modifier(self, game: &mut Game, name: &str, id: &str) -> bool {
        if self.has_saved_modifier(game, name, id) {
            game.change_attribute(self, name, Change::Remove(id));
            return true;
        }
        // Even an unsuccessful removal lists the base in the next /data query.
        if !matches!(self, Self::Player(_))
            && let Some(base) = self.attribute_base(game, name)
        {
            game.change_attribute(self, name, Change::Base(base));
        }
        let Some(attribute) = registry().id_of(name) else {
            return false;
        };
        if !self
            .effects(game)
            .remove_effect_modifier(attribute as u16, id)
        {
            let Some(slot) = self
                .attribute_modifiers(game, name)
                .iter()
                .find(|m| m.id == id)
                .and_then(|m| m.gear)
            else {
                return false;
            };
            self.effects(game).remove_gear_modifier(
                slot,
                registry().entries[attribute as usize],
                id,
            );
        }
        game.attribute_changed(self, name);
        true
    }

    fn has_saved_modifier(self, game: &Game, name: &str, id: &str) -> bool {
        let extra = match self {
            Self::Player(index) => game.players[index].attributes.as_deref(),
            Self::Mob(slot) => {
                let mob = game.entities.mob(slot);
                if name == "minecraft:follow_range"
                    && id == SPAWN_BONUS
                    && mob.follow_bonus.is_finite()
                {
                    return true;
                }
                mob.extra.as_deref()
            }
            Self::Stand(slot) => game.entities.stand(slot).extra.as_deref(),
        };
        attributes::modifiers(attributes::entry(extra, name)).any(|modifier| modifier.id == id)
    }

    /// The base, or nothing if this sort of entity lacks the attribute.
    pub(super) fn attribute_base(self, game: &Game, name: &str) -> Option<f64> {
        match self {
            Self::Player(index) => game.players[index].attribute_base(name),
            Self::Mob(slot) => {
                let mob = game.entities.mob(slot);
                Some(mob.saved_attribute(name, mob.default_attribute(name)?).0)
            }
            Self::Stand(slot) => {
                let usual = crate::entity::stand::Stand::default_attribute(name)?;
                let entry = attributes::entry(game.entities.stand(slot).extra.as_deref(), name);
                Some(entry.and_then(attributes::base).unwrap_or(usual))
            }
        }
    }

    /// What `base reset` goes back to.
    pub(super) fn default_attribute(self, game: &Game, name: &str) -> Option<f64> {
        match self {
            Self::Player(_) => attributes::player_base(name),
            Self::Mob(slot) => game.entities.mob(slot).default_attribute(name),
            Self::Stand(_) => crate::entity::stand::Stand::default_attribute(name),
        }
    }

    /// Everything that changes the attribute besides its base.
    pub(super) fn attribute_modifiers(self, game: &Game, name: &str) -> Modifiers {
        let mut all = Gathered::default();
        match self {
            Self::Player(index) => {
                let player = &game.players[index];
                all = player.equipped_modifiers(name);
            }
            Self::Mob(slot) => {
                let mob = game.entities.mob(slot);
                for (slot, _, stack) in mob.attribute_gear() {
                    all.wear(&mob.effects, usize::from(slot), &stack, name);
                }
                all.saved(mob.own_modifiers(name).0.iter().map(Modifier::view));
            }
            Self::Stand(slot) => {
                let stand = game.entities.stand(slot);
                for (slot, stack) in stand.gear() {
                    all.wear(&stand.effects, slot, stack, name);
                }
                all.saved(stand_modifiers(stand, name).0.iter().map(Modifier::view));
            }
        }
        all.0
    }

    pub(super) fn attribute(self, game: &Game, name: &str) -> Option<f64> {
        let mut base = self.attribute_base(game, name)?;
        if let Self::Mob(slot) = self
            && name == "minecraft:movement_speed"
        {
            let mob = game.entities.mob(slot);
            base += mob.ty.hooks.speed_bonus.map_or(0., |bonus| bonus(mob));
        }
        let modifiers = self.attribute_modifiers(game, name);
        Some(attributes::value(name, base, || {
            modifiers.iter().map(Modifier::view)
        }))
    }
}

impl crate::entity::stand::Stand {
    pub(super) fn absorption_packet(&self) -> Option<bytes::Bytes> {
        let name = "minecraft:max_absorption";
        let entry = attributes::entry(self.extra.as_deref(), name);
        if entry.is_none() && self.effects.level("minecraft:absorption") == 0 {
            return None;
        }
        let base = entry.and_then(attributes::base).unwrap_or(0.);
        packet(self.id, name, base, &stand_modifiers(self, name).0)
    }
}

fn stand_modifiers(stand: &crate::entity::stand::Stand, name: &str) -> Gathered {
    let mut all = Gathered::default();
    all.effects(&stand.effects, name);
    all.saved(attributes::modifiers(attributes::entry(
        stand.extra.as_deref(),
        name,
    )));
    all
}

impl crate::entity::mob::Mob {
    /// What isn't gear.
    fn own_modifiers(&self, name: &str) -> Gathered {
        let mut all = Gathered::default();
        all.effects(&self.effects, name);
        all.slowed(self.frozen_ticks, name);
        if name == "minecraft:follow_range" && self.follow_bonus.is_finite() {
            all.push(Modifier::new(SPAWN_BONUS, self.follow_bonus, 1));
        }
        if name == "minecraft:movement_speed"
            && self.age < 0
            && let Some(baby) = self.ty.hostile.as_ref().and_then(|hostile| hostile.baby)
        {
            all.push(Modifier::new(
                "minecraft:baby",
                baby.speed_multiplier - 1.,
                1,
            ));
        }
        all.saved(self.saved_attribute(name, 0.).1);
        all
    }

    pub(super) fn defence(&self, name: &str, usual: f32) -> f32 {
        if self.effects.previous_gear().is_none() && !self.effects.gear_removed(name, None) {
            return usual;
        }
        let mut all = Gathered::default();
        for (slot, _, stack) in self.attribute_gear() {
            all.wear(&self.effects, usize::from(slot), &stack, name);
        }
        all.saved(self.own_modifiers(name).0.iter().map(Modifier::view));
        let base = self
            .saved_attribute(name, self.default_attribute(name).unwrap_or_default())
            .0;
        attributes::value(name, base, || all.0.iter().map(Modifier::view)) as f32
    }

    /// Those a save, a command or its type's own rolls have changed, for
    /// somebody who has just seen it.
    pub(super) fn saved_attributes(&self, mut send: impl FnMut(bytes::Bytes)) {
        for name in names(self.extra.as_deref().and_then(|nbt| nbt.get("attributes"))) {
            // The movement update immediately following pairing carries this base.
            if name == "minecraft:movement_speed"
                && self.pending_speed_change().is_some()
                && self.movement_due()
            {
                continue;
            }
            if let Some(usual) = self.default_attribute(name) {
                let base = self.saved_attribute(name, usual).0;
                packet(self.id, name, base, &self.own_modifiers(name).0).map(&mut send);
            }
        }
    }
}

/// The attributes in a saved list.
fn names(list: Option<&Tag>) -> impl Iterator<Item = &str> {
    list.and_then(Tag::as_list)
        .into_iter()
        .flatten()
        .filter_map(|tag| tag.as_compound()?.str("id"))
}

impl Game {
    /// Follows up on `/data` changing the list of a mob or a stand.
    pub(super) fn attributes_edited(
        &mut self,
        slot: Slot,
        before: Option<Tag>,
        after: Option<Tag>,
    ) {
        let entries = |tag: &Option<Tag>| tag.as_ref().and_then(Tag::as_list).map(<[Tag]>::to_vec);
        let before = entries(&before).unwrap_or_default();
        let mut changed = entries(&after).unwrap_or_default();
        changed.retain(|entry| !before.contains(entry));
        if let Some(target) = Living::of(slot) {
            for name in names(Some(&Tag::List(changed.into()))) {
                self.attribute_changed(target, name);
            }
        }
    }

    /// Once viewers have seen the new stack, remove any command replacement
    /// for a modifier belonging to the old one and send the resulting value.
    pub(super) fn gear_replaced(&mut self, target: Living, slot: usize) {
        for removed in target.effects(self).gear_changed(slot) {
            self.change_attribute(target, removed.attribute, Change::Remove(&removed.id));
        }
    }

    pub(super) fn finish_gear_edit(&mut self, target: Living) {
        for removed in target.effects(self).take_gear(None) {
            self.change_attribute(target, removed.attribute, Change::Remove(&removed.id));
        }
    }

    /// Changes an attribute the entity is known to have and tells whoever can
    /// see it.
    pub(super) fn change_attribute(&mut self, target: Living, name: &str, change: Change<'_>) {
        let same =
            matches!(change, Change::Base(base) if target.attribute_base(self, name) == Some(base));
        match target {
            Living::Player(index) => {
                let player = &mut self.players[index];
                let usual = if name == "minecraft:movement_speed" {
                    f64::from(player.walk_speed)
                } else {
                    attributes::player_base(name).unwrap_or_default()
                };
                let mut list = player.attributes.take().unwrap_or_default();
                attributes::change_implicit(&mut list, name, usual, change);
                player.attributes = (!list.is_empty()).then_some(list);
            }
            Living::Mob(slot) => self.entities.mob_mut(slot).change_attribute(name, change),
            Living::Stand(slot) => self.entities.stand_mut(slot).change_attribute(name, change),
        }
        if !same {
            self.attribute_changed(target, name);
        }
    }

    pub(super) fn attribute_changed(&mut self, target: Living, name: &str) {
        self.send_attribute(target, name);
        match name {
            // What it has over a lowered maximum goes on its next turn.
            "minecraft:max_health" | "minecraft:max_absorption" => {
                let id = match target {
                    Living::Player(index) => self.players[index].entity_id,
                    Living::Mob(slot) => self.entities.mob(slot).id,
                    Living::Stand(slot) => {
                        let stand = self.entities.stand_mut(slot);
                        stand.wake();
                        stand.id
                    }
                };
                self.entities.refitted.insert(id);
            }
            "minecraft:scale" => {
                if let Living::Player(index) = target {
                    self.fit_stance(index);
                }
            }
            "minecraft:waypoint_transmit_range" | "minecraft:waypoint_receive_range" => {
                if let Living::Player(index) = target {
                    self.players[index].beacon.ranges = None;
                }
            }
            _ => {}
        }
    }

    pub(super) fn send_attribute(&self, target: Living, name: &str) {
        let Some(base) = target.attribute_base(self, name) else {
            return;
        };
        let (id, modifiers) = match target {
            Living::Player(index) => {
                let player = &self.players[index];
                (player.entity_id, player.equipped_modifiers(name))
            }
            Living::Mob(slot) => {
                let mob = self.entities.mob(slot);
                (mob.id, mob.own_modifiers(name))
            }
            Living::Stand(slot) => {
                let stand = self.entities.stand(slot);
                (stand.id, stand_modifiers(stand, name))
            }
        };
        let Some(body) = packet(id, name, base, &modifiers.0) else {
            return;
        };
        if matches!(target, Living::Player(_)) {
            self.broadcast_player(id, body);
        } else {
            self.broadcast_entity(id, body);
        }
    }
}

impl Game {
    pub(super) fn send_player_attributes(&mut self, index: usize, changed: AttributeSet) {
        self.players[index].paired_attributes.0 |= changed.0;
        let player = &self.players[index];
        for name in changed.names() {
            if let Some(body) = player.attribute_packet(name) {
                // A teleport can take a player out of view before the next peer pass.
                let [x, _, z] = player.position;
                let chunk = super::ChunkPos::containing(x, z);
                let percentage = self.shared.config.entity_broadcast_range.get();
                for viewer in &self.players {
                    if viewer.entity_id == player.entity_id
                        || viewer.peers.contains(&player.entity_id)
                            && (!player.moved || viewer.can_track_peer(player, chunk, percentage))
                    {
                        viewer.send_bytes(body.clone());
                    }
                }
            }
        }
    }
}
