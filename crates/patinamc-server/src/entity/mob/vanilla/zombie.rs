use super::*;
use hostile::{Baby, Despawn, Hostile, Loot, Melee, PlayerTargeting};

pub(super) static ZOMBIE: MobType = MobType {
    translation: "entity.minecraft.zombie",
    max_health: 20.0,
    width: 0.6_f32 as f64,
    height: 1.95_f32 as f64,
    eye_height: 1.74_f32 as f64,
    speed: 0.23_f32 as f64,
    navigation: &navigation::FARM_GROUND,
    follow_range: 35.0,
    panic_speed: 0.0,
    tempt_speed: 0.0,
    breeding: None,
    hostile: Some(Hostile {
        targeting: PlayerTargeting {
            search_interval: 5,
            unseen_updates: 30,
            disguise: Some("minecraft:zombie_head"),
        },
        despawn: Despawn::MONSTER,
        melee: Some(Melee {
            damage: 3.0,
            speed: 1.0,
            interval: 20,
            reach: 0.828_285_648_512_600_4, // sqrt(2.04f) minus 0.6f
            raise_arms_after: 5,
        }),
        ranged: None,
        burns_in_daylight: true,
        water_breathing: true,
        baby: Some(Baby {
            dimensions: [0.49_f32 as f64, 0.98_f32 as f64, 0.775_f32 as f64],
            speed_multiplier: 1.5,
            experience_multiplier: 2.5,
        }),
        armour: 2.0,
        experience: 5,
        loot: Some(Loot {
            common: "rotten_flesh",
            count: (0, 2),
            secondary: None,
            player_bonus: None,
            rare: &["iron_ingot", "carrot", "potato"],
            cooked: Some(("potato", "baked_potato")),
        }),
    }),
    natural_spawn: Some(NaturalSpawn::Monster {
        baby_chance: 0.05,
        sky_above_powder_snow: false,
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
    sounds: &sounds!("zombie"),
    hooks: MobHooks {
        metadata: Some(|mob, values| values.push((16, EntityData::Bool(mob.age < 0)))),
        read_field: Some(|mob, key, value| match key {
            "IsBaby" => {
                mob.age = if value.as_byte().unwrap_or(0) != 0 {
                    BABY_AGE
                } else {
                    0
                };
                true
            }
            "CanBreakDoors" => *value == Tag::Byte(0),
            "DrownedConversionTime" | "InWaterTime" => *value == Tag::Int(-1),
            _ => false,
        }),
        write_fields: Some(|mob, nbt| {
            nbt.insert("IsBaby", mob.age < 0);
            nbt.insert("CanBreakDoors", false);
            nbt.insert("DrownedConversionTime", -1_i32);
            nbt.insert("InWaterTime", -1_i32);
        }),
        ..MobHooks::DEFAULT
    },
};
