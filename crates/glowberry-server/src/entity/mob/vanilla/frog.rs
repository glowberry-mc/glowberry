//! What a frog is doing, its rest between leaps and its eggs fit in the five
//! state bytes. The rest and the eggs save as vanilla's own memories.

use super::*;
use aquatic::{Breath, FISH, SwimGoal};
use glowberry_protocol::packets::{entity::EntityPose, play::ENTITY_POSE};

pub const NAME: &str = "minecraft:frog";

const REST_MEMORY: &str = "minecraft:long_jump_cooling_down";
const EGGS_MEMORY: &str = "minecraft:is_pregnant";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Act {
    Idle,
    Croak,
    Stroll,
    /// Gathers itself for a leap.
    Crouch,
    Leap,
    Landed,
    /// The tongue is out.
    Lick,
}

impl Act {
    const ALL: [Self; 7] = [
        Self::Idle,
        Self::Croak,
        Self::Stroll,
        Self::Crouch,
        Self::Leap,
        Self::Landed,
        Self::Lick,
    ];
}

/// Ticks a stroll has to find its route. A longer timer is the walk itself.
pub const SEARCH: u8 = 4;

const ACT: u8 = 0x0f;
const EGGS: u8 = 0x80;

/// Ticks until it next looks for somewhere to leap.
pub fn rest(mob: &Mob) -> u8 {
    mob.state[0]
}

pub fn set_rest(mob: &mut Mob, ticks: u8) {
    mob.state[0] = ticks;
}

pub fn act(mob: &Mob) -> Act {
    Act::ALL[usize::from(mob.state[1] & ACT)]
}

pub fn timer(mob: &Mob) -> u8 {
    mob.state[2]
}

pub fn begin(mob: &mut Mob, act: Act, ticks: u8) {
    mob.state[1] = (mob.state[1] & !ACT) | act as u8;
    mob.state[2] = ticks;
    mob.sync.dirty = true;
}

pub fn count_down(mob: &mut Mob) -> u8 {
    mob.state[2] = mob.state[2].saturating_sub(1);
    mob.state[2]
}

pub fn carries_eggs(mob: &Mob) -> bool {
    mob.state[1] & EGGS != 0
}

pub fn set_eggs(mob: &mut Mob, carried: bool) {
    mob.state[1] = (mob.state[1] & !EGGS) | (u8::from(carried) * EGGS);
}

/// The cell it means to land in and the launch angle in degrees. The offset
/// is at most four blocks along the ground and two up or down.
pub fn set_leap(mob: &mut Mob, target: BlockPos, degrees: u8) {
    let from = block_at(mob.pos);
    let [x, y, z] = [target.x - from.x, target.y - from.y, target.z - from.z];
    mob.state[3] = ((x + 4) * 9 + z + 4) as u8;
    mob.state[4] = ((y + 2) as u8) << 5 | (degrees - 65);
}

pub fn leap(mob: &Mob) -> (BlockPos, u8) {
    let from = block_at(mob.pos);
    let (flat, rest) = (i32::from(mob.state[3]), mob.state[4]);
    let target = BlockPos::new(
        from.x + flat / 9 - 4,
        from.y + i32::from(rest >> 5) - 2,
        from.z + flat % 9 - 4,
    );
    (target, 65 + (rest & 31))
}

/// Courtship runs up to 50 ticks past the shared minute mark.
pub fn ready(updates: u8, rng: &mut Rng) -> bool {
    rng.below(u32::from(55_u8.saturating_sub(updates).max(1))) == 0
}

static SHORE: aquatic::Swimmer = aquatic::Swimmer {
    air: 300,
    goal: SwimGoal::Roam,
    school: None,
    spawn: None,
    amphibious: true,
    breath: Breath::Air,
    ashore: true,
    // It swims over the lip before landing, without stepping up underwater.
    steps_ashore: false,
    land_pace: |speed| speed * 0.1,
    stroke: 0.02,
    level: true,
    // The frog's own goal starts every stroll.
    stroll: u32::MAX,
    ..FISH
};

pub(super) static FROG: MobType = MobType {
    attributes: &[
        (Attribute::AttackDamage, 10.),
        TEMPT_RANGE,
        (Attribute::StepHeight, 1.),
    ],
    translation: "entity.minecraft.frog",
    max_health: 10.,
    width: 0.5,
    height: 0.5,
    eye_height: 0.425_f32 as f64,
    speed: 1.,
    navigation: &aquatic::ON_SHORE,
    follow_range: 16.,
    panic_speed: 2.,
    tempt_speed: 1.25,
    hostile: None,
    natural_spawn: Some(NaturalSpawn::Animal {
        ground_tag: tags::block::FROGS_SPAWNABLE_ON,
    }),
    breeding: Some(Breeding {
        baby_width: 0.5,
        baby_height: 0.5,
        baby_eye_height: 0.425_f32 as f64,
        follow_speed: 1.,
        offspring: |_, _, _, _, _| {},
        eating_sound: Some(|_| "minecraft:entity.frog.eat"),
    }),
    food: Some(tags::item::FROG_FOOD),
    tempt_item: None,
    tracking_range: 160.,
    riding: &Riding::ANIMAL,
    descent_scale: None,
    appearance: Some(Variant {
        component: "minecraft:frog/variant",
        registry: "minecraft:frog_variant",
        default: "minecraft:temperate",
    }),
    voice: None,
    initial_state: [0; 5],
    sounds: &sounds!("frog"),
    hooks: MobHooks {
        swimmer: Some(&SHORE),
        holds_station: true,
        young_chance: 0.,
        first_waits: Some(|mob, rng| {
            rng.below(1);
            set_rest(mob, 100 + rng.below(41) as u8);
        }),
        clutch: Some(&Clutch {
            ready,
            eggs: Eggs::Carried {
                // The mother always takes a stroll before she looks for water.
                conceive: |mob| {
                    set_eggs(mob, true);
                    mob.reset_navigation();
                    begin(mob, Act::Stroll, SEARCH);
                },
                laden: |_| false,
            },
        }),
        no_young: true,
        eating_volume: 2.,
        fall_cushion: 5.,
        // Its fright runs on to the end of its last route.
        panic_ticks: 130,
        glides: Some(|mob| act(mob) == Act::Leap),
        goal: Some(crate::game::Game::frog_goal),
        prepare_step: Some(crate::game::Game::frog_step),
        forced_stroll: Some(|mob| act(mob) == Act::Stroll && (1..=SEARCH).contains(&timer(mob))),
        partial_visits: true,
        landed: Some(|mob, _| {
            if act(mob) == Act::Leap {
                begin(mob, Act::Landed, 0);
            }
        }),
        initial_metadata: Some(|mob, values| {
            values.push((18, EntityData::FrogVariant(mob.variant)));
        }),
        metadata: Some(|mob, values| {
            let pose = match act(mob) {
                Act::Croak => EntityPose::Croaking,
                Act::Leap => EntityPose::LongJumping,
                Act::Lick => EntityPose::UsingTongue,
                _ => EntityPose::Standing,
            };
            let prey = (mob.goals.in_love() == 0)
                .then(|| u32::try_from(mob.goal_target).ok().filter(|&id| id != 0));
            values.extend([
                (ENTITY_POSE, EntityData::Pose(pose)),
                (19, EntityData::OptionalUnsignedInt(prey.flatten())),
            ]);
        }),
        read_field: Some(read),
        write_fields: Some(|mob, nbt| {
            nbt.insert("InLove", mob.goals.in_love());
        }),
        write_memories: Some(write_memories),
        ..MobHooks::DEFAULT
    },
};

fn read(mob: &mut Mob, key: &str, tag: &Tag) -> bool {
    if key != "Brain" {
        return false;
    }
    let Some(memories) = tag.as_compound().and_then(|b| b.compound("memories")) else {
        return false;
    };
    if let Some(ticks) = memories
        .compound(REST_MEMORY)
        .and_then(|memory| memory.int("value"))
    {
        set_rest(mob, ticks.clamp(0, 255) as u8);
    }
    set_eggs(mob, memories.contains(EGGS_MEMORY));
    memories
        .iter()
        .all(|(name, _)| matches!(name, REST_MEMORY | EGGS_MEMORY))
}

fn write_memories(mob: &Mob, nbt: &mut Compound) {
    let Some(memories) = nbt
        .compound_mut("Brain")
        .and_then(|brain| brain.compound_mut("memories"))
    else {
        return;
    };
    memories.remove(REST_MEMORY);
    memories.remove(EGGS_MEMORY);
    if rest(mob) > 0 {
        memories.insert(
            REST_MEMORY,
            Compound::new().with("value", i32::from(rest(mob))),
        );
    }
    if carries_eggs(mob) {
        memories.insert(EGGS_MEMORY, Compound::new().with("value", Compound::new()));
    }
}
