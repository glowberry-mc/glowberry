//! Settings and runtime state shared by hostile mob types.

use super::{GoalMemory, Mob};

pub struct Hostile {
    pub targeting: PlayerTargeting,
    pub despawn: Despawn,
    pub melee: Option<Melee>,
    pub ranged: Option<Ranged>,
    pub burns_in_daylight: bool,
    pub water_breathing: bool,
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
    pub disguise: Option<&'static str>,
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

impl GoalMemory {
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
        if self.ty.hostile.is_some() {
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

    /// Use a contextual base for cases such as a rolled attack or a spawn bonus.
    pub fn attribute(&self, name: &str, fallback: f64) -> f64 {
        let (mut base, modifiers) = self.saved_attribute(name, fallback);
        if name == "minecraft:max_health" {
            base = self.effects.health_with_boost(base);
        }
        let (mut relative, mut multiplier) = (0.0, 1.0);
        for modifier in modifiers {
            match modifier.operation {
                0 => base += modifier.amount,
                1 => relative += modifier.amount,
                _ => multiplier *= 1.0 + modifier.amount,
            }
        }
        let value = base * (1.0 + relative) * multiplier;
        if value.is_finite() { value } else { fallback }
    }

    /// Unusual saved attributes stay sparse alongside the rest of the entity NBT.
    pub fn saved_attribute(
        &self,
        name: &str,
        fallback: f64,
    ) -> (
        f64,
        impl Iterator<Item = glowberry_protocol::packets::play::AttributeModifier<'_>>,
    ) {
        use glowberry_protocol::packets::play::AttributeModifier;
        let fallback = self.base_attribute(name, fallback);
        let attribute = self
            .extra
            .as_ref()
            .and_then(|nbt| nbt.list("attributes"))
            .into_iter()
            .flatten()
            .filter_map(glowberry_nbt::Tag::as_compound)
            .find(|entry| entry.str("id") == Some(name));
        let base = attribute
            .and_then(|entry| entry.double("base"))
            .unwrap_or(fallback);
        let modifiers = attribute
            .and_then(|entry| entry.list("modifiers"))
            .into_iter()
            .flatten()
            .filter_map(glowberry_nbt::Tag::as_compound)
            .filter_map(|entry| {
                Some(AttributeModifier {
                    id: entry.str("id")?,
                    amount: entry.double("amount")?,
                    operation: match entry.str("operation")? {
                        "add_value" => 0,
                        "add_multiplied_base" => 1,
                        "add_multiplied_total" => 2,
                        _ => return None,
                    },
                })
            });
        let loaded = self.ballast().map_or(&[][..], |load| load.modifiers);
        let loaded = loaded
            .iter()
            .filter(move |modifier| modifier.attribute == name)
            .map(|modifier| AttributeModifier {
                id: modifier.id,
                amount: modifier.amount,
                operation: modifier.operation.into(),
            });
        (base, modifiers.chain(loaded))
    }
}

impl Mob {
    /// Saves a new base for an attribute, keeping its modifiers. A follow
    /// range bonus held in the mob moves into the same list first, because
    /// a saved list replaces the one written from the bonus.
    pub fn set_attribute(&mut self, name: &str, base: f64) {
        use glowberry_nbt::{Compound, Tag};
        let follow = self
            .follow_bonus
            .is_finite()
            .then(|| crate::entity::saved::follow_entry(self.ty.follow_range, self.follow_bonus));
        if follow.is_some() {
            self.follow_bonus = f64::NAN;
        }
        let extra = std::sync::Arc::make_mut(self.extra.get_or_insert_with(Default::default));
        let mut list: Vec<Tag> = extra
            .list("attributes")
            .map(<[Tag]>::to_vec)
            .unwrap_or_default();
        list.extend(follow);
        match list
            .iter_mut()
            .filter_map(Tag::as_compound_mut)
            .find(|entry| entry.str("id") == Some(name))
        {
            Some(entry) => {
                entry.insert("base", base);
            }
            None => list.push(Tag::compound(
                Compound::new().with("id", name).with("base", base),
            )),
        }
        extra.insert("attributes", list);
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

    pub(crate) fn set_equipment(
        &mut self,
        name: &str,
        stack: &glowberry_protocol::item::ItemStack,
        chance: Option<f32>,
    ) {
        if name == "feet" {
            self.sync.flags |= super::MobSync::BOOTS_CHANGED;
        }
        let extra = std::sync::Arc::make_mut(self.extra.get_or_insert_with(Default::default));
        for name in ["equipment", "drop_chances"] {
            if extra.compound(name).is_none() {
                extra.insert(name, glowberry_nbt::Compound::new());
            }
        }
        extra
            .compound_mut("equipment")
            .unwrap()
            .insert(name, stack.to_nbt(|_| {}).unwrap());
        if let Some(chance) = chance {
            extra
                .compound_mut("drop_chances")
                .unwrap()
                .insert(name, chance);
        }
        self.dressed();
    }

    /// Puts `stack` in its hand, or empties it. A drop chance stays as it is.
    pub(crate) fn hold(&mut self, stack: &glowberry_protocol::item::ItemStack) {
        const KEY: &str = "equipment";
        let extra = std::sync::Arc::make_mut(self.extra.get_or_insert_with(Default::default));
        let mut worn = match extra.remove(KEY) {
            Some(glowberry_nbt::Tag::Compound(worn)) => *worn,
            _ => glowberry_nbt::Compound::new(),
        };
        if let Some(stack) = stack.to_nbt(|_| {}) {
            worn.insert("mainhand", stack);
        } else {
            worn.remove("mainhand");
        }
        if !worn.is_empty() {
            extra.insert(KEY, worn);
        }
        if extra.is_empty() {
            self.extra = None;
        }
    }

    /// Empties the slots with these network ids. Their drop chances stay.
    pub(crate) fn strip(&mut self, slots: impl IntoIterator<Item = u8>) {
        const KEY: &str = "equipment";
        let Some(extra) = &mut self.extra else {
            return;
        };
        let extra = std::sync::Arc::make_mut(extra);
        if let Some(worn) = extra.compound_mut(KEY) {
            for slot in slots {
                worn.remove(EQUIPMENT[usize::from(slot)]);
            }
            if worn.is_empty() {
                extra.remove(KEY);
            }
        }
        self.dressed();
    }

    pub fn equipment(&self, slot: &str) -> glowberry_protocol::item::ItemStack {
        self.extra
            .as_ref()
            .and_then(|nbt| nbt.compound("equipment"))
            .and_then(|equipment| equipment.compound(slot))
            .and_then(|stack| glowberry_protocol::item::ItemStack::from_nbt(stack).ok())
            .unwrap_or_default()
    }

    pub fn equipped(
        &self,
    ) -> impl Iterator<Item = (u8, &'static str, glowberry_protocol::item::ItemStack)> {
        EQUIPMENT
            .into_iter()
            .enumerate()
            .filter_map(|(index, slot)| {
                let stack = self.equipment(slot);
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
        let equipment = std::sync::Arc::make_mut(self.extra.as_mut().unwrap())
            .compound_mut("equipment")
            .unwrap();
        if slot == "feet" {
            self.sync.flags |= super::MobSync::BOOTS_CHANGED;
        }
        if damage >= max {
            equipment.remove(slot);
            return true;
        }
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
