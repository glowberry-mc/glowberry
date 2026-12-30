//! Flight state for fireballs, Wither skulls and thrown items.

use std::sync::Arc;

use glowberry_data::Aabb;
use glowberry_nbt::Compound;
use glowberry_protocol::item::ItemStack;

use super::{
    current::Soaked,
    projectile::{Flight, Thrown, angles, length_squared},
};

pub const SMALL_NAME: &str = "minecraft:small_fireball";
pub const LARGE_NAME: &str = "minecraft:fireball";
pub const SKULL_NAME: &str = "minecraft:wither_skull";
pub const BREATH_NAME: &str = "minecraft:dragon_fireball";

#[derive(Clone, Copy, PartialEq)]
pub enum Blast {
    Fireball(i8),
    Skull {
        blue: bool,
    },
    /// Leaves a cloud of dragon's breath instead of a crater.
    Breath,
}

impl Blast {
    pub fn holds_item(self) -> bool {
        matches!(self, Self::Fireball(_))
    }
}

pub const BULLET_NAME: &str = "minecraft:shulker_bullet";

/// Only a homing shot needs a destination and a course.
#[derive(Clone, Default, PartialEq)]
pub struct Guidance {
    pub target: u128,
    pub direction: Option<u8>,
    pub remaining: i32,
    pub course: [f64; 3],
}

pub const ICE_NAME: &str = "minecraft:ice_ball";
const THROW_FLIGHT: Flight = Flight {
    gravity: 0.03,
    air_drag: 0.99_f32 as f64,
    water_drag: 0.8_f32 as f64,
};

/// Added along the direction of travel each tick before drag.
pub const DEFAULT_POWER: f64 = 0.1;
pub const AIR_INERTIA: f64 = 0.95_f32 as f64;
pub const WATER_INERTIA: f64 = 0.8_f32 as f64;
/// Damage dealt to whatever it hits, and how long that burns for.
pub const DAMAGE: f32 = 5.0;
pub const BURN_TICKS: i16 = 100;
const SIZE: f64 = 0.3125_f32 as f64;

/// The course is boxed to keep it out of ordinary shots.
#[derive(Clone, PartialEq)]
pub enum Payload {
    Ball {
        blast: Option<Blast>,
        power: f64,
        show_item: bool,
    },
    Item {
        kind: Thrown,
        power: f64,
    },
    Guided(Box<Guidance>),
}

#[derive(Clone)]
pub struct Fireball {
    pub portal_cooldown: u16,
    pub uuid: u128,
    pub owner: u128,
    pub id: i32,
    pub owner_id: i32,
    pub pos: [f64; 3],
    pub velocity: [f64; 3],
    pub rotation: [f32; 2],
    pub payload: Payload,
    pub left_owner: bool,
    pub has_been_shot: bool,
    pub soaked: Soaked,
    pub on_ground: bool,
    pub hit_wall: bool,
    pub removed: bool,
    /// Player pearls keep chunks loaded and save with their owner.
    pub player_pearl: bool,
    /// Flight ticks until the centre chunk ticket is renewed.
    pub pearl_renewal: u8,
    pub no_gravity: bool,
    pub flight_ticks: u8,
    pub snare: super::physics::Snare,
    pub fall: f64,
    pub extra: Option<Arc<Compound>>,
}

impl Fireball {
    pub fn thrown(&self) -> Option<Thrown> {
        match self.payload {
            Payload::Item { kind, .. } => Some(kind),
            _ => None,
        }
    }

    /// Whether it looks for water before it moves, and not once it has.
    pub fn looks_ahead(&self) -> bool {
        self.guided() || self.thrown() == Some(Thrown::Spit)
    }

    /// Spit checks enclosure before moving and skips swept block contacts.
    pub fn checks_contacts(&self) -> bool {
        self.thrown() != Some(Thrown::Spit)
    }

    pub fn throw(&mut self, kind: Thrown) {
        self.payload = Payload::Item {
            kind,
            power: if kind.is_wind() { 0. } else { DEFAULT_POWER },
        };
    }

    pub fn blast(&self) -> Option<Blast> {
        match self.payload {
            Payload::Ball { blast, .. } => blast,
            _ => None,
        }
    }

    pub fn guided(&self) -> bool {
        matches!(self.payload, Payload::Guided(_))
    }

    pub fn power(&self) -> f64 {
        match self.payload {
            Payload::Ball { power, .. } | Payload::Item { power, .. } => power,
            Payload::Guided(_) => 0.,
        }
    }

    pub fn set_power(&mut self, value: f64) {
        if let Payload::Ball { power, .. } | Payload::Item { power, .. } = &mut self.payload {
            *power = value;
        }
    }

    /// `direction` is any vector pointing the way it flies; its length is ignored.
    pub fn new(uuid: u128, pos: [f64; 3], direction: [f64; 3]) -> Self {
        let mut fireball = Self {
            uuid,
            owner: 0,
            portal_cooldown: 0,
            id: 0,
            owner_id: 0,
            pos,
            velocity: [0.0; 3],
            rotation: [0.0; 2],
            payload: Payload::Ball {
                blast: None,
                show_item: true,
                power: DEFAULT_POWER,
            },
            left_owner: false,
            has_been_shot: false,
            soaked: Soaked::default(),
            on_ground: false,
            hit_wall: false,
            removed: false,
            player_pearl: false,
            pearl_renewal: 0,
            no_gravity: false,
            flight_ticks: 0,
            snare: Default::default(),
            fall: 0.,
            extra: None,
        };
        fireball.aim(direction);
        fireball
    }

    /// Starts moving at the acceleration power along `direction`.
    pub fn aim(&mut self, direction: [f64; 3]) {
        let length = direction.iter().map(|v| v * v).sum::<f64>().sqrt();
        self.velocity = if length < 1.0e-7 {
            [0.0; 3]
        } else {
            direction.map(|axis| axis / length * self.power())
        };
        self.rotation = angles(self.velocity);
    }

    pub fn projectile(&self) -> &'static super::projectile::ProjectileType {
        use super::projectile::*;
        match self.payload {
            Payload::Guided(_) => &BULLET,
            Payload::Item { kind, .. } => kind.projectile(),
            Payload::Ball { blast, .. } => match blast {
                Some(Blast::Skull { .. }) => &SKULL,
                Some(Blast::Breath) => &BREATH,
                Some(Blast::Fireball(_)) => &LARGE_FIREBALL,
                None => &SMALL_FIREBALL,
            },
        }
    }

    pub fn name(&self) -> &'static str {
        self.projectile().name
    }

    /// Whether the shot leaves even a fragile target whole.
    pub fn spares_objects(&self) -> bool {
        self.blast() == Some(Blast::Breath)
    }

    /// Whether it looks like an item that commands can swap.
    pub fn holds_item(&self) -> bool {
        !self.guided() && self.thrown().is_none() && self.blast().is_none_or(Blast::holds_item)
    }

    pub fn carry(&mut self, stack: &ItemStack) {
        if (stack.patch().is_some() || stack.count() != 1)
            && let Some(stack) = stack.to_nbt(|component| {
                tracing::warn!(
                    component = component.name(),
                    "projectile component has no saved form"
                );
            })
        {
            self.extra = Some(std::sync::Arc::new(glowberry_nbt::Compound::new().with(
                if matches!(self.thrown(), Some(Thrown::Rocket { .. })) {
                    "FireworksItem"
                } else {
                    "Item"
                },
                stack,
            )));
        }
    }

    pub fn stack(&self, kind: Thrown) -> ItemStack {
        self.extra
            .as_ref()
            .and_then(|nbt| {
                nbt.compound(if matches!(kind, Thrown::Rocket { .. }) {
                    "FireworksItem"
                } else {
                    "Item"
                })
            })
            .and_then(|stack| ItemStack::from_nbt(stack).ok())
            .filter(|stack| !stack.is_empty())
            .unwrap_or_else(|| ItemStack::new(kind.item(), 1, None))
    }

    pub fn stars(&self) -> usize {
        self.extra
            .as_ref()
            .and_then(|data| data.compound("FireworksItem"))
            .and_then(|item| item.compound("components"))
            .and_then(|components| components.compound("minecraft:fireworks"))
            .and_then(|fireworks| fireworks.list("explosions"))
            .map_or(0, |stars| stars.len())
    }

    pub fn ice_damage(&self) -> f32 {
        (length_squared(self.velocity).sqrt() as f32 * 1.3).ceil()
    }

    /// Extra reach against entities after the first two ticks of flight.
    pub fn hit_margin(&self) -> f64 {
        let age = u16::from(self.flight_ticks) + u16::from(self.thrown() == Some(Thrown::Spit));
        f64::from((f32::from(age.saturating_sub(2)) / 20.0).min(0.3))
    }

    pub fn hitbox(&self) -> Aabb {
        let [x, y, z] = self.pos;
        let size = if matches!(self.blast(), Some(Blast::Fireball(_) | Blast::Breath)) {
            1.0
        } else if self.thrown().is_some_and(Thrown::is_wind) {
            0.3125
        } else if self.thrown().is_some() {
            0.25
        } else {
            SIZE
        };
        let half = size / 2.0;
        Aabb {
            min: [x - half, y, z - half],
            max: [x + half, y + size, z + half],
        }
    }

    /// The box it fills. A wind charge hangs a little below its position.
    pub fn body(&self) -> Aabb {
        let mut bounds = self.hitbox();
        if self.thrown().is_some_and(Thrown::is_wind) {
            bounds.min[1] -= 0.15;
            bounds.max[1] -= 0.15;
        }
        bounds
    }

    /// This tick's velocity, including acceleration and drag.
    pub fn accelerate(&mut self, wet: bool) {
        self.flight_ticks = self.flight_ticks.saturating_add(1);
        if let Some(kind) = self.thrown() {
            if kind == Thrown::Spit {
                self.removed |= wet;
                THROW_FLIGHT.apply_drag(&mut self.velocity, false);
                if !self.no_gravity {
                    self.velocity[1] -= 0.06;
                }
                return;
            }
            if matches!(
                kind,
                Thrown::Rocket {
                    flight: super::projectile::RocketFlight::Rising,
                    ..
                }
            ) {
                // A wall keeps the thrust but prevents the next sideways boost.
                if !self.hit_wall {
                    self.velocity[0] *= 1.15;
                    self.velocity[2] *= 1.15;
                }
                self.velocity[1] += 0.04;
            }
            if kind.is_wind() {
                self.push(1.);
                return;
            }
            if matches!(kind, Thrown::Rocket { .. }) {
                return;
            }
            if !self.no_gravity {
                self.velocity[1] -= match kind {
                    Thrown::Bottle => 0.07,
                    Thrown::Splash | Thrown::Lingering => 0.05,
                    _ => THROW_FLIGHT.gravity,
                };
            }
            THROW_FLIGHT.apply_drag(&mut self.velocity, wet);
            return;
        }
        let inertia = if wet {
            WATER_INERTIA
        } else if matches!(self.blast(), Some(Blast::Skull { blue: true })) {
            // Fraction of velocity retained each tick by a blue skull in air.
            0.73_f32 as f64
        } else {
            AIR_INERTIA
        };
        self.push(inertia);
    }

    fn push(&mut self, inertia: f64) {
        let speed = self.velocity.iter().map(|v| v * v).sum::<f64>().sqrt();
        let power = self.power();
        for axis in &mut self.velocity {
            let push = if speed > 0.0 {
                *axis / speed * power
            } else {
                0.0
            };
            *axis = (*axis + push) * inertia;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_settles_the_flight_speed_where_push_and_drag_balance() {
        let mut shot = Fireball::new(1, [0.0; 3], [3.0, 0.0, 4.0]);
        let speed = |shot: &Fireball| shot.velocity.iter().map(|v| v * v).sum::<f64>().sqrt();
        assert!((speed(&shot) - DEFAULT_POWER).abs() < 1.0e-12);
        for _ in 0..400 {
            shot.accelerate(false);
        }
        let settled = DEFAULT_POWER * AIR_INERTIA / (1.0 - AIR_INERTIA);
        assert!((speed(&shot) - settled).abs() < 1.0e-6);
        // Direction survives the push, and water slows it.
        assert!((shot.velocity[0] / shot.velocity[2] - 0.75).abs() < 1.0e-9);
        let before = speed(&shot);
        shot.accelerate(true);
        assert!(speed(&shot) < before);
    }
}
