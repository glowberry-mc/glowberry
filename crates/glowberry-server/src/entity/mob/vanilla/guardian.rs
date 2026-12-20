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
                unseen_updates: 0,
                disguise: None,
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
        tracking_range: 80.,
        fall_damage: true,
        descent_scale: None,
        appearance: None,
        voice: None,
        initial_state: [0; 5],
        sounds,
        hooks: MobHooks {
            attack: Some(AttackGoal::Beam { elder }),
            persistent: if elder { Some(|_| true) } else { None },
            swimmer: if elder {
                Some(&ELDER_SWIM)
            } else {
                Some(&SWIM)
            },
            metadata: Some(|mob, values| {
                values.push((16, EntityData::Bool(moving(mob))));
                values.push((
                    17,
                    EntityData::VarInt(if mob.state[0] >= WARMUP {
                        mob.goal_target
                    } else {
                        0
                    }),
                ));
            }),
            ..MobHooks::DEFAULT
        },
    }
}

const SWIM: Swimmer = Swimmer {
    range: 128.,
    school: None,
    cluster: 4,
    goal: aquatic::SwimGoal::Roam,
    spawn: None,
    flop: Some("minecraft:entity.guardian.flop"),
    ..aquatic::FISH
};
const ELDER_SWIM: Swimmer = Swimmer {
    flop: Some("minecraft:entity.elder_guardian.flop"),
    ..SWIM
};

// The first ten ticks of an attack have no visible beam.
pub const WARMUP: u8 = 10;
pub fn moving(mob: &Mob) -> bool {
    mob.state[1] != 0
}

pub fn steer(mob: &mut Mob, step: Option<navigation::Step>, wet: bool, rng: &mut Rng) -> bool {
    let moving_now = wet && step.is_some() && mob.goal_target == 0;
    if moving_now != moving(mob) {
        mob.state[1] = u8::from(moving_now);
        mob.sync.dirty = true;
    }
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
