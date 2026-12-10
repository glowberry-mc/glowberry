//! Arrows own their flight state. The item stacks share any component patches.

use std::sync::Arc;

use glowberry_data::{Aabb, BlockState, ItemId};
use glowberry_nbt::Compound;
use glowberry_protocol::item::{Component, ComponentType, ComponentValue, ItemStack};

use super::projectile::{Flight, angles, length_squared};

pub const NAME: &str = "minecraft:arrow";

pub const FLIGHT: Flight = Flight {
    gravity: 0.05,
    air_drag: 0.99_f32 as f64,
    water_drag: 0.6_f32 as f64,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Pickup {
    Disallowed,
    Allowed,
    Creative,
}

impl Pickup {
    pub fn from_saved(value: i8) -> Self {
        match value {
            1 => Self::Allowed,
            2 => Self::Creative,
            _ => Self::Disallowed,
        }
    }
}

#[derive(Clone)]
pub struct Arrow {
    pub uuid: u128,
    pub owner: u128,
    pub pos: [f64; 3],
    pub velocity: [f64; 3],
    pub base_damage: f64,
    pub support_revision: u64,
    pub stack: ItemStack,
    pub weapon: ItemStack,
    pub extra: Option<Arc<Compound>>,
    pub pierced: Option<Arc<smallvec::SmallVec<[i32; 4]>>>,
    pub rotation: [f32; 2],
    pub id: i32,
    pub owner_id: i32,
    pub colour: i32,
    pub last_block: Option<BlockState>,
    pub fire: i16,
    pub life: i16,
    pub potion_ticks: u16,
    pub flight_ticks: u8,
    pub shake: u8,
    pub pierce: u8,
    pub pickup: Pickup,
    pub in_ground: bool,
    pub on_ground: bool,
    pub critical: bool,
    pub no_gravity: bool,
    pub left_owner: bool,
    pub has_been_shot: bool,
    pub removed: bool,
    pub changed: bool,
}

impl Arrow {
    pub fn new(uuid: u128, pos: [f64; 3], velocity: [f64; 3]) -> Self {
        Self {
            uuid,
            pos,
            velocity,
            rotation: angles(velocity),
            owner: 0,
            owner_id: 0,
            id: 0,
            base_damage: 2.0,
            support_revision: u64::MAX,
            stack: plain_arrow(),
            weapon: ItemStack::EMPTY,
            extra: None,
            pierced: None,
            colour: -1,
            last_block: None,
            fire: 0,
            life: 0,
            potion_ticks: 0,
            flight_ticks: 0,
            shake: 0,
            pierce: 0,
            pickup: Pickup::Disallowed,
            in_ground: false,
            on_ground: false,
            critical: false,
            no_gravity: false,
            left_owner: false,
            has_been_shot: false,
            removed: false,
            changed: false,
        }
    }

    pub fn hitbox(&self) -> Aabb {
        let [x, y, z] = self.pos;
        Aabb {
            min: [x - 0.25, y, z - 0.25],
            max: [x + 0.25, y + 0.5, z + 0.25],
        }
    }

    pub fn set_stack(&mut self, stack: ItemStack) {
        self.colour = potion_colour(&stack);
        self.stack = stack;
    }

    pub fn next_position(&self) -> [f64; 3] {
        std::array::from_fn(|axis| self.pos[axis] + self.velocity[axis])
    }

    pub fn finish_flight(&mut self, wet: bool) {
        if !wet {
            FLIGHT.apply_drag(&mut self.velocity, false);
        }
        if !self.in_ground && !self.no_gravity {
            self.velocity[1] -= FLIGHT.gravity;
        }
        self.flight_ticks = self.flight_ticks.saturating_add(1);
        self.has_been_shot = true;
    }

    pub fn damage(&self, context: crate::enchantments::Context, rng: &mut crate::rng::Rng) -> f32 {
        let power = length_squared(self.velocity).sqrt() as f32;
        let damage = crate::enchantments::modify(
            &self.weapon,
            crate::enchantments::MAIN,
            glowberry_data::enchantments::ValueKind::Damage,
            self.base_damage as f32,
            context,
            None,
        );
        let base = (f64::from(power) * f64::from(damage)).ceil() as i32;
        let base = base.max(0);
        if self.critical {
            base.saturating_add(rng.below(base as u32 / 2 + 2) as i32) as f32
        } else {
            base as f32
        }
    }
}

pub fn plain_arrow() -> ItemStack {
    ItemStack::new(ItemId::from_name(NAME).unwrap(), 1, None)
}

pub fn slowness_arrow(tipped: bool, count: i32) -> ItemStack {
    if count == 0 {
        return ItemStack::EMPTY;
    }
    let (name, contents) = if tipped {
        (
            "minecraft:tipped_arrow",
            Compound::new().with("potion", "minecraft:slowness"),
        )
    } else {
        // Strays add an effect to the arrow they fire, independently of their loot.
        let effect = Compound::new()
            .with("id", "minecraft:slowness")
            .with("duration", 600_i32)
            .with("show_icon", true);
        (
            NAME,
            Compound::new().with("custom_effects", vec![glowberry_nbt::Tag::compound(effect)]),
        )
    };
    ItemStack::from_nbt(&Compound::new().with("id", name).with("count", count).with(
        "components",
        Compound::new().with("minecraft:potion_contents", contents),
    ))
    .expect("vanilla slowness arrow")
}

fn potion_colour(stack: &ItemStack) -> i32 {
    let ty = ComponentType::from_name("minecraft:potion_contents").unwrap();
    let Some(Component::Other(ComponentValue::Record(fields))) =
        stack.patch().and_then(|patch| patch.get(ty).flatten())
    else {
        return -1;
    };
    if let Some(ComponentValue::Optional(Some(colour))) = fields.get(1)
        && let ComponentValue::Int(colour) = **colour
    {
        return colour;
    }
    if let Some(ComponentValue::Optional(Some(potion))) = fields.first()
        && let ComponentValue::VarInt(id) = **potion
        && let Some(name) = glowberry_data::SyncedRegistry::get("minecraft:potion")
            .and_then(|registry| registry.entries.get(id as usize))
            .or_else(|| {
                glowberry_data::StaticRegistry::get("minecraft:potion")
                    .and_then(|registry| registry.entries.get(id as usize))
            })
        && matches!(
            *name,
            "minecraft:slowness" | "minecraft:long_slowness" | "minecraft:strong_slowness"
        )
    {
        return 0x8bafe0;
    }
    let registry = "minecraft:mob_effect";
    let slow = glowberry_data::SyncedRegistry::get(registry)
        .and_then(|registry| registry.id_of("minecraft:slowness"))
        .or_else(|| {
            glowberry_data::StaticRegistry::get(registry)
                .and_then(|registry| registry.id_of("minecraft:slowness"))
        })
        .unwrap() as i32;
    if let Some(ComponentValue::List(effects)) = fields.get(2)
        && effects.iter().any(|effect| {
            matches!(effect, ComponentValue::Record(values)
                if matches!(values.first(), Some(ComponentValue::VarInt(id)) if *id == slow))
        })
    {
        return 0x8bafe0;
    }
    0x385dc6
}
