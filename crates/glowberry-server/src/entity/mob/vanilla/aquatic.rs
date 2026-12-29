//! A school refers to its leader by network id. The rest of a swimmer's
//! state fits in the existing mob bytes and is saved only where vanilla does.

mod bucket;
pub use bucket::{Contents, catch, release};
mod movement;
pub(super) const WATER: movement::Water = movement::Water::FISH;
pub(super) const GUARDIAN: movement::Water = movement::Water {
    retry_dry: true,
    ..WATER
};
pub(super) const AMPHIBIOUS: movement::Water = movement::Water::AXOLOTL;
pub(super) const UNDEAD: movement::Water = movement::Water::DROWNED;
pub(super) const ON_SHORE: movement::Water = movement::Water {
    dry_stroll: super::frog::carries_eggs,
    ..movement::Water::SHORE
};
pub(super) const OFF_BEACH: movement::Water = movement::Water::BEACH;
pub(super) const DIVING: movement::Water = movement::Water {
    dives: true,
    ..movement::Water::SEA
};
pub(super) const OPEN_SEA: movement::Water = movement::Water::SEA;
use super::*;

pub const PLAY_DEAD_MEMORY: &str = "minecraft:play_dead_ticks";
const HUNTING_MEMORY: &str = "minecraft:has_hunting_cooldown";
pub const HUNTING_DELAY: u16 = 2400;

/// A water spawn tests cheap block and depth predicates before asking for light or biome.
pub struct WaterColumn<'a> {
    pub relative_y: i32,
    pub blocks: [BlockState; 3],
    pub brightness: &'a dyn Fn() -> u8,
    pub biome: &'a dyn Fn() -> u16,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Bucket {
    pub item: &'static str,
    /// Whether the animal shares it with water, or goes in an empty one.
    pub wet: bool,
    pub fill: &'static str,
    pub empty: &'static str,
    pub release: &'static str,
    pub dry_release: &'static str,
}

impl Bucket {
    /// What it was before the animal went in.
    pub fn empty_item(&self) -> &'static str {
        if self.wet {
            "minecraft:water_bucket"
        } else {
            "minecraft:bucket"
        }
    }
}

/// The optional synchronised appearance occupies the same four inline bytes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Appearance {
    Plain,
    Size,
    Pattern,
    Inflation,
    Darkening,
    Colour,
}
use Appearance::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Growth {
    Fixed,
    Ageable,
    Larva,
}

/// How a swimmer reacts to other entities, independent of how it moves.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SwimGoal {
    Roam,
    AvoidPlayers,
    Hunt,
}

/// What a swimmer breathes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Breath {
    /// Water. It dries out on land.
    Water,
    /// Without AI, recover air on land and in water.
    WaterWithAi,
    /// Air. The `can_breathe_under_water` tag spares it the trips to the surface.
    Air,
}

pub struct Resentment {
    /// Others of its kind this close join in.
    pub pod: f64,
    /// Given the attacker's network id.
    /// Takes the attacker, and whether it was this one that got hurt.
    pub remember: fn(&mut Mob, i32, bool),
}

pub type SwimSteer = fn(&mut Mob, Option<navigation::Step>, bool, &mut Rng) -> bool;
pub type SwimDrift = fn(&dyn Terrain, &mut Mob, &mut Rng);

/// Register the same rules for movement, spawning and bucket interactions.
/// A new fish can override just the fields that differ from FISH.
pub struct Swimmer {
    pub air: i16,
    pub range: f64,
    pub cluster: u8,
    pub spawn: Option<fn(&WaterColumn<'_>) -> bool>,
    pub school: Option<u8>,
    pub flop: Option<&'static str>,
    pub bucket: Option<Bucket>,
    pub appearance: Appearance,
    pub goal: SwimGoal,
    pub jet: bool,
    pub amphibious: bool,
    pub growth: Growth,
    pub tracking_range: f64,
    /// Idle roam denominator per goal update.
    pub stroll: u32,
    /// Picks a first destination on the second tick, before ordinary strolls.
    pub early_stroll: bool,
    /// How many blocks short a stroll can finish.
    pub stroll_reach: u32,
    /// Turns its walking speed into the one it manages on shore.
    pub land_pace: fn(f64) -> f64,
    /// Acceleration in water at speed 1.
    pub stroke: f64,
    /// How hard water pushes it up.
    pub lift: f64,
    /// The goal sets its gaze independently of the swimming stroke.
    pub level: bool,
    pub breath: Breath,
    /// Turns on whoever hits it.
    pub resents: Option<Resentment>,
    /// What a larva becomes at this age, and the sound of it.
    pub adult: Option<(&'static str, i32, &'static str)>,
    /// Swimming routes can end on the bank.
    pub ashore: bool,
    /// Can step onto the bank while its feet are still under water.
    pub steps_ashore: bool,
    pub steer: Option<SwimSteer>,
    pub drift: Option<SwimDrift>,
}

pub(super) fn open_water(column: &WaterColumn<'_>) -> bool {
    let [below, _, above] = column.blocks;
    below.data().fluid.is_water() && above == block::WATER
}

pub const FISH: Swimmer = Swimmer {
    air: 300,
    range: 64.,
    cluster: 8,
    spawn: Some(|c| open_water(c) && (-13..=0).contains(&c.relative_y)),
    school: Some(8),
    flop: None,
    bucket: None,
    appearance: Plain,
    goal: SwimGoal::AvoidPlayers,
    jet: false,
    amphibious: false,
    growth: Growth::Fixed,
    tracking_range: 64.,
    stroll: 20,
    early_stroll: false,
    stroll_reach: 0,
    land_pace: |speed| speed * 0.075,
    stroke: 0.025,
    lift: 0.005,
    level: false,
    breath: Breath::Water,
    resents: None,
    adult: None,
    ashore: false,
    steps_ashore: true,
    steer: None,
    drift: None,
};

const JET: Swimmer = Swimmer {
    goal: SwimGoal::Roam,
    jet: true,
    growth: Growth::Ageable,
    tracking_range: 128.,
    range: 128.,
    cluster: 4,
    school: None,
    ..FISH
};

const fn fish_bucket(item: &'static str, release: &'static str) -> Option<Bucket> {
    Some(Bucket {
        item,
        wet: true,
        fill: "minecraft:item.bucket.fill_fish",
        empty: "minecraft:item.bucket.empty_fish",
        release,
        dry_release: release,
    })
}

macro_rules! fish {
    ($name:literal) => {
        MobSounds {
            noises: |_| &Noises {
                swim: "minecraft:entity.fish.swim",
                ..Noises::NEUTRAL
            },
            ..sounds!($name, SILENT)
        }
    };
}

macro_rules! swimmer {
    ($kind:expr, $name:literal, $sounds:expr, $width:expr, $height:expr, $eye:expr, $health:expr) => {
        definition(
            $kind,
            concat!("entity.minecraft.", $name),
            &$sounds,
            [$width, $height, $eye],
            $health,
        )
    };
}

pub(super) fn register(registry: &mut MobRegistry) {
    const SHOAL: Swimmer = Swimmer {
        stroll_reach: 1,
        ..FISH
    };
    static COD: MobType = swimmer!(
        &Swimmer {
            flop: Some("minecraft:entity.cod.flop"),
            bucket: fish_bucket("minecraft:cod_bucket", "minecraft:entity.cod.ambient"),
            ..SHOAL
        },
        "cod",
        fish!("cod"),
        0.5,
        0.3,
        0.195,
        3.0
    );
    static SALMON: MobType = swimmer!(
        &Swimmer {
            appearance: Size,
            school: Some(5),
            cluster: 5,
            flop: Some("minecraft:entity.salmon.flop"),
            bucket: fish_bucket("minecraft:salmon_bucket", "minecraft:entity.salmon.ambient"),
            ..SHOAL
        },
        "salmon",
        fish!("salmon"),
        0.7,
        0.4,
        0.26,
        3.0
    );
    static TROPICAL: MobType = swimmer!(
        &Swimmer {
            appearance: Pattern,
            flop: Some("minecraft:entity.tropical_fish.flop"),
            bucket: fish_bucket(
                "minecraft:tropical_fish_bucket",
                "minecraft:entity.tropical_fish.ambient"
            ),
            spawn: Some(|c| open_water(c)
                && ((-13..=0).contains(&c.relative_y)
                    || tags::worldgen_biome::ALLOWS_TROPICAL_FISH_SPAWNS_AT_ANY_HEIGHT
                        .contains((c.biome)()))),
            ..SHOAL
        },
        "tropical_fish",
        fish!("tropical_fish"),
        0.5,
        0.4,
        0.26,
        3.0
    );
    static PUFFER: MobType = swimmer!(
        &Swimmer {
            appearance: Inflation,
            school: None,
            flop: Some("minecraft:entity.puffer_fish.flop"),
            bucket: fish_bucket("minecraft:pufferfish_bucket", ""),
            ..SHOAL
        },
        "pufferfish",
        fish!("puffer_fish"),
        0.7,
        0.7,
        0.455,
        3.0
    );
    static SQUID: MobType = swimmer!(&JET, "squid", sounds!("squid", HUSHED), 0.8, 0.8, 0.4, 10.0);
    static GLOW: MobType = swimmer!(
        &Swimmer {
            appearance: Darkening,
            tracking_range: 160.,
            spawn: Some(|c| c.relative_y < -32
                && c.blocks[1] == block::WATER
                && (c.brightness)() == 0),
            ..JET
        },
        "glow_squid",
        sounds!("glow_squid", HUSHED),
        0.8,
        0.8,
        0.4,
        10.0
    );
    static AXOLOTL: MobType = swimmer!(
        &Swimmer {
            air: 6000,
            range: 128.,
            cluster: 4,
            school: None,
            goal: SwimGoal::Hunt,
            amphibious: true,
            lift: 0.,
            growth: Growth::Ageable,
            tracking_range: 160.,
            stroll: 4,
            early_stroll: true,
            appearance: Colour,
            spawn: Some(|c| tags::block::AXOLOTLS_SPAWNABLE_ON.contains(c.blocks[0].block().0)),
            bucket: Some(Bucket {
                item: "minecraft:axolotl_bucket",
                wet: true,
                fill: "minecraft:item.bucket.fill_axolotl",
                empty: "minecraft:item.bucket.empty_axolotl",
                release: "minecraft:entity.axolotl.idle_water",
                dry_release: "minecraft:entity.axolotl.idle_air"
            }),
            ..FISH
        },
        "axolotl",
        MobSounds {
            noises: |_| {
                &Noises {
                    swim: "minecraft:entity.axolotl.swim",
                    splash: "minecraft:entity.axolotl.splash",
                    ..Noises::NEUTRAL
                }
            },
            ..sounds!("axolotl", BLOCK)
        },
        0.75,
        0.42,
        0.2751,
        14.0
    );
    static TADPOLE: MobType = swimmer!(
        &Swimmer {
            range: 128.,
            goal: SwimGoal::Roam,
            growth: Growth::Larva,
            adult: Some(("minecraft:frog", 24_000, "minecraft:entity.tadpole.grow_up")),
            tracking_range: 160.,
            stroll: 12,
            early_stroll: true,
            school: None,
            spawn: None,
            flop: Some("minecraft:entity.tadpole.flop"),
            bucket: Some(Bucket {
                item: "minecraft:tadpole_bucket",
                wet: true,
                fill: "minecraft:item.bucket.fill_tadpole",
                empty: "minecraft:item.bucket.empty_tadpole",
                release: "",
                dry_release: ""
            }),
            ..FISH
        },
        "tadpole",
        fish!("tadpole"),
        0.4,
        0.3,
        0.19500001,
        6.0
    );
    registry.register("minecraft:cod", &COD);
    registry.register("minecraft:salmon", &SALMON);
    registry.register("minecraft:tropical_fish", &TROPICAL);
    registry.register("minecraft:pufferfish", &PUFFER);
    registry.register("minecraft:squid", &SQUID);
    registry.register("minecraft:glow_squid", &GLOW);
    registry.register("minecraft:axolotl", &AXOLOTL);
    registry.register("minecraft:tadpole", &TADPOLE);
}

/// Fast swimmers cut a corner of their route once they're this close to it.
pub fn nears(mob: &Mob, node: BlockPos, radius: f64) -> bool {
    let away = [
        f64::from(node.x) + 0.5 - mob.pos[0],
        f64::from(node.y) - mob.pos[1],
        f64::from(node.z) + 0.5 - mob.pos[2],
    ];
    away.map(|v| v * v).iter().sum::<f64>() < radius * radius
}

pub const fn definition(
    kind: &'static Swimmer,
    translation: &'static str,
    sounds: &'static MobSounds,
    [width, height, eyes]: [f32; 3],
    max_health: f32,
) -> MobType {
    let hunter = matches!(kind.goal, SwimGoal::Hunt);
    let larva = matches!(kind.growth, Growth::Larva);
    MobType {
        attributes: if hunter {
            &[
                (Attribute::AttackDamage, 2.),
                TEMPT_RANGE,
                (Attribute::StepHeight, 1.),
            ]
        } else if larva {
            &[TEMPT_RANGE]
        } else {
            &[]
        },
        translation,
        width: width as f64,
        height: height as f64,
        eye_height: eyes as f64,
        max_health,
        sounds,
        speed: if kind.amphibious || larva { 1.0 } else { 0.7 },
        navigation: if kind.amphibious { &AMPHIBIOUS } else { &WATER },
        follow_range: 16.0,
        panic_speed: 1.25,
        tempt_speed: 1.0,
        breeding: if hunter {
            Some(Breeding {
                baby_width: 0.375,
                baby_height: 0.21_f32 as f64,
                baby_eye_height: 0.13755_f32 as f64,
                follow_speed: 1.0,
                offspring: |baby, parent, mate, _, rng| {
                    baby.variant = if rng.below(1200) == 0 {
                        4
                    } else if rng.below(2) == 0 {
                        parent.variant
                    } else {
                        mate.variant
                    };
                    Arc::make_mut(baby.extra.get_or_insert_with(Default::default))
                        .insert("PersistenceRequired", true);
                },
                eating_sound: None,
            })
        } else {
            None
        },
        hostile: None,
        natural_spawn: if kind.spawn.is_none() {
            None
        } else {
            Some(NaturalSpawn::Water(kind))
        },
        food: if hunter {
            Some(tags::item::AXOLOTL_FOOD)
        } else if larva {
            Some(tags::item::FROG_FOOD)
        } else {
            None
        },
        tempt_item: None,
        tracking_range: kind.tracking_range,
        riding: if hunter {
            &Riding::ANIMAL
        } else {
            &Riding::DEFAULT
        },
        descent_scale: None,
        appearance: None,
        voice: None,
        initial_state: match kind.appearance {
            Size => [0, 1, 0, 0, 0],
            _ if larva => [1, 0, 0, 0, 0],
            _ => [0; 5],
        },
        hooks: MobHooks {
            comfort: Some(Comfort::Anywhere),
            swimmer: Some(kind),
            item_components: match kind.appearance {
                Colour => &[MobComponent(
                    "minecraft:axolotl/variant",
                    "Variant",
                    |mob| i32::from(mob.variant),
                    |mob, value| mob.variant = value.clamp(0, 4) as u8,
                )],
                Size => &[MobComponent(
                    "minecraft:salmon/size",
                    "type",
                    |mob| i32::from(mob.state[1]),
                    |mob, value| mob.state[1] = value.clamp(0, 2) as u8,
                )],
                Pattern => &[
                    MobComponent(
                        "minecraft:tropical_fish/pattern",
                        "Variant",
                        |mob| pattern(mob) & 0xffff,
                        |mob, value| {
                            if matches!(value & 255, 0 | 1) && (0..6).contains(&(value >> 8)) {
                                mob.state[1..3].copy_from_slice(&(value as u16).to_le_bytes());
                            }
                        },
                    ),
                    MobComponent(
                        "minecraft:tropical_fish/base_color",
                        "Variant",
                        |mob| i32::from(mob.state[3]),
                        |mob, value| mob.state[3] = value as u8 & 15,
                    ),
                    MobComponent(
                        "minecraft:tropical_fish/pattern_color",
                        "Variant",
                        |mob| i32::from(mob.state[4]),
                        |mob, value| mob.state[4] = value as u8 & 15,
                    ),
                ],
                _ => &[],
            },
            // Idle shoals cover about three blocks in the 100 tick pool plots.
            stroll_speed: if kind.school.is_some() {
                Some(0.9)
            } else {
                None
            },
            no_young: larva,
            holds_station: true,
            cluster_limit: kind.cluster,
            baby_dimensions: if kind.jet {
                Some([0.5, 0.5, 0.25])
            } else {
                None
            },
            scale: match kind.appearance {
                Size => Some(|m| [0.5, 1.0, 1.5][usize::from(m.state[1])]),
                Inflation => Some(|m| [0.5, 0.7, 1.0][usize::from(m.state[1])]),
                _ => None,
            },
            persistent: Some(from_bucket),
            young_chance: if kind.jet { 0.05 } else { 0. },
            metadata: Some(metadata),
            read_field: Some(read),
            write_fields: Some(write),
            write_memories: if hunter { Some(write_memories) } else { None },

            generated: Some(|mob, _, _, rng| {
                let seed = rng.below(i32::MAX);
                initialise(mob, &mut Rng::seeded(seed as u64));
            }),
            summoned: Some(|mob, tag, rng, literal| {
                if literal && matches!(species(mob).appearance, Colour) {
                    return;
                }
                if !tag.contains("type") && !tag.contains("Variant") {
                    initialise(mob, rng);
                }
            }),
            sound: Some(|mob, action| match (species(mob).appearance, action) {
                (_, MobSound::Ambient) if species(mob).growth == Growth::Larva => "",
                (Inflation, MobSound::Ambient) => "",
                (Colour, MobSound::Ambient) if mob.air < 6000 => {
                    "minecraft:entity.axolotl.idle_air"
                }
                (Colour, MobSound::Ambient) => "minecraft:entity.axolotl.idle_water",
                _ => mob.ty.sounds.get(action),
            }),
            ..MobHooks::DEFAULT
        },
    }
}

pub(super) fn species(mob: &Mob) -> &'static Swimmer {
    mob.ty.hooks.swimmer.expect("registered swimmer")
}

// The common school colours are the 22 repeated packed variants measured
// across natural groups. Rare individuals roll the four fields separately.
const COMMON: [i32; 22] = [
    118161664, 117506305, 117441793, 234882305, 117899265, 67764993, 16778497, 459008, 918529,
    101253888, 918273, 67699456, 67108865, 67110144, 235340288, 50660352, 185008129, 917504,
    117441025, 65536, 67371009, 50726144,
];

fn initialise(mob: &mut Mob, rng: &mut Rng) {
    match species(mob).appearance {
        Size => {
            mob.state[1] = match rng.below(6) {
                0..=1 => 0,
                2..=4 => 1,
                _ => 2,
            }
        }
        Pattern => {
            let packed = if rng.next_f32() < 0.9 {
                COMMON[rng.below(COMMON.len() as u32) as usize]
            } else {
                i32::from_le_bytes([
                    rng.below(2) as u8,
                    rng.below(6) as u8,
                    rng.below(16) as u8,
                    rng.below(16) as u8,
                ])
            };
            set_pattern(mob, packed);
        }
        Colour => mob.variant = rng.below(4) as u8,
        _ => {}
    }
}

pub fn pattern(mob: &Mob) -> i32 {
    i32::from_le_bytes(mob.state[1..].try_into().unwrap())
}

pub fn set_pattern(mob: &mut Mob, packed: i32) {
    let [shape, pattern, body, spots] = packed.to_le_bytes();
    let fields = [shape.min(1), pattern.min(5), body & 15, spots & 15];
    mob.state[1..].copy_from_slice(&fields);
}

pub fn from_bucket(mob: &Mob) -> bool {
    mob.state[0] != 0
}

/// How far to dart on each axis, if a player startled it. It sets off for one
/// of the eight compass points roughly away from them and keeps to it, a
/// leader even beyond the detection radius. A follower makes a short dash
/// before it can go back to the school.
pub fn avoid_player(
    mob: &mut Mob,
    nearest: Option<(f64, [f64; 3])>,
    rng: &mut Rng,
) -> Option<[f64; 2]> {
    let [x, _, z] = mob.pos;
    let [_, _, _, time, compass] = &mut mob.goals.0;
    let Some((distance, near)) = nearest.filter(|(distance, _)| *distance < 256.) else {
        *time = 0;
        return None;
    };
    if *time == 0 && distance < 64. {
        *time = 100;
        let away = (z - near[2]).atan2(x - near[0]).to_degrees();
        let quarters = (away + rng.between_f64(-90., 90.)) / 90.;
        // A route from block to block starts on a diagonal unless it is
        // nearly straight along an axis.
        let straight = (quarters - quarters.round()).abs() < 1. / 6.;
        let heading = if straight {
            quarters.round() * 2.
        } else {
            quarters.floor() * 2. + 1.
        };
        *compass = heading.rem_euclid(8.) as u8;
    }
    *time = time.saturating_sub(1);
    let regroup = if mob.goal_target == 0 { 0 } else { 93 };
    (*time > regroup).then(|| {
        let (sin, cos) = (f64::from(*compass) * 45.).to_radians().sin_cos();
        [cos, sin].map(|v| v * distance.sqrt().max(1.))
    })
}

/// Ends a dash, so that whoever is still too close starts another.
pub fn stop_dash(mob: &mut Mob) {
    mob.goals.0[3] = 0;
}

pub fn playing_dead(mob: &Mob) -> bool {
    mob.ty
        .hooks
        .swimmer
        .is_some_and(|s| s.goal == SwimGoal::Hunt)
        && (2..=200).contains(&mob.state[1])
}

pub fn hunting_delay(mob: &Mob) -> u16 {
    u16::from_le_bytes([mob.state[2], mob.state[3]])
}

pub fn set_hunting_delay(mob: &mut Mob, ticks: u16) {
    mob.state[2..4].copy_from_slice(&ticks.to_le_bytes());
}

#[derive(Default)]
pub struct Group {
    leader: i32,
    colour: Option<i32>,
    parents: [u8; 2],
}

impl Group {
    pub(crate) fn live_pattern(
        &mut self,
        mob: &mut Mob,
        rng: &mut glowberry_features::random::CarverRandom,
    ) -> bool {
        if self.colour.is_none() {
            let common = rng.next_f32() < 0.9;
            let packed = if common {
                COMMON[rng.below(COMMON.len() as i32) as usize]
            } else {
                let pattern = rng.below(12) as u8;
                i32::from_le_bytes([
                    pattern % 2,
                    pattern / 2,
                    rng.below(16) as u8,
                    rng.below(16) as u8,
                ])
            };
            set_pattern(mob, packed);
            return !common;
        }
        false
    }

    pub fn join(
        &mut self,
        mob: &mut Mob,
        index: u8,
        rng: &mut glowberry_features::random::Random<impl glowberry_features::random::Bits>,
    ) {
        let kind = species(mob);
        if kind.school.is_some() {
            mob.goal_target = self.leader;
            if self.leader == 0 {
                self.leader = mob.id;
            }
        }
        if kind.appearance == Pattern {
            if let Some(packed) = self.colour {
                set_pattern(mob, packed);
            } else if COMMON.contains(&pattern(mob)) {
                self.colour = Some(pattern(mob));
            }
        }
        if kind.appearance == Colour {
            if index == 0 {
                self.parents = [mob.variant, rng.below(4) as u8];
            }
            mob.variant = self.parents[rng.below(2) as usize];
            if index >= 2 {
                mob.set_age(BABY_AGE);
            }
        }
    }
}

fn read(mob: &mut Mob, key: &str, tag: &Tag) -> bool {
    match (species(mob).appearance, key) {
        (_, "FromBucket") if species(mob).bucket.is_some() => {
            mob.state[0] =
                u8::from(species(mob).growth == Growth::Larva || tag.as_bool() == Some(true))
        }
        (Size, "type") => {
            mob.state[1] = match tag.as_str() {
                Some("small") => 0,
                Some("large") => 2,
                _ => 1,
            }
        }
        (Pattern, "Variant") => set_pattern(mob, tag.as_int().unwrap_or_default()),
        (Inflation, "PuffState") => {
            mob.state[1] = tag.as_int().unwrap_or_default().clamp(0, 2) as u8
        }
        (Darkening, "DarkTicksRemaining") => {
            mob.state[1] = tag.as_int().unwrap_or_default().clamp(0, 100) as u8
        }
        (Colour, "Variant") => mob.variant = tag.as_int().unwrap_or_default().clamp(0, 4) as u8,
        (_, "Brain") if species(mob).goal == SwimGoal::Hunt => {
            let Some(memories) = tag
                .as_compound()
                .and_then(|brain| brain.compound("memories"))
            else {
                return false;
            };
            if let Some(ticks) = memories
                .compound(HUNTING_MEMORY)
                .and_then(|v| v.long("ttl"))
            {
                set_hunting_delay(mob, ticks.clamp(0, i64::from(HUNTING_DELAY)) as u16);
            }
            // Zero is saved for the final tick, before the memory disappears.
            if let Some(ticks) = memories
                .compound(PLAY_DEAD_MEMORY)
                .and_then(|v| v.int("value"))
            {
                mob.state[1] = ticks.clamp(0, 200) as u8 + 1;
            }
            return memories
                .iter()
                .all(|(k, _)| matches!(k, HUNTING_MEMORY | PLAY_DEAD_MEMORY));
        }
        _ => return false,
    }
    true
}

fn write(mob: &Mob, nbt: &mut Compound) {
    let kind = species(mob);
    if kind.bucket.is_some() {
        nbt.insert("FromBucket", from_bucket(mob));
    }
    match kind.appearance {
        Size => {
            nbt.insert(
                "type",
                ["small", "medium", "large"][usize::from(mob.state[1])],
            );
        }
        Pattern => {
            nbt.insert("Variant", pattern(mob));
        }
        Inflation => {
            nbt.insert("PuffState", i32::from(mob.state[1]));
        }
        Darkening => {
            nbt.insert("DarkTicksRemaining", i32::from(mob.state[1]));
        }
        Colour => {
            nbt.insert("Variant", i32::from(mob.variant));
        }
        _ => {}
    }
}

/// Merge live timers after restoring the unmodelled memories.
pub fn write_memories(mob: &Mob, nbt: &mut Compound) {
    let Some(memories) = nbt
        .compound_mut("Brain")
        .and_then(|b| b.compound_mut("memories"))
    else {
        return;
    };
    if let Some(ticks) = mob.state[1].checked_sub(1) {
        memories.insert(
            PLAY_DEAD_MEMORY,
            Compound::new().with("value", i32::from(ticks)),
        );
    } else {
        memories.remove(PLAY_DEAD_MEMORY);
    }
    let remaining = hunting_delay(mob);
    if remaining == 0 {
        memories.remove(HUNTING_MEMORY);
    } else {
        memories.insert(
            HUNTING_MEMORY,
            Compound::new()
                .with("value", true)
                .with("ttl", i64::from(remaining)),
        );
    }
}

fn metadata(mob: &Mob, values: &mut Metadata<'_>) {
    let kind = species(mob);
    if kind.flop.is_some() {
        values.push((
            16,
            EntityData::Bool(from_bucket(mob) && kind.growth == Growth::Fixed),
        ));
    }
    match kind.appearance {
        Pattern => values.push((17, EntityData::VarInt(pattern(mob)))),
        Size | Inflation => values.push((17, EntityData::VarInt(i32::from(mob.state[1])))),
        Darkening => values.push((18, EntityData::VarInt(i32::from(mob.state[1])))),
        Colour => values.extend([
            (18, EntityData::VarInt(i32::from(mob.variant))),
            (19, EntityData::Bool(mob.ticks > 0 && playing_dead(mob))),
            (20, EntityData::Bool(from_bucket(mob))),
        ]),
        _ => {}
    }
}
