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
    natural_spawn: Some(NaturalSpawn::Animal {
        ground_tag: tags::block::MOOSHROOMS_SPAWNABLE_ON,
    }),
    breeding: Some(Breeding {
        offspring: farm::calf,
        ..COW.breeding.unwrap()
    }),
    hooks: MobHooks {
        land_stroll: LandStroll::Climb,
        comfort: Some(Comfort::Home(glowberry_data::block::MYCELIUM)),
        voice_volume: COW.hooks.voice_volume,
        item_components: &[MobComponent(
            "minecraft:mooshroom/variant",
            "Type",
            |mob| i32::from(mob.variant),
            |mob, value| mob.variant = u8::from(value == 1),
        )],
        item_use: Some(ItemUse::Farm(farm::mooshroom)),
        shearing_table: Some("minecraft:shearing/mooshroom"),
        interact: Some(|mob, item, rng| {
            if item.name() != "minecraft:shears" || mob.age < 0 {
                return None;
            }
            Some(MobInteraction {
                shearing: Some(Shearing {
                    drop_height: mob.ty.height,
                    convert_to: Some("minecraft:cow"),
                }),
                drops: rng.shear(mob),
                sound: "minecraft:entity.mooshroom.shear",
                pitch: 1.,
                tool_damage: 1,
                consume: false,
            })
        }),
        metadata: Some(|mob, values| values.push((18, EntityData::VarInt(i32::from(mob.variant))))),
        read_field: Some(|mob, key, value| {
            if key == "stew_effects" {
                return farm::read_stew(mob, value);
            }
            if key != "Type" {
                return false;
            }
            mob.variant = u8::from(value.as_str() == Some("brown"));
            true
        }),
        write_fields: Some(|mob, data| {
            farm::write_stew(mob, data);
            data.insert("Type", if mob.variant == 0 { "red" } else { "brown" });
        }),
        ..MobHooks::DEFAULT
    },
    ..COW
};

pub(super) static WITCH_TYPE: MobType = MobType {
    attributes: &[(Attribute::AttackDamage, 2.)],
    riding: &Riding {
        height: |_| 2.2625,
        ..Riding::DEFAULT
    },
    translation: "entity.minecraft.witch",
    navigation: &navigation::WILD_GROUND,
    max_health: 26.0,
    height: 1.95_f32 as f64,
    eye_height: 1.62_f32 as f64,
    natural_spawn: Some(NaturalSpawn::MONSTER),
    hostile: Some(Hostile {
        targeting: PlayerTargeting {
            search_interval: 10,
            unseen_updates: 60,
            min_range: 0.,
        },
        despawn: Despawn::MONSTER,
        melee: None,
        ranged: None,
        burns_in_daylight: false,
        baby: None,
        armour: 0.0,
        experience: 5,
    }),
    sounds: &MobSounds {
        ambient: "minecraft:entity.witch.ambient",
        hurt: "minecraft:entity.witch.hurt",
        death: "minecraft:entity.witch.death",
        ..MobSounds::BLOCK
    },
    hooks: MobHooks {
        land_stroll: LandStroll::Climb,
        monster_rules: MonsterRules::AlwaysBright,
        attack: Some(AttackGoal::Witch),
        summoned: Some(|mob, nbt, _, _| {
            if !nbt.contains("CanJoinRaid") {
                mob.state[2] = 1;
            }
        }),
        read_field: illager::RAIDER.read_field,
        write_fields: illager::RAIDER.write_fields,
        persistent: illager::RAIDER.persistent,
        metadata: illager::RAIDER.metadata,
        speed_bonus: Some(|mob| if mob.state[0] != 0 { -0.25 } else { 0. }),
        ..MobHooks::DEFAULT
    },
    ..skeleton::SKELETON
};

pub(super) const SKELETON_HORSE: MobType = MobType {
    riding: &Riding {
        height: |_| 1.31875,
        saddle: Some(Saddle {
            distance_stat: glowberry_data::custom_stat::HORSE_ONE_CM,
            sound: "minecraft:entity.horse.saddle",
            steering: Steering::Jump,
            exit: Exit::Side,
        }),
        leash: Some(crate::entity::riding::Leash::BY_FOUR),
        ..Riding::ANIMAL
    },
    translation: "entity.minecraft.skeleton_horse",
    navigation: &navigation::Ground {
        float: false,
        ..navigation::FARM_GROUND
    },
    max_health: 15.0,
    width: 1.3964844_f32 as f64,
    height: 1.6_f32 as f64,
    eye_height: 1.52_f32 as f64,
    speed: 0.2_f32 as f64,
    appearance: None,
    voice: None,
    natural_spawn: None,
    breeding: None,
    food: None,
    sounds: &MobSounds {
        footstep: mounts::BONY_HOOVES,
        noises: |_| &Noises {
            swim: "minecraft:entity.skeleton_horse.swim",
            stroke: |volume| (volume * 25.).min(0.1),
            ..mounts::NOISES
        },
        ..sounds!("skeleton_horse", OWN)
    },
    hooks: MobHooks {
        land_stroll: LandStroll::Climb,
        comfort: Some(Comfort::Home(glowberry_data::block::GRASS_BLOCK)),
        cluster_limit: 6,
        water_drag: 0.96,
        mount: Some(mounts::Kind::Skeleton),
        baby_dimensions: Some(mounts::UNDEAD_FOAL),
        heavy_landing: Some(mounts::LANDING),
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
                "SkeletonTrapTime" => set_trap_age(mob, value.as_int().unwrap_or(0)),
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

/// How long a trap has waited, in the three bytes before its hoof count.
pub fn trap_age(mob: &Mob) -> i32 {
    let [_, a, b, c, _] = mob.state;
    i32::from_le_bytes([a, b, c, 0])
}

pub fn set_trap_age(mob: &mut Mob, age: i32) {
    let [a, b, c, _] = age.clamp(0, 0xff_ffff).to_le_bytes();
    mob.state[1..4].copy_from_slice(&[a, b, c]);
}
