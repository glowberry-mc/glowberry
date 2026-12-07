//! Shared living simulation and the registry of mob definitions.

mod vanilla;

use std::sync::Arc;

use patinamc_data::{Aabb, EntityTypeId, ItemId, StaticRegistry, SyncedRegistry, tag};
use patinamc_features::random::FeatureRandom;
use patinamc_nbt::{Compound, Tag};
use patinamc_protocol::{
    item::ItemStack,
    packets::{block::BlockPos, play::EntityData},
};
use smallvec::SmallVec;
use uuid::Uuid;

use super::{
    FIRST_MOB,
    physics::{self, Terrain},
    saved,
};
use crate::{
    loot::MobLoot,
    rng::Rng,
    world::chunk::{ChunkPos, MIN_Y},
};

pub const BABY_AGE: i32 = -24_000;
pub const BREEDING_COOLDOWN: i32 = 6000;

/// The static definitions are shared by the game and chunk IO threads.
/// Pools are numbered in registration order, independently of wire ids.
pub struct MobRegistry {
    by_id: Vec<Option<u8>>,
    types: Vec<RegisteredMob>,
}

#[derive(Clone, Copy)]
pub struct RegisteredMob {
    id: EntityTypeId,
    pub(super) pool: u8,
    definition: &'static MobType,
}

impl RegisteredMob {
    pub fn dimensions(self) -> (f32, f32) {
        (self.definition.width as f32, self.definition.height as f32)
    }
}

impl MobRegistry {
    pub fn vanilla() -> Self {
        let mut registry = Self {
            by_id: vec![
                None;
                StaticRegistry::get("minecraft:entity_type")
                    .unwrap()
                    .entries
                    .len()
            ],
            types: Vec::new(),
        };
        vanilla::register(&mut registry);
        registry
    }

    pub fn register(&mut self, name: &str, definition: &'static MobType) {
        let id = EntityTypeId::from_name(name).expect("registered mob needs a baked entity type");
        assert!(!matches!(id.name(), saved::ITEM | saved::ORB));
        let index = &mut self.by_id[usize::from(id.0)];
        assert!(index.is_none(), "mob type {name} already registered");
        let dense = self.types.len();
        let pool = u8::try_from(dense + FIRST_MOB).expect("entity slot has eight pool bits");
        *index = Some(dense as u8);
        self.types.push(RegisteredMob {
            id,
            pool,
            definition,
        });
    }

    pub fn get(&self, id: EntityTypeId) -> Option<RegisteredMob> {
        let index = (*self.by_id.get(usize::from(id.0))?)?;
        Some(self.types[usize::from(index)])
    }

    pub fn len(&self) -> usize {
        self.types.len()
    }

    pub fn names(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.types.iter().map(|ty| ty.id.name())
    }
}

pub struct MobType {
    pub translation: &'static str,
    pub max_health: f32,
    pub width: f64,
    pub height: f64,
    pub eye_height: f64,
    pub speed: f64,
    pub panic_speed: f64,
    pub tempt_speed: f64,
    pub breeding: Option<Breeding>,
    pub food: Option<&'static str>,
    pub tempt_item: Option<&'static str>,
    pub tracking_range: f64,
    pub fall_damage: bool,
    pub descent_scale: Option<f64>,
    pub appearance: Option<Variant>,
    pub voice: Option<Variant>,
    pub initial_state: [u8; 5],
    pub loot: Option<&'static MobLoot>,
    pub sounds: &'static MobSounds,
    pub hooks: MobHooks,
}

pub struct Breeding {
    pub baby_width: f64,
    pub baby_height: f64,
    pub baby_eye_height: f64,
    pub follow_speed: f64,
    pub offspring: fn(&mut Mob, &Mob, &Mob, &mut Rng),
    pub eating_sound: Option<fn(&Mob) -> &'static str>,
}

pub struct Variant {
    pub registry: &'static str,
    pub default: &'static str,
}

impl Variant {
    fn id_of(&self, name: &str) -> Option<u8> {
        SyncedRegistry::get(self.registry)?
            .id_of(name)
            .and_then(|id| u8::try_from(id).ok())
    }
}

#[derive(Clone, Copy)]
pub enum MobSound {
    Ambient,
    Hurt,
    Death,
    Step,
}

pub struct MobSounds {
    pub ambient: &'static str,
    pub hurt: &'static str,
    pub death: &'static str,
    pub step: &'static str,
}

impl MobSounds {
    pub fn get(&self, action: MobSound) -> &'static str {
        match action {
            MobSound::Ambient => self.ambient,
            MobSound::Hurt => self.hurt,
            MobSound::Death => self.death,
            MobSound::Step => self.step,
        }
    }
}

pub type Metadata<'a> = SmallVec<[(u8, EntityData<'a>); 16]>;
type MetadataHook = fn(&Mob, &mut Metadata<'_>);
type InteractHook = fn(&mut Mob, ItemId, &mut Rng) -> Option<MobInteraction>;
type PendingDrop = fn(&Mob) -> MobDrop;
type TickHook = fn(&mut Mob, &mut Rng) -> Option<PendingDrop>;

pub struct MobHooks {
    pub initial_metadata: Option<MetadataHook>,
    pub metadata: Option<MetadataHook>,
    /// Returns true for a field the type owns. Other fields are retained as NBT.
    pub read_field: Option<fn(&mut Mob, &str, &Tag) -> bool>,
    pub write_fields: Option<fn(&Mob, &mut Compound)>,
    pub summoned: Option<fn(&mut Mob, &Compound, &mut Rng)>,
    pub generated: Option<fn(&mut Mob, u16, &mut FeatureRandom)>,
    /// Runs after age advances. Any drop is applied after movement and damage.
    pub tick: Option<TickHook>,
    pub interact: Option<InteractHook>,
    pub sound: Option<fn(&Mob, MobSound) -> &'static str>,
}

impl MobHooks {
    pub const DEFAULT: Self = Self {
        initial_metadata: None,
        metadata: None,
        read_field: None,
        write_fields: None,
        summoned: None,
        generated: None,
        tick: None,
        interact: None,
        sound: None,
    };
}

impl MobType {
    fn variant(&self, sound: bool) -> Option<&Variant> {
        if sound {
            self.voice.as_ref()
        } else {
            self.appearance.as_ref()
        }
    }

    pub fn variant_id(&self, name: &str, sound: bool) -> Option<u8> {
        self.variant(sound)?.id_of(name)
    }

    pub fn variant_name(&self, id: u8, sound: bool) -> Option<&'static str> {
        SyncedRegistry::get(self.variant(sound)?.registry)?
            .entries
            .get(usize::from(id))
            .copied()
    }

    pub fn tempts(&self, item: ItemId) -> bool {
        self.tempt_item.is_some_and(|name| item.name() == name) || self.is_food(item)
    }

    pub fn is_food(&self, item: ItemId) -> bool {
        self.food
            .and_then(|food| tag("minecraft:item", food))
            .is_some_and(|ids| ids.binary_search(&u32::from(item.0)).is_ok())
    }
}

pub struct MobDrop {
    pub stack: ItemStack,
    pub sound: &'static str,
}

pub struct MobInteraction {
    pub drop: MobDrop,
    pub rolls: u8,
    pub tool_damage: u16,
}

#[derive(Clone)]
pub struct Mob {
    pub uuid: Uuid,
    pub pos: [f64; 3],
    pub vel: [f64; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub head_yaw: f32,
    pub id: i32,
    pub health: f32,
    pub fall: f64,
    last_damage: f32,
    cooldown: u8,
    pub hurt_ticks: u8,
    pub death_ticks: u8,
    pub air: i16,
    pub ty: &'static MobType,
    pub type_id: EntityTypeId,
    pub on_ground: bool,
    pub no_ai: bool,
    pub no_gravity: bool,
    pub invulnerable: bool,
    pub silent: bool,
    pub fire: i16,
    pub age: i32,
    pub age_locked: bool,
    pub in_love: i32,
    /// Runtime network id. Zero means there is no mate or adult to follow.
    pub animal_target: i32,
    pub courtship_ticks: u8,
    growth_particles: u8,
    /// Inline bytes owned by the registered type.
    pub state: [u8; 5],
    pub variant: u8,
    pub voice: u8,
    /// NaN means the spawn bonus was absent from the saved attributes.
    pub follow_bonus: f64,
    pub extra: Option<Arc<Compound>>,
    pub sync: MobSync,
    pub ticks: u32,
    pub player_damage_ticks: u8,
    travel: [f32; 2],
    travel_ticks: u8,
    panic_ticks: u8,
    sound_ticks: u8,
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
    pub eyes: Option<f64>,
    pub pursuit: Option<Pursuit>,
}

#[derive(Clone, Copy)]
pub struct Pursuit {
    pub speed: f64,
    pub stop_distance: f64,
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
    pub drop: Option<PendingDrop>,
    pub ambient: bool,
    pub step: bool,
    pub growth_particle: bool,
}

pub struct Hurt {
    /// A stronger blow inside the cooldown only applies the difference.
    pub animate: bool,
    pub killed: bool,
}

impl Mob {
    pub fn new(ty: RegisteredMob, uuid: u128, pos: [f64; 3]) -> Self {
        Self {
            uuid: Uuid::from_u128(uuid),
            pos,
            ty: ty.definition,
            type_id: ty.id,
            health: ty.definition.max_health,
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
            in_love: 0,
            animal_target: 0,
            courtship_ticks: 0,
            growth_particles: 0,
            state: ty.definition.initial_state,
            variant: ty
                .definition
                .appearance
                .as_ref()
                .and_then(|variant| variant.id_of(variant.default))
                .unwrap_or(0),
            voice: ty
                .definition
                .voice
                .as_ref()
                .and_then(|variant| variant.id_of(variant.default))
                .unwrap_or(0),
            follow_bonus: f64::NAN,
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

    pub fn set_generated(&mut self, biome: u16, group_index: u8, random: &mut FeatureRandom) {
        if let Some(appearance) = &self.ty.appearance
            && let Some(rule) = patinamc_data::spawns::variants(appearance.registry)
                .iter()
                .filter(|rule| rule.matches(biome))
                .max_by_key(|rule| rule.priority)
        {
            self.variant = rule.id;
        }
        if let Some(voice) = &self.ty.voice
            && let Some(registry) = SyncedRegistry::get(voice.registry)
            && !registry.entries.is_empty()
        {
            self.voice = random.below(registry.entries.len() as i32) as u8;
        }
        if group_index > 0 && random.next_f32() <= 0.05 {
            self.set_age(BABY_AGE);
        }
        self.follow_bonus = random.next_gaussian() * 0.05;
        if let Some(initialise) = self.ty.hooks.generated {
            initialise(self, biome, random);
        }
        self.sync.angles =
            [self.yaw, self.pitch, self.head_yaw].map(patinamc_protocol::packets::play::pack_angle);
    }

    pub fn bbox(&self) -> Aabb {
        let [width, height, _] = self.dimensions();
        let half = width * 0.5;
        let [x, y, z] = self.pos;
        Aabb {
            min: [x - half, y, z - half],
            max: [x + half, y + height, z + half],
        }
    }

    pub fn dimensions(&self) -> [f64; 3] {
        let ty = self.ty;
        if self.age >= 0 {
            [ty.width, ty.height, ty.eye_height]
        } else if let Some(breeding) = &ty.breeding {
            [
                breeding.baby_width,
                breeding.baby_height,
                breeding.baby_eye_height,
            ]
        } else {
            [ty.width * 0.5, ty.height * 0.5, ty.eye_height * 0.5]
        }
    }

    pub fn set_age(&mut self, age: i32) {
        self.sync.dirty |= (self.age < 0) != (age < 0);
        self.age = age;
    }

    pub fn can_grow(&self) -> bool {
        self.age < 0 && !self.age_locked
    }

    pub fn feed_baby(&mut self) {
        // Vanilla rounds the remaining time to whole seconds before taking 10%.
        let seconds = (self.age.unsigned_abs() / 20) as f32;
        let gained = (seconds * 0.1) as i32 * 20;
        let forced = saved::add_forced_age(self, gained);
        let age = self.age + gained;
        self.set_age(if age == 0 { forced } else { age });
        if self.growth_particles == 0 {
            self.growth_particles = 40;
        }
    }

    pub fn panicking(&self) -> bool {
        self.panic_ticks > 0
    }

    pub fn visible_from(&self, [x, _, z]: [f64; 3], range: f64) -> bool {
        self.death_ticks < 20
            && (self.pos[0] - x).abs() <= range.min(self.ty.tracking_range)
            && (self.pos[2] - z).abs() <= range.min(self.ty.tracking_range)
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
        self.in_love = 0;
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
        target: Option<&Target>,
        rng: &mut Rng,
    ) -> MobTick {
        self.ticks = self.ticks.wrapping_add(1);
        self.hurt_ticks = self.hurt_ticks.saturating_sub(1);
        self.cooldown = self.cooldown.saturating_sub(1);
        self.player_damage_ticks = self.player_damage_ticks.saturating_sub(1);
        let mut result = MobTick::default();
        if self.health > 0.0 {
            // Start the ambient clock at a random offset so a batch of mobs
            // arriving on the same tick does not all vocalise together.
            if self.ticks == 1 {
                self.sound_ticks = 40 + rng.below(160) as u8;
            }
            self.sound_ticks = self.sound_ticks.saturating_sub(1);
            if self.sound_ticks == 0 {
                self.sound_ticks = 80 + rng.below(160) as u8;
                result.ambient = true;
            }
        } else {
            self.death_ticks = self.death_ticks.saturating_add(1);
        }

        let [x, y, z] = self.pos;
        let eye_height = self.dimensions()[2];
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
                || target.is_some_and(|t| t.pursuit.is_some()))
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
            if self.ty.fall_damage && damage > 0.0 {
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
        if let Some(scale) = self.ty.descent_scale
            && !self.on_ground
            && self.vel[1] < 0.0
        {
            self.vel[1] *= scale;
        }
        if result.damage.is_none() {
            self.advance_life(rng, &mut result);
        }
        result
    }

    /// Age and type-specific effects advance after movement and its damage.
    pub fn advance_life(&mut self, rng: &mut Rng, result: &mut MobTick) {
        if self.health > 0.0 {
            if self.can_grow() || self.age > 0 {
                self.set_age(self.age - self.age.signum());
            }
            if self.age != 0 {
                self.in_love = 0;
            } else if self.in_love > 0 {
                self.in_love -= 1;
            }
            if self.growth_particles != 0 {
                result.growth_particle = self.growth_particles.is_multiple_of(4);
                self.growth_particles -= 1;
            }
            if let Some(tick) = self.ty.hooks.tick {
                result.drop = tick(self, rng);
            }
        }
    }

    fn steer(
        &mut self,
        terrain: &dyn Terrain,
        target: Option<&Target>,
        eye: f64,
        wet: bool,
        rng: &mut Rng,
    ) {
        let ty = self.ty;
        let mut speed = ty.speed;
        let mut direction = self.travel.map(f64::from);
        let panicking = self.panicking();
        self.panic_ticks = self.panic_ticks.saturating_sub(1);
        if wet && rng.below(5) != 0 {
            self.vel[1] = (self.vel[1] + 0.04).min(0.3);
        }
        if panicking {
            speed *= ty.panic_speed;
        } else if let Some((target, pursuit)) =
            target.and_then(|target| target.pursuit.map(|pursuit| (target, pursuit)))
        {
            let dx = target.feet[0] - self.pos[0];
            let dz = target.feet[2] - self.pos[2];
            direction = if dx.hypot(dz) > pursuit.stop_distance {
                [dx, dz]
            } else {
                [0.0; 2]
            };
            speed *= pursuit.speed;
        } else {
            self.travel_ticks = self.travel_ticks.saturating_sub(1);
            if self.travel_ticks == 0 && rng.below(120) == 0 {
                let angle = rng.between_f64(0.0, std::f64::consts::TAU);
                self.travel = [angle.cos() as f32, angle.sin() as f32];
                self.travel_ticks = 20 + rng.below(50) as u8;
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
        if let Some((target, eyes)) = target
            .filter(|_| !panicking)
            .and_then(|target| target.eyes.map(|y| (target, y)))
        {
            let [dx, dz] = [target.feet[0] - self.pos[0], target.feet[2] - self.pos[2]];
            self.head_yaw = approach_angle(self.head_yaw, heading(dx, dz), 10.0);
            let pitch = -(eyes - self.pos[1] - eye).atan2(dx.hypot(dz)).to_degrees() as f32;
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
pub fn test_type(name: &str) -> RegisteredMob {
    MobRegistry::vanilla()
        .get(EntityTypeId::from_name(name).unwrap())
        .unwrap()
}

#[cfg(test)]
mod tests {
    use patinamc_data::block;

    use super::*;
    use crate::entity::physics::tests::Grid;

    #[test]
    fn feeding_rounds_before_accelerating_growth_and_natural_growth_clears_baby_metadata() {
        let mut calf = Mob::new(test_type("cow"), 0, [0.0; 3]);
        calf.age = -23_999;
        calf.no_ai = true;
        calf.feed_baby();
        assert_eq!(calf.age, -21_619);
        let nbt = saved::StoredEntity::Mob(calf.clone()).into_nbt().unwrap();
        assert_eq!(nbt.int("ForcedAge"), Some(2380));

        calf.age = -1;
        let mut update = MobTick::default();
        calf.advance_life(&mut Rng::seeded(1), &mut update);
        assert_eq!(calf.age, 0);
        assert!(calf.sync.dirty && update.growth_particle);
    }

    #[test]
    fn chick_uses_vanilla_baby_dimensions() {
        let mut chick = Mob::new(test_type("chicken"), 0, [0.0; 3]);
        chick.age = BABY_AGE;
        assert_eq!(
            chick.dimensions(),
            [0.3_f32 as f64, 0.4_f32 as f64, 0.28125],
        );
    }

    #[test]
    fn pig_hurt_cooldown_and_grounded_knockback_match_vanilla() {
        let mut pig = Mob::new(test_type("pig"), 1, [0.5, 64.0, 0.5]);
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
        for (kind, expected) in [(test_type("pig"), 3.0), (test_type("chicken"), 0.0)] {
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
