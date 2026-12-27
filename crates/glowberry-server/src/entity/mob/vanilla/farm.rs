//! Farm animals use the same dyes and stew recipes as a crafting grid.
use super::*;
use crate::{effects::EffectId, loot::farm_stack};
use glowberry_protocol::item::{Component, ComponentType, ComponentValue as V};

pub enum Action {
    /// With the sound it makes.
    Milk(&'static str),
    Dye,
    Stew(ItemStack),
    Feed,
    Full,
    /// Heard, though nothing comes of it.
    Vain,
}

const MILKING: &str = "minecraft:entity.cow.milk";

pub(super) fn milk_cow(mob: &mut Mob, held: &ItemStack) -> Option<Action> {
    milk(mob, held, MILKING)
}

pub(super) fn milk(mob: &Mob, held: &ItemStack, sound: &'static str) -> Option<Action> {
    (mob.age >= 0 && held.item().name() == "minecraft:bucket").then_some(Action::Milk(sound))
}

pub(super) fn dye(mob: &mut Mob, held: &ItemStack) -> Option<Action> {
    if held.item().name() == "minecraft:shears" && (sheared(mob) || mob.age < 0) {
        return Some(Action::Vain);
    }
    if sheared(mob) || !tags::item::SHEEP_WOOL_DYES.contains(held.item().0) {
        return None;
    }
    let colour = crate::dyes::colour(held)? as u8;
    if mob.state[0] == colour {
        return Some(Action::Vain);
    }
    mob.state[0] = colour;
    mob.sync.dirty = true;
    Some(Action::Dye)
}

pub(super) fn calf(child: &mut Mob, first: &Mob, second: &Mob, biome: u16, rng: &mut Rng) {
    if first.variant == second.variant && rng.below(1024) == 0 {
        child.variant = first.variant ^ 1;
    } else {
        inherit_appearance(child, first, second, biome, rng);
    }
}

// One flower supplies one effect. Reserve zero for an empty udder.
fn remember(mob: &mut Mob, id: EffectId, duration: i32) {
    mob.state[0] = id.0 + 1;
    mob.state[1..].copy_from_slice(&duration.to_ne_bytes());
}

fn stored(mob: &Mob) -> Option<(EffectId, i32)> {
    Some((
        EffectId(mob.state[0].checked_sub(1)?),
        i32::from_ne_bytes(mob.state[1..].try_into().unwrap()),
    ))
}

pub(super) fn read_stew(mob: &mut Mob, value: &Tag) -> bool {
    let Some([entry]) = value.as_list() else {
        return false;
    };
    let Some(effect) = entry.as_compound() else {
        return false;
    };
    let Some(id) = effect.str("id").and_then(EffectId::named) else {
        return false;
    };
    remember(mob, id, effect.int("duration").unwrap_or(160));
    true
}

pub(super) fn write_stew(mob: &Mob, data: &mut Compound) {
    if let Some((id, duration)) = stored(mob) {
        data.insert(
            "stew_effects",
            Tag::list([Tag::compound(
                Compound::new()
                    .with("id", id.name())
                    .with("duration", duration),
            )]),
        );
    }
}

pub(super) fn mooshroom(mob: &mut Mob, held: &ItemStack) -> Option<Action> {
    if mob.age < 0 {
        return None;
    }
    if held.item().name() == "minecraft:bowl" {
        let Some((id, duration)) = stored(mob) else {
            return Some(Action::Stew(farm_stack("mushroom_stew", 1)));
        };
        mob.state[0] = 0;
        let entry = V::Record([V::VarInt(id.0.into()), V::VarInt(duration)].into());
        let stack = farm_stack("suspicious_stew", 1).with_component(
            ComponentType::from_name("minecraft:suspicious_stew_effects").unwrap(),
            Some(Component::Other(V::List([entry].into()))),
        );
        return Some(Action::Stew(stack));
    }
    if mob.variant == 0 || !tags::item::SMALL_FLOWERS.contains(held.item().0) {
        return milk_cow(mob, held);
    }
    if stored(mob).is_some() {
        return Some(Action::Full);
    }
    let (id, duration) = crate::crafting::stew_effect(held)?;
    remember(mob, id, duration);
    Some(Action::Feed)
}

pub(crate) fn regrow(mob: &mut Mob) {
    mob.sync.dirty |= sheared(mob);
    mob.state[0] &= !SHEARED;
    if mob.can_grow() {
        mob.set_age((mob.age + 1200).min(0));
    }
}
