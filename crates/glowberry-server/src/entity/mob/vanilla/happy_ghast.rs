//! Happy ghasts and the ghastlings they grow from. Whether one stands still
//! and what it tows fit in the mob's inline state. The rest is made on its
//! first turn, so one without AI never carries it.

use super::*;
use crate::{
    entity::{physics::Terrain, riding::Leash},
    world::chunk::ChunkPos,
};
use glowberry_protocol::packets::{
    block::BlockPos,
    play::{ENTITY_NO_GRAVITY, EntityData},
};

pub const NAME: &str = "minecraft:happy_ghast";

/// Where the inline state keeps things.
const STILL: usize = 0;
const TOWING: usize = 1;
const RESYNC: usize = 2;

pub fn take_off(mob: &mut Mob) {
    mob.sync.dirty |= still(mob);
    mob.state[STILL] = 0;
}

// A rider leaving between ticks can stand on the ghast before tracking.
pub fn land(mob: &mut Mob) {
    if mob.state[RESYNC] == 1 {
        mob.state[RESYNC] = 2;
        mob.sync.dirty = true;
    }
}

/// How long it stays still once nobody is standing on it.
const LINGER: u8 = 10;
/// How long its ropes show after it last pulled something along by four.
const SLACK: u8 = 5;
/// One just made or loaded holds still for at least this long.
const SETTLED: u32 = 60;

/// How long a ghastling takes no interest in treats after one is put away.
pub const LAZE: u8 = 100;

/// How far an adult flies in one go, along each axis, and how far off the
/// ground it goes.
pub const REACH: i32 = 16;
/// It takes a new home once it is this much further off than it may stray.
const LOST: i32 = 16;

/// Who a ghastling is after, by network id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Errand {
    Tempted(i32),
    Follow(i32),
}

#[derive(Clone)]
pub struct Drifter {
    pub home: BlockPos,
    /// How far it may stray from home. Zero before it has one.
    pub radius: i32,
    pub flight: ghast::Flight,
    pub errand: Option<Errand>,
    /// Ticks before a ghastling can be tempted again.
    pub sated: u8,
    /// Ticks before a ghastling gives up on where it is strolling to.
    pub patience: u8,
}

impl Default for Drifter {
    fn default() -> Self {
        Self {
            home: BlockPos::new(0, 0, 0),
            radius: 0,
            flight: ghast::Flight {
                // Too far off to go to, so its first turn picks another.
                destination: [f64::INFINITY; 3],
                next_push: 0,
            },
            errand: None,
            sated: 0,
            patience: 0,
        }
    }
}

pub fn drifter_mut(mob: &mut Mob) -> &mut Drifter {
    mob.data.get_or_insert_with(|| Box::<Drifter>::default());
    mob.data_mut().expect("a happy ghast's memory")
}

pub fn harnessed(mob: &Mob) -> bool {
    !mob.equipment("body").is_empty()
}

pub fn still(mob: &Mob) -> bool {
    mob.state[STILL] > 0
}

/// Counts down, or starts again while somebody is on top of it. Returns
/// whether that stopped it or let it go.
pub fn hold_still(mob: &mut Mob, trodden: bool) -> bool {
    let before = still(mob);
    if trodden {
        mob.state[STILL] = LINGER;
    } else if mob.ticks > SETTLED {
        mob.state[STILL] = mob.state[STILL].saturating_sub(1);
    }
    let changed = still(mob) != before;
    mob.sync.dirty |= changed;
    changed
}

/// Shows the four ropes it pulls something along by.
pub fn haul(mob: &mut Mob) {
    mob.sync.dirty |= mob.state[TOWING] == 0;
    mob.state[TOWING] = SLACK;
}

pub fn slacken(mob: &mut Mob) {
    if mob.state[TOWING] > 0 {
        mob.state[TOWING] -= 1;
        mob.sync.dirty |= mob.state[TOWING] == 0;
    }
}

/// Makes the place it is in its home.
pub fn settle(mob: &mut Mob) {
    let home = block_at(mob.pos);
    drifter_mut(mob).home = home;
}

/// How far it may stray. Growing up lets it off the leash and a harness
/// brings it back in.
fn range(mob: &Mob) -> i32 {
    if mob.age < 0 || harnessed(mob) {
        32
    } else {
        64
    }
}

/// What catches its eye. With a harness on, another is no treat.
pub fn treats(mob: &Mob) -> glowberry_data::TagKey {
    if harnessed(mob) {
        tags::item::HAPPY_GHAST_FOOD
    } else {
        tags::item::HAPPY_GHAST_TEMPT_ITEMS
    }
}

/// Finds it a home if it has none, or one that no longer suits it.
pub fn keep_home(mob: &mut Mob) {
    let (at, range) = (block_at(mob.pos), range(mob));
    let drifter = drifter_mut(mob);
    if drifter.radius != range || apart(drifter.home, at) >= f64::from(range + LOST).powi(2) {
        drifter.radius = range;
        drifter.home = at;
    }
}

fn apart(a: BlockPos, b: BlockPos) -> f64 {
    // A saved home can be anywhere, so the gap may not fit an i32.
    [(a.x, b.x), (a.y, b.y), (a.z, b.z)]
        .iter()
        .map(|&(a, b)| (f64::from(a) - f64::from(b)).powi(2))
        .sum()
}

impl Drifter {
    pub fn allows(&self, at: BlockPos) -> bool {
        self.radius == 0 || apart(self.home, at) < f64::from(self.radius).powi(2)
    }
}

/// Whether the ground is close enough below `at` for it to fly there.
pub fn near_ground(terrain: &dyn Terrain, at: BlockPos) -> bool {
    terrain
        .chunk_if_loaded(ChunkPos::of_block(at))
        .is_some_and(|chunk| {
            let top = chunk.height(2, (at.x & 15) as usize, (at.z & 15) as usize);
            top > chunk.min_y() && at.y - top < REACH
        })
}

pub(super) static HAPPY_GHAST: MobType = MobType {
    attributes: &[
        (Attribute::CameraDistance, 8.),
        (Attribute::FlyingSpeed, 0.05),
        (Attribute::TemptRange, 16.),
    ],
    riding: &Riding {
        leash: Some(Leash {
            elastic: 10.,
            snap: 16.,
            by_four: false,
        }),
        saddle: Some(Saddle {
            distance_stat: glowberry_data::custom_stat::HAPPY_GHAST_ONE_CM,
            sound: "minecraft:entity.happy_ghast.equip",
            steering: Steering::Soar,
            exit: Exit::Top,
        }),
        ring: Some(1.7),
        ..Riding::DEFAULT
    },
    translation: "entity.minecraft.happy_ghast",
    max_health: 20.,
    width: 4.,
    height: 4.,
    eye_height: 2.6_f32 as f64,
    speed: 0.05,
    navigation: &allay::Air {
        home: |mob| mob.data::<Drifter>().filter(|drifter| drifter.radius > 0),
        lofty: true,
    },
    follow_range: 16.,
    panic_speed: 2.,
    tempt_speed: 1.25,
    breeding: None,
    hostile: None,
    natural_spawn: super::COW.natural_spawn,
    food: Some(tags::item::HAPPY_GHAST_FOOD),
    tempt_item: None,
    tracking_range: 160.,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0; 5],
    sounds: &MobSounds {
        ambient: "minecraft:entity.happy_ghast.ambient",
        hurt: "minecraft:entity.happy_ghast.hurt",
        death: "minecraft:entity.happy_ghast.death",
        ..MobSounds::SILENT
    },
    hooks: MobHooks {
        alights: true,
        cluster_limit: 1,
        baby_dimensions: Some([0.95_f32 as f64, 0.95_f32 as f64, 0.46875]),
        voice_volume: 4.,
        young_voice: Some((1., 1.)),
        sound: Some(|mob, action| match action {
            _ if mob.age >= 0 => HAPPY_GHAST.sounds.get(action),
            MobSound::Ambient => "minecraft:entity.ghastling.ambient",
            MobSound::Hurt => "minecraft:entity.ghastling.hurt",
            MobSound::Death => "minecraft:entity.ghastling.death",
            MobSound::Step => "",
        }),
        flight: Some(FlightGoal::Balloon),
        // Only a ghastling can.
        holds_breath: Some(|mob| mob.age < 0),
        partial_visits: true,
        forced_stroll: Some(|_| true),
        equipment_pickup: EquipmentPickup::None,
        item_use: Some(ItemUse::Game(crate::game::mobs::happy_ghast::handle)),
        after_move: Some(crate::game::mobs::happy_ghast::after_move),
        ridden: Some(crate::game::mobs::happy_ghast::ridden),
        take_position_sync: Some(|mob| std::mem::take(&mut mob.state[RESYNC]) == 2),
        stepped_on: Some(|mob| {
            mob.state[RESYNC] = 1;
            hold_still(mob, true);
        }),
        tows_by_four: Some(haul),
        hatching: Some(&Hatching {
            place: |_, _| ([0.5, 0., 0.5], 0.),
            settle: |_, _| {},
            cry: Some("minecraft:entity.ghastling.spawn"),
        }),
        metadata: Some(|mob, values| {
            // It gives up gravity on its first flight, long after its viewers
            // were sent the flags that never change.
            if mob.flags.no_gravity() && !values.iter().any(|(id, _)| *id == ENTITY_NO_GRAVITY) {
                values.push((ENTITY_NO_GRAVITY, EntityData::Bool(true)));
            }
            values.extend([
                (18, EntityData::Bool(mob.state[TOWING] > 0)),
                (19, EntityData::Bool(still(mob))),
            ]);
        }),
        read_field: Some(|mob, key, tag| {
            match (key, tag) {
                ("home_pos", Tag::IntArray(at)) if at.len() == 3 => {
                    drifter_mut(mob).home = BlockPos::new(at[0], at[1], at[2]);
                }
                ("home_radius", _) => {
                    drifter_mut(mob).radius = tag.as_int().unwrap_or(0).max(0);
                }
                ("still_timeout", _) => {
                    mob.state[STILL] = tag.as_int().unwrap_or(0).clamp(0, 255) as u8;
                }
                _ => return false,
            }
            true
        }),
        write_fields: Some(|mob, nbt| {
            nbt.insert("still_timeout", i32::from(mob.state[STILL]));
            if let Some(drifter) = mob.data::<Drifter>().filter(|drifter| drifter.radius > 0) {
                let BlockPos { x, y, z } = drifter.home;
                nbt.insert("home_pos", Tag::int_array([x, y, z]));
                nbt.insert("home_radius", drifter.radius);
            }
        }),
        ..MobHooks::DEFAULT
    },
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::mob::test_type;

    #[test]
    fn a_home_at_the_ends_of_the_world_is_given_up() {
        for far in [i32::MIN, i32::MAX] {
            let mut mob = Mob::new(test_type("happy_ghast"), 1, [8.5, 160., -8.5]);
            let read = mob.ty.hooks.read_field.unwrap();
            read(&mut mob, "home_pos", &Tag::int_array([far; 3]));
            read(&mut mob, "home_radius", &Tag::Int(64));
            let at = block_at(mob.pos);
            assert!(!drifter_mut(&mut mob).allows(at));
            keep_home(&mut mob);
            assert_eq!(drifter_mut(&mut mob).home, at);
        }
    }
}
