//! Living state and farm animal behaviour. Types share immutable definitions;
//! each type has its own pool and uses the same living simulation.

use patinamc_data::{Aabb, ItemId, SyncedRegistry, tag};
use patinamc_nbt::Compound;
use patinamc_protocol::packets::block::BlockPos;
use std::sync::Arc;

use super::physics::{self, Terrain};
use crate::{
    rng::Rng,
    world::chunk::{ChunkPos, MIN_Y},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MobKind {
    Pig,
    Cow,
    Sheep,
    Chicken,
}

pub struct MobType {
    pub name: &'static str,
    pub translation: &'static str,
    pub max_health: f32,
    width: f64,
    height: f64,
    eye_height: f64,
    speed: f64,
    panic_speed: f64,
    tempt_speed: f64,
    food: &'static str,
    tracking_range: f64,
}

impl MobKind {
    pub const ALL: [Self; 4] = [Self::Pig, Self::Cow, Self::Sheep, Self::Chicken];
    pub const COUNT: usize = Self::ALL.len();

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.definition().name == name)
    }

    pub fn definition(self) -> &'static MobType {
        match self {
            Self::Pig => &MobType {
                name: "minecraft:pig",
                translation: "entity.minecraft.pig",
                max_health: 10.0,
                width: 0.9,
                height: 0.9,
                eye_height: 0.765,
                speed: 0.25,
                panic_speed: 1.25,
                tempt_speed: 1.2,
                food: "minecraft:pig_food",
                tracking_range: 160.0,
            },
            Self::Cow => &MobType {
                name: "minecraft:cow",
                translation: "entity.minecraft.cow",
                max_health: 10.0,
                width: 0.9,
                height: 1.4,
                eye_height: 1.3,
                speed: 0.2,
                panic_speed: 2.0,
                tempt_speed: 1.25,
                food: "minecraft:cow_food",
                tracking_range: 160.0,
            },
            Self::Sheep => &MobType {
                name: "minecraft:sheep",
                translation: "entity.minecraft.sheep",
                max_health: 8.0,
                width: 0.9,
                height: 1.3,
                eye_height: 1.235,
                speed: 0.23,
                panic_speed: 1.25,
                tempt_speed: 1.1,
                food: "minecraft:sheep_food",
                tracking_range: 160.0,
            },
            Self::Chicken => &MobType {
                name: "minecraft:chicken",
                translation: "entity.minecraft.chicken",
                max_health: 4.0,
                width: 0.4,
                height: 0.7,
                eye_height: 0.644,
                speed: 0.25,
                panic_speed: 1.4,
                tempt_speed: 1.0,
                food: "minecraft:chicken_food",
                tracking_range: 160.0,
            },
        }
    }

    pub fn variant_registry(self, sound: bool) -> Option<&'static SyncedRegistry> {
        SyncedRegistry::get(match (self, sound) {
            (Self::Pig, false) => "minecraft:pig_variant",
            (Self::Pig, true) => "minecraft:pig_sound_variant",
            (Self::Cow, false) => "minecraft:cow_variant",
            (Self::Cow, true) => "minecraft:cow_sound_variant",
            (Self::Chicken, false) => "minecraft:chicken_variant",
            (Self::Chicken, true) => "minecraft:chicken_sound_variant",
            (Self::Sheep, _) => return None,
        })
    }

    pub fn variant_id(self, name: &str, sound: bool) -> Option<u8> {
        self.variant_registry(sound)?
            .id_of(name)
            .and_then(|id| u8::try_from(id).ok())
    }

    pub fn variant_name(self, id: u8, sound: bool) -> Option<&'static str> {
        self.variant_registry(sound)?
            .entries
            .get(usize::from(id))
            .copied()
    }

    pub fn tempts(self, item: ItemId) -> bool {
        (self == Self::Pig && item.name() == "minecraft:carrot_on_a_stick")
            || tag("minecraft:item", self.definition().food)
                .is_some_and(|ids| ids.binary_search(&u32::from(item.0)).is_ok())
    }
}

#[derive(Clone)]
pub struct Mob {
    pub uuid: u128,
    pub pos: [f64; 3],
    pub vel: [f64; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub head_yaw: f32,
    pub id: i32,
    pub health: f32,
    pub max_health: f32,
    pub fall: f64,
    last_damage: f32,
    cooldown: u8,
    pub hurt_ticks: u8,
    pub death_ticks: u8,
    pub air: i16,
    pub kind: MobKind,
    pub on_ground: bool,
    pub no_ai: bool,
    pub no_gravity: bool,
    pub invulnerable: bool,
    pub silent: bool,
    pub fire: i16,
    pub age: i32,
    pub age_locked: bool,
    pub wool: u8,
    pub egg_timer: i32,
    pub jockey: bool,
    pub variant: u8,
    pub voice: u8,
    pub follow_bonus: Option<f64>,
    pub extra: Option<Arc<Compound>>,
    pub sync: MobSync,
    pub ticks: u32,
    pub player_damage_ticks: u8,
    travel: [f32; 2],
    travel_ticks: u16,
    panic_ticks: u8,
    sound_ticks: u16,
    step_distance: f32,
}

#[derive(Clone, Copy)]
pub struct MobSync {
    pub base: [f64; 3],
    pub velocity: [f64; 3],
    pub angles: [u8; 3],
    pub on_ground: bool,
    pub dirty: bool,
    pub urgent: bool,
}

#[derive(Clone, Copy)]
pub struct Target {
    pub feet: [f64; 3],
    pub eyes: f64,
    pub tempted: bool,
}

#[derive(Clone, Copy)]
pub enum Hazard {
    Fall,
    Drown,
    Fire,
    Void,
}

#[derive(Default)]
pub struct MobTick {
    pub damage: Option<(Hazard, f32)>,
    pub egg: bool,
    pub ambient: bool,
    pub step: bool,
}

pub struct Hurt {
    /// A stronger blow inside the cooldown only applies the difference.
    pub animate: bool,
    pub killed: bool,
}

impl Mob {
    pub fn new(kind: MobKind, uuid: u128, pos: [f64; 3]) -> Self {
        let max_health = kind.definition().max_health;
        Self {
            uuid,
            pos,
            kind,
            max_health,
            health: max_health,
            id: 0,
            vel: [0.0; 3],
            yaw: 0.0,
            pitch: 0.0,
            head_yaw: 0.0,
            fall: 0.0,
            last_damage: 0.0,
            cooldown: 0,
            hurt_ticks: 0,
            death_ticks: 0,
            air: 300,
            on_ground: false,
            no_ai: false,
            no_gravity: false,
            invulnerable: false,
            silent: false,
            fire: 0,
            age: 0,
            age_locked: false,
            wool: 0,
            egg_timer: 6000,
            jockey: false,
            variant: kind.variant_id("minecraft:temperate", false).unwrap_or(0),
            voice: kind.variant_id("minecraft:classic", true).unwrap_or(0),
            follow_bonus: None,
            extra: None,
            sync: MobSync {
                base: pos,
                velocity: [0.0; 3],
                angles: [0; 3],
                on_ground: false,
                dirty: false,
                urgent: false,
            },
            ticks: 0,
            player_damage_ticks: 0,
            travel: [0.0; 2],
            travel_ticks: 0,
            panic_ticks: 0,
            sound_ticks: 0,
            step_distance: 0.0,
        }
    }

    pub fn bbox(&self) -> Aabb {
        let ty = self.kind.definition();
        let scale = if self.age < 0 { 0.5 } else { 1.0 };
        let half = ty.width * scale * 0.5;
        let [x, y, z] = self.pos;
        Aabb {
            min: [x - half, y, z - half],
            max: [x + half, y + ty.height * scale, z + half],
        }
    }

    pub fn visible_from(&self, [x, _, z]: [f64; 3], range: f64) -> bool {
        self.death_ticks < 20
            && (self.pos[0] - x).abs() <= range.min(self.kind.definition().tracking_range)
            && (self.pos[2] - z).abs() <= range.min(self.kind.definition().tracking_range)
    }

    pub fn hurt(&mut self, damage: f32, bypass: bool) -> Option<Hurt> {
        if self.health <= 0.0 || damage <= 0.0 || (self.invulnerable && !bypass) {
            return None;
        }
        let animate = self.cooldown <= 10 || bypass;
        let taken = if animate {
            self.cooldown = 20;
            self.hurt_ticks = 10;
            damage
        } else {
            if damage <= self.last_damage {
                return None;
            }
            damage - self.last_damage
        };
        self.last_damage = damage;
        self.health = (self.health - taken).max(0.0);
        self.sync.dirty = true;
        Some(Hurt {
            animate,
            killed: self.health == 0.0,
        })
    }

    /// `away` points away from the source of the blow.
    pub fn knockback(&mut self, mut away: [f64; 2], strength: f64, rng: &mut Rng) {
        while away[0] * away[0] + away[1] * away[1] < 1.0e-5 {
            away = std::array::from_fn(|_| (rng.next_f64() - rng.next_f64()) * 0.01);
        }
        let magnitude = strength / away[0].hypot(away[1]);
        self.vel[0] = self.vel[0] * 0.5 + away[0] * magnitude;
        self.vel[2] = self.vel[2] * 0.5 + away[1] * magnitude;
        if self.on_ground {
            self.vel[1] = (self.vel[1] * 0.5 + strength).min(0.4);
        }
        self.sync.urgent = true;
    }

    pub fn flee(&mut self, direction: [f64; 2]) {
        self.travel = direction.map(|v| v as f32);
        self.panic_ticks = 100;
        self.travel_ticks = 0;
    }

    pub fn tick(
        &mut self,
        terrain: &dyn Terrain,
        target: Option<Target>,
        rng: &mut Rng,
    ) -> MobTick {
        self.ticks = self.ticks.wrapping_add(1);
        self.hurt_ticks = self.hurt_ticks.saturating_sub(1);
        self.cooldown = self.cooldown.saturating_sub(1);
        self.player_damage_ticks = self.player_damage_ticks.saturating_sub(1);
        let mut result = MobTick::default();
        if self.health > 0.0 {
            if !self.age_locked && !self.no_ai {
                let baby = self.age < 0;
                self.age -= self.age.signum();
                self.sync.dirty |= baby && self.age == 0;
            }
            if self.kind == MobKind::Chicken && self.age >= 0 && !self.jockey {
                self.egg_timer = self.egg_timer.saturating_sub(1);
                if self.egg_timer <= 0 {
                    self.egg_timer = 6000 + rng.below(6000) as i32;
                    result.egg = true;
                }
            }
            // Start the ambient clock at a random offset so a batch of mobs
            // arriving on the same tick does not all vocalise together.
            if self.ticks == 1 {
                self.sound_ticks = 40 + rng.below(160) as u16;
            }
            self.sound_ticks = self.sound_ticks.saturating_sub(1);
            if self.sound_ticks == 0 {
                self.sound_ticks = 80 + rng.below(160) as u16;
                result.ambient = true;
            }
        } else {
            self.death_ticks = self.death_ticks.saturating_add(1);
        }

        let [x, y, z] = self.pos;
        let eye_height = self.kind.definition().eye_height * if self.age < 0 { 0.5 } else { 1.0 };
        let wet = physics::in_water(terrain, [x, y + 0.05, z]);
        if self.fire > 0 {
            if wet {
                self.fire = 0;
            } else {
                if self.fire % 20 == 0 {
                    result.damage = Some((Hazard::Fire, 1.0));
                }
                self.fire -= 1;
            }
            self.sync.dirty |= self.fire == 0;
        }
        let before_air = self.air;
        if wet && physics::in_water(terrain, [x, y + eye_height, z]) {
            self.air = self.air.saturating_sub(1);
            if self.air <= -20 {
                self.air = 0;
                result.damage = Some((Hazard::Drown, 2.0));
            }
        } else {
            self.air = self.air.saturating_add(4).min(300);
        }
        self.sync.dirty |= self.air != before_air;

        if !self.no_ai && self.health > 0.0 {
            self.steer(terrain, target, eye_height, wet, rng);
        }
        let on_ground = self.on_ground;
        if wet {
            self.fall = 0.0;
        }
        let b = self.bbox();
        let mut moved = physics::collide(terrain, &b, self.vel);
        let blocked = moved.collided[0] || moved.collided[2];
        if blocked && on_ground && !self.no_ai && self.health > 0.0 {
            let step = physics::step_up(terrain, &b, self.vel, 0.6);
            if step.delta[0].hypot(step.delta[2]) > moved.delta[0].hypot(moved.delta[2]) {
                moved = step;
            } else if (self.travel_ticks > 0
                || self.panic_ticks > 0
                || target.is_some_and(|t| t.tempted))
                && self.ticks.is_multiple_of(8)
            {
                self.vel[1] = 0.42;
                moved = physics::collide(terrain, &b, self.vel);
            }
        }
        self.on_ground = moved.landed(self.vel[1]);
        for axis in 0..3 {
            self.pos[axis] += moved.delta[axis];
            if moved.collided[axis] {
                self.vel[axis] = 0.0;
            }
        }
        if self.on_ground {
            let damage = (self.fall + (-moved.delta[1]).max(0.0) + 1.0e-6 - 3.0).floor() as f32;
            self.fall = 0.0;
            if self.kind != MobKind::Chicken && damage > 0.0 {
                result.damage = Some((Hazard::Fall, damage));
            }
            self.step_distance += moved.delta[0].hypot(moved.delta[2]) as f32;
            if self.step_distance >= 1.65 {
                self.step_distance -= 1.65;
                result.step = !wet && self.health > 0.0;
            }
        } else if moved.delta[1] < 0.0 {
            self.fall -= moved.delta[1];
        }
        if self.pos[1] < f64::from(MIN_Y - 64) {
            result.damage = Some((Hazard::Void, f32::MAX));
        }
        let friction = if wet {
            0.8
        } else if self.on_ground {
            f64::from(
                terrain
                    .block(block_at([self.pos[0], self.pos[1] - 0.01, self.pos[2]]))
                    .block()
                    .data()
                    .friction,
            ) * 0.91
        } else {
            0.91
        };
        self.vel[0] *= friction;
        self.vel[2] *= friction;
        if !self.no_gravity {
            self.vel[1] -= if wet { 0.02 } else { 0.08 };
        }
        self.vel[1] *= if wet { 0.8 } else { 0.98 };
        if self.kind == MobKind::Chicken && !self.on_ground && self.vel[1] < 0.0 {
            self.vel[1] *= 0.6;
        }
        result
    }

    fn steer(
        &mut self,
        terrain: &dyn Terrain,
        target: Option<Target>,
        eye: f64,
        wet: bool,
        rng: &mut Rng,
    ) {
        let ty = self.kind.definition();
        let mut speed = ty.speed;
        let mut direction = self.travel.map(f64::from);
        let panicking = self.panic_ticks > 0;
        self.panic_ticks = self.panic_ticks.saturating_sub(1);
        if wet && rng.below(5) != 0 {
            self.vel[1] = (self.vel[1] + 0.04).min(0.3);
        }
        if panicking {
            speed *= ty.panic_speed;
        } else if let Some(target) = target.filter(|target| target.tempted) {
            let dx = target.feet[0] - self.pos[0];
            let dz = target.feet[2] - self.pos[2];
            direction = if dx.hypot(dz) > 2.5 {
                [dx, dz]
            } else {
                [0.0; 2]
            };
            speed *= ty.tempt_speed;
        } else {
            self.travel_ticks = self.travel_ticks.saturating_sub(1);
            if self.travel_ticks == 0 && rng.below(120) == 0 {
                let angle = rng.between_f64(0.0, std::f64::consts::TAU);
                self.travel = [angle.cos() as f32, angle.sin() as f32];
                self.travel_ticks = 20 + rng.below(50) as u16;
                direction = self.travel.map(f64::from);
            } else if self.travel_ticks == 0 {
                direction = [0.0; 2];
            }
        }
        let length = direction[0].hypot(direction[1]);
        if length > 0.001 {
            let unit = direction.map(|v| v / length);
            let ahead = [
                self.pos[0] + unit[0] * 0.7,
                self.pos[1],
                self.pos[2] + unit[1] * 0.7,
            ];
            if terrain.is_loaded(ChunkPos::containing(ahead[0], ahead[2]))
                && (wet || !self.on_ground || has_footing(terrain, ahead))
            {
                let acceleration = speed * if self.on_ground { 0.45 } else { 0.08 };
                self.vel[0] += unit[0] * acceleration;
                self.vel[2] += unit[1] * acceleration;
                self.yaw = approach_angle(self.yaw, heading(unit[0], unit[1]), 30.0);
            } else {
                self.travel_ticks = 0;
            }
        }
        if let Some(target) = target.filter(|_| !panicking) {
            let [dx, dz] = [target.feet[0] - self.pos[0], target.feet[2] - self.pos[2]];
            self.head_yaw = approach_angle(self.head_yaw, heading(dx, dz), 10.0);
            let pitch = -(target.eyes - self.pos[1] - eye)
                .atan2(dx.hypot(dz))
                .to_degrees() as f32;
            self.pitch += (pitch - self.pitch).clamp(-10.0, 10.0);
        } else {
            self.head_yaw = approach_angle(self.head_yaw, self.yaw, 10.0);
            self.pitch *= 0.8;
        }
    }
}

fn block_at([x, y, z]: [f64; 3]) -> BlockPos {
    BlockPos::new(x.floor() as i32, y.floor() as i32, z.floor() as i32)
}

fn has_footing(terrain: &dyn Terrain, [x, y, z]: [f64; 3]) -> bool {
    [0.05, 1.05].into_iter().any(|dy| {
        !terrain
            .block(block_at([x, y - dy, z]))
            .data()
            .collision
            .boxes()
            .is_empty()
    })
}

fn heading(x: f64, z: f64) -> f32 {
    (-x).atan2(z).to_degrees() as f32
}

fn approach_angle(from: f32, to: f32, limit: f32) -> f32 {
    let delta = (to - from + 180.0).rem_euclid(360.0) - 180.0;
    (from + delta.clamp(-limit, limit) + 180.0).rem_euclid(360.0) - 180.0
}

#[cfg(test)]
mod tests {
    use patinamc_data::block;

    use super::*;
    use crate::entity::physics::tests::Grid;

    #[test]
    fn pig_hurt_cooldown_and_grounded_knockback_match_vanilla() {
        let mut pig = Mob::new(MobKind::Pig, 1, [0.5, 64.0, 0.5]);
        pig.on_ground = true;
        pig.vel = [0.2, 0.2, 0.2];

        let hit = pig.hurt(6.0, false).unwrap();
        assert!(hit.animate);
        assert_eq!(pig.health, 4.0);
        assert!(pig.hurt(6.0, false).is_none());
        let harder = pig.hurt(8.0, false).unwrap();
        assert!(!harder.animate);
        assert_eq!(pig.health, 2.0);

        pig.knockback([3.0, 4.0], f64::from(0.4_f32), &mut Rng::seeded(1));
        for (actual, expected) in pig.vel.into_iter().zip([0.34, 0.4, 0.42]) {
            assert!((actual - expected).abs() < 1.0e-7, "{actual} vs {expected}");
        }

        let terrain = Grid::floor(block::STONE, 63);
        let mut rng = Rng::seeded(1);
        pig.no_ai = true;
        for _ in 0..10 {
            pig.tick(&terrain, None, &mut rng);
        }
        assert!(pig.hurt(6.0, false).unwrap().killed);
        for _ in 0..19 {
            pig.tick(&terrain, None, &mut rng);
        }
        assert_eq!(pig.death_ticks, 19);
        pig.tick(&terrain, None, &mut rng);
        assert_eq!(pig.death_ticks, 20);
    }

    #[test]
    fn six_block_fall_hurts_the_pig_and_spares_the_chicken() {
        let floor = Grid::floor(block::STONE, 63);
        let mut rng = Rng::seeded(2);
        for (kind, expected) in [(MobKind::Pig, 3.0), (MobKind::Chicken, 0.0)] {
            let mut mob = Mob::new(kind, 1, [0.5, 70.0, 0.5]);
            mob.no_ai = true;
            let mut damage = 0.0;
            for _ in 0..100 {
                if let Some((Hazard::Fall, amount)) = mob.tick(&floor, None, &mut rng).damage {
                    damage += amount;
                }
                if mob.on_ground {
                    break;
                }
            }
            assert_eq!(mob.pos[1], 64.0);
            assert_eq!(damage, expected);
        }
    }
}
