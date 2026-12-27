//! What a goat is up to and its two rests, before it next charges and before
//! it next leaps, fit in the five state bytes. Its horns and whether it
//! screams are its variant. A charge or a leap takes a record for as long as
//! it lasts.

use super::*;
use glowberry_features::random::{Bits, Random};
use glowberry_protocol::packets::{entity::EntityPose, play::ENTITY_POSE};

pub const NAME: &str = "minecraft:goat";

pub const SCREAMS: u8 = 1;
/// Horns it has lost.
pub const LEFT: u8 = 2;
pub const RIGHT: u8 = 4;
/// Growing up leaves an explicit attack base, even at the adult default.
const GROWN: u8 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Act {
    Idle,
    /// Walks up to somebody it has seen.
    Greet,
    /// Looks for somebody to charge on its next turn.
    Spoil,
    /// Walks to where its charge starts and lowers its head.
    RunUp,
    Charge,
    /// Done with its charge, but still on the run.
    Coast,
    /// Looks for somewhere to leap to on its next turn.
    Poise,
    Crouch,
    /// Has thought better of a leap.
    Balk,
    Leap,
    Landed,
}

impl Act {
    const ALL: [Self; 11] = [
        Self::Idle,
        Self::Greet,
        Self::Spoil,
        Self::RunUp,
        Self::Charge,
        Self::Coast,
        Self::Poise,
        Self::Crouch,
        Self::Balk,
        Self::Leap,
        Self::Landed,
    ];

    /// It lets a blow go until it is done.
    pub fn rams(self) -> bool {
        matches!(self, Self::RunUp | Self::Charge)
    }
}

const ACT: u8 = 0x0f;

pub fn act(mob: &Mob) -> Act {
    Act::ALL[usize::from(mob.state[0] & ACT)]
}

pub fn begin(mob: &mut Mob, act: Act, ticks: u8) {
    let before = stretched(mob);
    mob.state[0] = (mob.state[0] & !ACT) | act as u8;
    mob.state[1] = ticks;
    mob.sync.dirty |= stretched(mob) != before;
}

/// Whether others see it stretched out in a leap, all they see of what it does.
fn stretched(mob: &Mob) -> bool {
    matches!(act(mob), Act::Leap | Act::Landed) && timer(mob) == 0
}

/// Ticks left of what it is doing, or gone since a ram began.
pub fn timer(mob: &Mob) -> u8 {
    mob.state[1]
}

pub fn set_timer(mob: &mut Mob, ticks: u8) {
    mob.state[1] = ticks;
}

pub fn count_down(mob: &mut Mob) -> u8 {
    mob.state[1] = mob.state[1].saturating_sub(1);
    mob.state[1]
}

/// Turns until it can ram again. At one it saves as a rest of nothing.
pub fn ram_rest(mob: &Mob) -> u16 {
    u16::from_le_bytes([mob.state[2], mob.state[3]])
}

pub fn set_ram_rest(mob: &mut Mob, turns: u16) {
    mob.state[2..4].copy_from_slice(&turns.to_le_bytes());
}

const LONGEST: u16 = 0x0fff;

/// Turns until it can leap again, in twelve bits.
pub fn leap_rest(mob: &Mob) -> u16 {
    u16::from(mob.state[0] >> 4) << 8 | u16::from(mob.state[4])
}

pub fn set_leap_rest(mob: &mut Mob, turns: u16) {
    let turns = turns.min(LONGEST);
    mob.state[0] = (mob.state[0] & ACT) | ((turns >> 8) as u8) << 4;
    mob.state[4] = turns as u8;
}

pub fn screams(mob: &Mob) -> bool {
    mob.variant & SCREAMS != 0
}

pub fn horned(mob: &Mob) -> bool {
    mob.variant & (LEFT | RIGHT) != LEFT | RIGHT
}

/// Its noise, or a screaming one's.
macro_rules! noise {
    ($mob:expr, $name:literal) => {
        if crate::entity::mob::vanilla::goat::screams($mob) {
            concat!("minecraft:entity.goat.screaming.", $name)
        } else {
            concat!("minecraft:entity.goat.", $name)
        }
    };
}
pub(crate) use noise;

/// How a new goat comes: its rests, its voice and its horns.
fn settle<B: Bits>(mob: &mut Mob, rng: &mut Random<B>) {
    let leap = 601 + rng.below(601);
    set_leap_rest(mob, leap as u16);
    set_ram_rest(mob, (601 + rng.below(5401)) as u16);
    mob.variant = u8::from(rng.next_f64() < 0.02) * SCREAMS;
    if rng.next_f32() < 0.1 {
        mob.variant |= if rng.next_bool() { LEFT } else { RIGHT };
    }
}

/// The first of a group is always grown.
fn member<B: Bits>(mob: &mut Mob, _: u16, group: &mut Option<u8>, rng: &mut Random<B>) {
    settle(mob, rng);
    if group.replace(0).is_some() && rng.next_f32() <= 0.05 {
        mob.set_age(BABY_AGE);
    }
}

pub(super) static GOAT: MobType = MobType {
    attributes: &[(Attribute::AttackDamage, 2.), TEMPT_RANGE],
    translation: "entity.minecraft.goat",
    max_health: 10.,
    width: 0.9_f32 as f64,
    height: 1.3_f32 as f64,
    eye_height: 1.105_f32 as f64,
    speed: 0.2_f32 as f64,
    navigation: &navigation::Ground {
        costs: navigation::Costs::TIMID.with(&[navigation::Surface::AbovePowder], -1),
        ..navigation::FARM_GROUND
    },
    follow_range: 16.,
    panic_speed: 2.,
    tempt_speed: 1.25,
    hostile: None,
    natural_spawn: Some(NaturalSpawn::Animal {
        ground_tag: tags::block::GOATS_SPAWNABLE_ON,
    }),
    breeding: Some(Breeding {
        baby_width: 0.45_f32 as f64,
        baby_height: 0.65_f32 as f64,
        baby_eye_height: 0.59375,
        follow_speed: 1.25,
        offspring: |child, first, second, _, rng| {
            settle(child, &mut FeatureRandom::new(rng.next_u64() as i64));
            let parent = if rng.below(2) == 0 { first } else { second };
            let screams = screams(parent) || rng.next_f64() < 0.02;
            child.variant = u8::from(screams) * SCREAMS;
        },
        eating_sound: Some(|mob| noise!(mob, "eat")),
    }),
    food: Some(tags::item::GOAT_FOOD),
    tempt_item: None,
    tracking_range: 160.,
    riding: &Riding::ANIMAL,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0; 5],
    sounds: &sounds!("goat"),
    hooks: MobHooks {
        alert: true,
        double_bite: true,
        fall_cushion: 10.,
        flees_from: Some(tags::damage_type::PANIC_CAUSES),
        grown: Some(|mob| mob.variant |= GROWN),
        save_scaled: |mob| mob.age < 0 || mob.variant & GROWN != 0,
        scaled_attributes: &[(
            "minecraft:attack_damage",
            |mob| {
                if mob.age < 0 { 1. } else { 2. }
            },
        )],
        melee_kind: DamageKind::MobAttackNoAggro,
        natural_litter: Some(member),
        generated_litter: Some(member),
        item_use: Some(ItemUse::Farm(|mob, held| {
            farm::milk(mob, held, noise!(mob, "milk"))
        })),
        sound: Some(|mob, sound| {
            if screams(mob) {
                sounds!("goat.screaming").get(sound)
            } else {
                mob.ty.sounds.get(sound)
            }
        }),
        adjacent_visits: true,
        glides: Some(|mob| act(mob) == Act::Leap),
        goal: Some(crate::game::Game::goat_goal),
        prepare_step: Some(crate::game::Game::goat_step),
        landed: Some(|mob, _| {
            if act(mob) == Act::Leap {
                begin(mob, Act::Landed, 0);
            }
        }),
        metadata: Some(|mob, values| {
            let pose = match stretched(mob) {
                true => EntityPose::LongJumping,
                false => EntityPose::Standing,
            };
            values.extend([
                (ENTITY_POSE, EntityData::Pose(pose)),
                (18, EntityData::Bool(screams(mob))),
                (19, EntityData::Bool(mob.variant & LEFT == 0)),
                (20, EntityData::Bool(mob.variant & RIGHT == 0)),
            ]);
        }),
        read_field: Some(read),
        write_fields: Some(|mob, nbt| {
            nbt.insert("IsScreamingGoat", screams(mob));
            nbt.insert("HasLeftHorn", mob.variant & LEFT == 0);
            nbt.insert("HasRightHorn", mob.variant & RIGHT == 0);
        }),
        write_memories: Some(write_memories),
        edited: Some(|mob, before| mob.data = before),
        ..MobHooks::DEFAULT
    },
};

const RAM_MEMORY: &str = "minecraft:ram_cooldown_ticks";
const LEAP_MEMORY: &str = "minecraft:long_jump_cooling_down";

fn read(mob: &mut Mob, key: &str, tag: &Tag) -> bool {
    let trait_bit = match key {
        "IsScreamingGoat" => SCREAMS,
        "HasLeftHorn" => LEFT,
        "HasRightHorn" => RIGHT,
        "Brain" => return read_memories(mob, tag),
        "attributes" => {
            if tag.as_list().is_some_and(|entries| {
                entries.iter().filter_map(Tag::as_compound).any(|entry| {
                    entry.str("id") == Some("minecraft:attack_damage")
                        && entry.double("base") == Some(2.)
                })
            }) {
                mob.variant |= GROWN;
            }
            return true;
        }
        _ => return false,
    };
    let Some(on) = tag.as_bool() else {
        return false;
    };
    if on == (trait_bit == SCREAMS) {
        mob.variant |= trait_bit;
    } else {
        mob.variant &= !trait_bit;
    }
    true
}

fn read_memories(mob: &mut Mob, brain: &Tag) -> bool {
    let Some(memories) = brain.as_compound().and_then(|b| b.compound("memories")) else {
        return false;
    };
    let turns = |name| {
        let ticks = memories.compound(name).and_then(|m| m.int("value"));
        ticks.map_or(0, |ticks| ticks.clamp(0, u16::MAX as i32 - 1) as u16 + 1)
    };
    set_ram_rest(mob, turns(RAM_MEMORY));
    set_leap_rest(mob, turns(LEAP_MEMORY));
    memories
        .iter()
        .all(|(name, _)| [RAM_MEMORY, LEAP_MEMORY].contains(&name))
}

fn write_memories(mob: &Mob, nbt: &mut Compound) {
    let Some(memories) = nbt
        .compound_mut("Brain")
        .and_then(|brain| brain.compound_mut("memories"))
    else {
        return;
    };
    for (name, turns) in [(RAM_MEMORY, ram_rest(mob)), (LEAP_MEMORY, leap_rest(mob))] {
        memories.remove(name);
        if let Some(ticks) = turns.checked_sub(1) {
            memories.insert(name, Compound::new().with("value", i32::from(ticks)));
        }
    }
}
