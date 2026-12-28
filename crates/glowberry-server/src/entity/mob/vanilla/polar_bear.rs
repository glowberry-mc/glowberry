//! A polar bear at rest owns no heap. One that is after somebody takes a
//! record, and keeps its anger in vanilla's fields.

use super::*;

pub const NAME: &str = "minecraft:polar_bear";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Act {
    Idle,
    Attack,
    Stroll,
}

/// The bytes of `Mob::state`.
const STANDING: usize = 0;
const ACT: usize = 1;

pub fn stands(mob: &Mob) -> bool {
    mob.state[STANDING] != 0
}

/// Rears up, or comes back down on all fours.
pub fn rear(mob: &mut Mob, up: bool) {
    mob.sync.dirty |= stands(mob) != up;
    mob.state[STANDING] = up.into();
}

pub fn act(mob: &Mob) -> Act {
    match mob.state[ACT] {
        1 => Act::Attack,
        2 => Act::Stroll,
        _ => Act::Idle,
    }
}

pub fn begin(mob: &mut Mob, act: Act) {
    mob.state[ACT] = act as u8;
}

pub(super) static POLAR_BEAR: MobType = MobType {
    attributes: &[(Attribute::AttackDamage, 6.), TEMPT_RANGE],
    translation: "entity.minecraft.polar_bear",
    max_health: 30.,
    width: 1.4_f32 as f64,
    height: 1.4_f32 as f64,
    eye_height: 1.19_f32 as f64,
    speed: 0.25,
    navigation: &navigation::FARM_GROUND,
    follow_range: 20.,
    panic_speed: 2.,
    tempt_speed: 1.,
    hostile: None,
    natural_spawn: Some(NaturalSpawn::Animal {
        ground_tag: tags::block::ANIMALS_SPAWNABLE_ON,
    }),
    breeding: Some(Breeding {
        baby_width: 0.7_f32 as f64,
        baby_height: 0.7_f32 as f64,
        baby_eye_height: 0.34375,
        follow_speed: 1.25,
        offspring: |_, _, _, _, _| {},
        eating_sound: None,
    }),
    food: None,
    tempt_item: None,
    tracking_range: 160.,
    riding: &Riding::ANIMAL,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0; 5],
    sounds: &sounds!("polar_bear"),
    hooks: MobHooks {
        land_stroll: LandStroll::Level,
        snarls: true,
        water_drag: 0.98,
        flees_from: Some(tags::damage_type::PANIC_ENVIRONMENTAL_CAUSES),
        young_chance: 1.,
        other_ground: Some((
            tags::block::POLAR_BEARS_SPAWNABLE_ON_ALTERNATE,
            tags::worldgen_biome::POLAR_BEARS_SPAWN_ON_ALTERNATE_BLOCKS,
        )),
        spawns_in: Some(tags::block::POLAR_BEAR_IMMUNE_TO),
        // Its record of who hit it takes care of anger.
        neutral: Some(NeutralAnger {
            on_hit: Some(|_, _, _| {}),
            ..NeutralAnger::DEFAULT
        }),
        sound: Some(|mob, sound| match sound {
            MobSound::Ambient if mob.age < 0 => "minecraft:entity.polar_bear.ambient_baby",
            _ => mob.ty.sounds.get(sound),
        }),
        struck: Some(crate::game::Game::feud_struck),
        goal: Some(crate::game::Game::bear_goal),
        metadata: Some(|mob, values| values.push((18, EntityData::Bool(stands(mob))))),
        read_field: Some(|mob, key, value| {
            key == "anger_end_time" && *value == Tag::Long(-1) || feud::read(mob, key, value)
        }),
        write_fields: Some(|mob, nbt| {
            if anger(mob).is_none() {
                nbt.insert("anger_end_time", -1_i64);
            }
            feud::write(mob, nbt);
        }),
        edited: Some(feud::edited),
        dressed: Some(feud::tidy),
        ..MobHooks::DEFAULT
    },
};
