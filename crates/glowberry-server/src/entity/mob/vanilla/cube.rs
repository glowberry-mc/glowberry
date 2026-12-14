use super::*;
use hostile::{Despawn, Hostile, Loot, PlayerTargeting};

/// The five state bytes: the size, grounded goal updates to wait, ticks until
/// it picks a new heading to wander along, and that heading in whole
/// degrees (a u16 whose top bit says whether it stood on the ground last
/// tick, as vanilla saves it).
const WAS_ON_GROUND: u16 = 0x8000;
const MAX_SIZE: i32 = 127;
/// Each piece takes the next corner, a quarter of the parent's width out.
const SPLIT_CORNERS: [[f32; 2]; 4] = [[-0.25, -0.25], [0.25, -0.25], [-0.25, 0.25], [0.25, 0.25]];

const SLIME_LOOT: Loot = Loot {
    common: "slime_ball",
    count: (0, 2),
    secondary: None,
    player_bonus: None,
    rare: &[],
    cooked: None,
};

const STATS: [ScaledAttribute; 3] = [
    ("minecraft:attack_damage", |mob| f64::from(size(mob))),
    ("minecraft:movement_speed", |mob| {
        f64::from(0.2_f32 + 0.1_f32 * size(mob) as f32)
    }),
    ("minecraft:max_health", |mob| f64::from(size(mob).pow(2))),
];

const SLIME_HOP: Hop = Hop {
    delay_factor: 1,
    jump_per_size: 0.0,
    lava_jump: None,
    smallest_attacker: 2,
    damage_bonus: 0.0,
    jump: [
        "minecraft:entity.slime.jump_small",
        "minecraft:entity.slime.jump",
    ],
    land: [
        "minecraft:entity.slime.squish_small",
        "minecraft:entity.slime.squish",
    ],
};

const MAGMA_HOP: Hop = Hop {
    delay_factor: 4,
    jump_per_size: 0.1,
    lava_jump: Some((0.22, 0.05)),
    smallest_attacker: 1,
    damage_bonus: 2.0,
    jump: ["minecraft:entity.magma_cube.jump"; 2],
    land: [
        "minecraft:entity.magma_cube.squish_small",
        "minecraft:entity.magma_cube.squish",
    ],
};

pub(super) const SLIME: MobType = MobType {
    riding: &Riding {
        height: |mob| mob.dimensions()[1] - 0.015625,
        ..Riding::DEFAULT
    },
    translation: "entity.minecraft.slime",
    // Size 1 defaults. The scaled attributes are derived from the size byte.
    max_health: 1.0,
    width: 0.52_f32 as f64,
    height: 0.52_f32 as f64,
    eye_height: 0.325_f32 as f64,
    speed: (0.2_f32 + 0.1_f32) as f64,
    navigation: &navigation::FARM_GROUND,
    follow_range: 16.0,
    panic_speed: 0.0,
    tempt_speed: 0.0,
    breeding: None,
    hostile: Some(Hostile {
        targeting: PlayerTargeting {
            search_interval: 5,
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
        experience: 1,
        loot: Some(SLIME_LOOT),
    }),
    natural_spawn: Some(NaturalSpawn::Slime),
    food: None,
    tempt_item: None,
    tracking_range: 128.0,
    fall_damage: true,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [1, 0, 0, 0, 0],
    loot: None,
    sounds: &sounds!("slime"),
    hooks: MobHooks {
        scaled_attributes: &STATS,
        metadata: Some(|mob, values| values.push((18, EntityData::VarInt(size(mob))))),
        read_field: Some(|mob, key, value| match key {
            "Size" => {
                let saved = value.as_int().unwrap_or(0);
                set_size_byte(mob, saved.saturating_add(1));
                true
            }
            "wasOnGround" => {
                set_was_on_ground(mob, value.as_byte().unwrap_or(0) != 0);
                true
            }
            _ => false,
        }),
        write_fields: Some(|mob, nbt| {
            nbt.insert("Size", size(mob) - 1);
            nbt.insert("wasOnGround", was_on_ground(mob));
        }),
        sound: Some(|mob, action| match action {
            MobSound::Hurt if size(mob) == 1 => "minecraft:entity.slime.hurt_small",
            MobSound::Death if size(mob) == 1 => "minecraft:entity.slime.death_small",
            MobSound::Hurt | MobSound::Death => mob.ty.sounds.get(action),
            _ => "",
        }),
        attack: Some(AttackGoal::Hop(&SLIME_HOP)),
        loot_condition: Some(|mob| size(mob) == 1),
        experience: Some(|mob, _| size(mob)),
        scale: Some(|mob| size(mob) as f32),
        // A cube is checked for room as if it were a size 4.
        spawn_scale: 4.0,
        split: Some(Split {
            count: |mob, rng| {
                if size(mob) > 1 {
                    rng.between(2, SPLIT_CORNERS.len() as i64) as u8
                } else {
                    0
                }
            },
            child: split_child,
        }),
        ..MobHooks::DEFAULT
    },
};

pub(super) const MAGMA_CUBE: MobType = MobType {
    riding: &Riding::DEFAULT,
    translation: "entity.minecraft.magma_cube",
    hostile: Some(Hostile {
        armour: 3.0,
        loot: Some(Loot {
            common: "magma_cream",
            count: (-2, 1),
            ..SLIME_LOOT
        }),
        ..SLIME.hostile.unwrap()
    }),
    natural_spawn: Some(NaturalSpawn::AnyLightMonster),
    sounds: &sounds!("magma_cube"),
    hooks: MobHooks {
        scaled_attributes: &[
            STATS[0],
            STATS[1],
            STATS[2],
            ("minecraft:armor", |mob| f64::from(size(mob) * 3)),
        ],
        sound: Some(|mob, action| match action {
            MobSound::Hurt if size(mob) == 1 => "minecraft:entity.magma_cube.hurt_small",
            MobSound::Death if size(mob) == 1 => "minecraft:entity.magma_cube.death_small",
            MobSound::Hurt | MobSound::Death => mob.ty.sounds.get(action),
            _ => "",
        }),
        attack: Some(AttackGoal::Hop(&MAGMA_HOP)),
        loot_condition: Some(|mob| size(mob) > 1),
        fire_immune: true,
        ..SLIME.hooks
    },
    ..SLIME
};

pub fn size(mob: &Mob) -> i32 {
    i32::from(mob.state[0])
}

fn set_size_byte(mob: &mut Mob, size: i32) {
    mob.state[0] = size.clamp(1, MAX_SIZE) as u8;
    mob.sync.dirty = true;
}

fn set_size(mob: &mut Mob, new_size: i32) {
    set_size_byte(mob, new_size);
    mob.health = mob
        .attribute("minecraft:max_health", 1.0)
        .clamp(1.0, 1024.0) as f32;
}

/// Each of 1, 2 and 4 has one ticket. Regional difficulty can promote a roll by one step.
pub fn roll_size(mob: &mut Mob, difficulty: f32, random: &mut FeatureRandom) {
    let mut exponent = random.below(3);
    if exponent < 2 && random.next_f32() < 0.5 * difficulty {
        exponent += 1;
    }
    set_size(mob, 1 << exponent);
}

impl Hop {
    pub fn next_jump_delay(&self, rng: &mut Rng, aggressive: bool) -> u8 {
        let delay = (rng.below(20) + 10) as u8 * self.delay_factor;
        if aggressive { delay / 3 } else { delay }
    }

    pub fn bite(&self, mob: &Mob) -> Option<f32> {
        (size(mob) >= self.smallest_attacker)
            .then(|| mob.attribute("minecraft:attack_damage", 0.0) as f32 + self.damage_bonus)
    }
}

pub fn jump_pitch(size: i32, rng: &mut Rng) -> f32 {
    let scale = if size == 1 { 1.4 } else { 0.8 };
    scale * (1.0 + (rng.next_f32() - rng.next_f32()) * 0.2)
}

pub fn jump_delay(mob: &Mob) -> u8 {
    mob.state[1]
}

pub fn set_jump_delay(mob: &mut Mob, ticks: u8) {
    mob.state[1] = ticks;
}

pub fn wander_timer(mob: &Mob) -> u8 {
    mob.state[2]
}

pub fn set_wander_timer(mob: &mut Mob, ticks: u8) {
    mob.state[2] = ticks;
}

fn heading_bits(mob: &Mob) -> u16 {
    u16::from_ne_bytes([mob.state[3], mob.state[4]])
}

fn set_heading_bits(mob: &mut Mob, bits: u16) {
    [mob.state[3], mob.state[4]] = bits.to_ne_bytes();
}

pub fn heading_degrees(mob: &Mob) -> u16 {
    heading_bits(mob) & !WAS_ON_GROUND
}

pub fn set_heading_degrees(mob: &mut Mob, degrees: u16) {
    let bits = heading_bits(mob) & WAS_ON_GROUND | degrees & !WAS_ON_GROUND;
    set_heading_bits(mob, bits);
}

pub fn was_on_ground(mob: &Mob) -> bool {
    heading_bits(mob) & WAS_ON_GROUND != 0
}

pub fn set_was_on_ground(mob: &mut Mob, grounded: bool) {
    let bits = heading_bits(mob) & !WAS_ON_GROUND | if grounded { WAS_ON_GROUND } else { 0 };
    set_heading_bits(mob, bits);
}

/// The pieces sit around the dead cube's middle and start at full health.
fn split_child(parent: &Mob, child: &mut Mob, index: u8, rng: &mut Rng) {
    let width = parent.dimensions()[0] as f32;
    let [x, z] = SPLIT_CORNERS[usize::from(index)].map(|fraction| f64::from(fraction * width));
    child.pos = [parent.pos[0] + x, parent.pos[1] + 0.5, parent.pos[2] + z];
    set_size(child, size(parent) / 2);
    child.yaw = rng.next_f32() * 360.0;
    child.head_yaw = child.yaw;
    child.no_ai = parent.no_ai;
    child.flags = MobFlags::new(parent.flags.invulnerable(), false);
    // A name, its visibility and persistence carry over.
    if let Some(parent_extra) = &parent.extra {
        for key in ["CustomName", "CustomNameVisible", "PersistenceRequired"] {
            if let Some(value) = parent_extra.get(key) {
                Arc::make_mut(child.extra.get_or_insert_with(Default::default))
                    .insert(key, value.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::mob::test_type;

    fn cube(size: i32) -> Mob {
        let mut mob = Mob::new(test_type("minecraft:magma_cube"), 1, [10.0, 70.0, 10.0]);
        set_size(&mut mob, size);
        mob
    }

    #[test]
    fn slimes_split_twice_then_drop_slimeballs() {
        use crate::loot::{mob_drops, mob_experience};

        let ty = test_type("minecraft:slime");
        let mut rng = Rng::seeded(42);
        let mut parent = Mob::new(ty, 1, [0.0; 3]);
        set_size(&mut parent, 4);
        let split = parent.ty.hooks.split.as_ref().unwrap();
        for expected in [4, 2, 1] {
            parent.player_damage_ticks = 100;
            assert_eq!(size(&parent), expected);
            assert_eq!(parent.health, (expected * expected) as f32);
            assert_eq!(parent.attribute("minecraft:armor", 0.0), 0.0);
            assert_eq!(mob_experience(&parent, &mut rng), expected);
            assert_eq!(
                SLIME_HOP.bite(&parent),
                (expected > 1).then_some(expected as f32)
            );
            if expected == 1 {
                break;
            }
            let count = (split.count)(&parent, &mut rng);
            assert!((2..=4).contains(&count));
            assert_eq!(mob_drops(&parent, 3, &mut rng).count(), 0);
            let mut child = Mob::new(ty, 2, parent.pos);
            (split.child)(&parent, &mut child, count - 1, &mut rng);
            parent = child;
        }
        assert_eq!((split.count)(&parent, &mut rng), 0);
        for looting in [0, 3] {
            let mut highest = 0;
            for _ in 0..128 {
                for stack in mob_drops(&parent, looting, &mut rng) {
                    assert_eq!(stack.item().name(), "minecraft:slime_ball");
                    highest = highest.max(stack.count());
                }
            }
            assert_eq!(highest, 2 + i32::from(looting));
        }
    }

    #[test]
    fn slime_size_precedes_the_health_limit_when_loading() {
        use saved::StoredEntity;

        let registry = MobRegistry::vanilla();
        let mut nbt = Compound::new()
            .with("Size", 3)
            .with("Health", 7.0_f32)
            .with("wasOnGround", true);
        let Some(StoredEntity::Mob(slime)) =
            saved::summoned("minecraft:slime", [0.0; 3], 1, &mut nbt, &registry)
        else {
            panic!("slime was not registered")
        };
        assert_eq!(slime.health, 7.0);
        assert!(slime.extra.is_none());
        let saved = StoredEntity::Mob(slime).into_nbt().unwrap();
        assert_eq!(saved.int("Size"), Some(3));
        assert_eq!(saved.bool("wasOnGround"), Some(true));
        let StoredEntity::Mob(loaded) =
            StoredEntity::read_counting(saved, &registry, &mut Default::default()).unwrap()
        else {
            panic!("slime stayed dormant")
        };
        assert!(loaded.extra.is_none());
        assert_eq!(size(&loaded), 4);
        assert_eq!(loaded.health, 7.0);
        assert_eq!(loaded.attribute("minecraft:max_health", 0.0), 16.0);
        assert_eq!(SLIME_HOP.bite(&loaded), Some(4.0));
    }

    #[test]
    fn size_sets_vanilla_stats_and_survives_saving() {
        let mob = cube(4);
        assert_eq!(mob.health, 16.0);
        assert_eq!(mob.attribute("minecraft:armor", 0.0), 12.0);
        assert_eq!(mob.attribute("minecraft:attack_damage", 0.0), 4.0);
        assert_eq!(MAGMA_HOP.bite(&mob), Some(6.0));
        assert!((mob.speed() - f64::from(0.2_f32 + 0.1_f32 * 4.0)).abs() < 1.0e-9);
        // The box scales with the size, as the client draws it.
        assert!((mob.dimensions()[0] - f64::from(0.52_f32 * 4.0)).abs() < 1.0e-6);

        let saved = saved::StoredEntity::Mob(mob).into_nbt().unwrap();
        assert_eq!(saved.int("Size"), Some(3));
        assert_eq!(saved.bool("wasOnGround"), Some(false));
        let registry = MobRegistry::vanilla();
        let again =
            saved::StoredEntity::read_counting(saved, &registry, &mut Default::default()).unwrap();
        let saved::StoredEntity::Mob(again) = again else {
            panic!("magma cube stayed dormant")
        };
        assert_eq!(size(&again), 4);
        assert_eq!(again.health, 16.0);
        assert_eq!(again.attribute("minecraft:max_health", 0.0), 16.0);
    }

    #[test]
    fn a_dead_cube_leaves_two_to_four_halves_around_it() {
        let parent = cube(4);
        let split = parent.ty.hooks.split.as_ref().unwrap();
        let mut rng = Rng::seeded(3);
        let mut seen = [false; 5];
        let reach = f64::from(0.52_f32);
        let corners = [
            [10.0 - reach, 70.5, 10.0 - reach],
            [10.0 + reach, 70.5, 10.0 - reach],
            [10.0 - reach, 70.5, 10.0 + reach],
            [10.0 + reach, 70.5, 10.0 + reach],
        ];
        for _ in 0..200 {
            let count = (split.count)(&parent, &mut rng);
            seen[usize::from(count)] = true;
            for index in 0..count {
                let mut piece = Mob::new(test_type("minecraft:magma_cube"), 2, parent.pos);
                (split.child)(&parent, &mut piece, index, &mut rng);
                assert_eq!(size(&piece), 2);
                assert_eq!(piece.health, 4.0);
                assert_eq!(piece.pos, corners[usize::from(index)]);
            }
        }
        assert_eq!(seen, [false, false, true, true, true]);
        // The smallest doesn't split.
        assert_eq!((split.count)(&cube(1), &mut rng), 0);
    }

    #[test]
    fn jumps_wait_four_times_as_long_as_a_slime_and_a_third_when_chasing() {
        let mut rng = Rng::seeded(11);
        let (mut calm, mut chasing) = ((u8::MAX, 0), (u8::MAX, 0));
        for _ in 0..5000 {
            let delay = MAGMA_HOP.next_jump_delay(&mut rng, false);
            calm = (calm.0.min(delay), calm.1.max(delay));
            let delay = MAGMA_HOP.next_jump_delay(&mut rng, true);
            chasing = (chasing.0.min(delay), chasing.1.max(delay));
        }
        assert_eq!(calm, (40, 116));
        assert_eq!(chasing, (13, 38));
    }

    #[test]
    fn dropping_cream_needs_more_than_the_smallest_size() {
        let mut rng = Rng::seeded(5);
        let (small, big) = (cube(1), cube(2));
        let mut creams = 0;
        for _ in 0..1000 {
            assert_eq!(crate::loot::mob_drops(&small, 0, &mut rng).count(), 0);
            creams += crate::loot::mob_drops(&big, 0, &mut rng).count();
        }
        // Only a roll of 1 out of -2..=1 leaves any.
        assert!((150..=350).contains(&creams), "{creams} stacks");
    }
}
