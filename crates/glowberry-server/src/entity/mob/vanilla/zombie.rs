use super::*;
use hostile::{Baby, Despawn, Hostile, Loot, Melee, PlayerTargeting};

pub(super) const ZOMBIE: MobType = MobType {
    riding: &Riding {
        height: |_| 2.0125,
        ..UNDEAD_RIDER
    },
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
    initial_state: [1, 0, 0, 0, 0],
    loot: None,
    sounds: &sounds!("zombie"),
    hooks: MobHooks {
        metadata: Some(|mob, values| {
            values.push((16, EntityData::Bool(mob.age < 0)));
            values.push((
                glowberry_protocol::packets::play::ZOMBIE_FREEZING_CONVERSION,
                EntityData::Bool(conversion_progress(mob, FREEZING_EXPOSURE) > FREEZING_EXPOSURE),
            ));
        }),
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
            "FreezingTime" => {
                if conversion_progress(mob, FREEZING_EXPOSURE) <= FREEZING_EXPOSURE {
                    let ticks = value.as_int().unwrap_or(-1);
                    set_conversion_progress(
                        mob,
                        FREEZING_EXPOSURE,
                        ticks
                            .saturating_add(1)
                            .clamp(0, i32::from(FREEZING_EXPOSURE)) as u16,
                    );
                }
                true
            }
            "FrostbiteConversionTime" => {
                if let Some(ticks) = value.as_int().filter(|&ticks| ticks >= 0) {
                    load_countdown(mob, FREEZING_EXPOSURE, ticks);
                }
                true
            }
            _ => false,
        }),
        write_fields: Some(|mob, nbt| {
            nbt.insert("IsBaby", mob.age < 0);
            nbt.insert("CanBreakDoors", false);
            nbt.insert("DrownedConversionTime", -1_i32);
            nbt.insert("InWaterTime", -1_i32);
            save_conversion(
                mob,
                FREEZING_EXPOSURE,
                "FreezingTime",
                "FrostbiteConversionTime",
                nbt,
            );
        }),
        ..MobHooks::DEFAULT
    },
};

pub const FREEZING_EXPOSURE: u16 = 140;
pub const DROWNING_EXPOSURE: u16 = 600;
const COUNTDOWN: u16 = 300;

// One counter represents both phases. Zero is dry, and exposure plus one
// through exposure plus 301 represents the 300 through zero countdown.
fn range(exposure: u16) -> std::ops::Range<usize> {
    if exposure == FREEZING_EXPOSURE {
        0..2
    } else {
        2..4
    }
}

pub fn conversion_progress(mob: &Mob, exposure: u16) -> u16 {
    u16::from_le_bytes(mob.state[range(exposure)].try_into().unwrap())
}

pub fn set_conversion_progress(mob: &mut Mob, exposure: u16, progress: u16) {
    mob.state[range(exposure)].copy_from_slice(&progress.to_le_bytes());
}

pub fn load_countdown(mob: &mut Mob, exposure: u16, time: i32) {
    let progress = exposure + 1 + COUNTDOWN - time.clamp(0, i32::from(COUNTDOWN)) as u16;
    set_conversion_progress(mob, exposure, progress);
}

pub fn save_conversion(mob: &Mob, exposure: u16, time: &str, countdown: &str, nbt: &mut Compound) {
    let progress = conversion_progress(mob, exposure);
    let converting = progress > exposure;
    nbt.insert(time, i32::from(progress.min(exposure + 1)) - 1);
    nbt.insert(
        countdown,
        if converting {
            i32::from(exposure + 1 + COUNTDOWN - progress)
        } else {
            -1
        },
    );
}

pub fn tick_conversion(mob: &mut Mob, exposure: u16, afflicted: bool) -> bool {
    let old = conversion_progress(mob, exposure);
    let next = if afflicted { old + 1 } else { 0 };
    if next > exposure + 1 + COUNTDOWN {
        return true;
    }
    mob.sync.dirty |= (old > exposure) != (next > exposure);
    set_conversion_progress(mob, exposure, next);
    false
}
