//! Only the roost flag persists. The other four bytes hold a nearby flight target.

use super::*;

pub const NAME: &str = "minecraft:bat";

pub(super) static BAT: MobType = MobType {
    attributes: &[],
    translation: "entity.minecraft.bat",
    max_health: 6.0,
    width: 0.5,
    height: 0.9_f32 as f64,
    eye_height: 0.45_f32 as f64,
    speed: 0.7,
    navigation: &navigation::HEAVY_GROUND,
    follow_range: 16.0,
    panic_speed: 0.0,
    tempt_speed: 0.0,
    breeding: None,
    hostile: None,
    natural_spawn: Some(NaturalSpawn::Bat),
    food: None,
    tempt_item: None,
    tracking_range: 80.0,
    riding: &Riding {
        despawn_when_far: Some(|_| true),
        ..Riding::DEFAULT
    },
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [1, 0, 0, 0, 0],
    sounds: &MobSounds {
        ambient: "minecraft:entity.bat.ambient",
        hurt: "minecraft:entity.bat.hurt",
        death: "minecraft:entity.bat.death",
        ..MobSounds::HUSHED
    },
    hooks: MobHooks {
        alights: true,
        spares_eggs: true,
        summoned: Some(|mob, tag, _, literal| {
            if literal && !tag.contains("BatFlags") {
                set_roosting(mob, false);
            }
        }),
        flight: Some(FlightGoal::Roost),
        wingbeat: Some(|mob, _| {
            (!roosting(mob) && mob.ticks.is_multiple_of(10)).then_some(Tread::Flap(None))
        }),
        pushable: false,
        pushes: false,
        voice_volume: 0.1,
        experience: Some(|_, _| 0),
        metadata: Some(|mob, values| values.push((16, EntityData::Byte(mob.state[0])))),
        read_field: Some(|mob, key, value| {
            if key != "BatFlags" {
                return false;
            }
            mob.state[0] = value.as_byte().unwrap_or_default() as u8;
            true
        }),
        write_fields: Some(|mob, nbt| {
            nbt.insert("BatFlags", mob.state[0] as i8);
        }),
        ..MobHooks::DEFAULT
    },
};

pub fn roosting(mob: &Mob) -> bool {
    mob.state[0] & 1 != 0
}

pub fn set_roosting(mob: &mut Mob, resting: bool) {
    mob.sync.dirty |= roosting(mob) != resting;
    mob.state[0] = (mob.state[0] & !1) | u8::from(resting);
}
