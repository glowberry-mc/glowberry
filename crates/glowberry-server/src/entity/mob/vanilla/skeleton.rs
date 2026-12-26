use std::sync::{Arc, OnceLock};

use super::*;
use crate::entity::{arrow, projectile};
use hostile::{Despawn, Hostile, Melee, PlayerTargeting, Ranged};

pub(super) const BOW: Ranged = Ranged {
    weapon: "minecraft:bow",
    projectile: &projectile::ARROW,
    ammunition: |_| arrow::plain_arrow(),
    range: 15.0,
    speed: 1.0,
    draw: 20,
    intervals: [40, 20],
    velocity: 1.6,
    aim_lift: 0.2_f32 as f64,
    base_damage: |difficulty, rng| {
        2.0 + f64::from(difficulty as u8) * 0.11 + (rng.next_f64() - rng.next_f64()) * 0.57425
    },
    spread: |difficulty| f32::from(14 - difficulty as u8 * 4),
    sound: "minecraft:entity.skeleton.shoot",
};

const HOSTILE: Hostile = Hostile {
    targeting: PlayerTargeting {
        search_interval: 5,
        unseen_updates: 30,
        disguise: Some("minecraft:skeleton_skull"),
        min_range: 0.,
    },
    despawn: Despawn::MONSTER,
    melee: Some(Melee {
        damage: 2.0,
        speed: 1.2,
        interval: 20,
        reach: 0.828_285_648_512_600_4,
        raise_arms_after: 5,
    }),
    ranged: Some(BOW),
    burns_in_daylight: true,
    baby: None,
    armour: 0.0,
    experience: 5,
};

pub(super) const SKELETON: MobType = MobType {
    attributes: &[],
    riding: &SKELETON_RIDER,
    translation: "entity.minecraft.skeleton",
    max_health: 20.0,
    width: 0.6_f32 as f64,
    height: 1.99_f32 as f64,
    eye_height: 1.74_f32 as f64,
    speed: 0.25,
    navigation: &navigation::HEAVY_GROUND,
    follow_range: 16.0,
    panic_speed: 0.0,
    tempt_speed: 0.0,
    breeding: None,
    hostile: Some(HOSTILE),
    natural_spawn: Some(NaturalSpawn::MONSTER),
    food: None,
    tempt_item: None,
    tracking_range: 128.0,
    fall_damage: true,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0; 5],
    sounds: &sounds!("skeleton"),
    hooks: MobHooks {
        avoids: Some((6., |mob| {
            mob.ty.hooks.companion() == Some(companions::Companion::Wolf)
        })),
        preferred_weapons: Some(tags::item::SKELETON_PREFERRED_WEAPONS),
        summoned: Some(equip_bow),
        generated: Some(|mob, _, _, _| equip_default_bow(mob)),
        ..MobHooks::DEFAULT
    },
};

// The bow owns the first four state bytes. The last stores exposure plus
// one, and ordinary skeletons have neither a coat nor a voice variant.
const CONTACT: u16 = 1 << 15;
const EXPOSURE: u8 = 141;
const COUNTDOWN: u16 = 301;

fn clock(mob: &Mob) -> u16 {
    u16::from_le_bytes([mob.variant, mob.voice])
}

fn remaining(mob: &Mob) -> u16 {
    clock(mob) & !CONTACT
}

fn freeze(mob: &mut Mob, powder: bool) -> Option<(&'static str, i32)> {
    // Contact is sampled after movement and consumed on the following tick.
    // It is absent on the first tick after loading, even in the same snow.
    let previous = clock(mob) & CONTACT != 0;
    let before = remaining(mob);
    let next = if !previous {
        mob.state[4] = 0;
        0
    } else if before == 1 {
        return Some(("minecraft:stray", 1048));
    } else if before > 0 {
        before - 1
    } else {
        mob.state[4] += 1;
        if mob.state[4] == EXPOSURE {
            COUNTDOWN
        } else {
            0
        }
    };
    let contact = if powder {
        CONTACT
    } else {
        mob.state[4] = 0;
        0
    };
    [mob.variant, mob.voice] = (contact | next).to_le_bytes();
    mob.sync.dirty |= (before > 0) != (next > 0);
    None
}

pub(super) static ORDINARY: MobType = MobType {
    initial_state: [0, 0, 0, 0, 1],
    hooks: MobHooks {
        snow_conversion: Some(freeze),
        metadata: Some(|mob, values| values.push((16, EntityData::Bool(remaining(mob) > 0)))),
        read_field: Some(|mob, key, value| {
            let ticks = value.as_int().unwrap_or(-1).saturating_add(1);
            match key {
                "FreezingTime" => mob.state[4] = ticks.clamp(0, i32::from(EXPOSURE)) as u8,
                "StrayConversionTime" => {
                    [mob.variant, mob.voice] =
                        (ticks.clamp(0, i32::from(COUNTDOWN)) as u16).to_le_bytes();
                }
                _ => return false,
            }
            true
        }),
        write_fields: Some(|mob, data| {
            data.insert("FreezingTime", i32::from(mob.state[4]) - 1);
            data.insert("StrayConversionTime", i32::from(remaining(mob)) - 1);
        }),
        ..SKELETON.hooks
    },
    ..SKELETON
};

pub(super) static STRAY: MobType = MobType {
    translation: "entity.minecraft.stray",
    natural_spawn: Some(NaturalSpawn::Monster {
        baby_chance: 0.0,
        sky_above_powder_snow: true,
    }),
    hostile: Some(Hostile {
        ranged: Some(Ranged {
            ammunition: |_| arrow::slowness_arrow(false, 1),
            ..BOW
        }),
        ..HOSTILE
    }),
    sounds: &sounds!("stray"),
    ..SKELETON
};

fn equip_bow(mob: &mut Mob, nbt: &Compound, _: &mut Rng) {
    if !nbt.contains("equipment") {
        equip_default_bow(mob);
    }
}

fn equip_default_bow(mob: &mut Mob) {
    static DEFAULT: OnceLock<Arc<Compound>> = OnceLock::new();
    let default = DEFAULT.get_or_init(|| {
        Arc::new(
            Compound::new().with(
                "equipment",
                Compound::new().with(
                    "mainhand",
                    Compound::new()
                        .with("id", "minecraft:bow")
                        .with("count", 1_i32),
                ),
            ),
        )
    });
    if let Some(extra) = mob.extra.as_mut() {
        Arc::make_mut(extra).insert("equipment", default.get("equipment").unwrap().clone());
    } else {
        mob.extra = Some(Arc::clone(default));
    }
}

const fn archer(ammunition: fn(&ItemStack) -> ItemStack, burns: bool) -> Hostile {
    Hostile {
        burns_in_daylight: burns,
        ranged: Some(Ranged {
            ammunition,
            intervals: [70, 50],
            ..BOW
        }),
        ..HOSTILE
    }
}

pub(super) static PARCHED: MobType = MobType {
    translation: "entity.minecraft.parched",
    max_health: 16.0,
    natural_spawn: Some(NaturalSpawn::Exposed { baby_chance: 0.0 }),
    hostile: Some(archer(
        |_| arrow::effect_arrow("minecraft:weakness", 600, false, 1),
        false,
    )),
    sounds: &sounds!("parched"),
    ..SKELETON
};

pub(super) static BOGGED: MobType = MobType {
    translation: "entity.minecraft.bogged",
    max_health: 16.0,
    hostile: Some(archer(
        |_| arrow::effect_arrow("minecraft:poison", 100, false, 1),
        true,
    )),
    sounds: &sounds!("bogged"),
    hooks: MobHooks {
        // The bow goal owns the first four bytes.
        metadata: Some(|mob, values| values.push((16, EntityData::Bool(mob.state[4] != 0)))),
        read_field: Some(|mob, key, value| {
            if key != "sheared" {
                return false;
            }
            mob.state[4] = u8::from(value.as_bool() == Some(true));
            true
        }),
        write_fields: Some(|mob, data| {
            data.insert("sheared", mob.state[4] != 0);
        }),
        interact: Some(|mob, item, rng| {
            if item.name() != "minecraft:shears" || mob.state[4] != 0 {
                return None;
            }
            mob.state[4] = 1;
            mob.sync.dirty = true;
            Some(MobInteraction {
                shearing: Some(Shearing {
                    drop_height: mob.ty.height,
                    convert_to: None,
                }),
                drops: rng.shear(mob),
                sound: "minecraft:entity.bogged.shear",
                pitch: 1.0,
                tool_damage: 1,
                consume: false,
            })
        }),
        ..SKELETON.hooks
    },
    ..SKELETON
};
