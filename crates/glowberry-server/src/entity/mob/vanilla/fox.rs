//! What a fox shows, what it is up to and its waits fit in the inline bytes.
//! Whom it trusts, what it is after and how long it has had a meal in its
//! mouth take a record, let go of once there is nothing in it.

use super::*;
use glowberry_features::random::{Bits, Random};
use glowberry_protocol::packets::block::BlockPos;

pub const NAME: &str = "minecraft:fox";
const SNOW: u8 = 1;

/// The flags clients are sent.
pub const SITTING: u8 = 1;
pub const CROUCHING: u8 = 4;
pub const INTERESTED: u8 = 8;
pub const POUNCING: u8 = 16;
pub const SLEEPING: u8 = 32;
pub const FACE_DOWN: u8 = 64;
pub const DEFENDING: u8 = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Act {
    Idle,
    Flee,
    Stalk,
    /// Crouches with its eyes on its prey, about to leap.
    Poise,
    Pounce,
    /// Stuck head first in the snow.
    Stuck,
    Shelter,
    Chase,
    /// In the air on its way to something close by.
    Hop,
    Nap,
    /// Off to a plant with berries on it.
    Forage,
    Fetch,
    /// Off for a walk, or meaning to be if it was told to sit.
    Stroll,
    Sit,
}

impl Act {
    const ALL: [Self; 14] = [
        Self::Idle,
        Self::Flee,
        Self::Stalk,
        Self::Poise,
        Self::Pounce,
        Self::Stuck,
        Self::Shelter,
        Self::Chase,
        Self::Hop,
        Self::Nap,
        Self::Forage,
        Self::Fetch,
        Self::Stroll,
        Self::Sit,
    ];
}

/// The bytes of `Mob::state`.
const FLAGS: usize = 0;
const ACT: usize = 1;
/// Goal updates until it next looks for shelter or for berries.
pub const SHELTER: usize = 2;
pub const FORAGE: usize = 3;
/// Goal updates it has to have been left in peace for before it sleeps.
pub const DROWSE: usize = 4;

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

pub fn act(mob: &Mob) -> Act {
    Act::ALL[usize::from(mob.state[ACT] & 0x0f)]
}

/// Starts on something for a number of goal updates, if it has an end.
pub fn begin(mob: &mut Mob, act: Act, updates: u8) {
    mob.state[ACT] = (mob.state[ACT] & 0xf0) | act as u8;
    mob.goals.0[0] = updates;
}

pub fn count_down(mob: &mut Mob) -> u8 {
    mob.goals.0[0] = mob.goals.0[0].saturating_sub(1);
    mob.goals.0[0]
}

/// The way it looks as it sits, in 256ths of a turn.
pub fn look(mob: &Mob) -> u8 {
    mob.goals.0[1]
}

pub fn set_look(mob: &mut Mob, look: u8) {
    mob.goals.0[1] = look;
}

/// Ticks until it next thinks of running its prey down.
pub fn patience(mob: &Mob) -> u8 {
    mob.goals.0[2]
}

pub fn set_patience(mob: &mut Mob, ticks: u8) {
    mob.goals.0[2] = ticks;
}

/// Goal updates left of looking at a player.
pub fn glance(mob: &Mob) -> u8 {
    mob.goals.0[3]
}

pub fn set_glance(mob: &mut Mob, updates: u8) {
    mob.goals.0[3] = updates;
}

/// How many more ways it looks before it gets up.
pub fn looks(mob: &Mob) -> u8 {
    mob.state[ACT] >> 4
}

pub fn set_looks(mob: &mut Mob, looks: u8) {
    mob.state[ACT] = (mob.state[ACT] & 0x0f) | looks << 4;
}

/// Counts one of its waits down and says whether it is over.
pub fn waited(mob: &mut Mob, wait: usize) -> bool {
    let over = mob.state[wait] == 0;
    mob.state[wait] = mob.state[wait].saturating_sub(1);
    over
}

pub fn snowy(mob: &Mob) -> bool {
    mob.variant == SNOW
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mind {
    /// Up to two players it won't run from, by UUID.
    pub trusted: [Option<u128>; 2],
    /// Who it is after, by network id.
    pub prey: i32,
    /// Goal updates since it last saw them, and ticks until it can bite.
    pub unseen: u8,
    pub cooldown: u8,
    /// Where it looks in the middle of a pounce.
    pub pitch: f32,
    /// The plant it is after, ticks since it set off and since it got there.
    pub plant: Option<BlockPos>,
    pub tries: u16,
    pub waited: u8,
    /// Ticks it has had this meal in its mouth.
    pub chewed: u16,
    /// What is left of a fright it hasn't had the time for.
    pub fright: u8,
}

pub fn mind(mob: &Mob) -> Option<&Mind> {
    mob.data()
}

/// Its record, made on first use. [`tidy`] lets go of a blank one.
pub fn mind_mut(mob: &mut Mob) -> &mut Mind {
    mob.data.get_or_insert_with(|| Box::<Mind>::default());
    mob.data_mut().expect("a fox's record")
}

pub fn tidy(mob: &mut Mob) {
    if mind(mob).is_some_and(|mind| *mind == Mind::default()) {
        mob.data = None;
    }
}

pub fn trusts(mob: &Mob, player: u128) -> bool {
    mind(mob).is_some_and(|mind| mind.trusted.contains(&Some(player)))
}

/// A third takes the second's place.
pub fn trust(mob: &mut Mob, player: u128) {
    if trusts(mob, player) {
        return;
    }
    let trusted = &mut mind_mut(mob).trusted;
    trusted[usize::from(trusted[0].is_some())] = Some(player);
    mob.sync.dirty = true;
}

fn coat(biome: u16) -> u8 {
    u8::from(tags::worldgen_biome::SPAWNS_SNOW_FOXES.contains(biome)) * SNOW
}

/// One in five comes with something in its mouth.
fn mouthful<B: Bits>(rng: &mut Random<B>) -> Option<&'static str> {
    if rng.next_f32() >= 0.2 {
        return None;
    }
    Some(match rng.next_f32() {
        roll if roll < 0.05 => "emerald",
        roll if roll < 0.2 => "egg",
        roll if roll < 0.4 && rng.next_bool() => "rabbit_foot",
        roll if roll < 0.4 => "rabbit_hide",
        roll if roll < 0.6 => "wheat",
        roll if roll < 0.8 => "leather",
        _ => "feather",
    })
}

/// A group shares its first member's coat. The third and later ones are young.
fn member<B: Bits>(mob: &mut Mob, biome: u16, group: &mut Option<u8>, rng: &mut Random<B>) {
    let own = coat(biome);
    let (coat, before) = group.map_or((own, 0), |group| (group & 1, group >> 1));
    *group = Some(coat | (before + 1).min(2) << 1);
    mob.variant = coat;
    if before >= 2 {
        mob.set_age(BABY_AGE);
    }
    if let Some(item) = mouthful(rng) {
        let item = ItemId::from_name(&format!("minecraft:{item}")).unwrap();
        mob.set_equipment("mainhand", &ItemStack::new(item, 1, None), None);
    }
    mob.flags.set_pickup(true);
}

fn parent_love(parent: &Mob) -> Option<u128> {
    saved::read_uuid(parent.extra.as_deref()?, "LoveCause")
}

pub(super) static FOX: MobType = MobType {
    attributes: &[
        (Attribute::AttackDamage, 2.),
        (Attribute::SafeFallDistance, 5.),
        TEMPT_RANGE,
    ],
    translation: "entity.minecraft.fox",
    max_health: 10.,
    width: 0.6_f32 as f64,
    height: 0.7_f32 as f64,
    eye_height: 0.4_f32 as f64,
    speed: 0.3_f32 as f64,
    navigation: &navigation::Ground {
        costs: navigation::Costs::TIMID.with(
            &[
                navigation::Surface::Harmful,
                navigation::Surface::HarmfulEdge,
            ],
            0,
        ),
        ..navigation::FARM_GROUND
    },
    follow_range: 32.,
    panic_speed: 2.2,
    tempt_speed: 1.,
    hostile: None,
    natural_spawn: Some(NaturalSpawn::Animal {
        ground_tag: tags::block::FOXES_SPAWNABLE_ON,
    }),
    breeding: Some(Breeding {
        baby_width: 0.36_f32 as f64,
        baby_height: 0.42_f32 as f64,
        baby_eye_height: 0.34375,
        follow_speed: 1.25,
        offspring: |child, first, second, _, rng| {
            let parent = if rng.below(2) == 0 { first } else { second };
            child.variant = parent.variant;
            child.flags.set_pickup(true);
            for player in [first, second].into_iter().filter_map(parent_love) {
                trust(child, player);
            }
        },
        eating_sound: Some(|_| "minecraft:entity.fox.eat"),
    }),
    food: Some(tags::item::FOX_FOOD),
    tempt_item: None,
    tracking_range: 128.,
    riding: &Riding::ANIMAL,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0; 5],
    sounds: &sounds!("fox", BLOCK),
    hooks: MobHooks {
        land_stroll: LandStroll::Climb,
        pickup_on_spawn: true,
        snarls: true,
        untempted: true,
        ignores_bushes: true,
        spawns_anywhere: true,
        paddles_from: Some(0.25),
        flees_from: Some(tags::damage_type::PANIC_CAUSES),
        panic_ticks: 40,
        natural_litter: Some(member),
        item_components: &[MobComponent(
            "minecraft:fox/variant",
            "Type",
            |mob| i32::from(mob.variant),
            |mob, value| mob.variant = u8::from(value == 1) * SNOW,
        )],
        generated_litter: Some(member),
        equipment_pickup: EquipmentPickup::By(crate::game::Game::fox_takes),
        raised: Some(trust),
        belongings: Some(|mob| {
            let held = mob.equipment("mainhand");
            mob.hold(&ItemStack::EMPTY);
            SmallVec::from_iter((!held.is_empty()).then_some(held))
        }),
        sound: Some(|mob, sound| match sound {
            MobSound::Ambient if has(mob, SLEEPING) => "minecraft:entity.fox.sleep",
            _ => mob.ty.sounds.get(sound),
        }),
        cry: Some(crate::game::Game::fox_screeches),
        is_sleeping: Some(|mob| has(mob, SLEEPING)),
        goal: Some(crate::game::Game::fox_goal),
        after_move: Some(crate::game::Game::fox_moved),
        metadata: Some(|mob, values| {
            let trusted = mind(mob).map_or([None; 2], |mind| mind.trusted);
            let [first, second] =
                trusted.map(|player| EntityData::Owner(player.map(Uuid::from_u128)));
            values.extend([
                (18, EntityData::VarInt(mob.variant.into())),
                (19, EntityData::Byte(mob.state[FLAGS])),
                (20, first),
                (21, second),
            ]);
        }),
        tidy: Some(|data, kept| {
            if data.str("Type").is_none()
                && data.get("Type") != kept.and_then(|old| old.get("Type"))
            {
                data.remove("Type");
            }
        }),
        read_field: Some(read),
        write_fields: Some(|mob, nbt| {
            nbt.insert("Type", if snowy(mob) { "snow" } else { "red" });
            nbt.insert("Sleeping", has(mob, SLEEPING));
            nbt.insert("Sitting", has(mob, SITTING));
            nbt.insert("Crouching", has(mob, CROUCHING));
            let trusted = mind(mob).map_or([None; 2], |mind| mind.trusted);
            let trusted = trusted.into_iter().flatten();
            let trusted = trusted.map(|uuid| Tag::IntArray(saved::uuid_words(uuid).into()));
            nbt.insert("Trusted", trusted.collect::<Vec<_>>());
        }),
        edited: Some(|mob, before| {
            let trusted = mind(mob).map_or([None; 2], |mind| mind.trusted);
            mob.data = before;
            mind_mut(mob).trusted = trusted;
            tidy(mob);
        }),
        ..MobHooks::DEFAULT
    },
};

fn read(mob: &mut Mob, key: &str, tag: &Tag) -> bool {
    let flag = match key {
        "Type" => {
            mob.variant = u8::from(tag.as_str() == Some("snow")) * SNOW;
            return tag.as_str().is_some();
        }
        "Trusted" => {
            let Some(players) = tag.as_list() else {
                return false;
            };
            if let Some(mind) = mob.data_mut::<Mind>() {
                mind.trusted = [None; 2];
            }
            for words in players.iter().filter_map(Tag::as_int_array) {
                if let Some(uuid) = saved::uuid_from_words(words) {
                    trust(mob, uuid);
                }
            }
            return true;
        }
        "Sleeping" => SLEEPING,
        "Sitting" => SITTING,
        "Crouching" => CROUCHING,
        _ => return false,
    };
    let Some(on) = tag.as_bool() else {
        return false;
    };
    show(mob, flag, on);
    true
}
