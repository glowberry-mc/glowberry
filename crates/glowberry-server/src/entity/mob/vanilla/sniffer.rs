//! What a sniffer is up to and its rest between digs fit in the five state
//! bytes. The places it has dug take a record of their own from the first.

use super::*;
use crate::world::Dimension;
use glowberry_protocol::packets::block::BlockPos;

pub const NAME: &str = "minecraft:sniffer";

/// Snifflets take two days to grow.
const CHILDHOOD: i32 = -48_000;
/// How long it leaves the ground alone after a dig.
pub const REST: u16 = 9600;
/// How far into a dig the seed comes up.
pub const UNEARTHED: u8 = 120;
/// It remembers this many of the places before the last.
const REMEMBERED: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Act {
    Idle,
    /// Its search came to nothing. Clients see it searching until it next
    /// does something else.
    Lost,
    Scent,
    Sniff,
    /// The happy memory ended during a sniff. The search still follows.
    HiddenSniff,
    /// Done sniffing, with somewhere to pick on its next turn.
    Whiff,
    Search,
    /// The ground under its nose will do.
    Arrived,
    Dig,
    /// Dug for long enough. It gets up on its next turn.
    Dug,
    Rise,
    /// Up, and about to be pleased with itself.
    Risen,
    Happy,
}

impl Act {
    const ALL: [Self; 13] = [
        Self::Idle,
        Self::Lost,
        Self::Scent,
        Self::Sniff,
        Self::HiddenSniff,
        Self::Whiff,
        Self::Search,
        Self::Arrived,
        Self::Dig,
        Self::Dug,
        Self::Rise,
        Self::Risen,
        Self::Happy,
    ];

    /// The state clients are sent.
    pub fn shown(self) -> u8 {
        match self {
            Self::Idle | Self::Whiff | Self::Risen | Self::HiddenSniff => 0,
            Self::Happy => 1,
            Self::Scent => 2,
            Self::Sniff => 3,
            Self::Lost | Self::Search | Self::Arrived => 4,
            Self::Dig | Self::Dug => 5,
            Self::Rise => 6,
        }
    }
}

const ACT: u8 = 0x0f;
const BUSY: u8 = 0x80;

pub fn act(mob: &Mob) -> Act {
    Act::ALL[usize::from(mob.state[0] & ACT)]
}

pub fn begin(mob: &mut Mob, act: Act, ticks: u8) {
    mob.state[0] = (mob.state[0] & !ACT) | act as u8;
    mob.state[1] = ticks;
    mob.sync.dirty = true;
}

/// Ticks the act has left, or how long it has dug for.
pub fn timer(mob: &Mob) -> u8 {
    mob.state[1]
}

pub fn count_down(mob: &mut Mob) -> u8 {
    mob.state[1] = mob.state[1].saturating_sub(1);
    mob.state[1]
}

pub fn dig(mob: &mut Mob) -> u8 {
    mob.state[1] += 1;
    mob.state[1]
}

/// Notes whether something has its attention, and says if that is new.
pub fn distract(mob: &mut Mob, busy: bool) -> bool {
    let before = mob.state[0] & BUSY != 0;
    mob.state[0] = (mob.state[0] & !BUSY) | (u8::from(busy) * BUSY);
    busy && !before
}

/// Ticks until it can sniff out another place.
pub fn rest(mob: &Mob) -> u16 {
    u16::from_le_bytes([mob.state[2], mob.state[3]])
}

pub fn set_rest(mob: &mut Mob, ticks: u16) {
    mob.state[2..4].copy_from_slice(&ticks.to_le_bytes());
}

/// Ticks until it makes up its mind again, the length of a dig, or the
/// happy memory left during a sniff.
pub fn wait(mob: &Mob) -> u8 {
    mob.state[4]
}

pub fn set_wait(mob: &mut Mob, ticks: u8) {
    mob.state[4] = ticks;
}

/// The places it has dug, the latest first.
#[derive(Clone, Debug, Default)]
struct Dug(Vec<(Dimension, BlockPos)>);

fn places(mob: &Mob) -> &[(Dimension, BlockPos)] {
    mob.data::<Dug>().map_or(&[], |dug| &dug.0)
}

pub fn has_dug(mob: &Mob, dimension: Dimension, at: BlockPos) -> bool {
    places(mob).contains(&(dimension, at))
}

pub fn remember(mob: &mut Mob, dimension: Dimension, at: BlockPos) {
    mob.data.get_or_insert_with(|| Box::<Dug>::default());
    let dug = mob.data_mut::<Dug>().expect("a sniffer's memory");
    dug.0.truncate(REMEMBERED);
    // A save can hand over a list of any length.
    dug.0.shrink_to(REMEMBERED + 1);
    dug.0.insert(0, (dimension, at));
}

/// Once in water it makes its way out. It never goes in by itself.
const GROUND: navigation::Ground = navigation::Ground {
    costs: navigation::Costs::TIMID
        .with(&[navigation::Surface::Water], 0)
        .with(
            &[
                navigation::Surface::AbovePowder,
                navigation::Surface::Caution,
            ],
            -1,
        ),
    ..navigation::FARM_GROUND
};

pub(super) static SNIFFER: MobType = MobType {
    attributes: &[TEMPT_RANGE],
    translation: "entity.minecraft.sniffer",
    max_health: 14.,
    width: 1.9_f32 as f64,
    height: 1.75,
    eye_height: 1.05_f32 as f64,
    speed: 0.1_f32 as f64,
    navigation: &navigation::Ground {
        costs: GROUND.costs.with(&[navigation::Surface::Water], -1),
        wet: Some(&GROUND),
        ..GROUND
    },
    follow_range: 16.,
    panic_speed: 2.,
    tempt_speed: 1.25,
    hostile: None,
    natural_spawn: None,
    breeding: Some(Breeding {
        baby_width: 0.95_f32 as f64,
        baby_height: 0.875,
        baby_eye_height: 0.525_f32 as f64,
        follow_speed: 1.,
        offspring: |_, _, _, _, _| {},
        eating_sound: Some(|_| "minecraft:entity.sniffer.eat"),
    }),
    food: Some(tags::item::SNIFFER_FOOD),
    tempt_item: None,
    tracking_range: 160.,
    riding: &Riding {
        height: |mob| if mob.age < 0 { 1.046875 } else { 2.09375 },
        leash: Some(crate::entity::riding::Leash::BY_FOUR),
        ..Riding::ANIMAL
    },
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0; 5],
    sounds: &MobSounds {
        ambient: "minecraft:entity.sniffer.idle",
        hurt: "minecraft:entity.sniffer.hurt",
        death: "minecraft:entity.sniffer.death",
        step: "minecraft:entity.sniffer.step",
        ..MobSounds::OWN
    },
    hooks: MobHooks {
        alert: true,
        baby_age: CHILDHOOD,
        group_age_roll: true,
        double_bite: true,
        flees_from: Some(tags::damage_type::PANIC_CAUSES),
        clutch: Some(&Clutch {
            ready: frog::ready,
            eggs: Eggs::Dropped {
                item: "minecraft:sniffer_egg",
                sound: "minecraft:block.sniffer_egg.plop",
            },
        }),
        hatching: Some(&Hatching {
            place: |_, rng| ([0.5; 3], rng.between_f64(-180., 180.) as f32),
            settle: |_, _| {},
            cry: None,
        }),
        goal: Some(crate::game::Game::sniffer_goal),
        metadata: Some(|mob, values| {
            let act = act(mob);
            values.push((18, EntityData::SnifferState(act.shown())));
            if act == Act::Dig {
                let left = i32::from(UNEARTHED) - i32::from(timer(mob));
                values.push((19, EntityData::VarInt(mob.ticks as i32 + left)));
            }
        }),
        adjacent_visits: true,
        read_field: Some(read),
        write_memories: Some(write_memories),
        ..MobHooks::DEFAULT
    },
};

const REST_MEMORY: &str = "minecraft:sniff_cooldown";
const DUG_MEMORY: &str = "minecraft:sniffer_explored_positions";

fn read(mob: &mut Mob, key: &str, tag: &Tag) -> bool {
    if key != "Brain" {
        return false;
    }
    let Some(memories) = tag.as_compound().and_then(|b| b.compound("memories")) else {
        return false;
    };
    if let Some(ticks) = memories
        .compound(REST_MEMORY)
        .and_then(|memory| memory.long("ttl"))
    {
        set_rest(mob, ticks.clamp(0, u16::MAX.into()) as u16);
    }
    let dug = memories
        .compound(DUG_MEMORY)
        .and_then(|memory| memory.list("value"))
        .into_iter()
        .flat_map(|places| places.iter())
        .filter_map(|place| {
            let place = place.as_compound()?;
            let &[x, y, z] = place.int_array("pos")? else {
                return None;
            };
            let dimension = Dimension::from_id(place.str("dimension")?)?;
            Some((dimension, BlockPos::new(x, y, z)))
        })
        .collect::<Vec<_>>();
    if !dug.is_empty() {
        mob.data = Some(Box::new(Dug(dug)));
    }
    memories
        .iter()
        .all(|(name, _)| [REST_MEMORY, DUG_MEMORY].contains(&name))
}

fn write_memories(mob: &Mob, nbt: &mut Compound) {
    let Some(memories) = nbt
        .compound_mut("Brain")
        .and_then(|brain| brain.compound_mut("memories"))
    else {
        return;
    };
    memories.remove(REST_MEMORY);
    memories.remove(DUG_MEMORY);
    if rest(mob) > 0 {
        memories.insert(
            REST_MEMORY,
            Compound::new()
                .with("value", Compound::new())
                .with("ttl", i64::from(rest(mob))),
        );
    }
    let dug = places(mob)
        .iter()
        .map(|&(dimension, at)| {
            Tag::compound(
                Compound::new()
                    .with("dimension", dimension.id())
                    .with("pos", Tag::int_array([at.x, at.y, at.z])),
            )
        })
        .collect::<Vec<_>>();
    if !dug.is_empty() {
        memories.insert(DUG_MEMORY, Compound::new().with("value", dug));
    }
}
