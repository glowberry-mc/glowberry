//! The short flight of an eye of ender.

pub const UPDATE_INTERVAL: u8 = 4;

use glowberry_data::{Aabb, ItemId};
use glowberry_protocol::item::ItemStack;

use super::{current::Immersion, physics::Terrain, projectile, saved::SavedFields};

pub const NAME: &str = "minecraft:eye_of_ender";

pub fn default_stack() -> ItemStack {
    ItemStack::new(ItemId::from_name("minecraft:ender_eye").unwrap(), 1, None)
}

#[derive(Clone)]
pub struct Eye {
    pub id: i32,
    pub uuid: u128,
    pub pos: [f64; 3],
    pub velocity: [f64; 3],
    pub rotation: [f32; 2],
    /// Only a thrown eye has a target. Vanilla doesn't save it in NBT.
    pub target: Option<[f64; 3]>,
    pub stack: ItemStack,
    pub ticks: u8,
    pub drops: bool,
    pub saved: SavedFields,
}

impl Eye {
    pub fn aim(&mut self, target: [f64; 3]) {
        let dx = target[0] - self.pos[0];
        let dz = target[2] - self.pos[2];
        let distance = dx.hypot(dz);
        self.target = Some(if distance > 12.0 {
            [
                self.pos[0] + dx * 12.0 / distance,
                self.pos[1] + 8.0,
                self.pos[2] + dz * 12.0 / distance,
            ]
        } else {
            target
        });
    }

    pub fn bounds(&self) -> Aabb {
        let [x, y, z] = self.pos;
        Aabb {
            min: [x - 0.125, y, z - 0.125],
            max: [x + 0.125, y + 0.25, z + 0.125],
        }
    }

    pub fn tick(&mut self, terrain: &dyn Terrain) {
        Immersion::of(terrain, self.bounds()).carry(&mut self.velocity);
        let before = self.pos;
        for (at, velocity) in self.pos.iter_mut().zip(self.velocity) {
            *at += velocity;
        }
        if let Some([x, y, z]) = self.target {
            let dx = x - self.pos[0];
            let dz = z - self.pos[2];
            let distance = dx.hypot(dz);
            let [vx, mut vy, vz] = self.velocity;
            let speed = vx.hypot(vz);
            let mut next = speed + (distance - speed) * 0.0025;
            if distance < 1.0 {
                next *= 0.8;
                vy *= 0.8;
            }
            let scale = if distance == 0.0 {
                0.0
            } else {
                next / distance
            };
            let vertical = if before[1] < y { 1.0 } else { -1.0 };
            self.velocity = [dx * scale, vy + (vertical - vy) * 0.015, dz * scale];
            self.rotation = projectile::angles(self.velocity);
        }
        self.ticks += 1;
    }

    pub fn expired(&self) -> bool {
        self.ticks > 80
    }
}

#[cfg(test)]
#[test]
fn eye_follows_the_vanilla_flight_until_tick_81() {
    let mut eye = Eye {
        id: 1,
        uuid: 0,
        pos: [32.5, 81.9, 29.5],
        velocity: [0.0; 3],
        rotation: [0.0; 2],
        target: None,
        stack: default_stack(),
        ticks: 0,
        drops: false,
        saved: Default::default(),
    };
    eye.aim([-160.0, 0.0, 320.0]);
    let sky = super::physics::tests::Grid::floor(glowberry_data::block::STONE, 0);
    // Positions sampled from a vanilla 26.3 eye ticked in a test world.
    let mut checkpoints = [
        (1, [32.5, 81.9, 29.5]),
        (20, [29.63446617, 84.50909556, 33.82435106]),
        (40, [25.84224086, 89.56261588, 39.54716379]),
        (80, [25.87144058, 89.99978371, 39.50309877]),
        (81, [25.87143630, 89.97497918, 39.50310522]),
    ]
    .into_iter()
    .peekable();
    for tick in 1..=81 {
        eye.tick(&sky);
        assert_eq!(eye.expired(), tick == 81);
        if checkpoints
            .peek()
            .is_some_and(|&(sample, _)| sample == tick)
        {
            let (_, expected) = checkpoints.next().unwrap();
            for (actual, expected) in eye.pos.into_iter().zip(expected) {
                assert!(
                    (actual - expected).abs() < 1e-8,
                    "tick {tick}: {actual} != {expected}"
                );
            }
        }
    }
}
