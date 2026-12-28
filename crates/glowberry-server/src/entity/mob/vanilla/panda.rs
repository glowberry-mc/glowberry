//! A panda's two genes, what it shows, its counters and its rests all fit in
//! the inline bytes. Only one in a fight takes a record.

use super::*;
use glowberry_features::random::{Bits, Random};

pub const NAME: &str = "minecraft:panda";

/// What clients are sent, by number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Gene {
    Normal,
    Lazy,
    Worried,
    Playful,
    Brown,
    Weak,
    Aggressive,
}

impl Gene {
    const ALL: [Self; 7] = [
        Self::Normal,
        Self::Lazy,
        Self::Worried,
        Self::Playful,
        Self::Brown,
        Self::Weak,
        Self::Aggressive,
    ];
    const NAMES: [&'static str; 7] = [
        "normal",
        "lazy",
        "worried",
        "playful",
        "brown",
        "weak",
        "aggressive",
    ];

    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }

    /// Only shows if both genes are the same.
    fn recessive(self) -> bool {
        matches!(self, Self::Brown | Self::Weak)
    }

    /// One out of the blue, from a number up to 16.
    fn roll(roll: i32) -> Self {
        match roll {
            0 => Self::Lazy,
            1 => Self::Worried,
            2 => Self::Playful,
            4 => Self::Aggressive,
            ..=8 => Self::Weak,
            9..=10 => Self::Brown,
            _ => Self::Normal,
        }
    }
}

/// The main gene and the hidden one.
pub fn genes(mob: &Mob) -> [Gene; 2] {
    [mob.variant & 0x0f, mob.variant >> 4].map(|gene| Gene::ALL[usize::from(gene)])
}

pub fn set_genes(mob: &mut Mob, [main, hidden]: [Gene; 2]) {
    mob.variant = main as u8 | (hidden as u8) << 4;
    mob.sync.dirty = true;
}

/// What it is like.
pub fn nature(mob: &Mob) -> Gene {
    match genes(mob) {
        [main, hidden] if main.recessive() && main != hidden => Gene::Normal,
        [main, _] => main,
    }
}

/// The flags clients are sent.
pub const SNEEZING: u8 = 2;
pub const ROLLING: u8 = 4;
pub const SITTING: u8 = 8;
pub const LYING: u8 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Act {
    Idle,
    /// Hides from a storm it is afraid of.
    Hide,
    Attack,
    Flee,
    /// Goes and gets something to eat, sits down with it and stays put for a
    /// while after. One that was handed its food just sits.
    Dine,
    Lie,
    Roll,
    Stroll,
}

impl Act {
    const ALL: [Self; 8] = [
        Self::Idle,
        Self::Hide,
        Self::Attack,
        Self::Flee,
        Self::Dine,
        Self::Lie,
        Self::Roll,
        Self::Stroll,
    ];
}

/// The bytes of `Mob::state`. The sulk takes two of them.
const FLAGS: usize = 0;
const COUNTER: usize = 1;
const ACT: usize = 2;
const SULK: usize = 3;

pub fn has(mob: &Mob, flags: u8) -> bool {
    mob.state[FLAGS] & flags != 0
}

pub fn show(mob: &mut Mob, flags: u8, on: bool) {
    let before = mob.state[FLAGS];
    if on {
        mob.state[FLAGS] |= flags;
    } else {
        mob.state[FLAGS] &= !flags;
    }
    mob.sync.dirty |= mob.state[FLAGS] != before;
}

/// Gets it up from its meal.
pub fn stand(mob: &mut Mob) {
    if !has(mob, SNEEZING) {
        set_counter(mob, 0);
    }
    show(mob, SITTING, false);
}

pub fn act(mob: &Mob) -> Act {
    Act::ALL[usize::from(mob.state[ACT])]
}

pub fn begin(mob: &mut Mob, act: Act) {
    mob.state[ACT] = act as u8;
}

/// How far it is through its sneeze if it is having one, and otherwise
/// through its food.
pub fn counter(mob: &Mob) -> u8 {
    mob.state[COUNTER]
}

pub fn set_counter(mob: &mut Mob, count: u8) {
    mob.sync.dirty |= mob.state[COUNTER] != count;
    mob.state[COUNTER] = count;
}

/// Ticks until it can cry about a lack of bamboo again. The first few of
/// them it shows.
pub fn sulk(mob: &Mob) -> u16 {
    u16::from_le_bytes([mob.state[SULK], mob.state[SULK + 1]])
}

pub const SULKS: u16 = 600;

pub fn set_sulk(mob: &mut Mob, ticks: u16) {
    let before = tears(mob);
    mob.state[SULK..].copy_from_slice(&ticks.to_le_bytes());
    mob.sync.dirty |= tears(mob) != before;
}

/// How much longer it shakes its head.
pub fn tears(mob: &Mob) -> u16 {
    sulk(mob).saturating_sub(SULKS - 32)
}

/// Ticks it has been rolling for.
pub fn rolled(mob: &Mob) -> u8 {
    mob.goals.0[0]
}

pub fn set_rolled(mob: &mut Mob, ticks: u8) {
    mob.goals.0[0] = ticks;
}

/// Seconds until it can lie down again.
pub fn lie_rest(mob: &Mob) -> u8 {
    mob.goals.0[1]
}

pub fn set_lie_rest(mob: &mut Mob, seconds: u8) {
    mob.goals.0[1] = seconds;
}

/// Seconds until it can sit down with food again.
pub fn meal_rest(mob: &Mob) -> u8 {
    mob.voice
}

pub fn set_meal_rest(mob: &mut Mob, seconds: u8) {
    mob.voice = seconds;
}

/// A weak one has half the health and a lazy one takes its time.
fn build(mob: &mut Mob) {
    match nature(mob) {
        Gene::Weak => {
            let health = mob.health;
            mob.set_attribute("minecraft:max_health", 10.);
            mob.health = health;
        }
        Gene::Lazy => mob.set_attribute("minecraft:movement_speed", 0.07_f32.into()),
        _ => {}
    }
}

fn member<B: Bits>(mob: &mut Mob, _: u16, group: &mut Option<u8>, rng: &mut Random<B>) {
    set_genes(mob, [0; 2].map(|_| Gene::roll(rng.below(16))));
    build(mob);
    mob.flags.set_pickup(true);
    if group.replace(0).is_some() && rng.next_f32() <= 0.2 {
        mob.set_age(BABY_AGE);
    }
}

/// One gene from each parent, in no set order. Now and then one of them is
/// something else altogether.
fn inherit(child: &mut Mob, first: &Mob, second: &Mob, _: u16, rng: &mut Rng) {
    let mut genes = [first, second].map(|parent| genes(parent)[rng.below(2) as usize]);
    if rng.below(2) == 0 {
        genes.reverse();
    }
    let genes = genes.map(|gene| match rng.below(32) {
        0 => Gene::roll(rng.below(16) as i32),
        _ => gene,
    });
    set_genes(child, genes);
    build(child);
    child.flags.set_pickup(true);
}

pub(super) static PANDA: MobType = MobType {
    attributes: &[(Attribute::AttackDamage, 6.), TEMPT_RANGE],
    translation: "entity.minecraft.panda",
    max_health: 20.,
    width: 1.3_f32 as f64,
    height: 1.25,
    eye_height: 1.0625,
    speed: 0.15_f32 as f64,
    navigation: &navigation::FARM_GROUND,
    follow_range: 16.,
    panic_speed: 2.,
    tempt_speed: 1.,
    hostile: None,
    natural_spawn: Some(NaturalSpawn::Animal {
        ground_tag: tags::block::ANIMALS_SPAWNABLE_ON,
    }),
    breeding: Some(Breeding {
        baby_width: 0.65_f32 as f64,
        baby_height: 0.625,
        baby_eye_height: 0.28125,
        follow_speed: 1.25,
        offspring: inherit,
        eating_sound: None,
    }),
    food: Some(tags::item::PANDA_FOOD),
    tempt_item: None,
    tracking_range: 160.,
    riding: &Riding {
        leash: None,
        ..Riding::ANIMAL
    },
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0; 5],
    sounds: &sounds!("panda"),
    hooks: MobHooks {
        land_stroll: LandStroll::Climb,
        pickup_on_spawn: true,
        snarls: true,
        flees_from: Some(tags::damage_type::PANIC_ENVIRONMENTAL_CAUSES),
        spawns_anywhere: true,
        natural_litter: Some(member),
        generated_litter: Some(member),
        equipment_pickup: EquipmentPickup::By(crate::game::Game::panda_takes),
        item_use: Some(ItemUse::Game(crate::game::Game::panda_fed)),
        refuses_food: Some(|mob| act(mob) == Act::Hide),
        holds_still: Some(|mob| matches!(act(mob), Act::Hide | Act::Lie | Act::Roll)),
        ready_to_breed: Some(crate::game::Game::panda_finds_bamboo),
        sound: Some(|mob, sound| match (sound, nature(mob)) {
            (MobSound::Ambient, Gene::Worried) => "minecraft:entity.panda.worried_ambient",
            (MobSound::Ambient, Gene::Aggressive) => "minecraft:entity.panda.aggressive_ambient",
            _ => mob.ty.sounds.get(sound),
        }),
        struck: Some(crate::game::Game::feud_struck),
        on_hurt: Some(|mob, _| stand(mob)),
        goal: Some(crate::game::Game::panda_goal),
        after_move: Some(crate::game::Game::panda_moved),
        metadata: Some(|mob, values| {
            let sneezes = has(mob, SNEEZING);
            let count = i32::from(counter(mob));
            let [main, hidden] = genes(mob).map(|gene| EntityData::Byte(gene as u8));
            values.extend([
                (18, EntityData::VarInt(tears(mob).into())),
                (19, EntityData::VarInt(if sneezes { count } else { 0 })),
                (20, EntityData::VarInt(if sneezes { 0 } else { count })),
                (21, main),
                (22, hidden),
                (23, EntityData::Byte(mob.state[FLAGS])),
            ]);
        }),
        read_field: Some(|mob, key, tag| {
            let index = match key {
                "MainGene" => 0,
                "HiddenGene" => 1,
                _ => return feud::read(mob, key, tag),
            };
            let known = Gene::NAMES
                .iter()
                .position(|&own| Some(own) == tag.as_str());
            let mut genes = genes(mob);
            genes[index] = Gene::ALL[known.unwrap_or(0)];
            set_genes(mob, genes);
            true
        }),
        write_fields: Some(|mob, nbt| {
            let [main, hidden] = genes(mob);
            nbt.insert("MainGene", main.name());
            nbt.insert("HiddenGene", hidden.name());
            feud::write(mob, nbt);
        }),
        edited: Some(feud::edited),
        dressed: Some(feud::tidy),
        ..MobHooks::DEFAULT
    },
};
