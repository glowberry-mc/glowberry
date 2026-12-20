use super::*;
use hostile::{Despawn, Hostile, PlayerTargeting};

pub(super) fn register(registry: &mut MobRegistry) {
    registry.register("minecraft:guardian", &GUARDIAN);
    registry.register("minecraft:elder_guardian", &ELDER);
}

static GUARDIAN: MobType = guardian(false, &sounds!("guardian"));
static ELDER: MobType = guardian(true, &sounds!("elder_guardian"));

const fn guardian(elder: bool, sounds: &'static MobSounds) -> MobType {
    let size = if elder { 1.9975_f32 } else { 0.85_f32 };
    let swim = if elder { &ELDER_SWIM } else { &SWIM };
    MobType {
        attributes: if elder {
            &[(Attribute::AttackDamage, 8.)]
        } else {
            &[(Attribute::AttackDamage, 6.)]
        },
        riding: &Riding::DEFAULT,
        translation: if elder {
            "entity.minecraft.elder_guardian"
        } else {
            "entity.minecraft.guardian"
        },
        max_health: if elder { 80. } else { 30. },
        width: size as f64,
        height: size as f64,
        eye_height: (size * 0.5) as f64,
        speed: if elder { 0.3_f32 as f64 } else { 0.5 },
        navigation: &aquatic::WATER,
        follow_range: 16.,
        panic_speed: 0.,
        tempt_speed: 0.,
        breeding: None,
        hostile: Some(Hostile {
            targeting: PlayerTargeting {
                search_interval: 5,
                unseen_updates: 30,
                disguise: None,
                min_range: 3.,
            },
            despawn: Despawn::MONSTER,
            melee: None,
            ranged: None,
            burns_in_daylight: false,
            water_breathing: true,
            baby: None,
            armour: 0.,
            experience: 10,
        }),
        natural_spawn: if elder {
            None
        } else {
            Some(NaturalSpawn::Guardian)
        },
        food: None,
        tempt_item: None,
        tracking_range: swim.tracking_range,
        fall_damage: true,
        descent_scale: None,
        appearance: None,
        voice: None,
        initial_state: [0; 5],
        sounds,
        hooks: MobHooks {
            attack: Some(AttackGoal::Beam { elder }),
            persistent: if elder { Some(|_| true) } else { None },
            swimmer: Some(swim),
            retaliation: Some(retaliation),
            on_hurt: Some(trigger_stroll),
            forced_stroll: Some(ForcedStroll {
                pending: has_forced_stroll,
                clear: clear_forced_stroll,
            }),
            metadata: Some(|mob, values| {
                values.push((16, EntityData::Bool(moving(mob))));
                values.push((17, EntityData::VarInt(beam_id(mob))));
            }),
            ..MobHooks::DEFAULT
        },
    }
}

const SWIM: Swimmer = Swimmer {
    range: 128.,
    tracking_range: 128.,
    stroll: 40,
    school: None,
    cluster: 4,
    goal: aquatic::SwimGoal::Roam,
    spawn: None,
    flop: Some("minecraft:entity.guardian.flop"),
    steer: Some(steer),
    drift: Some(drift),
    ..aquatic::FISH
};
const ELDER_SWIM: Swimmer = Swimmer {
    tracking_range: 160.,
    stroll: 200,
    flop: Some("minecraft:entity.elder_guardian.flop"),
    ..SWIM
};

// The first ten ticks of an attack have no visible beam.
pub const WARMUP: u8 = 10;

// Inline state layout (`mob.state[0..5]`):
// - `state[0]`: bits 0..7 hold beam charge (0..=90); bit 7 queues a forced stroll.
// - `state[1..5]`: `u32` where bit 31 is the moving flag and bits 0..31 hold the beam target id.
const CHARGE_MASK: u8 = 0x7F;
const FORCE_STROLL: u8 = 0x80;
const MOVING_BIT: u32 = 1 << 31;

fn packed(mob: &Mob) -> u32 {
    u32::from_ne_bytes(mob.state[1..5].try_into().unwrap())
}

fn set_packed(mob: &mut Mob, value: u32) {
    mob.state[1..5].copy_from_slice(&value.to_ne_bytes());
}

pub fn charge(mob: &Mob) -> u8 {
    mob.state[0] & CHARGE_MASK
}

pub fn set_charge(mob: &mut Mob, ticks: u8) {
    mob.state[0] = (mob.state[0] & FORCE_STROLL) | (ticks & CHARGE_MASK);
}

pub fn moving(mob: &Mob) -> bool {
    packed(mob) & MOVING_BIT != 0
}

pub fn set_moving(mob: &mut Mob, value: bool) {
    let raw = packed(mob);
    let next = if value {
        raw | MOVING_BIT
    } else {
        raw & !MOVING_BIT
    };
    if next != raw {
        set_packed(mob, next);
        mob.sync.dirty = true;
    }
}

pub fn beam_id(mob: &Mob) -> i32 {
    (packed(mob) & !MOVING_BIT) as i32
}

pub fn set_beam_id(mob: &mut Mob, id: i32) {
    let raw = packed(mob);
    let next = (raw & MOVING_BIT) | ((id.max(0) as u32) & !MOVING_BIT);
    if next != raw {
        set_packed(mob, next);
        mob.sync.dirty = true;
    }
}

pub fn trigger_stroll(mob: &mut Mob) {
    mob.state[0] |= FORCE_STROLL;
}

fn has_forced_stroll(mob: &Mob) -> bool {
    mob.state[0] & FORCE_STROLL != 0
}

fn clear_forced_stroll(mob: &mut Mob) {
    mob.state[0] &= !FORCE_STROLL;
}

fn beaming(mob: &Mob) -> bool {
    charge(mob) > 0 || mob.goal_target != 0
}

fn retaliation(mob: &Mob, source: &str, melee: bool) -> f32 {
    if !moving(mob) && (melee || source == "minecraft:mob_attack") {
        2.
    } else {
        0.
    }
}

fn steer(mob: &mut Mob, step: Option<navigation::Step>, wet: bool, rng: &mut Rng) -> bool {
    let moving_now = wet && step.is_some() && !beaming(mob);
    set_moving(mob, moving_now);
    if !wet && mob.on_ground {
        mob.vel[1] += 0.5;
        for axis in [0, 2] {
            mob.vel[axis] += rng.between_f64(-0.4, 0.4);
        }
        mob.yaw = rng.next_f32() * 360.;
        mob.on_ground = false;
        return true;
    }
    if moving_now && let Some(step) = step {
        let [x, y, z] = std::array::from_fn(|i| step.point[i] - mob.pos[i]);
        let distance = x.hypot(z).hypot(y).max(0.01);
        mob.yaw = approach_angle(mob.yaw, heading(x, z), 90.);
        mob.head_yaw = mob.yaw;
        let thrust = 0.1 * step.speed * mob.speed() / distance;
        for (v, delta) in mob.vel.iter_mut().zip([x, y, z]) {
            *v += thrust * delta;
        }
    }
    false
}

fn drift(_terrain: &dyn Terrain, mob: &mut Mob, _rng: &mut Rng) {
    mob.vel = mob.vel.map(|v| v * 0.9);
    if !moving(mob) && !beaming(mob) {
        mob.vel[1] -= 0.005;
    }
}
