//! A patch replaces one component at a time. The generated spear table
//! supplies the defaults without constructing or decoding a component.
use super::*;
use glowberry_protocol::item::{Component, ComponentType, ComponentValue as V};
use std::sync::LazyLock;

pub(in crate::game) fn damage_kind(stack: &ItemStack, fallback: DamageKind) -> DamageKind {
    static ID: LazyLock<ComponentType> =
        LazyLock::new(|| ComponentType::from_name("minecraft:damage_type").unwrap());
    match stack.patch().and_then(|patch| patch.get(*ID)) {
        None if stack.item().spear().is_some() => DamageKind::Spear,
        Some(Some(Component::Other(V::VarInt(id)))) => DamageKind::from_id(*id).unwrap_or(fallback),
        _ => fallback,
    }
}

pub(super) fn minimum_charge(stack: &ItemStack) -> f32 {
    match enchantments::component(stack, "minecraft:minimum_attack_charge") {
        Some(Some(Component::Other(V::Float(bits)))) => f32::from_bits(*bits),
        None if stack.item().spear().is_some() => 1.,
        _ => 0.,
    }
}

pub(in crate::game) struct Range {
    pub min: f64,
    pub max: f64,
    pub margin: f64,
    pub mob_factor: f64,
}

pub(in crate::game) fn range(stack: &ItemStack, creative: bool) -> Option<Range> {
    static ID: LazyLock<ComponentType> =
        LazyLock::new(|| ComponentType::from_name("minecraft:attack_range").unwrap());
    match stack.patch().and_then(|patch| patch.get(*ID)) {
        None => {
            let s = stack.item().spear()?;
            Some(Range {
                min: s.min,
                max: if creative { s.creative } else { s.max },
                margin: s.margin,
                mob_factor: s.mob_factor,
            })
        }
        Some(Some(Component::Other(V::Record(fields)))) => {
            let [
                V::Float(min),
                V::Float(max),
                V::Float(cmin),
                V::Float(cmax),
                V::Float(margin),
                V::Float(factor),
            ] = &**fields
            else {
                return None;
            };
            let (min, max) = if creative { (cmin, cmax) } else { (min, max) };
            let number = |v: &u32| f64::from(f32::from_bits(*v));
            Some(Range {
                min: number(min),
                max: number(max),
                margin: number(margin),
                mob_factor: number(factor),
            })
        }
        _ => None,
    }
}

pub(super) struct Jab {
    pub push: bool,
    pub eject: bool,
    pub sound: Option<&'static str>,
    pub hit_sound: Option<&'static str>,
}

pub(super) fn jab(stack: &ItemStack) -> Option<Jab> {
    match enchantments::component(stack, "minecraft:piercing_weapon") {
        None => {
            let s = stack.item().spear()?;
            Some(Jab {
                push: true,
                eject: false,
                sound: Some(s.jab_sound),
                hit_sound: Some(s.hit_sound),
            })
        }
        Some(Some(Component::Other(V::Record(fields)))) => {
            let [V::Bool(push), V::Bool(eject), sound, hit] = &**fields else {
                return None;
            };
            Some(Jab {
                push: *push,
                eject: *eject,
                sound: blocking::sound(sound),
                hit_sound: blocking::sound(hit),
            })
        }
        _ => None,
    }
}

pub(in crate::game) struct Condition {
    pub last: u32,
    speed: f64,
    relative: f64,
}

impl Condition {
    fn read(field: &V) -> Option<Self> {
        let V::Optional(Some(rule)) = field else {
            return None;
        };
        let V::Record(fields) = &**rule else {
            return None;
        };
        let [V::VarInt(last), V::Float(speed), V::Float(relative)] = &**fields else {
            return None;
        };
        Some(Self {
            last: (*last).try_into().ok()?,
            speed: f32::from_bits(*speed).into(),
            relative: f32::from_bits(*relative).into(),
        })
    }

    pub fn allows(&self, tick: u32, speed: f64, relative: f64) -> bool {
        tick <= self.last && speed >= self.speed && relative >= self.relative
    }
}

pub(in crate::game) struct Kinetic {
    pub delay: u32,
    pub cooldown: u32,
    pub damage: Option<Condition>,
    pub push: Option<Condition>,
    pub eject: Option<Condition>,
    pub multiplier: f32,
    pub sound: Option<&'static str>,
}

pub(in crate::game) fn kinetic(stack: &ItemStack) -> Option<Kinetic> {
    static ID: LazyLock<ComponentType> =
        LazyLock::new(|| ComponentType::from_name("minecraft:kinetic_weapon").unwrap());
    match stack.patch().and_then(|patch| patch.get(*ID)) {
        None => {
            let s = stack.item().spear()?;
            let moving = |(last, speed): (u16, f64)| {
                Some(Condition {
                    last: last.into(),
                    speed,
                    relative: 0.,
                })
            };
            Some(Kinetic {
                delay: s.delay.into(),
                cooldown: s.contact_cooldown.into(),
                damage: Some(Condition {
                    last: s.damage.0.into(),
                    speed: 0.,
                    relative: s.damage.1,
                }),
                push: moving(s.knockback),
                eject: moving(s.dismount),
                multiplier: s.multiplier,
                sound: Some(s.charge_sound),
            })
        }
        Some(Some(Component::Other(V::Record(fields)))) => {
            let [
                V::VarInt(cooldown),
                V::VarInt(delay),
                eject,
                push,
                damage,
                _,
                V::Float(multiplier),
                sound,
                _,
            ] = &**fields
            else {
                return None;
            };
            Some(Kinetic {
                delay: (*delay).try_into().ok()?,
                cooldown: (*cooldown).try_into().ok()?,
                damage: Condition::read(damage),
                push: Condition::read(push),
                eject: Condition::read(eject),
                multiplier: f32::from_bits(*multiplier),
                sound: blocking::sound(sound),
            })
        }
        _ => None,
    }
}
