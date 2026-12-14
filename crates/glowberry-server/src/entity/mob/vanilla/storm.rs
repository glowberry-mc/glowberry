//! Mobs involved in lightning transformations and skeleton traps.

use super::*;
use hostile::{Despawn, Hostile, PlayerTargeting};

pub const MOOSHROOM: &str = "minecraft:mooshroom";
pub const WITCH: &str = "minecraft:witch";
pub const HORSE: &str = "minecraft:skeleton_horse";

pub(super) static MUSHROOM_COW: MobType = MobType {
    translation: "entity.minecraft.mooshroom",
    appearance: None,
    voice: None,
    natural_spawn: None,
    hooks: MobHooks {
        voice_volume: COW.hooks.voice_volume,
        interact: Some(|mob, item, _| {
            if item.name() != "minecraft:shears" || mob.age < 0 {
                return None;
            }
            let mushroom = if mob.variant == 0 {
                "red_mushroom"
            } else {
                "brown_mushroom"
            };
            Some(MobInteraction {
                convert_to: Some("minecraft:cow"),
                drops: smallvec::smallvec![crate::loot::farm_stack(mushroom, 1); 5],
                sound: "minecraft:entity.mooshroom.shear",
                pitch: 1.,
                tool_damage: 1,
                consume: false,
            })
        }),
        metadata: Some(|mob, values| values.push((18, EntityData::VarInt(i32::from(mob.variant))))),
        read_field: Some(|mob, key, value| {
            if key != "Type" {
                return false;
            }
            mob.variant = u8::from(value.as_str() == Some("brown"));
            true
        }),
        write_fields: Some(|mob, data| {
            data.insert("Type", if mob.variant == 0 { "red" } else { "brown" });
        }),
        ..MobHooks::DEFAULT
    },
    ..COW
};

pub(super) static WITCH_TYPE: MobType = MobType {
    riding: &Riding {
        height: |_| 2.2625,
        ..Riding::DEFAULT
    },
    translation: "entity.minecraft.witch",
    max_health: 26.0,
    height: 1.95_f32 as f64,
    eye_height: 1.62_f32 as f64,
    natural_spawn: None,
    hostile: Some(Hostile {
        targeting: PlayerTargeting {
            search_interval: 10,
            unseen_updates: 60,
            disguise: None,
        },
        despawn: Despawn::MONSTER,
        melee: None,
        ranged: None,
        burns_in_daylight: false,
        water_breathing: false,
        baby: None,
        armour: 0.0,
        experience: 5,
        loot: None,
    }),
    sounds: &MobSounds {
        ambient: "minecraft:entity.witch.ambient",
        hurt: "minecraft:entity.witch.hurt",
        death: "minecraft:entity.witch.death",
        step: "",
    },
    hooks: MobHooks::DEFAULT,
    ..skeleton::SKELETON
};

pub(super) static SKELETON_HORSE: MobType = MobType {
    riding: &Riding {
        height: |_| 1.31875,
        saddle: Some(Saddle {
            distance_stat: glowberry_data::custom_stat::HORSE_ONE_CM,
            sound: "minecraft:entity.horse.saddle",
            steering: Steering::Jump,
            exit: Exit::Side,
        }),
        ..Riding::ANIMAL
    },
    translation: "entity.minecraft.skeleton_horse",
    max_health: 15.0,
    width: 1.3964844_f32 as f64,
    height: 1.6_f32 as f64,
    eye_height: 1.52_f32 as f64,
    speed: 0.2,
    appearance: None,
    voice: None,
    natural_spawn: None,
    breeding: None,
    food: None,
    loot: None,
    sounds: &sounds!("skeleton_horse"),
    hooks: MobHooks {
        metadata: Some(|mob, values| {
            let tame = mob
                .extra
                .as_ref()
                .and_then(|extra| extra.bool("Tame"))
                .unwrap_or(false);
            values.push((18, EntityData::Byte(if tame { 2 } else { 0 })));
        }),
        read_field: Some(|mob, key, value| {
            match key {
                "SkeletonTrap" => mob.state[0] = u8::from(value.as_bool().unwrap_or(false)),
                "SkeletonTrapTime" => {
                    mob.state[1..].copy_from_slice(&value.as_int().unwrap_or(0).to_ne_bytes())
                }
                _ => return false,
            }
            true
        }),
        write_fields: Some(|mob, data| {
            data.insert("SkeletonTrap", mob.state[0] != 0);
            data.insert("SkeletonTrapTime", trap_age(mob));
        }),
        ..MobHooks::DEFAULT
    },
    ..COW
};

pub fn trap_age(mob: &Mob) -> i32 {
    i32::from_ne_bytes(mob.state[1..].try_into().unwrap())
}
