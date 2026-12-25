//! What piglins and hoglins have on their minds about one another. None of it
//! is saved, as in vanilla.
use super::nether::{ADMIRES, memory};
use super::*;

pub const ANGRY_WITH_ALL: &str = "minecraft:universal_anger";
pub const HUNTED: &str = "minecraft:hunted_recently";
/// How long a feast lasts, with the ticks it starts and ends on.
pub const FEAST: u16 = 302;

/// Allocated for a flight or a feast and freed after it.
#[derive(Clone)]
pub enum Mood {
    Fleeing(Dread),
    Feasting {
        place: [f64; 3],
        /// Where in the crowd it stands.
        spot: [f64; 3],
        ticks: u16,
        dances: bool,
    },
}

#[derive(Clone, Copy)]
pub struct Dread {
    pub from: i32,
    pub ticks: u16,
    pub cause: Cause,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Cause {
    /// Something that shouldn't be walking about. It runs until that is out
    /// of sight, however long it takes.
    Dead,
    /// The other side has the numbers.
    Odds,
    /// It is too young to hit back.
    Blow,
}

pub fn mood(mob: &Mob) -> Option<&Mood> {
    mob.data()
}

pub fn flees(mob: &Mob) -> bool {
    matches!(mood(mob), Some(Mood::Fleeing(_)))
}

pub fn dances(mob: &Mob) -> bool {
    matches!(mood(mob), Some(Mood::Feasting { dances: true, .. }))
}

pub fn set_mood(mob: &mut Mob, mood: Option<Mood>) {
    let danced = dances(mob);
    mob.data = mood.map(|mood| Box::new(mood) as Box<dyn MobData>);
    mob.sync.dirty |= danced != dances(mob);
    mob.reset_navigation();
}

const VOICE: u8 = 0b1_1100;
const COVETS: u8 = 0b10_0000;

/// What it is up to, as far as its voice goes.
#[derive(Clone, Copy, PartialEq)]
#[repr(u8)]
pub enum Voice {
    Idle,
    Angry,
    Fleeing,
    Feasting,
    Admiring,
}

pub fn voice(mob: &Mob) -> Voice {
    match mood(mob) {
        Some(Mood::Fleeing(_)) => Voice::Fleeing,
        _ if mob.goal_target != 0 => Voice::Angry,
        Some(Mood::Feasting { .. }) => Voice::Feasting,
        None if memory(mob, ADMIRES).is_some() => Voice::Admiring,
        None => Voice::Idle,
    }
}

/// Whether it is up to something new. The answer is kept beside the flags in
/// the third state byte.
pub fn changes_voice(mob: &mut Mob) -> bool {
    let now = (voice(mob) as u8) << 2;
    let new = mob.state[2] & VOICE != now;
    mob.state[2] = mob.state[2] & !VOICE | now;
    new
}

/// Whether it has seen somebody with gold in hand.
pub fn set_covets(mob: &mut Mob, covets: bool) {
    mob.state[2] = mob.state[2] & !COVETS | if covets { COVETS } else { 0 };
}

pub fn piglin_sound(mob: &Mob, action: MobSound) -> &'static str {
    match (action, voice(mob)) {
        (MobSound::Ambient, Voice::Angry) => "minecraft:entity.piglin.angry",
        (MobSound::Ambient, Voice::Fleeing) => "minecraft:entity.piglin.retreat",
        (MobSound::Ambient, Voice::Feasting) => "minecraft:entity.piglin.celebrate",
        (MobSound::Ambient, Voice::Admiring) => "minecraft:entity.piglin.admiring_item",
        (MobSound::Ambient, Voice::Idle) if mob.state[2] & COVETS != 0 => {
            "minecraft:entity.piglin.jealous"
        }
        _ => mob.ty.sounds.get(action),
    }
}

pub fn brute_sound(mob: &Mob, action: MobSound) -> &'static str {
    match (action, voice(mob)) {
        (MobSound::Ambient, Voice::Angry) => "minecraft:entity.piglin_brute.angry",
        _ => mob.ty.sounds.get(action),
    }
}

pub fn hoglin_sound(mob: &Mob, action: MobSound) -> &'static str {
    match (action, voice(mob)) {
        (MobSound::Ambient, Voice::Angry) => "minecraft:entity.hoglin.angry",
        (MobSound::Ambient, Voice::Fleeing) => "minecraft:entity.hoglin.retreat",
        _ => mob.ty.sounds.get(action),
    }
}
