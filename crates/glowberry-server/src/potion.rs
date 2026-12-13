//! The potion registry is a built-in fact. Brewing recipes live in the data image.
use glowberry_data::{ItemId, StaticRegistry};
use glowberry_protocol::item::{Component, ComponentType, ComponentValue as V, ItemStack};
use smallvec::SmallVec;

use crate::{
    effects::{Effect, EffectId},
    enchantments::component,
};

pub fn cloud_contents(contents: glowberry_nbt::Compound, scale: f32) -> Option<ItemStack> {
    let patch = glowberry_nbt::Compound::new()
        .with("minecraft:potion_contents", contents)
        .with("minecraft:potion_duration_scale", scale);
    ItemStack::from_nbt(
        &glowberry_nbt::Compound::new()
            .with("id", "minecraft:potion")
            .with("components", patch),
    )
    .ok()
}

pub fn water_bottle() -> ItemStack {
    let water = StaticRegistry::get("minecraft:potion")
        .unwrap()
        .id_of("minecraft:water")
        .unwrap();
    bottle(ItemId::from_name("minecraft:potion").unwrap(), water as u16)
}

pub fn bottle(item: ItemId, potion: u16) -> ItemStack {
    let contents = V::Record(
        [
            V::Optional(Some(Box::new(V::VarInt(i32::from(potion))))),
            V::Optional(None),
            V::List(Box::default()),
            V::Optional(None),
        ]
        .into(),
    );
    ItemStack::new(item, 1, None).with_component(
        ComponentType::from_name("minecraft:potion_contents").unwrap(),
        Some(Component::Other(contents)),
    )
}

fn contents(stack: &ItemStack) -> Option<&[V]> {
    let Component::Other(V::Record(values)) = component(stack, "minecraft:potion_contents")??
    else {
        return None;
    };
    Some(values)
}

/// The item codec preserves non-canonical components verbatim, including
/// effects whose optional display fields were left out.
fn kept(stack: &ItemStack) -> Option<&glowberry_nbt::Compound> {
    stack.patch()?.kept().compound("minecraft:potion_contents")
}

pub fn base(stack: &ItemStack) -> Option<u16> {
    if let Some(saved) = kept(stack) {
        return StaticRegistry::get("minecraft:potion")?
            .id_of(saved.str("potion")?)?
            .try_into()
            .ok();
    }
    let V::Optional(Some(id)) = contents(stack)?.first()? else {
        return None;
    };
    let V::VarInt(id) = **id else { return None };
    id.try_into().ok()
}

pub fn name(stack: &ItemStack) -> Option<&'static str> {
    let id = base(stack)?;
    StaticRegistry::get("minecraft:potion")?
        .entries
        .get(usize::from(id))
        .copied()
}

pub fn is_water(stack: &ItemStack) -> bool {
    name(stack) == Some("minecraft:water")
}

pub fn scale(stack: &ItemStack) -> f32 {
    match component(stack, "minecraft:potion_duration_scale") {
        Some(Some(Component::Other(V::Float(bits)))) => f32::from_bits(*bits),
        None if stack.item().name() == "minecraft:tipped_arrow" => 0.125,
        None if stack.item().name() == "minecraft:lingering_potion" => 0.25,
        _ => 1.0,
    }
}

pub type Dose = SmallVec<[Effect; 2]>;

/// Durations before delivery, in ticks. Turtle Master is the only blend.
pub fn effects(stack: &ItemStack) -> Dose {
    let mut dose = Dose::new();
    let mut add = |name, ticks, level| {
        dose.push(Effect::new(
            EffectId::named(name).unwrap(),
            ticks,
            level,
            true,
        ));
    };
    if let Some(id) = name(stack)
        && let Some(name) = id.strip_prefix("minecraft:")
    {
        let long = name.starts_with("long_");
        let strong = name.starts_with("strong_");
        let kind = name
            .trim_start_matches("long_")
            .trim_start_matches("strong_");
        let duration = |normal, extended, potent| {
            if long {
                extended
            } else if strong {
                potent
            } else {
                normal
            }
        };
        let level = u8::from(strong);
        match kind {
            "leaping" => add("minecraft:jump_boost", duration(3600, 9600, 1800), level),
            "swiftness" => add("minecraft:speed", duration(3600, 9600, 1800), level),
            "strength" => add("minecraft:strength", duration(3600, 9600, 1800), level),
            "slowness" => add("minecraft:slowness", duration(1800, 4800, 400), 3 * level),
            "poison" => add("minecraft:poison", duration(900, 1800, 432), level),
            "regeneration" => add("minecraft:regeneration", duration(900, 1800, 450), level),
            "healing" => add("minecraft:instant_health", 1, level),
            "harming" => add("minecraft:instant_damage", 1, level),
            "turtle_master" => {
                let ticks = if long { 800 } else { 400 };
                add("minecraft:slowness", ticks, 3 + 2 * level);
                add("minecraft:resistance", ticks, 2 + level);
            }
            "weakness" => add("minecraft:weakness", if long { 4800 } else { 1800 }, 0),
            "slow_falling" => add("minecraft:slow_falling", if long { 4800 } else { 1800 }, 0),
            "freezing" => add("minecraft:freezing", if long { 1800 } else { 900 }, 0),
            "fire_resistance" => add(
                "minecraft:fire_resistance",
                if long { 9600 } else { 3600 },
                0,
            ),
            "night_vision" => add("minecraft:night_vision", if long { 9600 } else { 3600 }, 0),
            "invisibility" => add("minecraft:invisibility", if long { 9600 } else { 3600 }, 0),
            "water_breathing" => add(
                "minecraft:water_breathing",
                if long { 9600 } else { 3600 },
                0,
            ),
            "luck" => add("minecraft:luck", 6000, 0),
            "infested" | "oozing" | "weaving" | "wind_charged" => add(id, 3600, 0),
            _ => {}
        }
    }
    if let Some(V::List(custom)) = contents(stack).and_then(|v| v.get(2)) {
        dose.extend(custom.iter().filter_map(Effect::from_component));
    } else if let Some(custom) = kept(stack).and_then(|v| v.list("custom_effects")) {
        dose.extend(custom.iter().filter_map(|tag| {
            let effect = tag.as_compound()?;
            let id = EffectId::named(effect.str("id")?)?;
            Some(Effect::from_nbt(id, effect))
        }));
    }
    dose
}

pub fn scaled(stack: &ItemStack) -> Dose {
    let scale = scale(stack);
    let mut dose = effects(stack);
    for effect in &mut dose {
        if effect.duration != -1 {
            effect.duration = ((effect.duration as f32 * scale) as i32).max(1);
        }
    }
    dose
}

pub fn colour(stack: &ItemStack) -> Option<i32> {
    if let Some(saved) = kept(stack) {
        return Some(
            saved
                .int("custom_color")
                .unwrap_or_else(|| blend(&effects(stack))),
        );
    }
    let values = contents(stack)?;
    if let Some(V::Optional(Some(colour))) = values.get(1)
        && let V::Int(value) = **colour
    {
        return Some(value);
    }
    Some(blend(&effects(stack)))
}

pub fn blend(dose: &[Effect]) -> i32 {
    let mut weight = 0;
    let mut rgb = [0; 3];
    for effect in dose {
        let Some(colour) = effect.colour() else {
            continue;
        };
        let parts = i32::from(effect.amplifier) + 1;
        weight += parts;
        for (channel, shift) in rgb.iter_mut().zip([16, 8, 0]) {
            *channel += parts * ((colour >> shift) & 255);
        }
    }
    if weight == 0 {
        return 0x385dc6;
    }
    rgb.into_iter()
        .fold(0, |value, channel| (value << 8) | (channel / weight))
}
