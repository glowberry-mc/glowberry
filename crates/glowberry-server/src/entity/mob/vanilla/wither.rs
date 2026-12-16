use super::*;
use hostile::{Despawn, Hostile, PlayerTargeting};

pub const NAME: &str = "minecraft:wither";
pub const CHARGE: i32 = 220;

#[derive(Clone, Default)]
pub struct Heads {
    pub targets: [i32; 3],
    pub cooldown: [u8; 3],
}

pub(super) static WITHER: MobType = MobType {
    attributes: &[(Attribute::FlyingSpeed, 0.6)],
    riding: &Riding::DEFAULT,
    translation: "entity.minecraft.wither",
    max_health: 300.,
    width: 0.9_f32 as f64,
    height: 3.5,
    eye_height: 2.975_f32 as f64,
    speed: 0.6,
    navigation: &navigation::FARM_GROUND,
    follow_range: 40.,
    panic_speed: 0.,
    tempt_speed: 0.,
    breeding: None,
    hostile: Some(Hostile {
        targeting: PlayerTargeting {
            search_interval: 0,
            unseen_updates: 0,
            disguise: None,
        },
        despawn: Despawn {
            in_peaceful: true,
            near: f64::INFINITY,
            far: f64::INFINITY,
        },
        melee: None,
        ranged: None,
        burns_in_daylight: false,
        water_breathing: true,
        baby: None,
        armour: 4.,
        experience: 50,
    }),
    natural_spawn: None,
    food: None,
    tempt_item: None,
    tracking_range: 160.,
    fall_damage: false,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0; 5],
    sounds: &MobSounds {
        ambient: "minecraft:entity.wither.ambient",
        hurt: "minecraft:entity.wither.hurt",
        death: "minecraft:entity.wither.death",
        step: "",
    },
    hooks: MobHooks {
        data: Some(|| Box::<Heads>::default()),
        metadata: Some(|mob, values| {
            for (index, id) in mob.data::<Heads>().unwrap().targets.into_iter().enumerate() {
                values.push((16 + index as u8, EntityData::VarInt(id)));
            }
            values.push((19, EntityData::VarInt(remaining(mob))));
        }),
        read_field: Some(|mob, key, value| {
            if key != "Invul" {
                return false;
            }
            set_charge(mob, value.as_int().unwrap_or_default().max(0));
            true
        }),
        write_fields: Some(|mob, nbt| {
            nbt.insert("Invul", remaining(mob));
        }),
        flight: Some(FlightGoal::Wither),
        fire_immune: true,
        ..MobHooks::DEFAULT
    },
};

pub fn remaining(mob: &Mob) -> i32 {
    i32::from_ne_bytes(mob.state[..4].try_into().unwrap())
}

pub fn set_charge(mob: &mut Mob, ticks: i32) {
    mob.state[..4].copy_from_slice(&ticks.to_ne_bytes());
    mob.sync.dirty = true;
}

pub fn progress(mob: &Mob) -> f32 {
    let ticks = remaining(mob);
    if ticks > 0 {
        (1. - ticks as f32 / CHARGE as f32).max(0.)
    } else {
        mob.health / mob.max_health()
    }
}
