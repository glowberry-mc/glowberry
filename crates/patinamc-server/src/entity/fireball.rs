//! Flight state shared by blaze and ghast fireballs.

use std::sync::Arc;

use patinamc_data::Aabb;
use patinamc_nbt::Compound;

use super::projectile::angles;

pub const SMALL_NAME: &str = "minecraft:small_fireball";
pub const LARGE_NAME: &str = "minecraft:fireball";

/// Added along the direction of travel each tick before drag.
pub const DEFAULT_POWER: f64 = 0.1;
pub const AIR_INERTIA: f64 = 0.95_f32 as f64;
pub const WATER_INERTIA: f64 = 0.8_f32 as f64;
/// Damage dealt to whatever it hits, and how long that burns for.
pub const DAMAGE: f32 = 5.0;
pub const BURN_TICKS: i16 = 100;
const SIZE: f64 = 0.3125_f32 as f64;

#[derive(Clone)]
pub struct Fireball {
    pub uuid: u128,
    pub owner: u128,
    pub id: i32,
    pub owner_id: i32,
    pub pos: [f64; 3],
    pub velocity: [f64; 3],
    pub rotation: [f32; 2],
    pub power: f64,
    pub left_owner: bool,
    pub has_been_shot: bool,
    pub removed: bool,
    pub explosion_power: Option<i8>,
    pub extra: Option<Arc<Compound>>,
}

impl Fireball {
    /// `direction` is any vector pointing the way it flies; its length is ignored.
    pub fn new(uuid: u128, pos: [f64; 3], direction: [f64; 3]) -> Self {
        let mut fireball = Self {
            uuid,
            owner: 0,
            id: 0,
            owner_id: 0,
            pos,
            velocity: [0.0; 3],
            rotation: [0.0; 2],
            power: DEFAULT_POWER,
            left_owner: false,
            has_been_shot: false,
            removed: false,
            explosion_power: None,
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
            direction.map(|axis| axis / length * self.power)
        };
        self.rotation = angles(self.velocity);
    }

    pub fn name(&self) -> &'static str {
        if self.explosion_power.is_some() {
            LARGE_NAME
        } else {
            SMALL_NAME
        }
    }

    pub fn hitbox(&self) -> Aabb {
        let [x, y, z] = self.pos;
        let size = if self.explosion_power.is_some() {
            1.0
        } else {
            SIZE
        };
        let half = size / 2.0;
        Aabb {
            min: [x - half, y, z - half],
            max: [x + half, y + size, z + half],
        }
    }

    /// This tick's velocity: a push along the line of flight, then drag.
    pub fn accelerate(&mut self, wet: bool) {
        let speed = self.velocity.iter().map(|v| v * v).sum::<f64>().sqrt();
        let inertia = if wet { WATER_INERTIA } else { AIR_INERTIA };
        for axis in &mut self.velocity {
            let push = if speed > 0.0 {
                *axis / speed * self.power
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
