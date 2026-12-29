//! Nautiluses, alive and undead, swim under a saddle. The living ones keep
//! two flags and two timers inline, and a tame one saves its owner.

use super::*;
use aquatic::{Breath, FISH, Resentment, SwimGoal, WaterColumn};
use navigation::Step;

pub const NAME: &str = "minecraft:nautilus";

/// Bucketed fish have no food component. Use the nutrition of the fish inside.
pub fn bucket_nutrition(item: glowberry_data::ItemId) -> i32 {
    match item.name() {
        "minecraft:cod_bucket" | "minecraft:salmon_bucket" => 2,
        _ => 1,
    }
}

/// `goal_target` is somebody it means to ram.
pub const GRUDGE: u8 = 1;
/// Under way at them.
pub const RAMMING: u8 = 1 << 1;

const BUOYANCY: f64 = 0.005;
const DASH_REST: u8 = 40;
const DASH_TICKS: u8 = 6;

pub fn has(mob: &Mob, flag: u8) -> bool {
    mob.state[0] & flag != 0
}

pub fn set(mob: &mut Mob, flag: u8, on: bool) {
    mob.state[0] = (mob.state[0] & !flag) | if on { flag } else { 0 };
}

/// Ticks until it can dash with a rider again. The undead share this byte.
pub fn dash_rest(mob: &Mob) -> u8 {
    mob.state[2]
}

pub fn dashing(mob: &Mob) -> bool {
    dash_rest(mob) >= DASH_REST - DASH_TICKS
}

/// Counts down the rest after a dash. True on the tick it's ready again.
pub fn recover(mob: &mut Mob) -> bool {
    if mob.state[2] == 0 {
        return false;
    }
    let before = dashing(mob);
    mob.state[2] -= 1;
    mob.sync.dirty |= before != dashing(mob);
    mob.state[2] == 0
}

/// A rider's keys, with the look they apply to.
pub struct Reins {
    pub yaw: f32,
    pub pitch: f32,
    pub forward: f64,
    pub sideways: f64,
}

impl Reins {
    fn look(&self) -> [f64; 3] {
        let (sin, cos) = f64::from(self.yaw).to_radians().sin_cos();
        let (rise, level) = f64::from(-self.pitch).to_radians().sin_cos();
        [-sin * level, rise, cos * level]
    }
}

/// In water it goes up and down as the rider looks, and forwards the way it
/// has turned so far. The shared ground movement covers dry land.
pub fn paddle(mob: &mut Mob, reins: &Reins) {
    let reins = &Reins {
        yaw: mob.yaw,
        ..*reins
    };
    let (sin, cos) = f64::from(reins.yaw).to_radians().sin_cos();
    let side = [cos * reins.sideways, 0., sin * reins.sideways];
    let look = reins.look();
    let pull = 0.0325 * mob.speed();
    for axis in 0..3 {
        mob.vel[axis] += pull * (look[axis] * reins.forward + side[axis]);
    }
    mob.vel[1] += BUOYANCY;
}

pub fn dash(mob: &mut Mob, reins: &Reins, power: f64, wet: bool) {
    let look = reins.look();
    let push = power * mob.speed() * if wet { 1.2 } else { 0.5 };
    for axis in 0..3 {
        mob.vel[axis] += look[axis] * push;
    }
    mob.state[2] = DASH_REST - 1;
    mob.sync.dirty = true;
}

/// The metadata both kinds share.
pub fn metadata(mob: &Mob, values: &mut Metadata<'_>) {
    let owner = companions::owner(mob);
    values.extend([
        (18, EntityData::Byte(u8::from(owner.is_some()) << 2)),
        (19, EntityData::Owner(owner)),
        (20, EntityData::Bool(dashing(mob))),
    ]);
}

pub const RIDING: Riding = Riding {
    height: |_| 1.1375,
    leash: Riding::ANIMAL.leash,
    saddle: Some(Saddle {
        distance_stat: glowberry_data::custom_stat::NAUTILUS_ONE_CM,
        sound: "minecraft:item.nautilus_saddle_equip",
        steering: Steering::Swim,
        exit: Exit::Around,
    }),
    ..Riding::DEFAULT
};

fn swim(mob: &mut Mob, step: Option<Step>, wet: bool, _: &mut Rng) -> bool {
    if !wet {
        return false;
    }
    mob.vel[1] += BUOYANCY;
    let Some(step) = step else {
        return false;
    };
    let [x, y, z]: [f64; 3] = std::array::from_fn(|i| step.point[i] - mob.pos[i]);
    let distance = x.hypot(z).hypot(y);
    if distance < 0.05 {
        return false;
    }
    if x.hypot(z) > 0.01 {
        mob.yaw = approach_angle(mob.yaw, heading(x, z), 10.);
        mob.head_yaw = mob.yaw;
    }
    let thrust = step.speed * aquatic::species(mob).stroke;
    for (vel, toward) in mob.vel.iter_mut().zip([x, y, z]) {
        *vel += thrust * toward / distance;
    }
    false
}

fn sound(mob: &Mob, action: MobSound) -> &'static str {
    let dry = mob.on_ground;
    match (action, mob.age < 0, dry) {
        (MobSound::Step, ..) => "",
        (MobSound::Ambient, false, false) => "minecraft:entity.nautilus.ambient",
        (MobSound::Ambient, false, true) => "minecraft:entity.nautilus.ambient_land",
        (MobSound::Ambient, true, false) => "minecraft:entity.baby_nautilus.ambient",
        (MobSound::Ambient, true, true) => "minecraft:entity.baby_nautilus.ambient_land",
        (MobSound::Hurt, false, false) => "minecraft:entity.nautilus.hurt",
        (MobSound::Hurt, false, true) => "minecraft:entity.nautilus.hurt_land",
        (MobSound::Hurt, true, false) => "minecraft:entity.baby_nautilus.hurt",
        (MobSound::Hurt, true, true) => "minecraft:entity.baby_nautilus.hurt_land",
        (MobSound::Death, false, false) => "minecraft:entity.nautilus.death",
        (MobSound::Death, false, true) => "minecraft:entity.nautilus.death_land",
        (MobSound::Death, true, false) => "minecraft:entity.baby_nautilus.death",
        (MobSound::Death, true, true) => "minecraft:entity.baby_nautilus.death_land",
    }
}

pub fn eating_sound(mob: &Mob) -> &'static str {
    match (mob.age < 0, mob.ty.breeding.is_some()) {
        (true, _) => "minecraft:entity.baby_nautilus.eat",
        (false, true) => "minecraft:entity.nautilus.eat",
        (false, false) => "minecraft:entity.zombie_nautilus.eat",
    }
}

const SHELL: aquatic::Swimmer = aquatic::Swimmer {
    stroke: 0.0106,
    breath: Breath::WaterWithAi,
    goal: SwimGoal::Roam,
    school: None,
    growth: aquatic::Growth::Ageable,
    range: 128.,
    cluster: 4,
    tracking_range: 160.,
    stroll: 1,
    spawn: Some(|column: &WaterColumn<'_>| {
        aquatic::open_water(column) && (-25..=-10).contains(&column.relative_y)
    }),
    resents: Some(Resentment {
        pod: 0.,
        remember: |mob, attacker, _| {
            mob.goal_target = attacker;
            set(mob, GRUDGE, true);
        },
    }),
    steer: Some(swim),
    drift: Some(|_, mob, _| mob.vel = mob.vel.map(|v| v * 0.9)),
    ..FISH
};

// The undead share the stroke and drag, but can breathe on land too.
pub(super) static UNDEAD: aquatic::Swimmer = aquatic::Swimmer {
    breath: Breath::Air,
    growth: aquatic::Growth::Fixed,
    spawn: None,
    resents: None,
    stroke: 0.011,
    ..SHELL
};

pub(super) static NAUTILUS: MobType = MobType {
    attributes: &[(Attribute::AttackDamage, 3.), TEMPT_RANGE],
    speed: 1.,
    panic_speed: 0.,
    natural_spawn: Some(NaturalSpawn::Water(&SHELL)),
    navigation: &aquatic::OPEN_SEA,
    riding: &RIDING,
    food: Some(tags::item::NAUTILUS_FOOD),
    breeding: Some(Breeding {
        baby_width: 0.4375,
        baby_height: 0.475_f32 as f64,
        baby_eye_height: 0.13755_f32 as f64,
        follow_speed: 1.1,
        offspring: |child, first, _, _, _| {
            if let Some(uuid) = companions::owner(first) {
                companions::tame(child, uuid);
            }
        },
        eating_sound: Some(eating_sound),
    }),
    hooks: MobHooks {
        comfort: Some(Comfort::Anywhere),
        young_chance: 0.05,
        // Its first hunt, which it never sets out on here.
        first_waits: Some(|_, rng| {
            rng.below(1201);
        }),
        airborne_waypoint: Some(|mob, node| aquatic::nears(mob, node, 1.5)),
        cluster_limit: 4,
        knockback_resistance: 0.3_f32 as f64,
        goal: Some(crate::game::Game::nautilus_goal),
        sound: Some(sound),
        metadata: Some(metadata),
        read_field: Some(|_, key, _| key == "Sitting"),
        write_fields: Some(|_, nbt| {
            nbt.insert("Sitting", false);
        }),
        ..BASE.hooks
    },
    ..BASE
};

const BASE: MobType = aquatic::definition(
    &SHELL,
    "entity.minecraft.nautilus",
    &MobSounds {
        noises: |mob| {
            if mob.age < 0 {
                &Noises {
                    swim: "minecraft:entity.baby_nautilus.swim",
                    ..Noises::NEUTRAL
                }
            } else {
                &Noises {
                    swim: "minecraft:entity.nautilus.swim",
                    ..Noises::NEUTRAL
                }
            }
        },
        ..sounds!("nautilus", SILENT)
    },
    [0.875, 0.95, 0.2751],
    15.,
);
