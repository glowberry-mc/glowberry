//! Settings and runtime state shared by hostile mob types.

use glowberry_protocol::packets::play::AttributeModifier;
use smallvec::SmallVec;

use super::{GoalMemory, Mob};
use crate::entity::attributes;

pub struct Hostile {
    pub targeting: PlayerTargeting,
    pub despawn: Despawn,
    pub melee: Option<Melee>,
    pub ranged: Option<Ranged>,
    pub burns_in_daylight: bool,
    pub baby: Option<Baby>,
    pub armour: f32,
    pub experience: i32,
}

pub struct Despawn {
    pub in_peaceful: bool,
    pub near: f64,
    pub far: f64,
}

impl Despawn {
    pub const MONSTER: Self = Self {
        in_peaceful: true,
        near: 32.0,
        far: 128.0,
    };
}

pub struct PlayerTargeting {
    /// Number of full goal updates, which run every other tick. Zero disables targeting.
    pub search_interval: u32,
    pub unseen_updates: u8,
    /// Targets closer than this distance (in blocks) are skipped during acquisition.
    pub min_range: f64,
}

/// A ranged goal can share targeting and supply its own projectile and ammunition.
pub struct Ranged {
    pub weapon: &'static str,
    pub projectile: &'static crate::entity::projectile::ProjectileType,
    pub ammunition: fn(&glowberry_protocol::item::ItemStack) -> glowberry_protocol::item::ItemStack,
    pub range: f64,
    pub speed: f64,
    pub draw: u8,
    pub intervals: [u8; 2],
    pub velocity: f32,
    pub aim_lift: f64,
    pub base_damage: fn(crate::vitals::Difficulty, &mut crate::rng::Rng) -> f64,
    pub spread: fn(crate::vitals::Difficulty) -> f32,
    pub sound: &'static str,
}

impl Ranged {
    pub fn hand(&self, mob: &Mob) -> Option<glowberry_protocol::packets::block::Hand> {
        use glowberry_protocol::packets::block::Hand;
        if mob.equipment("mainhand").item().name() == self.weapon {
            Some(Hand::Main)
        } else if mob.equipment("offhand").item().name() == self.weapon {
            Some(Hand::Off)
        } else {
            None
        }
    }
}

pub struct Melee {
    pub damage: f32,
    pub speed: f64,
    pub interval: u8,
    pub reach: f64,
    /// Ticks into the goal before the aggressive pose can appear.
    pub raise_arms_after: u8,
}

#[derive(Clone, Copy)]
pub struct Baby {
    pub dimensions: [f64; 3],
    pub speed_multiplier: f64,
    pub experience_multiplier: f32,
}

#[derive(Clone, Copy, Default)]
pub struct HostileState {
    pub idle_ticks: u16,
    pub unseen: u8,
    pub melee_ticks: u8,
    pub attack_cooldown: u8,
}

impl HostileState {
    /// Between pursuits the unused attack clock counts down to the next check.
    pub(crate) fn waiting(&mut self, interval: u8, update: bool, found: bool) -> bool {
        if interval == 0 || self.melee_ticks != 0 {
            return false;
        }
        self.attack_cooldown = self.attack_cooldown.saturating_sub(1);
        if update && self.attack_cooldown == 0 && !found {
            self.attack_cooldown = interval;
        }
        found && (!update || self.attack_cooldown != 0)
    }
}

impl GoalMemory {
    pub(crate) fn using_ranged_weapon(&self) -> bool {
        self.1[0] != 0
    }

    pub(crate) fn change_melee_target(&mut self) {
        let old = self.hostile();
        self.set_hostile(HostileState {
            idle_ticks: old.idle_ticks,
            attack_cooldown: if old.melee_ticks == 0 {
                old.attack_cooldown
            } else {
                0
            },
            ..Default::default()
        });
    }

    /// Mixed weapon users do not breed. Keep the melee delay in the first
    /// love byte while their attack clock belongs to the ranged weapon.
    pub(crate) fn switch_weapon(&mut self, state: &mut HostileState, interval: u8, ranged: bool) {
        let remaining = &mut self.1[0];
        if ranged {
            if *remaining == 0 {
                let wait = if state.melee_ticks == 0 {
                    state.attack_cooldown
                } else {
                    interval.saturating_sub(state.melee_ticks)
                };
                *remaining = wait.saturating_add(1);
                state.melee_ticks = 0;
                state.attack_cooldown = 0;
            }
            *remaining = remaining.saturating_sub(1).max(1);
        } else if *remaining != 0 {
            state.attack_cooldown = *remaining;
            *remaining = 0;
        }
    }

    pub fn hostile(self) -> HostileState {
        let [a, b, unseen, melee_ticks, attack_cooldown] = self.0;
        HostileState {
            idle_ticks: u16::from_ne_bytes([a, b]),
            unseen,
            melee_ticks,
            attack_cooldown,
        }
    }

    pub fn set_hostile(&mut self, state: HostileState) {
        let [a, b] = state.idle_ticks.to_ne_bytes();
        self.0 = [a, b, state.unseen, state.melee_ticks, state.attack_cooldown];
    }
}

impl Mob {
    pub fn set_aggressive(&mut self, aggressive: bool) {
        if self.flags.aggressive() != aggressive {
            self.flags.0 ^= super::MobFlags::AGGRESSIVE;
            self.sync.dirty = true;
        }
    }

    pub fn follow_range(&self) -> f64 {
        let bonus = if self.follow_bonus.is_finite() {
            self.follow_bonus
        } else {
            0.0
        };
        let base = self.ty.follow_range * (1.0 + bonus);
        if self.extra.is_some() || self.ty.hooks.ballast.is_some() {
            self.attribute("minecraft:follow_range", base)
                .clamp(0.0, 2048.0)
        } else {
            base.min(2048.0)
        }
    }

    pub fn base_attribute(&self, name: &str, fallback: f64) -> f64 {
        if self.ty.hooks.mount.is_some()
            && let Some(bases) = self.data::<super::vanilla::mounts::Bases>()
        {
            return bases.get(name).unwrap_or(fallback);
        }
        if matches!(
            name,
            "minecraft:max_health"
                | "minecraft:spawn_reinforcements"
                | "minecraft:knockback_resistance"
        ) && let Some(rolls) = super::vanilla::zombie::SpawnBonuses::get(self)
        {
            for (id, value) in rolls.entries() {
                if name == id {
                    return value;
                }
            }
        }
        self.ty
            .hooks
            .scaled_attributes
            .iter()
            .find(|(id, _)| *id == name)
            .map_or(fallback, |(_, value)| value(self))
    }

    /// Effective value for an attribute with a fixed starting base.
    pub fn registered_attribute(&self, name: &str) -> Option<f64> {
        Some(self.attribute(name, self.default_attribute(name)?))
    }

    /// See [`crate::vitals::Landing::damage`].
    pub fn fall_care(&self) -> [f64; 2] {
        let tuned = |name, usual| self.registered_attribute(name).unwrap_or(usual);
        let boost = f64::from(self.effects.level("minecraft:jump_boost"));
        [
            tuned("minecraft:safe_fall_distance", 3.) + boost,
            tuned("minecraft:fall_damage_multiplier", 1.),
        ]
    }

    /// Use a contextual base for cases such as a rolled attack or a spawn bonus.
    pub fn attribute(&self, name: &str, fallback: f64) -> f64 {
        let boosted = name == "minecraft:max_health";
        let loaded = self.ballast().is_some();
        if self.extra.is_none() && !boosted && !loaded {
            return self.base_attribute(name, fallback);
        }
        let (mut base, _) = self.saved_attribute(name, fallback);
        if boosted {
            base = self.effects.health_with_boost(base);
        }
        if !loaded && attributes::entry(self.extra.as_deref(), name).is_none() {
            return base;
        }
        attributes::value(name, base, || self.saved_attribute(name, fallback).1)
    }

    /// Unusual saved attributes stay sparse alongside the rest of the entity NBT.
    pub fn saved_attribute(
        &self,
        name: &str,
        fallback: f64,
    ) -> (f64, impl Iterator<Item = AttributeModifier<'_>>) {
        let entry = attributes::entry(self.extra.as_deref(), name);
        let base = entry
            .and_then(attributes::base)
            .unwrap_or_else(|| self.base_attribute(name, fallback));
        let loaded = self.ballast().map_or(&[][..], |load| load.modifiers);
        let loaded = loaded
            .iter()
            .filter(move |modifier| modifier.attribute == name)
            .map(|modifier| AttributeModifier {
                id: modifier.id,
                amount: modifier.amount,
                operation: modifier.operation.into(),
            });
        (base, attributes::modifiers(entry).chain(loaded))
    }
}

impl Mob {
    /// Saves a new base for an attribute, keeping its modifiers.
    pub fn set_attribute(&mut self, name: &str, base: f64) {
        self.change_attribute(name, attributes::Change::Base(base));
    }

    /// A follow range bonus held in the mob moves into the saved list first,
    /// because that list replaces the one written from the bonus.
    pub fn change_attribute(&mut self, name: &str, change: attributes::Change<'_>) {
        let usual = self.default_attribute(name).unwrap_or_default();
        let base = self.base_attribute(name, usual);
        let bonus = std::mem::replace(&mut self.follow_bonus, f64::NAN);
        let mut extra = self.extra.take().unwrap_or_default();
        let nbt = std::sync::Arc::make_mut(&mut extra);
        if bonus.is_finite() {
            let mut list = nbt
                .list("attributes")
                .map(<[_]>::to_vec)
                .unwrap_or_default();
            list.push(crate::entity::saved::follow_entry(
                self.ty.follow_range,
                bonus,
            ));
            nbt.insert("attributes", list);
        }
        if self.saved_scales().iter().any(|&(id, _)| id == name) {
            attributes::change_implicit(nbt, name, base, change);
        } else {
            attributes::change(nbt, name, base, change);
        }
        self.extra = (!extra.is_empty()).then_some(extra);
        if name == "minecraft:scale" {
            self.effects.set_body_scale(self.attribute(name, 1.) as f32);
        }
        self.wake();
    }
}

const EQUIPMENT: [&str; 8] = [
    "mainhand", "offhand", "feet", "legs", "chest", "head", "body", "saddle",
];

impl Mob {
    pub fn equip_loot(&mut self, name: &str, stack: &glowberry_protocol::item::ItemStack) {
        self.set_equipment(name, stack, Some(2.0));
        self.persist();
    }

    /// Keeps it from despawning.
    pub(crate) fn persist(&mut self) {
        std::sync::Arc::make_mut(self.extra.get_or_insert_with(Default::default))
            .insert("PersistenceRequired", true);
    }

    fn defer_gear(&mut self) {
        if self.ticks != 0 && self.effects.previous_gear().is_none() {
            self.effects
                .remember_gear(self.extra.as_deref().and_then(|n| n.compound("equipment")));
        }
    }

    pub(crate) fn set_equipment(
        &mut self,
        name: &str,
        stack: &glowberry_protocol::item::ItemStack,
        chance: Option<f32>,
    ) {
        if self.effects.has_removed_gear()
            && let Some(slot) = EQUIPMENT.iter().position(|&key| key == name)
            && !stack.is_empty()
            && !crate::inventory::same_stack(&self.equipment(name), stack)
        {
            self.effects.edit_gear(slot);
        }
        // A pack's equipment table can roll an empty stack.
        let Some(stack) = stack.to_nbt(|_| {}) else {
            return;
        };
        self.defer_gear();
        if name == "feet" {
            self.sync.flags |= super::MobSync::BOOTS_CHANGED;
        }
        let extra = std::sync::Arc::make_mut(self.extra.get_or_insert_with(Default::default));
        let chance = chance.map(|chance| ("drop_chances", glowberry_nbt::Tag::from(chance)));
        for (map, value) in [("equipment", stack.into())].into_iter().chain(chance) {
            if extra.compound(map).is_none() {
                extra.insert(map, glowberry_nbt::Compound::new());
            }
            let map = extra.compound_mut(map).unwrap();
            map.insert(name, value);
        }
        self.dressed();
    }

    /// Puts `stack` in its hand, or empties it. A drop chance stays as it is.
    pub(crate) fn hold(&mut self, stack: &glowberry_protocol::item::ItemStack) {
        if stack.is_empty() {
            self.strip([0]);
        } else {
            self.set_equipment("mainhand", stack, None);
        }
    }

    /// Remove a slot and its drop chance together, as when a player takes the gear.
    pub(crate) fn unequip(&mut self, name: &str) {
        let slot = EQUIPMENT
            .iter()
            .position(|&key| key == name)
            .expect("equipment slot");
        self.strip([slot as u8]);
        if let Some(extra) = self.extra.as_mut() {
            let extra = std::sync::Arc::make_mut(extra);
            if let Some(chances) = extra.compound_mut("drop_chances") {
                chances.remove(name);
                if chances.is_empty() {
                    extra.remove("drop_chances");
                }
            }
            if extra.is_empty() {
                self.extra = None;
            }
        }
    }

    /// Empties the slots with these network ids. Their drop chances stay.
    pub(crate) fn strip(&mut self, slots: impl IntoIterator<Item = u8>) {
        if self.health > 0. && self.gear().is_some() {
            self.defer_gear();
        }
        self.strip_now(slots);
    }

    fn strip_now(&mut self, slots: impl IntoIterator<Item = u8>) {
        const KEY: &str = "equipment";
        let Some(extra) = &mut self.extra else {
            return;
        };
        let extra = std::sync::Arc::make_mut(extra);
        if let Some(worn) = extra.compound_mut(KEY) {
            for slot in slots {
                if EQUIPMENT[usize::from(slot)] == "feet" {
                    self.sync.flags |= super::MobSync::BOOTS_CHANGED;
                }
                self.effects.edit_gear(usize::from(slot));
                worn.remove(EQUIPMENT[usize::from(slot)]);
            }
            if worn.is_empty() {
                extra.remove(KEY);
            }
        }
        if extra.is_empty() {
            self.extra = None;
        }
        self.dressed();
    }

    /// Takes off everything sure to drop, cursed or not.
    pub(crate) fn shed_kept(&mut self) -> SmallVec<[glowberry_protocol::item::ItemStack; 2]> {
        let (slots, stacks): (SmallVec<[u8; 8]>, _) = self
            .equipped()
            .filter(|&(_, slot, _)| self.equipment_drop_chance(slot) > 1.)
            .map(|(wire, _, stack)| (wire, stack))
            .unzip();
        self.strip(slots);
        stacks
    }

    pub(crate) fn equipment_data(&self, slot: &str) -> Option<&glowberry_nbt::Compound> {
        self.gear()?.compound(slot)
    }

    pub(crate) fn gear(&self) -> Option<&glowberry_nbt::Compound> {
        self.extra.as_ref()?.compound("equipment")
    }

    pub fn equipment(&self, slot: &str) -> glowberry_protocol::item::ItemStack {
        self.equipment_data(slot)
            .and_then(|stack| glowberry_protocol::item::ItemStack::from_nbt(stack).ok())
            .unwrap_or_default()
    }

    pub fn equipped(
        &self,
    ) -> impl Iterator<Item = (u8, &'static str, glowberry_protocol::item::ItemStack)> {
        Self::stacks(self.gear())
    }

    pub(crate) fn attribute_gear(
        &self,
    ) -> impl Iterator<Item = (u8, &'static str, glowberry_protocol::item::ItemStack)> {
        let gear = self.effects.previous_gear().or_else(|| self.gear());
        Self::stacks(gear.filter(|_| self.ticks != 0))
    }

    fn stacks(
        gear: Option<&glowberry_nbt::Compound>,
    ) -> impl Iterator<Item = (u8, &'static str, glowberry_protocol::item::ItemStack)> {
        EQUIPMENT
            .into_iter()
            .enumerate()
            .filter_map(move |(index, slot)| {
                let stack =
                    glowberry_protocol::item::ItemStack::from_nbt(gear?.compound(slot)?).ok()?;
                (!stack.is_empty()).then_some((index as u8, slot, stack))
            })
    }

    pub fn equipment_drop_chance(&self, slot: &str) -> f32 {
        self.extra
            .as_ref()
            .and_then(|nbt| nbt.compound("drop_chances"))
            .and_then(|chances| chances.float(slot))
            .unwrap_or(0.085)
    }

    /// Mutate only the damage component so unknown saved components round-trip.
    pub fn wear_armour(&mut self, slot: &str, cost: u16, rng: &mut crate::rng::Rng) -> bool {
        let stack = self.equipment(slot);
        let Some(max) = stack.integer_component(
            "minecraft:max_damage",
            stack.item().max_damage().map(i32::from),
        ) else {
            return false;
        };
        if stack.has_unit_component("minecraft:unbreakable") {
            return false;
        }
        let wear = crate::enchantments::durability(&stack, cost, rng);
        if wear == 0 {
            return false;
        }
        let damage = stack
            .integer_component("minecraft:damage", Some(0))
            .unwrap_or(0)
            .saturating_add(wear);
        if damage >= max {
            let index = EQUIPMENT
                .iter()
                .position(|&key| key == slot)
                .expect("equipment slot");
            self.effects.break_gear(slot);
            self.strip_now([index as u8]);
            return true;
        }
        if slot == "feet" {
            self.sync.flags |= super::MobSync::BOOTS_CHANGED;
        }
        let equipment = std::sync::Arc::make_mut(self.extra.as_mut().unwrap())
            .compound_mut("equipment")
            .unwrap();
        let saved = equipment.compound_mut(slot).unwrap();
        if let Some(components) = saved.compound_mut("components") {
            components.insert("minecraft:damage", damage);
        } else {
            saved.insert(
                "components",
                glowberry_nbt::Compound::new().with("minecraft:damage", damage),
            );
        }
        false
    }
}
