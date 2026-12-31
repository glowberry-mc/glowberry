use super::*;
pub const NAME: &str = "minecraft:phantom";

pub(super) static PHANTOM: MobType = MobType {
    attributes: &[(Attribute::AttackDamage, 2.)],
    translation: "entity.minecraft.phantom",
    navigation: &navigation::HEAVY_GROUND,
    max_health: 20.,
    width: 0.9_f32 as f64,
    height: 0.5,
    eye_height: 0.175_f32 as f64,
    speed: 0.7,
    follow_range: 16.,
    hostile: Some(hostile::Hostile {
        burns_in_daylight: true,
        melee: None,
        ..endermite::hostile(6., 5)
    }),
    sounds: &MobSounds {
        noises: |_| &Noises::NEUTRAL,
        ..sounds!("phantom", BLOCK)
    },
    hooks: MobHooks {
        monster_rules: MonsterRules::Exempt,
        alights: true,
        comfort: Some(Comfort::Anywhere),
        lit_spawner: true,
        flight: Some(FlightGoal::Swoop),
        wingbeat: Some(Wingbeat::Timed(|mob| {
            let phase = mob.ticks.wrapping_add((mob.id as u32).wrapping_mul(3));
            phase.is_multiple_of(25)
        })),
        metadata: Some(|mob, values| values.push((16, EntityData::VarInt(mob.variant.into())))),
        scale: Some(|mob| 1. + f32::from(mob.variant) * 0.15),
        read_field: Some(|mob, key, tag| {
            if key != "size" {
                return false;
            }
            mob.variant = tag.as_int().unwrap_or_default().clamp(0, 64) as u8;
            true
        }),
        write_fields: Some(|mob, nbt| {
            nbt.insert("size", i32::from(mob.variant));
        }),
        ..MobHooks::DEFAULT
    },
    ..endermite::SILVERFISH
};
