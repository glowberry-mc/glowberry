use std::sync::{Arc, OnceLock};

use super::*;
use crate::entity::saved::{read_uuid, uuid_words};
use hostile::{Baby, Despawn, Hostile, Loot, Melee, PlayerTargeting};

pub const ZOMBIFIED: &str = "minecraft:zombified_piglin";

pub(super) static ZOMBIFIED_PIGLIN: MobType = MobType {
    translation: "entity.minecraft.zombified_piglin",
    max_health: 20.0,
    width: 0.6_f32 as f64,
    height: 1.95_f32 as f64,
    eye_height: 1.79_f32 as f64,
    speed: 0.23_f32 as f64,
    navigation: &navigation::FARM_GROUND,
    follow_range: 35.0,
    breeding: None,
    panic_speed: 0.0,
    tempt_speed: 0.0,
    hostile: Some(Hostile {
        targeting: PlayerTargeting {
            search_interval: 5,
            unseen_updates: 150,
            disguise: None,
        },
        despawn: Despawn::MONSTER,
        melee: Some(Melee {
            damage: 5.0,
            speed: 1.0,
            interval: 20,
            reach: 0.828_285_648_512_600_4,
            raise_arms_after: 5,
        }),
        ranged: None,
        burns_in_daylight: false,
        water_breathing: true,
        baby: Some(Baby {
            dimensions: [0.49_f32 as f64, 0.98_f32 as f64, 0.78_f32 as f64],
            speed_multiplier: 1.5,
            experience_multiplier: 2.5,
        }),
        armour: 2.0,
        experience: 5,
        loot: Some(Loot {
            common: "rotten_flesh",
            count: (0, 1),
            secondary: Some("gold_nugget"),
            player_bonus: None,
            rare: &["gold_ingot"],
            cooked: None,
        }),
    }),
    natural_spawn: None,
    food: None,
    tempt_item: None,
    tracking_range: 128.0,
    fall_damage: true,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0; 5],
    loot: None,
    sounds: &sounds!("zombified_piglin"),
    hooks: MobHooks {
        metadata: Some(|mob, values| values.push((16, EntityData::Bool(mob.age < 0)))),
        read_field: Some(|mob, key, value| match key {
            "IsBaby" => {
                mob.age = if value.as_bool().unwrap_or(false) {
                    BABY_AGE
                } else {
                    0
                };
                true
            }
            "CanBreakDoors" => *value == Tag::Byte(0),
            "DrownedConversionTime" | "InWaterTime" => *value == Tag::Int(-1),
            "anger_end_time" => *value == Tag::Long(-1),
            _ => false,
        }),
        write_fields: Some(|mob, nbt| {
            nbt.insert("IsBaby", mob.age < 0);
            nbt.insert("CanBreakDoors", false);
            nbt.insert("DrownedConversionTime", -1_i32);
            nbt.insert("InWaterTime", -1_i32);
            nbt.insert("anger_end_time", -1_i64);
        }),
        summoned: Some(|mob, nbt, _| {
            if !nbt.contains("equipment") {
                equip_zombified(mob);
            }
        }),
        speed_bonus: Some(|mob| {
            if mob.age >= 0 && mob.goal_target != 0 {
                0.05
            } else {
                0.0
            }
        }),
        fireproof: true,
        ..MobHooks::DEFAULT
    },
};

pub(crate) fn equip_zombified(mob: &mut Mob) {
    static SWORD: OnceLock<Arc<Compound>> = OnceLock::new();
    equip_mainhand(mob, &SWORD, "minecraft:golden_sword");
}

fn equip_mainhand(mob: &mut Mob, shared: &OnceLock<Arc<Compound>>, name: &str) {
    let default = shared.get_or_init(|| {
        Arc::new(Compound::new().with(
            "equipment",
            Compound::new().with(
                "mainhand",
                Compound::new().with("id", name).with("count", 1_i32),
            ),
        ))
    });
    if let Some(extra) = mob.extra.as_mut() {
        Arc::make_mut(extra).insert("equipment", default.get("equipment").unwrap().clone());
    } else {
        mob.extra = Some(Arc::clone(default));
    }
}

pub fn anger(mob: &Mob) -> Option<(u128, i64)> {
    let extra = mob.extra.as_ref()?;
    Some((read_uuid(extra, "angry_at")?, extra.long("anger_end_time")?))
}

pub fn set_anger(mob: &mut Mob, target: u128, until: i64) {
    let data = Arc::make_mut(mob.extra.get_or_insert_with(Default::default));
    data.insert("angry_at", uuid_words(target));
    data.insert("anger_end_time", until);
}

pub fn clear_anger(mob: &mut Mob) {
    if let Some(extra) = &mut mob.extra {
        let data = Arc::make_mut(extra);
        data.remove("angry_at");
        data.remove("anger_end_time");
    }
}

pub fn renew_anger(mob: &mut Mob, until: i64) {
    if let Some(extra) = &mut mob.extra
        && let Some(Tag::Long(end)) = Arc::make_mut(extra).get_mut("anger_end_time")
    {
        *end = until;
    }
}
