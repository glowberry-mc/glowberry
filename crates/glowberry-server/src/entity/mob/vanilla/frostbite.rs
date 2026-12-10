use std::sync::{Arc, OnceLock};

use super::{
    zombie::{self, DROWNING_EXPOSURE, ZOMBIE},
    *,
};
use crate::entity::fireball::ICE_NAME;

pub const NAME: &str = "minecraft:frostbite";
pub const THROWING: u8 = 1;
const PICKS_UP_LOOT: u8 = 2;

const ZOMBIE_HOSTILE: hostile::Hostile = ZOMBIE.hostile.unwrap();

pub(super) static FROSTBITE: MobType = MobType {
    translation: "entity.minecraft.frostbite",
    max_health: 24.0,
    speed: 0.21_f32 as f64,
    hostile: Some(hostile::Hostile {
        melee: Some(hostile::Melee {
            interval: 30,
            ..ZOMBIE_HOSTILE.melee.unwrap()
        }),
        loot: None,
        ..ZOMBIE_HOSTILE
    }),
    initial_state: [0, 0, 1, 0, 0],
    sounds: &sounds!("frostbite"),
    hooks: MobHooks {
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
            "CanPickUpLoot" => {
                set_pickup(mob, tag.as_bool() == Some(true));
                true
            }
            "DrownedConversionTime" => {
                if let Some(ticks) = tag.as_int().filter(|&ticks| ticks >= 0) {
                    zombie::load_countdown(mob, DROWNING_EXPOSURE, ticks);
                }
                true
            }
            "InWaterTime" => {
                if zombie::conversion_progress(mob, DROWNING_EXPOSURE) <= DROWNING_EXPOSURE {
                    let ticks = tag.as_int().unwrap_or(-1);
                    zombie::set_conversion_progress(
                        mob,
                        DROWNING_EXPOSURE,
                        ticks
                            .saturating_add(1)
                            .clamp(0, i32::from(DROWNING_EXPOSURE)) as u16,
                    );
                }
                true
            }
            _ => ZOMBIE.hooks.read_field.unwrap()(mob, key, tag),
        }),
        write_fields: Some(|mob, nbt| {
            nbt.insert("IsBaby", mob.age < 0);
            nbt.insert("CanBreakDoors", false);
            nbt.insert("CanPickUpLoot", picks_up_loot(mob));
            zombie::save_conversion(
                mob,
                DROWNING_EXPOSURE,
                "InWaterTime",
                "DrownedConversionTime",
                nbt,
            );
        }),
        generated: Some(|mob, _, rng| {
            if rng.next_f32() > 0.75 {
                equip_default(mob);
            }
        }),
        drops: Some(|_, looting, rng| {
            let mut count = |max: u32| {
                rng.below(max + 1) as i32 + (rng.next_f32() * f32::from(looting)).round() as i32
            };
            SmallVec::from_iter([
                farm_stack("rotten_flesh", count(2)),
                farm_stack("ice_ball", count(3)),
            ])
        }),
        hit_effect: Some(|_| Some(("minecraft:freezing", 60))),
        ..MobHooks::DEFAULT
    },
    ..ZOMBIE
};

fn equip_default(mob: &mut Mob) {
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

pub fn picks_up_loot(mob: &Mob) -> bool {
    mob.state[4] & PICKS_UP_LOOT != 0
}

pub fn set_pickup(mob: &mut Mob, pickup: bool) {
    mob.state[4] = (mob.state[4] & !PICKS_UP_LOOT) | (u8::from(pickup) * PICKS_UP_LOOT);
}
