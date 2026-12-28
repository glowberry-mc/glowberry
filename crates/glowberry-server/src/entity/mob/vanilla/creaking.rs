//! Only a heart-bound creaking needs a saved position.
use super::*;
pub const NAME: &str = "minecraft:creaking";

pub fn home(mob: &Mob) -> Option<BlockPos> {
    mob.data::<i64>().copied().map(BlockPos::from_packed)
}

pub(super) static CREAKING: MobType = MobType {
    attributes: &[(Attribute::StepHeight, 1.0625)],
    translation: "entity.minecraft.creaking",
    width: 0.9_f32 as f64,
    height: 2.7_f32 as f64,
    eye_height: 2.3_f32 as f64,
    max_health: 1.,
    follow_range: 32.,
    speed: 0.4_f32 as f64,
    hostile: Some(endermite::hostile(3., 0)),
    sounds: &sounds!("creaking"),
    hooks: MobHooks {
        land_stroll: LandStroll::Roam,
        stroll_interval: 12,
        alert: true,
        persistent: Some(|mob| home(mob).is_some()),
        metadata: Some(|mob, values| {
            values.extend([
                (16, EntityData::Bool(mob.state[0] == 0)),
                (17, EntityData::Bool(mob.state[1] != 0)),
                (18, EntityData::Bool(mob.state[3] != 0)),
                (19, EntityData::OptionalBlockPos(home(mob))),
            ]);
        }),
        read_field: Some(|mob, key, tag| {
            if key == "home_pos"
                && let Some(pos) = bee::position(tag)
            {
                mob.data = Some(Box::new(pos.packed()));
                return true;
            }
            false
        }),
        write_fields: Some(|mob, nbt| {
            if let Some(pos) = home(mob) {
                nbt.insert("home_pos", bee::coordinates(pos));
            }
        }),
        ..MobHooks::DEFAULT
    },
    ..endermite::SILVERFISH
};
