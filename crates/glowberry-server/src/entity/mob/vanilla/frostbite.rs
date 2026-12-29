use std::sync::{Arc, OnceLock};

use super::{
    zombie::{self, DROWNING_EXPOSURE, ZOMBIE},
    *,
};
use crate::entity::fireball::ICE_NAME;

pub const NAME: &str = "minecraft:frostbite";
pub const THROWING: u8 = 1;

const ZOMBIE_HOSTILE: hostile::Hostile = ZOMBIE.hostile.unwrap();

pub(super) static FROSTBITE: MobType = MobType {
    translation: "entity.minecraft.frostbite",
    natural_spawn: Some(NaturalSpawn::Exposed { baby_chance: 0.05 }),
    navigation: &navigation::Ground {
        costs: navigation::Costs::USUAL.with(&[navigation::Surface::Powder], 0),
        ..navigation::HEAVY_GROUND
    },
    max_health: 24.0,
    speed: 0.21_f32 as f64,
    hostile: Some(hostile::Hostile {
        melee: Some(hostile::Melee {
            interval: 30,
            ..ZOMBIE_HOSTILE.melee.unwrap()
        }),
        ..ZOMBIE_HOSTILE
    }),
    initial_state: [0, 0, 1, 0, 0],
    sounds: &sounds!("frostbite"),
    hooks: MobHooks {
        land_stroll: LandStroll::Level,
        melee_check_interval: 20,
        suffer: Some(crate::game::Game::hurt_reinforcing_mob),
        raids_eggs: true,
        breaks_doors: true,
        water_conversion: Some(("minecraft:zombie", 1057)),
        preferred_weapons: Some(tags::item::FROSTBITE_PREFERRED_WEAPONS),
        attack: Some(AttackGoal::IceBalls),
        metadata: Some(|mob, values| {
            values.push((16, EntityData::Bool(mob.age < 0)));
            values.push((
                glowberry_protocol::packets::play::ZOMBIE_DROWNING_CONVERSION,
                EntityData::Bool(
                    zombie::conversion_progress(mob, DROWNING_EXPOSURE) > DROWNING_EXPOSURE,
                ),
            ));
        }),
        read_field: Some(|mob, key, tag| match key {
            "FrostbiteConversionTime" | "FreezingTime" => false,
            _ => ZOMBIE.hooks.read_field.unwrap()(mob, key, tag),
        }),
        write_fields: Some(|mob, nbt| {
            nbt.insert("IsBaby", mob.age < 0);
            nbt.insert("CanBreakDoors", false);
            zombie::save_conversion(
                mob,
                DROWNING_EXPOSURE,
                "InWaterTime",
                "DrownedConversionTime",
                nbt,
            );
        }),
        spawn_gear: Some(|mob, rng| {
            if rng.below(4) == 0 {
                equip_default(mob);
            }
        }),
        generated: Some(|mob, _, _, rng| {
            if rng.next_f32() > 0.75 {
                equip_default(mob);
            }
        }),
        hit_effect: Some(|_, _, _| Some(("minecraft:freezing", 60))),
        ..MobHooks::DEFAULT
    },
    ..ZOMBIE
};

pub(crate) fn equip_default(mob: &mut Mob) {
    static EQUIPMENT: OnceLock<Arc<Compound>> = OnceLock::new();
    let data = EQUIPMENT.get_or_init(|| {
        Arc::new(Compound::new().with(
            "equipment",
            Compound::new().with(
                "mainhand",
                Compound::new().with("id", ICE_NAME).with("count", 1_i32),
            ),
        ))
    });
    if let Some(extra) = mob.extra.as_mut() {
        Arc::make_mut(extra).insert("equipment", data.get("equipment").unwrap().clone());
    } else {
        mob.extra = Some(Arc::clone(data));
    }
}
