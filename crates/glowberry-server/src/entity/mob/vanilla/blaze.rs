use super::*;
use hostile::{Despawn, Hostile, Melee, PlayerTargeting};

/// What the blaze keeps in its five state bytes: the height above its
/// eyes it likes the target to stay under (a float, redrawn every 100
/// ticks), then a byte for whether it is charging and how long it has gone
/// without seeing its target.
const CHARGED: u8 = 0x80;
const UNSEEN: u8 = 0x7f;
const FIRST_OFFSET: f32 = 0.5;

pub(super) static BLAZE: MobType = MobType {
    attributes: &[],
    riding: &Riding::DEFAULT,
    translation: "entity.minecraft.blaze",
    max_health: 20.0,
    width: 0.6_f32 as f64,
    height: 1.8_f32 as f64,
    eye_height: (1.8_f32 * 0.85) as f64,
    speed: 0.23_f32 as f64,
    navigation: &navigation::Ground {
        costs: navigation::Costs::USUAL
            .with(&[navigation::Surface::Lava], 8)
            .with(&[navigation::Surface::Water], -1)
            .with(
                &[navigation::Surface::FireEdge, navigation::Surface::Burning],
                0,
            ),
        ..navigation::HEAVY_GROUND
    },
    follow_range: 48.0,
    panic_speed: 0.0,
    tempt_speed: 0.0,
    breeding: None,
    hostile: Some(Hostile {
        targeting: PlayerTargeting {
            search_interval: 5,
            unseen_updates: 30,
            disguise: None,
            min_range: 0.,
        },
        despawn: Despawn::MONSTER,
        // Only used within two blocks. Its attack goal does the swinging.
        melee: Some(Melee {
            damage: 6.0,
            speed: 1.0,
            interval: 20,
            reach: 0.0,
            raise_arms_after: 0,
        }),
        ranged: None,
        burns_in_daylight: false,
        baby: None,
        armour: 0.0,
        experience: 10,
    }),
    natural_spawn: Some(NaturalSpawn::AnyLightMonster),
    food: None,
    tempt_item: None,
    tracking_range: 128.0,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: {
        let [a, b, c, d] = FIRST_OFFSET.to_ne_bytes();
        [a, b, c, d, 0]
    },
    sounds: &MobSounds {
        ambient: "minecraft:entity.blaze.ambient",
        hurt: "minecraft:entity.blaze.hurt",
        death: "minecraft:entity.blaze.death",
        ..MobSounds::BLOCK
    },
    hooks: MobHooks {
        land_stroll: LandStroll::Climb,
        always_bright: true,
        metadata: Some(|mob, values| {
            values.push((16, EntityData::Byte(u8::from(is_charged(mob)))));
        }),
        before_tick: Some(glide),
        attack: Some(AttackGoal::Fireballs),
        fire_immune: true,
        water_sensitive: true,

        ..MobHooks::DEFAULT
    },
};

/// A blaze never falls fast: it sheds 40% of its descent each tick.
fn glide(mob: &mut Mob) -> Option<MobAction> {
    if !mob.on_ground && mob.vel[1] < 0.0 {
        mob.vel[1] *= 0.6;
    }
    None
}

pub fn is_charged(mob: &Mob) -> bool {
    mob.state[4] & CHARGED != 0
}

pub fn set_charged(mob: &mut Mob, charged: bool) {
    if is_charged(mob) != charged {
        mob.state[4] ^= CHARGED;
        mob.sync.dirty = true;
    }
}

/// How many ticks the target has been out of sight, up to a limit that is
/// well past the five the goal cares about.
pub fn unseen_ticks(mob: &Mob) -> u8 {
    mob.state[4] & UNSEEN
}

pub fn set_unseen_ticks(mob: &mut Mob, ticks: u8) {
    mob.state[4] = (mob.state[4] & CHARGED) | ticks.min(UNSEEN);
}

pub fn height_offset(mob: &Mob) -> f32 {
    f32::from_ne_bytes(*mob.state.first_chunk::<4>().unwrap())
}

pub fn set_height_offset(mob: &mut Mob, offset: f32) {
    mob.state[..4].copy_from_slice(&offset.to_ne_bytes());
}
