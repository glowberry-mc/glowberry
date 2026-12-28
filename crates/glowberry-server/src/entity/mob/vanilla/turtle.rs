//! Flags and timers fit in the state bytes. The beach it hatched on and the
//! cell it is walking to live in a small boxed record.

use super::*;
use aquatic::{Breath, FISH, SwimGoal};

pub const NAME: &str = "minecraft:turtle";

pub const EGGS: u8 = 1;
pub const LAYING: u8 = 1 << 1;
/// On its way back to its beach.
pub const HOMING: u8 = 1 << 2;
/// Hasn't left its scute behind yet.
const YOUNG: u8 = 1 << 3;
/// `Places::bound` holds a cell.
const BOUND: u8 = 1 << 4;
/// Sets off again as soon as it stops.
pub const RESTLESS: u8 = 1 << 5;

#[derive(Clone, Default)]
struct Places {
    home: i64,
    bound: i64,
}

/// Whether this is a young one on land, which wolves, cats and foxes hunt.
pub fn is_easy_prey(mob: &Mob, world: &crate::world::World) -> bool {
    mob.type_id.name() == NAME && mob.age < 0 && !physics::in_water(world, mob.pos)
}

fn places(mob: &mut Mob) -> &mut Places {
    mob.data.get_or_insert_with(|| Box::<Places>::default());
    mob.data_mut().expect("turtle memory")
}

pub fn has(mob: &Mob, flag: u8) -> bool {
    mob.state[0] & flag != 0
}

pub fn set(mob: &mut Mob, flag: u8, on: bool) {
    let before = mob.state[0];
    mob.state[0] = (before & !flag) | if on { flag } else { 0 };
    mob.sync.dirty |= (before ^ mob.state[0]) & (EGGS | LAYING) != 0;
}

pub fn home(mob: &Mob) -> Option<BlockPos> {
    mob.data::<Places>()
        .map(|places| BlockPos::from_packed(places.home))
}

pub fn set_home(mob: &mut Mob, at: BlockPos) {
    places(mob).home = at.packed();
}

/// The nest or water it is walking to.
pub fn bound(mob: &Mob) -> Option<BlockPos> {
    let places = mob.data::<Places>().filter(|_| has(mob, BOUND))?;
    Some(BlockPos::from_packed(places.bound))
}

pub fn set_bound(mob: &mut Mob, at: Option<BlockPos>) {
    set(mob, BOUND, at.is_some());
    if let Some(at) = at {
        places(mob).bound = at.packed();
    }
}

pub enum Effort {
    Wait,
    SetOff,
    GiveUp,
}

/// Every tick it spends off its nest wears its patience, and every tick on
/// it restores some. It sets off for the nest each time that comes to
/// another two seconds, and gives up after a minute.
pub fn strive(mob: &mut Mob, there: bool) -> Effort {
    const RETRY: i16 = 40;
    const LIMIT: i16 = 1200;
    let spent = patience(mob);
    set_patience(mob, spent + if there { -1 } else { 1 });
    match spent {
        _ if there => Effort::Wait,
        _ if spent > LIMIT => Effort::GiveUp,
        _ if spent % RETRY == 0 => Effort::SetOff,
        _ => Effort::Wait,
    }
}

/// Drops the nest it had in mind. It strolls for a while before it picks
/// another if it gave up on the last.
pub fn forget_nest(mob: &mut Mob, tired: bool) {
    set_bound(mob, None);
    set_patience(mob, if tired { -400 } else { 0 });
}

/// True once it may look for a nest again.
pub fn rested(mob: &mut Mob) -> bool {
    let left = patience(mob).min(0);
    set_patience(mob, (left + 1).min(0));
    left == 0
}

fn patience(mob: &Mob) -> i16 {
    i16::from_le_bytes([mob.state[3], mob.state[4]])
}

fn set_patience(mob: &mut Mob, ticks: i16) {
    mob.state[3..].copy_from_slice(&ticks.to_le_bytes());
}

/// Its pace on land. The slowest shuffle barely depends on its speed.
pub fn crawl(speed: f64) -> f64 {
    0.0525 + speed * 0.125
}

/// Counts a tick of digging and returns the total.
pub fn dig(mob: &mut Mob) -> u8 {
    mob.state[1] = mob.state[1].saturating_add(1);
    mob.state[1]
}

/// Drops the eggs and everything to do with laying them.
pub fn finish_laying(mob: &mut Mob) {
    set(mob, EGGS | LAYING | HOMING, false);
    forget_nest(mob, false);
    mob.state[1] = 0;
}

/// Runs at most once every `every` ticks, when a route can be planned.
pub fn due(mob: &mut Mob, every: u8) -> bool {
    mob.state[2] = mob.state[2].saturating_sub(1);
    let due = mob.state[2] == 0 && mob.goal_update();
    if due {
        mob.state[2] = every;
    }
    due
}

/// Runs before the tick's ageing, so one loaded on the last tick of its
/// childhood still counts as young.
pub fn note_age(mob: &mut Mob) {
    if mob.age < 0 {
        set(mob, YOUNG, true);
    }
}

fn grow(mob: &mut Mob, _: &mut Rng) -> Option<PendingDrop> {
    let grown = has(mob, YOUNG) && mob.age >= 0;
    if grown {
        set(mob, YOUNG, false);
    }
    grown.then_some(&MobDrop {
        table: "minecraft:gameplay/turtle_grow",
        sound: None,
        ruled: true,
    })
}

fn sound(mob: &Mob, action: MobSound) -> &'static str {
    match (action, mob.age < 0) {
        // It only calls from land.
        (MobSound::Ambient, false) if mob.on_ground => "minecraft:entity.turtle.ambient_land",
        (MobSound::Ambient, _) => "",
        (MobSound::Hurt, true) => "minecraft:entity.turtle.hurt_baby",
        (MobSound::Death, true) => "minecraft:entity.turtle.death_baby",
        (MobSound::Step, true) => "minecraft:entity.turtle.shamble_baby",
        _ => mob.ty.sounds.get(action),
    }
}

static SHELL: aquatic::Swimmer = aquatic::Swimmer {
    air: 300,
    goal: SwimGoal::Roam,
    school: None,
    growth: aquatic::Growth::Ageable,
    spawn: None,
    amphibious: true,
    breath: Breath::Air,
    ashore: true,
    land_pace: crawl,
    stroke: 0.043,
    stroll: 100,
    ..FISH
};

pub(super) static TURTLE: MobType = MobType {
    attributes: &[TEMPT_RANGE, (Attribute::StepHeight, 1.)],
    translation: "entity.minecraft.turtle",
    max_health: 30.,
    width: 1.2_f32 as f64,
    height: 0.4_f32 as f64,
    eye_height: 0.34_f32 as f64,
    speed: 0.25,
    navigation: &aquatic::OFF_BEACH,
    follow_range: 16.,
    panic_speed: 1.2,
    tempt_speed: 1.1,
    hostile: None,
    natural_spawn: Some(NaturalSpawn::Animal {
        ground_tag: tags::block::SAND,
    }),
    breeding: Some(Breeding {
        baby_width: 0.36_f32 as f64,
        baby_height: 0.12_f32 as f64,
        baby_eye_height: 0.102_f32 as f64,
        follow_speed: 1.,
        offspring: |_, _, _, _, _| {},
        eating_sound: None,
    }),
    food: Some(tags::item::TURTLE_FOOD),
    tempt_item: None,
    tracking_range: 160.,
    riding: &Riding::ANIMAL,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0; 5],
    sounds: &MobSounds {
        ambient: "minecraft:entity.turtle.ambient_land",
        hurt: "minecraft:entity.turtle.hurt",
        death: "minecraft:entity.turtle.death",
        step: "minecraft:entity.turtle.shamble",
        noises: |_| &Noises {
            swim: "minecraft:entity.turtle.swim",
            ..Noises::NEUTRAL
        },
        ..MobSounds::OWN
    },
    hooks: MobHooks {
        land_stroll: LandStroll::Level,
        swimmer: Some(&SHELL),
        holds_station: true,
        beach: true,
        comfort: Some(Comfort::Home(glowberry_data::block::SAND)),
        clutch: Some(&Clutch {
            ready: |_, _| true,
            eggs: Eggs::Carried {
                conceive: |mob| set(mob, EGGS, true),
                laden: |mob| has(mob, EGGS),
            },
        }),
        spares_eggs: true,
        stride: Some(0.15),
        hatching: Some(&Hatching {
            place: |nth, _| ([0.3 + f64::from(nth) * 0.2, 0., 0.3], 0.),
            settle: set_home,
            cry: None,
        }),
        // Its fright runs on to the end of its last, slow route.
        panic_ticks: 160,
        partial_visits: true,
        adjacent_visits: true,
        goal: Some(crate::game::Game::turtle_goal),
        prepare_step: Some(crate::game::Game::turtle_step),
        forced_stroll: Some(|mob| has(mob, RESTLESS)),
        tick: Some(grow),
        sound: Some(sound),
        metadata: Some(|mob, values| {
            values.extend([
                (18, EntityData::Bool(has(mob, EGGS))),
                (19, EntityData::Bool(has(mob, LAYING))),
            ]);
        }),
        read_field: Some(read),
        write_fields: Some(|mob, nbt| {
            let BlockPos { x, y, z } = home(mob).unwrap_or_else(|| block_at(mob.pos));
            nbt.insert("home_pos", Tag::IntArray(Box::new([x, y, z])));
            nbt.insert("has_egg", has(mob, EGGS));
        }),
        ..MobHooks::DEFAULT
    },
};

fn read(mob: &mut Mob, key: &str, tag: &Tag) -> bool {
    match (key, tag) {
        ("home_pos", Tag::IntArray(at)) if at.len() == 3 => {
            set_home(mob, BlockPos::new(at[0], at[1], at[2]));
        }
        ("has_egg", Tag::Byte(egg)) => set(mob, EGGS, *egg != 0),
        _ => return false,
    }
    true
}
