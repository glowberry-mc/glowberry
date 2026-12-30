//! The vanilla enchantment definitions and the effect components used by gameplay.

pub use crate::bake::gameplay::enchantments::FloatProvider;
use crate::{ItemId, TagKey, bake::gameplay::enchantments::definitions};

#[derive(Clone, Copy, Debug)]
pub enum Set {
    Empty,
    One(&'static str),
    Tag(TagKey),
    List(&'static [&'static str]),
}

impl Set {
    /// Whether the set holds an entry, given both its id and its name: a tag
    /// goes by the one and a list by the other.
    pub fn contains(self, id: u32, name: &str) -> bool {
        match self {
            Self::Empty => false,
            Self::One(one) => name == one,
            Self::Tag(tag) => tag.contains(id),
            Self::List(entries) => entries.contains(&name),
        }
    }

    pub fn contains_item(self, item: ItemId) -> bool {
        self.contains(u32::from(item.0), item.name())
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Amount {
    Constant(f32),
    Linear(f32, f32),
    Squared(f32),
    /// Level numbers index the table directly. Entry zero is the fallback.
    Lookup(&'static [Self]),
    Fraction(&'static Self, &'static Self),
    Power(&'static Self, &'static Self),
    Clamped(&'static Self, f32, f32),
}

impl Amount {
    /// The amount at a level, which is always a finite number.
    pub fn value(self, level: u8) -> f32 {
        let n = f32::from(level);
        let value = match self {
            Self::Constant(value) => value,
            Self::Linear(base, step) => base + (n - 1.0) * step,
            Self::Squared(added) => n * n + added,
            Self::Lookup(values) => values
                .get(usize::from(level))
                .unwrap_or(&values[0])
                .value(level),
            Self::Power(base, exponent) => {
                f64::from(base.value(level)).powf(f64::from(exponent.value(level))) as f32
            }
            Self::Fraction(numerator, denominator) => match denominator.value(level) {
                0.0 => 0.0,
                denominator => numerator.value(level) / denominator,
            },
            Self::Clamped(value, min, max) => value.value(level).clamp(min, max),
        };
        value.clamp(f32::MIN, f32::MAX)
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Target {
    Victim,
    Attacker,
    Direct,
}

#[derive(Clone, Copy, Debug)]
pub enum Flag {
    Active,
    Ground,
    Flying,
    Gliding,
    Wet,
    Riding,
    Player,
    Creative,
    Storm,
    Sky,
}

#[derive(Clone, Copy, Debug)]
pub enum Condition {
    Always,
    Any(&'static [Self]),
    Flag(Flag, bool),
    Surface(Set),
    MinSpeed(f32),
    Period(u32),
    Food(i32),
    Entity(Target, Set),
    Direct(bool),
    /// Whether the damage type is in each of these sets.
    Damage(&'static [(Set, bool)]),
    Tool(Set),
    ToolDamage(i32),
    ToolCount {
        min: i32,
        max: i32,
    },
    All(&'static [Self]),
    Not(&'static Self),
    Chance(Amount),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Add,
    Multiply,
    Set,
    RemoveBinomial,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueKind {
    Damage,
    Knockback,
    Protection,
    ArmourEffectiveness,
    ItemDamage,
    RepairWithXp,
    AmmoUse,
    ChargeTime,
    ProjectileCount,
    ProjectileSpread,
    Piercing,
    Loyalty,
    SpinStrength,

    BlockExperience,
    EquipmentDrops,
    FishingTimeReduction,
    FishingLuckBonus,
    SmashDamage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    Spin,
    ChargeStart,
    ChargeMiddle,
    ChargeEnd,
}

#[derive(Clone, Copy, Debug)]
pub enum Action {
    Sounds(Sound, &'static [&'static str]),
    LocationAttribute(u8, &'static str, &'static str, u8, Amount),
    LocationWear(Amount),
    TickParticle(&'static str, [f32; 2], &'static [FloatProvider; 2]),
    TickSound(&'static str, &'static [FloatProvider; 2]),
    Lightning {
        block: bool,
        sound: &'static str,
        playback: &'static [FloatProvider; 2],
    },
    Lunge {
        amounts: &'static [Amount; 3],
        playback: &'static [FloatProvider; 2],
        sounds: &'static [&'static str],
    },
    /// A single condition gates the next N arithmetic operations.
    ValueGroup(ValueKind, u16),
    Value(ValueKind, Operation, Amount),
    Attribute(u8, &'static str, &'static str, u8, Amount),
    Ignite(Amount),
    WindBurst {
        min_fall: f32,
        radius: Amount,
        knockback: Amount,
    },
    ProjectileIgnite(Amount),
    Inflict(&'static str, Amount, Amount, Amount),
    Retaliate(Amount, Amount, Amount),
    DamageImmunity,
    Frost(Amount),
    Binding,
    Vanishing,
}

#[derive(Clone, Copy, Debug)]
pub struct Effect {
    pub condition: Condition,
    pub action: Action,
}

#[derive(Clone, Copy, Debug)]
pub struct Enchantment {
    pub name: &'static str,
    pub slots: u8,
    pub weight: u16,
    pub max_level: u8,
    pub min_cost: (i32, i32),
    pub max_cost: (i32, i32),
    pub anvil_cost: u32,
    pub supported: Set,
    pub primary: Set,
    pub exclusive: Set,
    pub effects: &'static [Effect],
}

impl Enchantment {
    pub fn cost_at(cost: (i32, i32), level: u8) -> i32 {
        cost.1
            .wrapping_mul(i32::from(level) - 1)
            .wrapping_add(cost.0)
    }
}

pub fn definition(id: i32) -> Option<&'static Enchantment> {
    definitions().entries.get(id as usize)
}

/// What an enchanting table picks from, in order.
pub fn table_order() -> &'static [u16] {
    crate::tags::enchantment::IN_ENCHANTING_TABLE.ids()
}

/// Enchantments available to newly equipped mobs, by regional difficulty.
#[derive(Clone, Copy)]
pub struct MobEquipment {
    pub options: TagKey,
    pub min_cost: u16,
    pub max_cost_span: u16,
}

pub fn mob_equipment() -> MobEquipment {
    definitions().mob_equipment
}

pub fn compatible(a: i32, b: i32) -> bool {
    a != b
        && definition(a)
            .zip(definition(b))
            .is_some_and(|(first, second)| {
                !first.exclusive.contains(b as u32, second.name)
                    && !second.exclusive.contains(a as u32, first.name)
            })
}

pub fn enchantability(item: ItemId) -> i32 {
    ITEM_ENCHANTABILITY
        .get(usize::from(item.0))
        .copied()
        .unwrap_or_default()
        .into()
}

pub fn repair_materials(item: ItemId) -> Set {
    REPAIR_MATERIALS
        .binary_search_by_key(&item.0, |entry| entry.0)
        .map_or(Set::Empty, |index| REPAIR_MATERIALS[index].1)
}

include!(concat!(env!("OUT_DIR"), "/enchantments.rs"));

#[test]
fn every_vanilla_enchantment_bakes() {
    let entries = &definitions().entries;
    assert_eq!(entries.len(), 43);
    for entry in entries {
        // Fortune is read by loot functions and has no effect component.
        assert!(
            entry.name == "minecraft:fortune" || !entry.effects.is_empty(),
            "no effects for {}",
            entry.name
        );
    }
}
