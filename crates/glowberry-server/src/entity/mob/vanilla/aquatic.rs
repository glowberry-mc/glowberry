//! A school refers to its leader by network id. The rest of a swimmer's
//! state fits in the existing mob bytes and is saved only where vanilla does.

mod bucket;
pub use bucket::{catch, release};
mod movement;
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Species {
    Cod,
    Salmon,
    Tropical,
    Puffer,
    Squid,
    Glow,
    Axolotl,
    Tadpole,
}
use Species::*;

const HUNTING_MEMORY: &str = "minecraft:has_hunting_cooldown";
pub const HUNTING_DELAY: u16 = 2400;

impl Species {
    pub const fn fish(self) -> bool {
        matches!(self, Cod | Salmon | Tropical | Puffer)
    }

    pub const fn squid(self) -> bool {
        matches!(self, Squid | Glow)
    }

    pub fn school(self) -> Option<u8> {
        match self {
            Cod | Tropical => Some(8),
            Salmon => Some(5),
            _ => None,
        }
    }

    pub fn cluster(self) -> u8 {
        match self {
            Cod | Tropical | Puffer | Tadpole => 8,
            Salmon => 5,
            _ => 4,
        }
    }

    pub fn range(self) -> f64 {
        if self.fish() { 64.0 } else { 128.0 }
    }

    pub fn air(self) -> i16 {
        if self == Axolotl { 6000 } else { 300 }
    }
}

macro_rules! swimmer {
    ($kind:ident, $name:literal, $sound:literal, $width:expr, $height:expr, $eye:expr, $health:expr) => {
        definition(
            $kind,
            concat!("entity.minecraft.", $name),
            &sounds!($sound),
            [$width, $height, $eye],
            $health,
        )
    };
}

pub(super) fn register(registry: &mut MobRegistry) {
    static COD: MobType = swimmer!(Cod, "cod", "cod", 0.5, 0.3, 0.195, 3.0);
    static SALMON: MobType = swimmer!(Salmon, "salmon", "salmon", 0.7, 0.4, 0.26, 3.0);
    static TROPICAL: MobType = swimmer!(
        Tropical,
        "tropical_fish",
        "tropical_fish",
        0.5,
        0.4,
        0.26,
        3.0
    );
    static PUFFER: MobType = swimmer!(Puffer, "pufferfish", "puffer_fish", 0.7, 0.7, 0.455, 3.0);
    static SQUID: MobType = swimmer!(Squid, "squid", "squid", 0.8, 0.8, 0.4, 10.0);
    static GLOW: MobType = swimmer!(Glow, "glow_squid", "glow_squid", 0.8, 0.8, 0.4, 10.0);
    static AXOLOTL: MobType = swimmer!(Axolotl, "axolotl", "axolotl", 0.75, 0.42, 0.2751, 14.0);
    static TADPOLE: MobType = swimmer!(Tadpole, "tadpole", "tadpole", 0.4, 0.3, 0.19500001, 6.0);
    registry.register("minecraft:cod", &COD);
    registry.register("minecraft:salmon", &SALMON);
    registry.register("minecraft:tropical_fish", &TROPICAL);
    registry.register("minecraft:pufferfish", &PUFFER);
    registry.register("minecraft:squid", &SQUID);
    registry.register("minecraft:glow_squid", &GLOW);
    registry.register("minecraft:axolotl", &AXOLOTL);
    registry.register("minecraft:tadpole", &TADPOLE);
}

const fn definition(
    kind: Species,
    translation: &'static str,
    sounds: &'static MobSounds,
    [width, height, eyes]: [f32; 3],
    max_health: f32,
) -> MobType {
    let amphibian = matches!(kind, Axolotl);
    MobType {
        translation,
        width: width as f64,
        height: height as f64,
        eye_height: eyes as f64,
        max_health,
        sounds,
        speed: if amphibian || matches!(kind, Tadpole) {
            1.0
        } else {
            0.7
        },
        navigation: &movement::Water,
        follow_range: 16.0,
        panic_speed: 1.25,
        tempt_speed: 1.0,
        breeding: if amphibian {
            Some(Breeding {
                baby_width: 0.375,
                baby_height: 0.21_f32 as f64,
                baby_eye_height: 0.13755_f32 as f64,
                follow_speed: 1.0,
                offspring: |baby, parent, mate, rng| {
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
        natural_spawn: if matches!(kind, Tadpole) {
            None
        } else {
            Some(NaturalSpawn::Water(kind))
        },
        food: if amphibian {
            Some(tags::item::AXOLOTL_FOOD)
        } else {
            None
        },
        tempt_item: None,
        tracking_range: match kind {
            Squid => 128.0,
            Glow | Axolotl | Tadpole => 160.0,
            _ => 64.0,
        },
        riding: if amphibian {
            &Riding::ANIMAL
        } else {
            &Riding::DEFAULT
        },
        fall_damage: true,
        descent_scale: None,
        appearance: None,
        voice: None,
        initial_state: match kind {
            Salmon => [0, 1, 0, 0, 0],
            Tadpole => [1, 0, 0, 0, 0],
            _ => [0; 5],
        },
        loot: None,
        hooks: MobHooks {
            swimmer: Some(kind),
            baby_dimensions: if kind.squid() {
                Some([0.5, 0.5, 0.25])
            } else {
                None
            },
            scale: match kind {
                Salmon => Some(|m| [0.5, 1.0, 1.5][usize::from(m.state[1])]),
                Puffer => Some(|m| [0.5, 0.7, 1.0][usize::from(m.state[1])]),
                _ => None,
            },
            persistent: Some(|m| {
                from_bucket(m)
                    || m.extra
                        .as_ref()
                        .is_some_and(|tag| tag.contains("CustomName"))
            }),
            metadata: Some(metadata),
            read_field: Some(read),
            write_fields: Some(write),
            drops: Some(drops),
            generated: Some(|mob, _, rng| {
                let seed = rng.below(i32::MAX);
                initialise(mob, &mut Rng::seeded(seed as u64));
            }),
            summoned: Some(|mob, tag, rng| {
                if !tag.contains("type") && !tag.contains("Variant") {
                    initialise(mob, rng);
                }
            }),
            sound: Some(|mob, action| match (species(mob), action) {
                (_, MobSound::Step) | (Puffer | Tadpole, MobSound::Ambient) => "",
                (Axolotl, MobSound::Ambient) if mob.air < 6000 => {
                    "minecraft:entity.axolotl.idle_air"
                }
                (Axolotl, MobSound::Ambient) => "minecraft:entity.axolotl.idle_water",
                _ => mob.ty.sounds.get(action),
            }),
            ..MobHooks::DEFAULT
        },
    }
}

fn species(mob: &Mob) -> Species {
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
    match species(mob) {
        Salmon => {
            mob.state[1] = match rng.below(6) {
                0..=1 => 0,
                2..=4 => 1,
                _ => 2,
            }
        }
        Tropical => {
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
        Axolotl => mob.variant = rng.below(4) as u8,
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

pub fn playing_dead(mob: &Mob) -> bool {
    mob.ty.hooks.swimmer == Some(Axolotl) && (1..200).contains(&mob.state[1])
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
    pub fn join(&mut self, mob: &mut Mob, index: u8, rng: &mut FeatureRandom) {
        let kind = species(mob);
        if kind.school().is_some() {
            mob.goal_target = self.leader;
            if self.leader == 0 {
                self.leader = mob.id;
            }
        }
        if kind == Tropical {
            if let Some(packed) = self.colour {
                set_pattern(mob, packed);
            } else if COMMON.contains(&pattern(mob)) {
                self.colour = Some(pattern(mob));
            }
        }
        if kind == Axolotl {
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
    match (species(mob), key) {
        (kind, "FromBucket") if !kind.squid() => {
            mob.state[0] = u8::from(kind == Tadpole || tag.as_bool() == Some(true))
        }
        (Salmon, "type") => {
            mob.state[1] = match tag.as_str() {
                Some("small") => 0,
                Some("large") => 2,
                _ => 1,
            }
        }
        (Tropical, "Variant") => set_pattern(mob, tag.as_int().unwrap_or_default()),
        (Puffer, "PuffState") => mob.state[1] = tag.as_int().unwrap_or_default().clamp(0, 2) as u8,
        (Glow, "DarkTicksRemaining") => {
            mob.state[1] = tag.as_int().unwrap_or_default().clamp(0, 100) as u8
        }
        (Axolotl, "Variant") => mob.variant = tag.as_int().unwrap_or_default().clamp(0, 4) as u8,
        (Axolotl, "Brain") => {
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
            return memories.iter().all(|(k, _)| k == HUNTING_MEMORY);
        }
        _ => return false,
    }
    true
}

fn write(mob: &Mob, nbt: &mut Compound) {
    let kind = species(mob);
    if !kind.squid() {
        nbt.insert("FromBucket", from_bucket(mob));
    }
    match kind {
        Salmon => {
            nbt.insert(
                "type",
                ["small", "medium", "large"][usize::from(mob.state[1])],
            );
        }
        Tropical => {
            nbt.insert("Variant", pattern(mob));
        }
        Puffer => {
            nbt.insert("PuffState", i32::from(mob.state[1]));
        }
        Glow => {
            nbt.insert("DarkTicksRemaining", i32::from(mob.state[1]));
        }
        Axolotl => {
            nbt.insert("Variant", i32::from(mob.variant));
        }
        _ => {}
    }
}

/// Update only the memory we simulate, after the other saved memories have
/// been restored. A hunt can end while those other memories are still live.
pub fn write_hunting_delay(mob: &Mob, nbt: &mut Compound) {
    let Some(memories) = nbt
        .compound_mut("Brain")
        .and_then(|b| b.compound_mut("memories"))
    else {
        return;
    };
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
    if kind.fish() || kind == Tadpole {
        values.push((16, EntityData::Bool(from_bucket(mob) && kind != Tadpole)));
    }
    match kind {
        Tropical => values.push((17, EntityData::VarInt(pattern(mob)))),
        Salmon | Puffer => values.push((17, EntityData::VarInt(i32::from(mob.state[1])))),
        Glow => values.push((18, EntityData::VarInt(i32::from(mob.state[1])))),
        Axolotl => values.extend([
            (18, EntityData::VarInt(i32::from(mob.variant))),
            (19, EntityData::Bool(playing_dead(mob))),
            (20, EntityData::Bool(from_bucket(mob))),
        ]),
        _ => {}
    }
}

fn drops(mob: &Mob, looting: u8, rng: &mut Rng) -> SmallVec<[ItemStack; 4]> {
    let mut drops = SmallVec::new();
    let kind = species(mob);
    if kind.fish() {
        let item = match (kind, mob.fire > 0) {
            (Cod, true) => "cooked_cod",
            (Salmon, true) => "cooked_salmon",
            _ => mob.type_id.name().trim_start_matches("minecraft:"),
        };
        drops.push(farm_stack(item, 1));
        if rng.next_f32() < 0.05 {
            drops.push(farm_stack("bone_meal", 1));
        }
    } else if kind.squid() {
        let count = 1 + rng.below(3) as i32 + (rng.next_f32() * f32::from(looting)).round() as i32;
        drops.push(farm_stack(
            if kind == Glow {
                "glow_ink_sac"
            } else {
                "ink_sac"
            },
            count,
        ));
    }
    drops
}
