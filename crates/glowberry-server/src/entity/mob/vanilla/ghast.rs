//! Ghasts keep their charge and blast power inline. Only active flight needs a waypoint.

use super::*;
use hostile::{Despawn, Hostile, PlayerTargeting};

pub const NAME: &str = "minecraft:ghast";

#[derive(Clone)]
pub struct Flight {
    pub destination: [f64; 3],
    pub next_push: u8,
}

pub(super) static GHAST: MobType = MobType {
    riding: &Riding {
        height: |_| 4.0625,
        ..Riding::DEFAULT
    },
    translation: "entity.minecraft.ghast",
    max_health: 10.0,
    width: 4.0,
    height: 4.0,
    eye_height: 2.6_f32 as f64,
    speed: 0.0,
    navigation: &navigation::FARM_GROUND,
    follow_range: 100.0,
    panic_speed: 0.0,
    tempt_speed: 0.0,
    breeding: None,
    hostile: Some(Hostile {
        targeting: PlayerTargeting {
            search_interval: 10,
            unseen_updates: 30,
            disguise: None,
        },
        despawn: Despawn::MONSTER,
        melee: None,
        ranged: None,
        burns_in_daylight: false,
        water_breathing: false,
        baby: None,
        armour: 0.0,
        experience: 5,
        loot: None,
    }),
    natural_spawn: Some(NaturalSpawn::Ghast),
    food: None,
    tempt_item: None,
    tracking_range: 160.0,
    fall_damage: false,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [1, 0, 0, 0, 0],
    loot: None,
    sounds: &MobSounds {
        ambient: "minecraft:entity.ghast.ambient",
        hurt: "minecraft:entity.ghast.hurt",
        death: "minecraft:entity.ghast.death",
        step: "",
    },
    hooks: MobHooks {
        metadata: Some(|mob, values| {
            values.push((16, EntityData::Bool(charge(mob) > 10)));
        }),
        read_field: Some(|mob, key, value| {
            if key != "ExplosionPower" {
                return false;
            }
            if let Some(power) = value.as_int() {
                mob.state[0] = power as u8;
            }
            true
        }),
        write_fields: Some(|mob, nbt| {
            nbt.insert("ExplosionPower", blast_power(mob));
        }),
        flight: Some(FlightGoal::Drift),
        fire_immune: true,
        attack: Some(AttackGoal::LargeFireball),
        drops: Some(drops),
        ..MobHooks::DEFAULT
    },
};

pub fn blast_power(mob: &Mob) -> i8 {
    mob.state[0] as i8
}

pub fn charge(mob: &Mob) -> i8 {
    mob.state[1] as i8
}

pub fn set_charge(mob: &mut Mob, ticks: i8) {
    mob.sync.dirty |= (charge(mob) > 10) != (ticks > 10);
    mob.state[1] = ticks as u8;
}

fn drops(_: &Mob, looting: u8, rng: &mut Rng) -> SmallVec<[ItemStack; 4]> {
    [("ghast_tear", 2), ("gunpowder", 3)]
        .into_iter()
        .map(|(name, bound)| {
            let count =
                rng.below(bound) as i32 + (rng.next_f32() * f32::from(looting)).round() as i32;
            farm_stack(name, count)
        })
        .collect()
}
