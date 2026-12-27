//! Dolphins breathe at the surface and dry out on land. The moisture left
//! takes two state bytes, next to the flags for what they're busy with.

use super::*;
use aquatic::{Breath, FISH, Resentment, SwimGoal, WaterColumn};
use navigation::Step;

/// Full of fish, and leading the way to a wreck or ruin.
pub const FED: u8 = 1;
/// `goal_target` is somebody it's angry with rather than company.
pub const GRUDGE: u8 = 1 << 1;
/// Chasing something that floats.
pub const PLAYING: u8 = 1 << 2;
/// Sets off on a stroll straight away.
pub const RESTLESS: u8 = 1 << 3;
/// It took up the grudge for one of its pod, which no distance settles.
pub const LOYAL: u8 = 1 << 4;
/// Keeping a swimmer company.
pub const COMPANY: u8 = 1 << 5;
/// The driver occupies goal_target until the boat stops.
pub const BOAT: u8 = 1 << 6;
/// Within reach, it races ahead of the bow.
pub const AHEAD: u8 = 1 << 7;
pub const STROLL: u32 = 10;

const AIR: i16 = 4800;
/// Heads up for air below this.
const BREATHLESS: i16 = 140;
const MOIST: i16 = 2400;
const TURN: f32 = 10.;
const PITCH: f32 = 5.;
const THRUST: f64 = 0.0204;
/// A dolphin joining a swimmer gains 0.096 blocks per tick at base speed 1.2.
const COMPANY_THRUST: f64 = 0.08;
/// Extra lift on the way up for air.
const LIFT: f64 = 0.016;
/// Lifts it before each move and is taken back after the drag.
const BUOYANCY: f64 = 0.005;

pub fn has(mob: &Mob, flag: u8) -> bool {
    mob.state[0] & flag != 0
}

pub fn set(mob: &mut Mob, flag: u8, on: bool) {
    let before = mob.state[0];
    mob.state[0] = (before & !flag) | if on { flag } else { 0 };
    mob.sync.dirty |= (before ^ mob.state[0]) & FED != 0;
}

pub fn breathless(mob: &Mob) -> bool {
    mob.air < BREATHLESS
}

/// Goes below zero once it has dried out, as in vanilla's save.
pub fn moisture(mob: &Mob) -> i16 {
    i16::from_le_bytes([mob.state[3], mob.state[4]])
}

fn set_moisture(mob: &mut Mob, ticks: i16) {
    mob.sync.dirty |= moisture(mob) != ticks;
    mob.state[3..].copy_from_slice(&ticks.to_le_bytes());
}

/// True on a tick it's too dry to bear.
pub fn dry(mob: &mut Mob, damp: bool) -> bool {
    let left = if damp {
        MOIST
    } else {
        moisture(mob).saturating_sub(1)
    };
    set_moisture(mob, left);
    left <= 0
}

/// Counts down to the next bite. A bite lands at most once a second.
pub fn bites(mob: &mut Mob, in_reach: bool) -> bool {
    mob.state[2] = mob.state[2].saturating_sub(1);
    let bites = in_reach && mob.state[2] == 0;
    if bites {
        mob.state[2] = 20;
    }
    bites
}

fn swim(mob: &mut Mob, step: Option<Step>, wet: bool, rng: &mut Rng) -> bool {
    if !wet {
        if mob.on_ground {
            mob.vel[0] += rng.between_f64(-0.2, 0.2);
            mob.vel[1] += 0.5;
            mob.vel[2] += rng.between_f64(-0.2, 0.2);
            mob.yaw = rng.next_f32() * 360.;
            mob.head_yaw = mob.yaw;
            mob.on_ground = false;
        }
        return false;
    }
    mob.vel[1] += BUOYANCY;
    let Some(step) = step else {
        return false;
    };
    let [x, y, z]: [f64; 3] = std::array::from_fn(|i| step.point[i] - mob.pos[i]);
    // A dolphin diving towards a waypoint can carry its belly past it.
    let y = if mob.pitch > 0. && !mob.on_ground {
        y - mob.dimensions()[1] * 0.5
    } else {
        y
    };
    let flat = x.hypot(z);
    if flat.hypot(y) < 0.05 {
        return false;
    }
    if flat > 0.01 {
        mob.yaw = approach_angle(mob.yaw, heading(x, z), TURN);
        mob.head_yaw = mob.yaw;
    }
    let pitch = -y.atan2(flat).to_degrees() as f32;
    mob.pitch = approach_angle(mob.pitch, pitch.clamp(-85., 85.), PITCH);
    let thrust = step.speed
        * if has(mob, BOAT) {
            // Cruise at 0.42 blocks per tick and ease off near the bow.
            0.035 * (flat / 4.).min(1.)
        } else if has(mob, COMPANY) && !breathless(mob) && !has(mob, FED) {
            COMPANY_THRUST
        } else {
            THRUST
        };
    let (sin, cos) = f64::from(mob.yaw).to_radians().sin_cos();
    let (rise, level) = f64::from(-mob.pitch).to_radians().sin_cos();
    mob.vel[0] -= sin * level * thrust;
    mob.vel[1] += rise * thrust + if breathless(mob) { LIFT } else { 0. };
    mob.vel[2] += cos * level * thrust;
    false
}

fn sound(mob: &Mob, action: MobSound) -> &'static str {
    match action {
        MobSound::Ambient if moisture(mob) == MOIST && !mob.on_ground => {
            "minecraft:entity.dolphin.ambient_water"
        }
        _ => mob.ty.sounds.get(action),
    }
}

fn read(mob: &mut Mob, key: &str, tag: &Tag) -> bool {
    match (key, tag) {
        ("GotFish", _) => set(mob, FED, tag.as_bool() == Some(true)),
        ("Moistness", Tag::Int(ticks)) => {
            set_moisture(mob, (*ticks).clamp(i16::MIN.into(), MOIST.into()) as i16);
        }
        _ => return false,
    }
    true
}

static POD: aquatic::Swimmer = aquatic::Swimmer {
    air: AIR,
    breath: Breath::Air,
    goal: SwimGoal::Roam,
    school: None,
    growth: aquatic::Growth::Ageable,
    range: 128.,
    cluster: 4,
    tracking_range: 80.,
    stroll: STROLL,
    spawn: Some(|column: &WaterColumn<'_>| {
        aquatic::open_water(column) && (-13..=0).contains(&column.relative_y)
    }),
    resents: Some(Resentment {
        pod: 16.,
        remember: |mob, attacker, struck| {
            set(mob, BOAT | AHEAD, false);
            mob.goal_target = attacker;
            set(mob, GRUDGE, true);
            set(mob, LOYAL, !struck);
        },
    }),
    steer: Some(swim),
    drift: Some(|_, mob, _| {
        mob.vel = mob.vel.map(|v| v * 0.9);
        mob.vel[1] -= BUOYANCY;
    }),
    ..FISH
};

pub(super) static DOLPHIN: MobType = MobType {
    attributes: &[(Attribute::AttackDamage, 3.)],
    speed: 1.2_f32 as f64,
    panic_speed: 0.,
    initial_state: [0, 0, 0, MOIST.to_le_bytes()[0], MOIST.to_le_bytes()[1]],
    natural_spawn: Some(NaturalSpawn::Water(&POD)),
    navigation: &aquatic::OPEN_SEA,
    riding: &Riding::ANIMAL,
    hooks: MobHooks {
        young_chance: 0.1,
        airborne_waypoint: Some(|mob, node| aquatic::nears(mob, node, 2.)),
        cluster_limit: 4,
        // Only as toys, which its own goal sees to.
        pickup_on_spawn: true,
        equipment_pickup: EquipmentPickup::None,
        baby_dimensions: Some([0.585, 0.39, 0.09375]),
        item_use: Some(ItemUse::Game(crate::game::Game::feed_dolphin)),
        goal: Some(crate::game::Game::dolphin_goal),
        forced_stroll: Some(|mob| {
            let restless = has(mob, RESTLESS);
            set(mob, RESTLESS, false);
            restless
        }),
        sound: Some(sound),
        metadata: Some(|mob, values| {
            values.extend([
                (18, EntityData::Bool(has(mob, FED))),
                (19, EntityData::VarInt(moisture(mob).into())),
            ]);
        }),
        read_field: Some(read),
        write_fields: Some(|mob, nbt| {
            nbt.insert("GotFish", has(mob, FED));
            nbt.insert("Moistness", i32::from(moisture(mob)));
        }),
        ..BASE.hooks
    },
    ..BASE
};

const BASE: MobType = aquatic::definition(
    &POD,
    "entity.minecraft.dolphin",
    &MobSounds {
        noises: |_| &Noises {
            swim: "minecraft:entity.dolphin.swim",
            splash: "minecraft:entity.dolphin.splash",
            ..Noises::NEUTRAL
        },
        ..sounds!("dolphin", BLOCK)
    },
    [0.9, 0.6, 0.3],
    10.,
);
