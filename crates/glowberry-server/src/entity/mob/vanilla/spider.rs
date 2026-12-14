use super::*;
use crate::loot::farm_stack;
use hostile::{Despawn, Hostile, Loot, Melee, PlayerTargeting};

pub const SPIDER_NAME: &str = "minecraft:spider";
pub const CAVE_SPIDER_NAME: &str = "minecraft:cave_spider";

/// The first state byte holds whether it is in the air from a leap.
pub const LEAPING: u8 = 1;

const POISON: &str = "minecraft:poison";

const HOSTILE: Hostile = Hostile {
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
    experience: 5,
    // String, and a spider eye on a player's kill as often none as one.
    loot: Some(Loot {
        common: "string",
        count: (0, 2),
        secondary: None,
        player_bonus: Some(|looting, rng| {
            let count =
                rng.between(-1, 1) as i32 + (rng.next_f32() * f32::from(looting)).round() as i32;
            farm_stack("spider_eye", count)
        }),
        rare: &[],
        cooked: None,
    }),
};

const HOOKS: MobHooks = MobHooks {
    metadata: Some(|mob, values| {
        values.push((16, EntityData::Byte(u8::from(mob.flags.climbing()))));
    }),
    climbs_walls: true,
    ignores_webs: true,
    shy_in_light: true,
    leap: Some(0.4_f32 as f64),
    ..MobHooks::DEFAULT
};

pub(super) const SPIDER: MobType = MobType {
    riding: &Riding {
        height: |mob| mob.dimensions()[1] * 0.85,
        jockey: Some(Jockey::Spider),
        ..Riding::DEFAULT
    },
    translation: "entity.minecraft.spider",
    max_health: 16.0,
    width: 1.4_f32 as f64,
    height: 0.9_f32 as f64,
    eye_height: 0.65_f32 as f64,
    speed: 0.3_f32 as f64,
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
    sounds: &sounds!("spider"),
    hooks: MobHooks {
        stroll_speed: Some(0.8),
        ..HOOKS
    },
};

/// Smaller and weaker, with a poisonous bite from Normal up. Spawning sets
/// up nothing at all, not even the follow range bonus other mobs roll.
pub(super) const CAVE_SPIDER: MobType = MobType {
    riding: &Riding::DEFAULT,
    translation: "entity.minecraft.cave_spider",
    max_health: 12.0,
    width: 0.7_f32 as f64,
    height: 0.5_f32 as f64,
    eye_height: 0.45_f32 as f64,
    hooks: MobHooks {
        stroll_speed: Some(0.8),
        hit_effect: Some(|_, difficulty, _| match difficulty {
            glowberry_anvil::Difficulty::Normal => Some((POISON, 7 * 20)),
            glowberry_anvil::Difficulty::Hard => Some((POISON, 15 * 20)),
            _ => None,
        }),
        generated: Some(|mob, _, _, _| mob.follow_bonus = f64::NAN),
        ..HOOKS
    },
    ..SPIDER
};
