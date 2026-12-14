//! Pearl spawns use ordinary hostile targeting but expire after two minutes.

use super::*;
use hostile::{Despawn, Hostile, Melee, PlayerTargeting};

pub(super) const ENDERMITE: MobType = MobType {
    riding: &Riding::DEFAULT,
    translation: "entity.minecraft.endermite",
    max_health: 8.0,
    width: 0.4_f32 as f64,
    height: 0.3_f32 as f64,
    eye_height: 0.13_f32 as f64,
    speed: 0.25,
    navigation: &navigation::FARM_GROUND,
    follow_range: 16.0,
    panic_speed: 0.0,
    tempt_speed: 0.0,
    breeding: None,
    natural_spawn: None,
    hostile: Some(Hostile {
        targeting: PlayerTargeting {
            search_interval: 5,
            unseen_updates: 30,
            disguise: None,
        },
        despawn: Despawn::MONSTER,
        melee: Some(Melee {
            damage: 2.0,
            speed: 1.0,
            interval: 20,
            reach: 0.828_285_648_512_600_4,
            raise_arms_after: 5,
        }),
        ranged: None,
        burns_in_daylight: false,
        water_breathing: false,
        baby: None,
        armour: 0.0,
        experience: 3,
        loot: None,
    }),
    food: None,
    tempt_item: None,
    tracking_range: 128.0,
    fall_damage: true,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0; 5],
    loot: None,
    sounds: &sounds!("endermite"),
    hooks: MobHooks {
        read_field: Some(|mob, key, tag| {
            if key != "Lifetime" {
                return false;
            }
            let ticks = tag.as_int().unwrap_or(0).clamp(0, 2400) as u16;
            mob.state[..2].copy_from_slice(&ticks.to_ne_bytes());
            true
        }),
        write_fields: Some(|mob, nbt| {
            nbt.insert("Lifetime", i32::from(lifetime(mob)));
        }),
        before_tick: Some(|mob| {
            if !mob.excluded_from_spawn_caps() {
                let ticks = lifetime(mob) + 1;
                mob.state[..2].copy_from_slice(&ticks.to_ne_bytes());
                if ticks >= 2400 {
                    return Some(MobAction::Discard);
                }
            }
            None
        }),
        ..MobHooks::DEFAULT
    },
};

fn lifetime(mob: &Mob) -> u16 {
    u16::from_ne_bytes([mob.state[0], mob.state[1]])
}
