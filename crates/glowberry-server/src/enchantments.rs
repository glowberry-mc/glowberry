//! Evaluates gameplay effects from the generated enchantment definitions.

use glowberry_data::{
    ItemId, StaticRegistry, SyncedRegistry, TagKey,
    enchantments::{Action, Condition, Flag, Operation, Sound, Target, ValueKind, definition},
};
use glowberry_protocol::item::{Component, ComponentType, ComponentValue, Enchantment, ItemStack};
use smallvec::SmallVec;

use crate::rng::Rng;

pub const MAIN: u8 = 1;
pub const OFF: u8 = 2;
pub const FEET: u8 = 4;
pub const LEGS: u8 = 8;
pub const CHEST: u8 = 16;
pub const HEAD: u8 = 32;
pub const ANY: u8 = u8::MAX;

pub fn list(stack: &ItemStack, stored: bool) -> &[Enchantment] {
    let name = if stored {
        "minecraft:stored_enchantments"
    } else {
        "minecraft:enchantments"
    };
    let kind = ComponentType::from_name(name).expect("enchantment component");
    match stack.patch().and_then(|patch| patch.get(kind).flatten()) {
        Some(Component::Enchantments(list)) => list,
        _ => &[],
    }
}

pub fn with_list(stack: &ItemStack, stored: bool, values: &[Enchantment]) -> ItemStack {
    let name = if stored {
        "minecraft:stored_enchantments"
    } else {
        "minecraft:enchantments"
    };
    let kind = ComponentType::from_name(name).expect("enchantment component");
    stack.with_component(kind, Some(Component::Enchantments(values.into())))
}

pub fn component<'a>(stack: &'a ItemStack, name: &str) -> Option<Option<&'a Component>> {
    stack.patch()?.get(ComponentType::from_name(name)?)
}

pub fn enchantability(stack: &ItemStack) -> i32 {
    stack
        .integer_component(
            "minecraft:enchantable",
            Some(glowberry_data::enchantments::enchantability(stack.item())),
        )
        .unwrap_or_default()
}

pub fn repairable(stack: &ItemStack, material: ItemId) -> bool {
    match component(stack, "minecraft:repairable") {
        Some(Some(Component::Other(ComponentValue::RegistryTag(tag_id)))) => {
            // The stack names its tag, so the key is found by name.
            TagKey::lookup("minecraft:item", tag_id).is_some_and(|tag| tag.contains(material.0))
        }
        Some(Some(Component::Other(ComponentValue::RegistryList(items)))) => items
            .iter()
            .any(|item| matches!(item, ComponentValue::VarInt(id) if *id == i32::from(material.0))),
        None => {
            glowberry_data::enchantments::repair_materials(stack.item()).contains_item(material)
        }
        _ => false,
    }
}

pub fn effects(
    stack: &ItemStack,
    slot: u8,
) -> impl Iterator<Item = (u8, &'static glowberry_data::enchantments::Effect)> + '_ {
    list(stack, false)
        .iter()
        .filter_map(move |entry| {
            let enchantment = definition(entry.id)?;
            (enchantment.slots & slot != 0 && entry.level != 0)
                .then_some((entry.level, enchantment.effects))
        })
        .flat_map(|(level, effects)| effects.iter().map(move |effect| (level, effect)))
}

#[derive(Clone, Copy, Default)]
pub struct Context {
    pub event: Event,
    pub target: Option<&'static str>,
    pub attacker: Option<&'static str>,
    pub direct: Option<&'static str>,
    pub damage: Option<&'static str>,
}

/// Transient inputs for location, tick, impact and jab conditions.
#[derive(Clone, Copy, Default)]
pub struct Event {
    pub surface: Option<glowberry_data::BlockState>,
    pub active: bool,
    pub ground: bool,
    pub flying: bool,
    pub gliding: bool,
    pub wet: bool,
    pub riding: bool,
    pub creative: bool,
    pub food: i32,
    pub storm: bool,
    pub sky: bool,
    pub speed: f64,
    pub tick: u64,
}

pub fn level_sound(names: &'static [&'static str], level: u8) -> &'static str {
    names[usize::from(level).min(names.len()) - 1]
}

pub fn sound(stack: &ItemStack, kind: Sound, fallback: &'static str) -> Option<&'static str> {
    let name = effects(stack, ANY)
        .filter_map(|(level, effect)| match effect.action {
            Action::Sounds(event, names) if event == kind => Some((level, names)),
            _ => None,
        })
        .max_by_key(|&(level, _)| level)
        .map(|(level, names)| level_sound(names, level))
        .unwrap_or(fallback);
    (!name.is_empty()).then_some(name)
}

impl Context {
    pub fn melee(target: &'static str) -> Self {
        Self {
            target: Some(target),
            attacker: Some("minecraft:player"),
            direct: Some("minecraft:player"),
            damage: Some("minecraft:player_attack"),
            ..Default::default()
        }
    }

    pub fn arrow(target: &'static str, attacker: Option<&'static str>) -> Self {
        Self {
            target: Some(target),
            attacker,
            direct: Some("minecraft:arrow"),
            damage: Some("minecraft:arrow"),
            ..Default::default()
        }
    }

    pub fn matches(&self, condition: Condition, level: u8, rng: &mut Option<&mut Rng>) -> bool {
        self.matches_with_tool(condition, level, rng, None)
    }

    fn matches_with_tool(
        &self,
        condition: Condition,
        level: u8,
        rng: &mut Option<&mut Rng>,
        tool: Option<&ItemStack>,
    ) -> bool {
        let event = &self.event;
        match condition {
            Condition::Always => true,
            Condition::Flag(flag, expected) => {
                let actual = match flag {
                    Flag::Active => event.active,
                    Flag::Ground => event.ground,
                    Flag::Flying => event.flying,
                    Flag::Gliding => event.gliding,
                    Flag::Wet => event.wet,
                    Flag::Riding => event.riding,
                    Flag::Player => self.target == Some("minecraft:player"),
                    Flag::Creative => event.creative,
                    Flag::Storm => event.storm,
                    Flag::Sky => event.sky,
                };
                actual == expected
            }
            Condition::Surface(set) => event
                .surface
                .is_some_and(|state| set.contains(state.block().0.into(), state.block().name())),
            Condition::MinSpeed(min) => event.speed >= f64::from(min),
            Condition::Period(period) => event.tick.is_multiple_of(u64::from(period)),
            Condition::Food(min) => event.food >= min,
            Condition::Any(terms) => terms
                .iter()
                .any(|&term| self.matches_with_tool(term, level, rng, tool)),
            Condition::Entity(target, set) => {
                let name = match target {
                    Target::Victim => self.target,
                    Target::Attacker => self.attacker,
                    Target::Direct => self.direct,
                };
                name.is_some_and(|name| {
                    let id =
                        StaticRegistry::get("minecraft:entity_type").and_then(|r| r.id_of(name));
                    id.is_some_and(|id| set.contains(id, name))
                })
            }
            Condition::Direct(wanted) => {
                self.damage.is_some() && (self.direct == self.attacker) == wanted
            }
            Condition::Damage(checks) => self.damage.is_some_and(|name| {
                let id = SyncedRegistry::get("minecraft:damage_type")
                    .and_then(|registry| registry.id_of(name));
                checks
                    .iter()
                    .all(|&(set, expected)| id.is_some_and(|id| set.contains(id, name)) == expected)
            }),
            Condition::ToolDamage(expected) => tool.is_some_and(|stack| {
                let name = "minecraft:damage";
                match component(stack, name) {
                    Some(Some(Component::Integer(value))) => *value == expected,
                    Some(_) => false,
                    None => stack
                        .item()
                        .default_component(name)
                        .is_some_and(|value| value == expected),
                }
            }),
            Condition::Tool(set) => tool.is_some_and(|stack| set.contains_item(stack.item())),
            Condition::ToolCount { min, max } => {
                tool.is_some_and(|stack| (min..=max).contains(&stack.count()))
            }
            Condition::All(conditions) => conditions
                .iter()
                .all(|&condition| self.matches_with_tool(condition, level, rng, tool)),
            Condition::Not(condition) => !self.matches_with_tool(*condition, level, rng, tool),
            Condition::Chance(chance) => rng
                .as_mut()
                .is_some_and(|rng| rng.next_f32() < chance.value(level)),
        }
    }
}

/// The most rolls one call of [`modify`] makes to take points away.
const MAX_ROLLS: u32 = 65_536;

/// How far a pack's enchantments can move a value of this kind either way.
/// Vanilla sets no limits, but nothing it ships comes near these.
fn limit(kind: ValueKind) -> f32 {
    match kind {
        ValueKind::Knockback | ValueKind::SpinStrength => 256.,
        ValueKind::BlockExperience => 65_536.,
        _ => 1.0e6,
    }
}

pub fn modify(
    stack: &ItemStack,
    slot: u8,
    kind: ValueKind,
    value: f32,
    context: Context,
    rng: Option<&mut Rng>,
) -> f32 {
    modify_with_tool(stack, stack, slot, kind, value, context, rng)
}

// Ammo predicates see the entire ammunition stack before the shot, while
// the enchantments themselves come from the weapon.
pub fn ammo_use(weapon: &ItemStack, ammo: &ItemStack, context: Context) -> i32 {
    modify_with_tool(weapon, ammo, MAIN, ValueKind::AmmoUse, 1., context, None) as i32
}

fn modify_with_tool(
    stack: &ItemStack,
    tool: &ItemStack,
    slot: u8,
    kind: ValueKind,
    mut value: f32,
    context: Context,
    mut rng: Option<&mut Rng>,
) -> f32 {
    let mut rolls = MAX_ROLLS;
    let mut effects = effects(stack, slot);
    while let Some((level, effect)) = effects.next() {
        let Action::Value(component, operation, amount) = effect.action else {
            if let Action::ValueGroup(component, count) = effect.action
                && (component != kind
                    || !context.matches_with_tool(effect.condition, level, &mut rng, Some(tool)))
                && count != 0
            {
                effects.nth(usize::from(count) - 1);
            }
            continue;
        };
        if component != kind
            || !context.matches_with_tool(effect.condition, level, &mut rng, Some(tool))
        {
            continue;
        }
        let amount = amount.value(level);
        match operation {
            Operation::Add => value += amount,
            Operation::Multiply => value *= amount,
            Operation::Set => value = amount,
            Operation::RemoveBinomial => {
                if let Some(rng) = rng.as_mut() {
                    let rolled = (value as u32).min(rolls);
                    rolls -= rolled;
                    let rest = (value as u32 - rolled) as f32 * amount.clamp(0., 1.);
                    value -= (0..rolled).filter(|_| rng.next_f32() < amount).count() as f32;
                    value -= rest.floor();
                }
            }
        }
        value = value.clamp(-limit(kind), limit(kind));
    }
    value
}

pub fn projectile_value(stack: &ItemStack, kind: ValueKind, base: f32) -> f32 {
    modify(stack, ANY, kind, base, Context::default(), None)
}

pub fn durability(stack: &ItemStack, amount: u16, rng: &mut Rng) -> i32 {
    modify(
        stack,
        ANY,
        ValueKind::ItemDamage,
        f32::from(amount),
        Context::default(),
        Some(rng),
    ) as i32
}

pub fn enabled(stack: &ItemStack, slot: u8, flag: Action) -> bool {
    effects(stack, slot).any(|(_, effect)| {
        matches!(
            (flag, effect.action),
            (Action::Binding, Action::Binding) | (Action::Vanishing, Action::Vanishing)
        )
    })
}

pub fn supports_value(stack: &ItemStack, slot: u8, kind: ValueKind) -> bool {
    effects(stack, slot).any(
        |(_, effect)| matches!(effect.action, Action::Value(component, ..) | Action::ValueGroup(component, _) if component == kind),
    )
}

pub fn immune(stack: &ItemStack, slot: u8, context: Context) -> bool {
    effects(stack, slot).any(|(level, effect)| {
        matches!(effect.action, Action::DamageImmunity)
            && context.matches(effect.condition, level, &mut None)
    })
}

pub fn equipment_modifiers(
    stack: &ItemStack,
    slot: u8,
) -> impl Iterator<Item = (&'static str, &'static str, u8, f64)> + '_ {
    effects(stack, slot).filter_map(move |(level, effect)| {
        let Action::Attribute(mask, name, id, operation, amount) = effect.action else {
            return None;
        };
        (mask == slot).then(|| (name, id, operation, f64::from(amount.value(level))))
    })
}

pub fn attributes(
    stack: &ItemStack,
    slot: u8,
    attribute: &str,
) -> SmallVec<[(&'static str, u8, f64); 2]> {
    equipment_modifiers(stack, slot)
        .filter_map(|(name, id, op, amount)| (name == attribute).then_some((id, op, amount)))
        .collect()
}

pub fn attribute_value(stack: &ItemStack, slot: u8, attribute: &str, base: f64) -> f64 {
    let modifiers = attributes(stack, slot, attribute);
    let mut added = base;
    for &(_, op, amount) in &modifiers {
        if op == 0 {
            added += amount;
        }
    }
    let total = added
        + modifiers
            .iter()
            .filter(|(_, op, _)| *op == 1)
            .map(|(_, _, amount)| amount * added)
            .sum::<f64>();
    let value = modifiers
        .iter()
        .filter(|(_, op, _)| *op == 2)
        .fold(total, |value, (_, _, amount)| value * (1.0 + amount));
    // A pack's amounts can run out of numbers.
    if value.is_nan() { base } else { value }
}

pub fn burn_seconds(stack: &ItemStack, context: Context) -> f32 {
    effects(stack, MAIN)
        .filter_map(|(level, effect)| {
            if let Action::Ignite(duration) = effect.action
                && context.matches(effect.condition, level, &mut None)
            {
                return Some(duration.value(level));
            }
            None
        })
        .fold(0.0, f32::max)
}

pub fn projectile_fire_ticks(stack: &ItemStack) -> i16 {
    effects(stack, MAIN)
        .filter_map(|(level, effect)| {
            if let Action::ProjectileIgnite(duration) = effect.action {
                return Some((duration.value(level) * 20.0) as i16);
            }
            None
        })
        .max()
        .unwrap_or(0)
}

pub fn inflicted(
    stack: &ItemStack,
    context: Context,
    rng: &mut Rng,
) -> SmallVec<[crate::effects::Effect; 1]> {
    effects(stack, MAIN)
        .filter_map(|(level, effect)| {
            let Action::Inflict(id, min, max, amplifier) = effect.action else {
                return None;
            };
            if !context.matches(effect.condition, level, &mut Some(rng)) {
                return None;
            }
            let min = min.value(level);
            let seconds = min + rng.next_f32() * (max.value(level) - min);
            Some(crate::effects::Effect::new(
                crate::effects::EffectId::named(id)?,
                (seconds * 20.0).round() as i32,
                amplifier.value(level) as u8,
                true,
            ))
        })
        .collect()
}

pub fn retaliation(
    stack: &ItemStack,
    slot: u8,
    context: Context,
    rng: &mut Rng,
) -> SmallVec<[(f32, u16); 1]> {
    effects(stack, slot)
        .filter_map(|(level, effect)| {
            let Action::Retaliate(min, max, cost) = effect.action else {
                return None;
            };
            if !context.matches(effect.condition, level, &mut Some(rng)) {
                return None;
            }
            let min = min.value(level);
            let damage = min + rng.next_f32() * (max.value(level) - min);
            Some((damage.max(0.), cost.value(level) as u16))
        })
        .collect()
}

/// Whether the damage type called `name` is in `tag`.
pub fn damage_tag(name: &str, tag: TagKey) -> bool {
    SyncedRegistry::get("minecraft:damage_type")
        .and_then(|registry| registry.id_of(name))
        .is_some_and(|id| tag.contains(id))
}

pub fn armour_mask(slot: usize) -> u8 {
    1 << (10 - slot)
}
