//! Arrows own their flight state. The item stacks share any component patches.

use std::sync::Arc;

use glowberry_data::{Aabb, BlockState, ItemId};
use glowberry_nbt::Compound;
use glowberry_protocol::item::ItemStack;

use super::{
    current::Soaked,
    projectile::{self, Flight, angles, length_squared},
};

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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Arrow,
    Spectral {
        duration: i32,
    },
    Trident {
        loyalty: u8,
        dealt: bool,
        returning: bool,
    },
}

impl Kind {
    pub fn projectile(self) -> &'static projectile::ProjectileType {
        match self {
            Self::Arrow => &projectile::ARROW,
            Self::Spectral { .. } => &projectile::SPECTRAL,
            Self::Trident { .. } => &projectile::TRIDENT,
        }
    }
    pub fn name(self) -> &'static str {
        self.projectile().name
    }

    pub fn trident(stack: &ItemStack, dealt: bool) -> Self {
        let loyalty = crate::enchantments::projectile_value(
            stack,
            glowberry_data::enchantments::ValueKind::Loyalty,
            0.0,
        ) as u8;
        Self::Trident {
            loyalty,
            dealt,
            returning: false,
        }
    }

    pub fn returning(self) -> bool {
        matches!(
            self,
            Self::Trident {
                returning: true,
                ..
            }
        )
    }
}

/// Only piercing arrows allocate a hit list. A kill retains the victim's
/// type even if the body leaves the world before the arrow hits again.
#[derive(Clone, Copy)]
pub struct Pierced {
    pub id: i32,
    pub killed: Option<glowberry_data::EntityTypeId>,
}

#[derive(Clone)]
pub struct Arrow {
    pub kind: Kind,
    pub portal_cooldown: u16,
    pub uuid: u128,
    pub owner: u128,
    pub pos: [f64; 3],
    pub velocity: [f64; 3],
    pub fall: f64,
    pub base_damage: f64,
    pub support_revision: u64,
    pub stack: ItemStack,
    pub weapon: ItemStack,
    pub extra: Option<Arc<Compound>>,
    pub pierced: Option<Arc<smallvec::SmallVec<[Pierced; 4]>>>,
    pub rotation: [f32; 2],
    pub id: i32,
    pub owner_id: i32,
    pub colour: i32,
    pub last_block: Option<BlockState>,
    pub fire: i16,
    pub fire_visible: bool,
    pub life: i16,
    pub ground_ticks: u16,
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
    pub soaked: Soaked,
    pub removed: bool,
    pub changed: bool,
}

impl Arrow {
    pub fn new(uuid: u128, pos: [f64; 3], velocity: [f64; 3]) -> Self {
        Self {
            kind: Kind::Arrow,
            uuid,
            pos,
            velocity,
            rotation: angles(velocity),
            owner: 0,
            owner_id: 0,
            portal_cooldown: 0,
            id: 0,
            fall: 0.,
            base_damage: 2.0,
            support_revision: u64::MAX,
            stack: plain_arrow(),
            weapon: ItemStack::EMPTY,
            extra: None,
            pierced: None,
            colour: -1,
            last_block: None,
            fire: 0,
            fire_visible: false,
            life: 0,
            ground_ticks: 0,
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
            soaked: Soaked::default(),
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
        self.colour = crate::potion::colour(&stack).unwrap_or(-1);
        self.stack = stack;
    }

    pub fn weapon_stack(&self) -> &ItemStack {
        if matches!(self.kind, Kind::Trident { .. }) {
            &self.stack
        } else {
            &self.weapon
        }
    }

    pub fn hit_sound(&self) -> &'static str {
        if matches!(self.kind, Kind::Trident { .. }) {
            "minecraft:item.trident.hit_ground"
        } else if self.weapon.item().name() == "minecraft:crossbow" {
            "minecraft:item.crossbow.hit"
        } else {
            "minecraft:entity.arrow.hit"
        }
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
    }

    pub fn damage(&self, context: crate::enchantments::Context, rng: &mut crate::rng::Rng) -> f32 {
        let trident = matches!(self.kind, Kind::Trident { .. });
        let damage = crate::enchantments::modify(
            self.weapon_stack(),
            crate::enchantments::MAIN,
            glowberry_data::enchantments::ValueKind::Damage,
            if trident {
                8.0
            } else {
                self.base_damage as f32
            },
            context,
            None,
        );
        if trident {
            return damage;
        }
        let power = length_squared(self.velocity).sqrt() as f32;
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
    effect_arrow("minecraft:slowness", 600, tipped, count)
}

pub fn effect_arrow(effect: &'static str, duration: i32, tipped: bool, count: i32) -> ItemStack {
    if count == 0 {
        return ItemStack::EMPTY;
    }
    let (name, contents) = if tipped {
        (
            "minecraft:tipped_arrow",
            Compound::new().with("potion", effect),
        )
    } else {
        // Archers add an effect to the arrow they fire, independently of their loot.
        let effect = Compound::new()
            .with("id", effect)
            .with("duration", duration)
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
    .expect("vanilla effect arrow")
}
