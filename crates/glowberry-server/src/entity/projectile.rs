//! Launch and flight parameters shared by registered projectiles.

use glowberry_data::Aabb;
use glowberry_protocol::packets::block::BlockPos;

use super::physics::{Terrain, fluid_at};
use crate::rng::Rng;

use super::{arrow, fireball};

pub struct ProjectileType {
    pub name: &'static str,
    pub pool: usize,
}

pub const ARROW: ProjectileType = ProjectileType {
    name: arrow::NAME,
    pool: super::ARROWS,
};

pub const SPECTRAL: ProjectileType = ProjectileType {
    name: "minecraft:spectral_arrow",
    pool: super::ARROWS,
};
pub const TRIDENT: ProjectileType = ProjectileType {
    name: "minecraft:trident",
    pool: super::ARROWS,
};
pub const ROCKET: ProjectileType = ProjectileType {
    name: "minecraft:firework_rocket",
    pool: super::ROCKETS,
};

pub const SMALL_FIREBALL: ProjectileType = ProjectileType {
    name: fireball::SMALL_NAME,
    pool: super::FIREBALLS,
};

pub const LARGE_FIREBALL: ProjectileType = ProjectileType {
    name: fireball::LARGE_NAME,
    pool: super::LARGE_FIREBALLS,
};

pub const ICE_BALL: ProjectileType = ProjectileType {
    name: fireball::ICE_NAME,
    pool: super::ICE_BALLS,
};

pub const SPIT: ProjectileType = ProjectileType {
    name: "minecraft:llama_spit",
    pool: super::SNOWBALLS,
};
pub const SNOWBALL: ProjectileType = ProjectileType {
    name: "minecraft:snowball",
    pool: super::SNOWBALLS,
};
pub const EGG: ProjectileType = ProjectileType {
    name: "minecraft:egg",
    pool: super::EGGS,
};
pub const BOTTLE: ProjectileType = ProjectileType {
    name: "minecraft:experience_bottle",
    pool: super::BOTTLES,
};
pub const SPLASH: ProjectileType = ProjectileType {
    name: "minecraft:splash_potion",
    pool: super::SPLASH_POTIONS,
};
pub const LINGERING: ProjectileType = ProjectileType {
    name: "minecraft:lingering_potion",
    pool: super::LINGERING_POTIONS,
};
pub const PEARL: ProjectileType = ProjectileType {
    name: "minecraft:ender_pearl",
    pool: super::PEARLS,
};
pub const WIND: ProjectileType = ProjectileType {
    name: "minecraft:wind_charge",
    pool: super::WIND_CHARGES,
};

pub const GUST: ProjectileType = ProjectileType {
    name: "minecraft:breeze_wind_charge",
    pool: super::WIND_CHARGES,
};

pub const TYPES: &[ProjectileType] = &[
    ARROW,
    SPECTRAL,
    TRIDENT,
    ROCKET,
    SMALL_FIREBALL,
    LARGE_FIREBALL,
    ProjectileType {
        name: fireball::SKULL_NAME,
        pool: super::LARGE_FIREBALLS,
    },
    ICE_BALL,
    SNOWBALL,
    SPIT,
    EGG,
    BOTTLE,
    SPLASH,
    LINGERING,
    PEARL,
    WIND,
    GUST,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RocketFlight {
    Shot,
    Rising,
    Attached,
}

/// The carried item is implicit except for coloured eggs and component patches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Thrown {
    Ice,
    Snow,
    Spit,
    Egg(glowberry_data::ItemId),
    Bottle,
    Splash,
    Lingering,
    Pearl,
    Wind,
    /// A breeze's wind charge, which is no item.
    Gust,
    Rocket {
        flight: RocketFlight,
        age: u16,
        lifetime: u16,
    },
}

impl Thrown {
    pub fn from_item(item: glowberry_data::ItemId) -> Option<Self> {
        Some(match item.name() {
            fireball::ICE_NAME => Self::Ice,
            "minecraft:snowball" => Self::Snow,
            "minecraft:egg" | "minecraft:blue_egg" | "minecraft:brown_egg" => Self::Egg(item),
            "minecraft:experience_bottle" => Self::Bottle,
            "minecraft:splash_potion" => Self::Splash,
            "minecraft:lingering_potion" => Self::Lingering,
            "minecraft:ender_pearl" => Self::Pearl,
            "minecraft:wind_charge" => Self::Wind,
            _ => return None,
        })
    }

    pub fn is_wind(self) -> bool {
        matches!(self, Self::Wind | Self::Gust)
    }

    /// Whether it turns back from a mob that deflects projectiles.
    pub fn bounces(self) -> bool {
        !self.is_wind()
    }

    /// How many ticks it flies before a punch can turn it.
    pub fn unturnable_ticks(self) -> u8 {
        if self == Self::Wind { 5 } else { 0 }
    }

    pub fn projectile(self) -> &'static ProjectileType {
        match self {
            Self::Ice => &ICE_BALL,
            Self::Snow => &SNOWBALL,
            Self::Spit => &SPIT,
            Self::Egg(_) => &EGG,
            Self::Bottle => &BOTTLE,
            Self::Splash => &SPLASH,
            Self::Lingering => &LINGERING,
            Self::Pearl => &PEARL,
            Self::Wind => &WIND,
            Self::Gust => &GUST,
            Self::Rocket { .. } => &ROCKET,
        }
    }

    pub fn item(self) -> glowberry_data::ItemId {
        match self {
            Self::Egg(item) => item,
            _ => glowberry_data::ItemId::from_name(self.projectile().name).unwrap(),
        }
    }
}

pub struct Flight {
    pub gravity: f64,
    pub air_drag: f64,
    pub water_drag: f64,
}

impl Flight {
    pub fn apply_drag(&self, velocity: &mut [f64; 3], wet: bool) {
        let drag = if wet { self.water_drag } else { self.air_drag };
        for speed in velocity {
            *speed *= drag;
        }
    }
}

pub fn length_squared(vector: [f64; 3]) -> f64 {
    vector.into_iter().map(|v| v * v).sum()
}

pub fn launch(direction: [f64; 3], speed: f32, spread: f32, rng: &mut Rng) -> [f64; 3] {
    let length = length_squared(direction).sqrt();
    direction.map(|axis| {
        let aim = if length < 1.0e-5 { 0.0 } else { axis / length };
        let noise = (rng.next_f64() - rng.next_f64()) * (0.0172275 * f64::from(spread));
        (aim + noise) * f64::from(speed)
    })
}

pub fn angles([x, y, z]: [f64; 3]) -> [f32; 2] {
    [
        x.atan2(z).to_degrees() as f32,
        y.atan2(x.hypot(z)).to_degrees() as f32,
    ]
}

/// Arrows and rockets turn a fifth of the way towards their motion each tick.
pub fn turn_towards(rotation: &mut [f32; 2], velocity: [f64; 3]) {
    let target_angles = angles(velocity);
    for (angle, target) in rotation.iter_mut().zip(target_angles) {
        *angle += (target - *angle + 180.0)
            .rem_euclid(360.0)
            .mul_add(0.2, -36.0);
    }
}

pub fn touches_water(terrain: &dyn Terrain, bounds: Aabb) -> bool {
    touches_fluid(terrain, bounds, true)
}

/// Full columns cover the gap above a fluid's exposed surface.
pub fn touches_fluid(terrain: &dyn Terrain, bounds: Aabb, water_only: bool) -> bool {
    let min = bounds.min.map(|v| (v + 0.001).floor() as i32);
    let max = bounds.max.map(|v| (v - 0.001).floor() as i32);
    for x in min[0]..=max[0] {
        for z in min[2]..=max[2] {
            for y in min[1]..=max[1] {
                let pos = BlockPos::new(x, y, z);
                if let Some((surface, water)) = fluid_at(terrain, pos)
                    && (water || !water_only)
                    && (surface >= bounds.min[1] + 0.001
                        || fluid_at(terrain, BlockPos::new(x, y + 1, z))
                            .is_some_and(|(_, above)| above == water))
                {
                    return true;
                }
            }
        }
    }
    false
}
