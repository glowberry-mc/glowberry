use std::sync::{Arc, OnceLock};

use super::*;
use crate::entity::{arrow, projectile};
use hostile::{Despawn, Hostile, Loot, Melee, PlayerTargeting, Ranged};

const LOOT: Loot = Loot {
    common: "arrow",
    count: (0, 2),
    secondary: Some("bone"),
    player_bonus: None,
    rare: &[],
    cooked: None,
};

const BOW: Ranged = Ranged {
    weapon: "minecraft:bow",
    projectile: &projectile::ARROW,
    ammunition: arrow::plain_arrow,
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
    water_breathing: false,
    baby: None,
    armour: 0.0,
    experience: 5,
    loot: Some(LOOT),
};

pub(super) const SKELETON: MobType = MobType {
    riding: &SKELETON_RIDER,
    translation: "entity.minecraft.skeleton",
    max_health: 20.0,
    width: 0.6_f32 as f64,
    height: 1.99_f32 as f64,
    eye_height: 1.74_f32 as f64,
    speed: 0.25,
    navigation: &navigation::FARM_GROUND,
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
    loot: None,
    sounds: &sounds!("skeleton"),
    hooks: MobHooks {
        summoned: Some(equip_bow),
        generated: Some(|mob, _, _| equip_default_bow(mob)),
        ..MobHooks::DEFAULT
    },
};

pub(super) static STRAY: MobType = MobType {
    translation: "entity.minecraft.stray",
    natural_spawn: Some(NaturalSpawn::Monster {
        baby_chance: 0.0,
        sky_above_powder_snow: true,
    }),
    hostile: Some(Hostile {
        ranged: Some(Ranged {
            ammunition: || arrow::slowness_arrow(false, 1),
            ..BOW
        }),
        loot: Some(Loot {
            player_bonus: Some(|looting, rng| {
                arrow::slowness_arrow(
                    true,
                    (rng.below(2) as i32 + (rng.next_f32() * f32::from(looting)).round() as i32)
                        .min(1),
                )
            }),
            ..LOOT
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
