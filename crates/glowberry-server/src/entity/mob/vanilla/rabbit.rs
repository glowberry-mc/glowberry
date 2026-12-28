//! A litter takes its first member's coat, even across a biome boundary.
use super::*;
use glowberry_features::random::{Bits, Random};

pub const NAME: &str = "minecraft:rabbit";
/// The second state byte holds the wait for the next hop and, above it, how
/// many more ticks it paddles.
pub const HOP_WAIT: u8 = 15;
pub const STROKE: u8 = 16;
const STROKES: u8 = 15 * STROKE;

pub fn delay(mob: &Mob) -> i32 {
    let [a, b, c, d, _] = mob.goals.0;
    i32::from_le_bytes([a, b, c, d])
}

pub fn set_delay(mob: &mut Mob, ticks: i32) {
    mob.goals.0[..4].copy_from_slice(&ticks.to_le_bytes());
}

pub fn coat(biome: u16, roll: i32) -> u8 {
    if tags::worldgen_biome::SPAWNS_WHITE_RABBITS.contains(biome) {
        if roll < 80 { 1 } else { 3 }
    } else if tags::worldgen_biome::SPAWNS_GOLD_RABBITS.contains(biome) {
        4
    } else {
        match roll {
            0..50 => 0,
            50..90 => 5,
            _ => 2,
        }
    }
}

pub fn litter<B: Bits>(mob: &mut Mob, biome: u16, first: &mut Option<u8>, rng: &mut Random<B>) {
    // Both rolls still advance the shared stream for every subsequent baby.
    let variant = coat(biome, rng.below(100));
    if first.is_some() {
        rng.next_f32();
        mob.set_age(BABY_AGE);
    }
    mob.variant = *first.get_or_insert(variant);
}

pub fn offspring(first: &Mob, second: &Mob, biome: u16, rng: &mut Rng) -> u8 {
    if rng.below(20) == 0 {
        coat(biome, rng.below(100) as i32)
    } else if rng.below(2) == 0 {
        first.variant
    } else {
        second.variant
    }
}

pub(super) static RABBIT: MobType = MobType {
    attributes: &[(Attribute::AttackDamage, 3.), TEMPT_RANGE],
    translation: "entity.minecraft.rabbit",
    max_health: 3.,
    width: 0.49_f32 as f64,
    height: 0.6_f32 as f64,
    eye_height: 0.59_f32 as f64,
    speed: 0.3_f32 as f64,
    navigation: &navigation::FARM_GROUND,
    follow_range: 16.,
    panic_speed: 2.2,
    tempt_speed: 1.,
    hostile: None,
    natural_spawn: Some(NaturalSpawn::Animal {
        ground_tag: tags::block::RABBITS_SPAWNABLE_ON,
    }),
    breeding: Some(Breeding {
        baby_width: 0.24_f32 as f64,
        baby_height: 0.4_f32 as f64,
        baby_eye_height: 0.39_f32 as f64,
        follow_speed: 1.,
        offspring: |child, first, second, biome, rng| {
            child.variant = offspring(first, second, biome, rng)
        },
        eating_sound: None,
    }),
    food: Some(tags::item::RABBIT_FOOD),
    tempt_item: None,
    tracking_range: 128.,
    riding: &Riding::ANIMAL,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0; 5],
    sounds: &sounds!("rabbit", BLOCK),
    hooks: MobHooks {
        land_stroll: LandStroll::Climb,
        goal: Some(crate::game::Game::rabbit_goal),
        prepare_step: Some(crate::game::Game::rabbit_jump),
        stroke: Some(|mob, asked| {
            let landed = mob.on_ground && mob.state[1] & !HOP_WAIT != 0;
            if landed {
                // It gathers itself first.
                mob.state[1] &= HOP_WAIT;
            } else if asked {
                mob.state[1] = mob.state[1] & HOP_WAIT | STROKES;
            }
            mob.state[1] & !HOP_WAIT != 0
        }),
        spring: Some(0.2_f32 as f64),
        item_components: &[MobComponent(
            "minecraft:rabbit/variant",
            "RabbitType",
            |mob| i32::from(mob.variant),
            |mob, value| {
                if matches!(value, 0..=5 | 99) {
                    mob.variant = value as u8;
                }
            },
        )],
        generated_litter: Some(litter),
        natural_litter: Some(litter),
        adjacent_visits: true,
        // In flight a hop can clear the node from above. A low approach
        // keeps accelerating until the feet touch the ground.
        airborne_waypoint: Some(|mob, node| {
            let [x, y, z] = mob.pos;
            x.floor() as i32 == node.x && z.floor() as i32 == node.z && y >= f64::from(node.y) + 0.5
        }),
        scaled_attributes: &[
            (
                "minecraft:armor",
                |mob| if mob.variant == 99 { 8. } else { 0. },
            ),
            ("minecraft:attack_damage", |mob| {
                if mob.variant == 99 { 8. } else { 3. }
            }),
        ],
        stroll_speed: Some(0.6),
        voice_volume: 0.4,
        metadata: Some(|mob, values| values.push((18, EntityData::VarInt(mob.variant.into())))),
        read_field: Some(|mob, key, value| {
            let Some(n) = value.as_int() else {
                return false;
            };
            match key {
                "RabbitType" => {
                    mob.variant = match n {
                        0..=5 | 99 => n as u8,
                        _ => 0,
                    }
                }
                "MoreCarrotTicks" => set_delay(mob, n),
                _ => return false,
            }
            true
        }),
        write_fields: Some(|mob, data| {
            data.insert("RabbitType", i32::from(mob.variant));
            data.insert("MoreCarrotTicks", delay(mob));
        }),
        ..MobHooks::DEFAULT
    },
};
