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

pub const HOGLIN: &str = "minecraft:hoglin";
pub const ZOGLIN: &str = "minecraft:zoglin";

const TUSKED_BABY: Baby = Baby {
    dimensions: [0.75, 0.85_f32 as f64, 0.625],
    speed_multiplier: 1.0,
    experience_multiplier: 1.0,
};

const TUSKED_HOSTILE: Hostile = Hostile {
    targeting: PlayerTargeting {
        search_interval: 5,
        unseen_updates: 30,
        disguise: None,
    },
    despawn: Despawn::MONSTER,
    melee: Some(Melee {
        damage: 6.0,
        speed: 1.0,
        interval: 40,
        reach: 0.828_285_648_512_600_4,
        raise_arms_after: u8::MAX,
    }),
    ranged: None,
    burns_in_daylight: false,
    water_breathing: false,
    baby: Some(TUSKED_BABY),
    armour: 0.0,
    experience: 5,
    loot: None,
};

pub(super) const HOGLIN_TYPE: MobType = MobType {
    translation: "entity.minecraft.hoglin",
    max_health: 40.0,
    width: 1.396_484_375,
    height: 1.4_f32 as f64,
    eye_height: (1.4_f32 * 0.85) as f64,
    speed: 0.3_f32 as f64,
    navigation: &navigation::FARM_GROUND,
    follow_range: 16.0,
    panic_speed: 0.0,
    tempt_speed: 0.0,
    breeding: Some(Breeding {
        baby_width: TUSKED_BABY.dimensions[0],
        baby_height: TUSKED_BABY.dimensions[1],
        baby_eye_height: TUSKED_BABY.dimensions[2],
        follow_speed: 0.6,
        offspring: |child, _, _, _| {
            Arc::make_mut(child.extra.get_or_insert_with(Default::default))
                .insert("PersistenceRequired", true);
        },
        eating_sound: None,
    }),
    hostile: Some(Hostile {
        baby: Some(Baby {
            experience_multiplier: 0.6,
            ..TUSKED_BABY
        }),
        ..TUSKED_HOSTILE
    }),
    natural_spawn: None,
    food: Some("minecraft:hoglin_food"),
    tempt_item: None,
    tracking_range: 128.0,
    fall_damage: true,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0; 5],
    loot: Some(&MobLoot {
        raw: "porkchop",
        cooked: "cooked_porkchop",
        meat_count: (2, 4),
        byproduct: Some(("leather", 1)),
        extra: None,
    }),
    sounds: &sounds!("hoglin"),
    hooks: MobHooks {
        metadata: Some(|mob, values| {
            values.extend([
                (16, EntityData::Bool(mob.age < 0)),
                (17, EntityData::Bool(immune_to_conversion(mob))),
            ]);
        }),
        read_field: Some(|mob, key, value| match key {
            "CannotBeHunted" => {
                mob.state[2] |= u8::from(value.as_bool().unwrap_or(false)) << 1;
                true
            }
            _ => read_conversion(mob, key, value),
        }),
        write_fields: Some(|mob, nbt| {
            write_conversion(mob, nbt);
            nbt.insert("CannotBeHunted", mob.state[2] & 2 != 0);
        }),
        ..MobHooks::DEFAULT
    },
};

pub(super) static ZOGLIN_TYPE: MobType = MobType {
    translation: "entity.minecraft.zoglin",
    breeding: None,
    hostile: Some(Hostile {
        loot: Some(Loot {
            common: "rotten_flesh",
            count: (1, 3),
            secondary: None,
            player_bonus: None,
            rare: &[],
            cooked: None,
        }),
        ..TUSKED_HOSTILE
    }),
    food: None,
    loot: None,
    sounds: &sounds!("zoglin"),
    hooks: MobHooks {
        metadata: Some(|mob, values| values.push((16, EntityData::Bool(mob.age < 0)))),
        read_field: Some(read_baby),
        write_fields: Some(write_baby),
        fireproof: true,
        ..MobHooks::DEFAULT
    },
    ..HOGLIN_TYPE
};

fn read_baby(mob: &mut Mob, key: &str, value: &Tag) -> bool {
    if key != "IsBaby" {
        return false;
    }
    mob.age = if value.as_bool().unwrap_or(false) {
        BABY_AGE
    } else {
        0
    };
    true
}

fn write_baby(mob: &Mob, nbt: &mut Compound) {
    nbt.insert("IsBaby", mob.age < 0);
}

fn read_conversion(mob: &mut Mob, key: &str, value: &Tag) -> bool {
    match key {
        "TimeInOverworld" => {
            set_conversion_time(mob, value.as_int().unwrap_or(0).clamp(0, 301) as u16)
        }
        "IsImmuneToZombification" => {
            mob.state[2] |= u8::from(value.as_bool().unwrap_or(false));
        }
        _ => return false,
    }
    true
}

fn write_conversion(mob: &Mob, nbt: &mut Compound) {
    nbt.insert("TimeInOverworld", i32::from(conversion_time(mob)));
    nbt.insert("IsImmuneToZombification", immune_to_conversion(mob));
}

pub fn immune_to_conversion(mob: &Mob) -> bool {
    mob.state[2] & 1 != 0
}

pub fn conversion_time(mob: &Mob) -> u16 {
    u16::from_ne_bytes(mob.state[..2].try_into().unwrap())
}

pub fn set_conversion_time(mob: &mut Mob, ticks: u16) {
    mob.state[..2].copy_from_slice(&ticks.to_ne_bytes());
}
