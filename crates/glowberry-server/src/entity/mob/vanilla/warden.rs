//! Wardens listen instead of looking. Everything one remembers sits in a side
//! record, so no other mob pays for it.

use super::*;
use crate::{entity::saved, vitals::DamageKind, world::vibrations::Flight};
use glowberry_protocol::packets::play::{ENTITY_POSE, EntityData, EntityPose};
use hostile::{Despawn, Hostile, Melee, PlayerTargeting};

pub const NAME: &str = "minecraft:warden";

/// How far it hears.
pub const EARSHOT: u8 = 16;
/// It roars at anyone who makes it this angry.
pub const ANGRY: u8 = 80;
pub const AGITATED: u8 = 40;
pub const FURIOUS: u8 = 150;
/// The most suspects it takes from a save. It hears too seldom, and forgets
/// too soon, to be after this many.
const SUSPECTS: usize = 64;
/// Undisturbed for this long, it digs back down.
pub const PATIENCE: u32 = 1200;
/// Its first look for a scent comes at any point in the second.
pub const UNSET: u8 = u8::MAX;
const TRAIL: u8 = 100;
/// How long it takes over a scent.
pub const SNIFF: u8 = 86;
/// The climb out of the ground.
const CLIMB: u32 = 134;

/// What it counts down, by the memory each is saved as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Timer {
    Dig,
    Sniff,
    Hearing,
    Touch,
    Roar,
    Roared,
    Boom,
    Charge,
    Boomed,
    Projectile,
    Climb,
}

const MEMORIES: [(Timer, &str); 11] = [
    (Timer::Dig, "minecraft:dig_cooldown"),
    (Timer::Sniff, "minecraft:sniff_cooldown"),
    (Timer::Hearing, "minecraft:vibration_cooldown"),
    (Timer::Touch, "minecraft:touch_cooldown"),
    (Timer::Roar, "minecraft:roar_sound_delay"),
    (Timer::Roared, "minecraft:roar_sound_cooldown"),
    (Timer::Boom, "minecraft:sonic_boom_cooldown"),
    (Timer::Charge, "minecraft:sonic_boom_sound_delay"),
    (Timer::Boomed, "minecraft:sonic_boom_sound_cooldown"),
    (Timer::Projectile, "minecraft:recent_projectile"),
    (Timer::Climb, "minecraft:is_emerging"),
];
const SNIFFING: &str = "minecraft:is_sniffing";

/// What it is in the middle of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Act {
    #[default]
    Idle,
    Emerging,
    Sniffing,
    Roaring,
    Booming,
    Digging,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Suspect {
    pub uuid: u128,
    pub anger: u8,
    /// Seen since the warden loaded. One that only its save remembers can't
    /// be blamed yet.
    pub known: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Warden {
    pub suspects: Vec<Suspect>,
    /// One more than the ticks left. Zero has run out.
    timers: [u32; MEMORIES.len()],
    pub flight: Option<Flight>,
    pub act: Act,
    /// Turns since the act began.
    pub clock: u8,
    /// Whom it is after, or roaring at.
    pub target: u128,
    /// Whom it turns on next turn.
    pub roused: u128,
    /// Whom it can smell.
    pub scent: u128,
    /// Whoever was about when it last looked round. It strikes nobody else.
    pub near: Vec<u128>,
    /// Where it last heard or smelt somebody.
    pub lead: [f64; 3],
    /// One more than the turns it stays interested in that. Zero has lost it.
    pub trail: u8,
    /// Turns left of a sniff that something else cut short. It still ends in
    /// its own time, whatever the warden has gone on to do.
    pub nose: u8,
    /// Nothing has kept it above ground since last turn.
    pub bored: bool,
    /// Just hit by whoever it is after.
    pub startled: bool,
    /// Its save left it in the middle of this act.
    pub resumed: bool,
    /// Caught a scent on its first turn, to see to once it is out.
    pub itching: bool,
    /// Turns until it strikes again, looks round for a scent, wanders off or
    /// tries to place the suspects from its save.
    pub swing: u8,
    pub scan: u8,
    pub rest: u8,
    pub recall: u8,
    pub stroll: bool,
    /// The anger clients last heard about.
    shown: u8,
}

impl Warden {
    pub fn running(&self, timer: Timer) -> bool {
        self.timers[timer as usize] != 0
    }

    pub fn set(&mut self, timer: Timer, ticks: u32) {
        self.timers[timer as usize] = ticks + 1;
    }

    pub fn clear(&mut self, timer: Timer) {
        self.timers[timer as usize] = 0;
    }

    /// Counts a turn and returns the timers that ran out, as bits.
    pub fn count_down(&mut self) -> u16 {
        let mut ended = 0;
        for (index, timer) in self.timers.iter_mut().enumerate() {
            if *timer > 0 {
                *timer -= 1;
                ended |= u16::from(*timer == 0) << index;
            }
        }
        ended
    }

    pub fn begin(&mut self, act: Act) {
        self.act = act;
        self.clock = 0;
        self.trail = 0;
        self.resumed = false;
        self.nose = 0;
    }

    /// Turns to something else in the middle of a sniff.
    pub fn abandon_sniff(&mut self, act: Act) {
        let left = SNIFF.saturating_sub(self.clock);
        self.begin(act);
        self.nose = left;
    }

    /// Goes to see what made a noise, or a smell.
    pub fn follow(&mut self, place: [f64; 3]) {
        self.lead = place;
        self.trail = TRAIL + 1;
    }

    /// Too busy with the ground to hear, smell or feel a blow.
    pub fn buried(&self) -> bool {
        matches!(self.act, Act::Emerging | Act::Digging)
    }

    pub fn anger(&self, uuid: u128) -> u8 {
        self.suspects
            .iter()
            .find(|suspect| suspect.uuid == uuid)
            .map_or(0, |suspect| suspect.anger)
    }

    pub fn provoke(&mut self, uuid: u128, by: u8) {
        let index = self
            .suspects
            .iter()
            .position(|suspect| suspect.uuid == uuid)
            .unwrap_or_else(|| {
                self.suspects.push(Suspect {
                    uuid,
                    anger: 0,
                    known: true,
                });
                self.suspects.len() - 1
            });
        let suspect = &mut self.suspects[index];
        suspect.known = true;
        suspect.anger = suspect.anger.saturating_add(by).min(FURIOUS);
    }

    /// How angry it is with the one it blames most, or is already after.
    pub fn mood(&self) -> u8 {
        if self.target != 0 {
            return self.anger(self.target);
        }
        self.suspects
            .iter()
            .filter(|suspect| suspect.known)
            .map(|suspect| suspect.anger)
            .max()
            .unwrap_or_default()
    }

    /// Tells clients how fast to beat its heart. True if that changed.
    pub fn show_mood(&mut self) -> bool {
        let mood = self.mood();
        std::mem::replace(&mut self.shown, mood) != mood
    }

    pub fn pose(&self) -> EntityPose {
        match self.act {
            Act::Idle if self.nose > 0 => EntityPose::Sniffing,
            Act::Idle | Act::Booming => EntityPose::Standing,
            // It lies under the ground for a turn first.
            Act::Emerging if self.itching && self.clock < 2 => EntityPose::Sniffing,
            Act::Emerging if self.resumed && self.clock < 2 => EntityPose::Standing,
            Act::Sniffing if self.itching && self.clock < 3 => EntityPose::Emerging,
            Act::Sniffing if self.resumed => EntityPose::Standing,
            Act::Emerging => EntityPose::Emerging,
            Act::Sniffing => EntityPose::Sniffing,
            Act::Roaring => EntityPose::Roaring,
            Act::Digging => EntityPose::Digging,
        }
    }
}

pub(crate) fn mind(mob: &Mob) -> &Warden {
    mob.data().expect("a warden has a mind")
}

pub(crate) fn mind_mut(mob: &mut Mob) -> &mut Warden {
    mob.data_mut().expect("a warden has a mind")
}

/// Starts a fresh one off in the ground.
pub(crate) fn emerge(mob: &mut Mob) {
    let mind = mind_mut(mob);
    mind.begin(Act::Emerging);
    mind.set(Timer::Climb, CLIMB);
    mind.set(Timer::Dig, PATIENCE);
}

pub(super) static WARDEN: MobType = MobType {
    attributes: &[
        (Attribute::AttackDamage, 30.),
        (Attribute::AttackKnockback, 1.5),
    ],
    translation: "entity.minecraft.warden",
    navigation: &navigation::Ground {
        level: true,
        costs: navigation::Costs::USUAL
            .with(
                &[
                    navigation::Surface::Lava,
                    navigation::Surface::Powder,
                    navigation::Surface::Harmful,
                ],
                8,
            )
            .with(
                &[
                    navigation::Surface::UnusableRail,
                    navigation::Surface::FireEdge,
                    navigation::Surface::Burning,
                ],
                0,
            ),
        ..navigation::WILD_GROUND
    },
    max_health: 500.,
    width: 0.9_f32 as f64,
    height: 2.9_f32 as f64,
    eye_height: 2.465_f32 as f64,
    speed: 0.3_f32 as f64,
    follow_range: 24.,
    tracking_range: 256.,
    hostile: Some(Hostile {
        targeting: PlayerTargeting {
            // It makes up its own mind.
            search_interval: 0,
            unseen_updates: 0,
            min_range: 0.,
        },
        despawn: Despawn {
            in_peaceful: true,
            near: Despawn::MONSTER.near,
            far: f64::INFINITY,
        },
        melee: Some(Melee {
            damage: 30.,
            speed: 1.2,
            interval: 19,
            reach: 0.828_285_648_512_600_4,
            raise_arms_after: u8::MAX,
        }),
        ..endermite::hostile(30., 5)
    }),
    sounds: &MobSounds {
        footstep: Footstep::Own(10.),
        ..sounds!("warden")
    },
    hooks: MobHooks {
        data: Some(|| {
            let mut mind = Warden::default();
            mind.set(Timer::Dig, PATIENCE);
            mind.scan = UNSET;
            Box::new(mind)
        }),
        land_stroll: LandStroll::Roam,
        stroll_speed: Some(0.5),
        hushed: true,
        fire_immune: true,
        shield_break: 100,
        knockback_resistance: 1.,
        voice_volume: 4.,
        stride: Some(0.55),
        immune: Some(|mob, _: DamageKind, _| mind(mob).buried()),
        sound: Some(|mob, action| match (action, mind(mob).mood()) {
            (MobSound::Ambient, _) if mind(mob).buried() || mind(mob).act == Act::Roaring => "",
            (MobSound::Ambient, ANGRY..) => "minecraft:entity.warden.angry",
            (MobSound::Ambient, AGITATED..) => "minecraft:entity.warden.agitated",
            _ => WARDEN.sounds.get(action),
        }),
        metadata: Some(|mob, values| {
            let mind = mind(mob);
            values.extend([
                (ENTITY_POSE, EntityData::Pose(mind.pose())),
                (16, EntityData::VarInt(mind.shown.into())),
            ]);
        }),
        summoned: Some(|mob, nbt, _, _| {
            // One given data of its own but no brain digs straight back down.
            let given = |key: &str| !matches!(key, "id" | "Pos" | "UUID" | "Motion" | "Rotation");
            if !nbt.contains("Brain") && nbt.iter().any(|(key, _)| given(key)) {
                mind_mut(mob).clear(Timer::Dig);
            }
        }),
        read_field: Some(read),
        write_fields: Some(write),
        write_memories: Some(write_memories),
        forced_stroll: Some(|mob| std::mem::take(&mut mind_mut(mob).stroll)),
        goal: Some(crate::game::mobs::warden::think),
        after_move: Some(crate::game::mobs::warden::listen),
        touched: Some(crate::game::mobs::warden::touched),
        struck: Some(crate::game::mobs::warden::struck),
        ..MobHooks::DEFAULT
    },
    ..endermite::SILVERFISH
};

fn read(mob: &mut Mob, key: &str, tag: &Tag) -> bool {
    let Some(data) = tag.as_compound() else {
        return false;
    };
    let mind = mind_mut(mob);
    match key {
        "anger" => {
            let mut suspects = data
                .list("suspects")
                .into_iter()
                .flatten()
                .filter_map(|entry| {
                    let entry = entry.as_compound()?;
                    let anger = entry.int("anger")?.clamp(0, FURIOUS.into()) as u8;
                    Some(Suspect {
                        uuid: saved::read_uuid(entry, "uuid")?,
                        anger,
                        known: false,
                    })
                })
                .collect::<Vec<_>>();
            // The last entry for somebody is the one that counts.
            suspects.reverse();
            suspects.sort_by_key(|suspect| suspect.uuid);
            suspects.dedup_by_key(|suspect| suspect.uuid);
            suspects.retain(|suspect| suspect.anger > 0);
            suspects.sort_by_key(|suspect| std::cmp::Reverse(suspect.anger));
            suspects.truncate(SUSPECTS);
            suspects.shrink_to_fit();
            mind.suspects = suspects;
            true
        }
        "listener" => {
            mind.flight = Flight::load(data, EARSHOT.into());
            true
        }
        "Brain" => {
            let Some(memories) = data.compound("memories") else {
                return false;
            };
            mind.clear(Timer::Dig);
            for (timer, name) in MEMORIES {
                if let Some(ticks) = memories
                    .compound(name)
                    .and_then(|memory| memory.long("ttl"))
                {
                    mind.set(timer, ticks.clamp(0, i64::from(i32::MAX)) as u32);
                }
            }
            if mind.running(Timer::Climb) {
                mind.begin(Act::Emerging);
                mind.itching = memories.compound(SNIFFING).is_some();
            } else if memories.compound(SNIFFING).is_some() {
                mind.begin(Act::Sniffing);
            }
            mind.resumed = mind.act != Act::Idle;
            memories.iter().all(|(name, _)| {
                name == SNIFFING || MEMORIES.iter().any(|(_, known)| *known == name)
            })
        }
        _ => false,
    }
}

fn write(mob: &Mob, nbt: &mut Compound) {
    let mind = mind(mob);
    let mut anger = Compound::new();
    if !mind.suspects.is_empty() {
        anger.insert(
            "suspects",
            Tag::list(
                mind.suspects
                    .iter()
                    .map(|suspect| {
                        Compound::new()
                            .with("uuid", saved::uuid_words(suspect.uuid))
                            .with("anger", i32::from(suspect.anger))
                    })
                    .map(Tag::compound)
                    .collect::<Vec<_>>(),
            ),
        );
    }
    nbt.insert("anger", anger);
    nbt.insert("listener", Flight::save(mind.flight.as_ref()));
}

fn write_memories(mob: &Mob, nbt: &mut Compound) {
    let mind = mind(mob);
    let Some(memories) = nbt
        .compound_mut("Brain")
        .and_then(|brain| brain.compound_mut("memories"))
    else {
        return;
    };
    let memory = || Compound::new().with("value", Compound::new());
    for (timer, name) in MEMORIES {
        if let Some(ticks) = mind.timers[timer as usize].checked_sub(1) {
            memories.insert(name, memory().with("ttl", i64::from(ticks)));
        } else {
            memories.remove(name);
        }
    }
    let sniffs = mind.act == Act::Sniffing || mind.act == Act::Emerging && mind.itching;
    if sniffs && mind.running(Timer::Dig) {
        memories.insert(SNIFFING, memory());
    } else {
        memories.remove(SNIFFING);
    }
}
