use super::*;
use crate::loot::farm_stack;
use hostile::{Despawn, Hostile, PlayerTargeting};

/// The five state bytes: the size, ticks until the next jump, ticks until
/// it picks a new heading to wander along, and that heading in whole
/// degrees (a u16 whose top bit says whether it stood on the ground last
/// tick, as vanilla saves it).
const WAS_ON_GROUND: u16 = 0x8000;
/// Jumps wait a random 10 to 29 ticks, four times that for magma cubes.
const JUMP_DELAY_FACTOR: u32 = 4;
const MAX_SIZE: i32 = 127;
/// Attack damage it deals on top of its attribute.
const BITE: f32 = 2.0;
/// Each piece takes the next corner, a quarter of the parent's width out.
const SPLIT_CORNERS: [[f32; 2]; 4] = [[-0.25, -0.25], [0.25, -0.25], [-0.25, 0.25], [0.25, 0.25]];

pub(super) static MAGMA_CUBE: MobType = MobType {
    translation: "entity.minecraft.magma_cube",
    // These are the size 1 values. Other sizes save their own attributes.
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
        armour: 3.0,
        experience: 1,
        loot: None,
    }),
    natural_spawn: Some(NaturalSpawn::AnyLightMonster),
    food: None,
    tempt_item: None,
    tracking_range: 128.0,
    fall_damage: true,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [1, 0, 0, 0, 0],
    loot: None,
    sounds: &MobSounds {
        ambient: "",
        hurt: "minecraft:entity.magma_cube.hurt",
        death: "minecraft:entity.magma_cube.death",
        step: "",
    },
    hooks: MobHooks {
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
        summoned: Some(|mob, nbt, rng| {
            if nbt.contains("Size") {
                // A saved size without saved attributes still needs its stats.
                if !nbt.contains("attributes") {
                    set_size(mob, size(mob), !nbt.contains("Health"));
                }
            } else {
                set_size(mob, random_size(rng), true);
            }
        }),
        sound: Some(|mob, action| match (action, size(mob) <= 1) {
            (MobSound::Hurt, false) => "minecraft:entity.magma_cube.hurt",
            (MobSound::Hurt, true) => "minecraft:entity.magma_cube.hurt_small",
            (MobSound::Death, false) => "minecraft:entity.magma_cube.death",
            (MobSound::Death, true) => "minecraft:entity.magma_cube.death_small",
            _ => "",
        }),
        fire_immune: true,
        attack: Some(AttackGoal::Hop),
        drops: Some(drops),
        experience: Some(size),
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

pub fn size(mob: &Mob) -> i32 {
    i32::from(mob.state[0])
}

fn set_size_byte(mob: &mut Mob, size: i32) {
    mob.state[0] = size.clamp(1, MAX_SIZE) as u8;
    mob.sync.dirty = true;
}

/// Makes it `size` big, with the health, speed, bite and armour that go
/// with it, saved as attributes the way vanilla does.
pub fn set_size(mob: &mut Mob, size: i32, heal: bool) {
    set_size_byte(mob, size);
    let size = self::size(mob);
    mob.set_attribute("minecraft:max_health", f64::from(size * size));
    mob.set_attribute(
        "minecraft:movement_speed",
        f64::from(0.2_f32 + 0.1_f32 * size as f32),
    );
    mob.set_attribute("minecraft:attack_damage", f64::from(size));
    mob.set_attribute("minecraft:armor", f64::from(size * 3));
    if heal {
        mob.health = (size * size) as f32;
    }
}

/// A size of 1, 2 or 4. Vanilla nudges it up for higher local difficulty,
/// which Glowberry doesn't track, so this is its unnudged spread.
pub fn random_size(rng: &mut Rng) -> i32 {
    let scale = rng.below(3);
    if scale < 2 {
        rng.next_f32();
    }
    1 << scale
}

/// Ticks of waiting between jumps. Drawn when one starts.
pub fn next_jump_delay(rng: &mut Rng, aggressive: bool) -> u8 {
    let delay = (rng.below(20) + 10) * JUMP_DELAY_FACTOR;
    (if aggressive { delay / 3 } else { delay }) as u8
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

/// How hard it bites a player it touches.
pub fn bite(mob: &Mob) -> f32 {
    mob.attribute("minecraft:attack_damage", f64::from(size(mob))) as f32 + BITE
}

/// Magma cream from anything bigger than the smallest, between none and
/// one, and up to one more per level of looting.
fn drops(mob: &Mob, looting: u8, rng: &mut Rng) -> SmallVec<[ItemStack; 4]> {
    let mut stacks = SmallVec::new();
    if size(mob) >= 2 {
        let bonus = (rng.next_f32() * f32::from(looting)).round() as i32;
        stacks.push(farm_stack("magma_cream", rng.between(-2, 1) as i32 + bonus));
    }
    stacks
}

/// The pieces sit around the dead cube's middle and start at full health.
fn split_child(parent: &Mob, child: &mut Mob, index: u8, rng: &mut Rng) {
    let width = parent.dimensions()[0] as f32;
    let [x, z] = SPLIT_CORNERS[usize::from(index)].map(|fraction| f64::from(fraction * width));
    child.pos = [parent.pos[0] + x, parent.pos[1] + 0.5, parent.pos[2] + z];
    set_size(child, size(parent) / 2, true);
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
        set_size(&mut mob, size, true);
        mob
    }

    #[test]
    fn size_sets_vanilla_stats_and_survives_saving() {
        let mob = cube(4);
        assert_eq!(mob.health, 16.0);
        assert_eq!(mob.attribute("minecraft:armor", 0.0), 12.0);
        assert_eq!(mob.attribute("minecraft:attack_damage", 0.0), 4.0);
        assert_eq!(bite(&mob), 6.0);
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
            let delay = next_jump_delay(&mut rng, false);
            calm = (calm.0.min(delay), calm.1.max(delay));
            let delay = next_jump_delay(&mut rng, true);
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
            assert!(drops(&small, 0, &mut rng).is_empty());
            creams += drops(&big, 0, &mut rng)
                .iter()
                .filter(|stack| stack.count() > 0)
                .count();
        }
        // Only a roll of 1 out of -2..=1 leaves any.
        assert!((150..=350).contains(&creams), "{creams} stacks");
    }
}
