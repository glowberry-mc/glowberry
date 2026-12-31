use super::*;
use glowberry_features::random::CarverRandom;
use hostile::{Baby, Despawn, Hostile, Melee, PlayerTargeting};

pub(super) const ZOMBIE: MobType = MobType {
    attributes: &[(Attribute::SpawnReinforcements, 0.)],
    riding: &Riding {
        height: |_| 2.0125,
        ..UNDEAD_RIDER
    },
    translation: "entity.minecraft.zombie",
    max_health: 20.0,
    width: 0.6_f32 as f64,
    height: 1.95_f32 as f64,
    eye_height: 1.74_f32 as f64,
    speed: 0.23_f32 as f64,
    navigation: &navigation::HEAVY_GROUND,
    follow_range: 35.0,
    panic_speed: 0.0,
    tempt_speed: 0.0,
    breeding: None,
    hostile: Some(Hostile {
        targeting: PlayerTargeting {
            search_interval: 5,
            unseen_updates: 30,
            min_range: 0.,
        },
        despawn: Despawn::MONSTER,
        melee: Some(Melee {
            damage: 3.0,
            speed: 1.0,
            interval: 20,
            reach: 0.828_285_648_512_600_4, // sqrt(2.04f) minus 0.6f
            raise_arms_after: 5,
        }),
        ranged: None,
        burns_in_daylight: true,
        baby: Some(Baby {
            dimensions: [0.49_f32 as f64, 0.98_f32 as f64, 0.775_f32 as f64],
            speed_multiplier: 1.5,
            experience_multiplier: 2.5,
        }),
        armour: 2.0,
        experience: 5,
    }),
    natural_spawn: Some(NaturalSpawn::Monster {
        baby_chance: 0.05,
        sky_above_powder_snow: false,
    }),
    food: None,
    tempt_item: None,
    tracking_range: 128.0,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [1, 0, 1, 0, 0],
    sounds: &sounds!("zombie"),
    hooks: MobHooks {
        land_stroll: LandStroll::Climb,
        suffer: Some(crate::game::Game::hurt_reinforcing_mob),
        raids_eggs: true,
        breaks_doors: true,
        melee_check_interval: 20,
        generated: Some(|mob, _, difficulty, rng| {
            use std::sync::{Arc, OnceLock};
            static SWORD: OnceLock<Arc<Compound>> = OnceLock::new();
            static SHOVEL: OnceLock<Arc<Compound>> = OnceLock::new();
            static SPEAR: OnceLock<Arc<Compound>> = OnceLock::new();
            let chance = if difficulty == glowberry_anvil::Difficulty::Hard {
                0.05
            } else {
                0.01
            };
            if rng.next_f32() < chance {
                match rng.below(6) {
                    0 => nether::equip_mainhand(mob, &SWORD, "minecraft:iron_sword"),
                    1 => nether::equip_mainhand(mob, &SPEAR, "minecraft:iron_spear"),
                    _ => nether::equip_mainhand(mob, &SHOVEL, "minecraft:iron_shovel"),
                }
            }
        }),
        water_conversion: Some(("minecraft:drowned", 1040)),
        metadata: Some(|mob, values| {
            values.push((16, EntityData::Bool(mob.age < 0)));
            values.push((
                glowberry_protocol::packets::play::ZOMBIE_DROWNING_CONVERSION,
                EntityData::Bool(conversion_progress(mob, DROWNING_EXPOSURE) > DROWNING_EXPOSURE),
            ));
            values.push((
                glowberry_protocol::packets::play::ZOMBIE_FREEZING_CONVERSION,
                EntityData::Bool(conversion_progress(mob, FREEZING_EXPOSURE) > FREEZING_EXPOSURE),
            ));
        }),
        read_field: Some(|mob, key, value| match key {
            "IsBaby" => {
                mob.age = if value.as_byte().unwrap_or(0) != 0 {
                    BABY_AGE
                } else {
                    0
                };
                true
            }
            "CanBreakDoors" => *value == Tag::Byte(0),
            "DrownedConversionTime" | "FrostbiteConversionTime" => {
                let exposure = if key == "DrownedConversionTime" {
                    DROWNING_EXPOSURE
                } else {
                    FREEZING_EXPOSURE
                };
                if let Some(ticks) = value.as_int().filter(|&ticks| ticks >= 0) {
                    load_countdown(mob, exposure, ticks);
                }
                true
            }
            "InWaterTime" | "FreezingTime" => {
                let exposure = if key == "InWaterTime" {
                    DROWNING_EXPOSURE
                } else {
                    FREEZING_EXPOSURE
                };
                // Either field may come first in the compound. A countdown takes precedence.
                if conversion_progress(mob, exposure) <= exposure {
                    let ticks = value.as_int().unwrap_or(-1);
                    set_conversion_progress(
                        mob,
                        exposure,
                        ticks.saturating_add(1).clamp(0, i32::from(exposure)) as u16,
                    );
                }
                true
            }
            _ => false,
        }),
        write_fields: Some(|mob, nbt| {
            nbt.insert("IsBaby", mob.age < 0);
            nbt.insert("CanBreakDoors", false);
            save_conversion(
                mob,
                DROWNING_EXPOSURE,
                "InWaterTime",
                "DrownedConversionTime",
                nbt,
            );
            save_conversion(
                mob,
                FREEZING_EXPOSURE,
                "FreezingTime",
                "FrostbiteConversionTime",
                nbt,
            );
        }),
        ..MobHooks::DEFAULT
    },
};

pub const FREEZING_EXPOSURE: u16 = 140;
pub const DROWNING_EXPOSURE: u16 = 600;
const COUNTDOWN: u16 = 300;

// One counter represents both phases. Zero is dry, and exposure plus one
// through exposure plus 301 represents the 300 through zero countdown.
fn range(exposure: u16) -> std::ops::Range<usize> {
    if exposure == FREEZING_EXPOSURE {
        0..2
    } else {
        2..4
    }
}

pub fn conversion_progress(mob: &Mob, exposure: u16) -> u16 {
    u16::from_le_bytes(mob.state[range(exposure)].try_into().unwrap())
}

pub fn set_conversion_progress(mob: &mut Mob, exposure: u16, progress: u16) {
    mob.state[range(exposure)].copy_from_slice(&progress.to_le_bytes());
}

pub fn load_countdown(mob: &mut Mob, exposure: u16, time: i32) {
    let progress = exposure + 1 + COUNTDOWN - time.clamp(0, i32::from(COUNTDOWN)) as u16;
    set_conversion_progress(mob, exposure, progress);
}

pub fn save_conversion(mob: &Mob, exposure: u16, time: &str, countdown: &str, nbt: &mut Compound) {
    let progress = conversion_progress(mob, exposure);
    let converting = progress > exposure;
    nbt.insert(time, i32::from(progress.min(exposure + 1)) - 1);
    nbt.insert(
        countdown,
        if converting {
            i32::from(exposure + 1 + COUNTDOWN - progress)
        } else {
            -1
        },
    );
}

pub fn tick_conversion(mob: &mut Mob, exposure: u16, afflicted: bool) -> bool {
    let old = conversion_progress(mob, exposure);
    let next = if afflicted { old + 1 } else { 0 };
    if next > exposure + 1 + COUNTDOWN {
        return true;
    }
    mob.sync.dirty |= (old > exposure) != (next > exposure);
    set_conversion_progress(mob, exposure, next);
    false
}

pub(super) static HUSK: MobType = MobType {
    translation: "entity.minecraft.husk",
    riding: &Riding {
        jockey: Some(Jockey::Group(&crate::entity::riding::MountedGroup {
            baby_chicken_jockey: true,
            mount: "minecraft:camel_husk",
            passenger: Some("minecraft:parched"),
            requires: None,
            chance: 0.1,
            equip: Some(|mob| {
                static SPEAR: std::sync::OnceLock<std::sync::Arc<Compound>> =
                    std::sync::OnceLock::new();
                nether::equip_mainhand(mob, &SPEAR, "minecraft:iron_spear");
            }),
        })),
        height: |_| 2.0125,
        ..UNDEAD_RIDER
    },
    hostile: Some(Hostile {
        burns_in_daylight: false,
        ..ZOMBIE.hostile.unwrap()
    }),
    natural_spawn: Some(NaturalSpawn::Exposed { baby_chance: 0.05 }),
    sounds: &sounds!("husk"),
    hooks: MobHooks {
        loot_table: Some("minecraft:entities/husk"),
        water_conversion: Some(("minecraft:zombie", 1041)),
        hit_effect: Some(|mob, _, regional| {
            mob.equipment("mainhand")
                .is_empty()
                .then_some(("minecraft:hunger", 140 * regional as i32))
        }),
        ..ZOMBIE.hooks
    },
    ..ZOMBIE
};

pub(super) static DROWNED: MobType = MobType {
    attributes: &[
        (Attribute::SpawnReinforcements, 0.),
        (Attribute::StepHeight, 1.),
    ],
    translation: "entity.minecraft.drowned",
    riding: &Riding {
        jockey: Some(Jockey::Group(&crate::entity::riding::MountedGroup {
            baby_chicken_jockey: true,
            mount: "minecraft:zombie_nautilus",
            passenger: None,
            requires: Some("minecraft:trident"),
            chance: 0.5,
            equip: None,
        })),
        height: |_| 2.0125,
        ..UNDEAD_RIDER
    },
    natural_spawn: Some(NaturalSpawn::Submerged { baby_chance: 0.05 }),
    navigation: &aquatic::UNDEAD,
    initial_state: [0; 5],
    sounds: &MobSounds {
        noises: |_| &Noises {
            swim: "minecraft:entity.drowned.swim",
            ..Noises::HOSTILE
        },
        ..sounds!("drowned")
    },
    hostile: Some(Hostile {
        ranged: Some(hostile::Ranged {
            weapon: "minecraft:trident",
            projectile: &crate::entity::projectile::TRIDENT,
            ammunition: |held| held.with_count(1),
            range: 10.0,
            speed: 1.0,
            draw: 40,
            intervals: [40; 2],
            velocity: 1.6,
            aim_lift: 0.2_f32 as f64,
            base_damage: |_, _| 8.0,
            spread: |difficulty| f32::from(14 - difficulty as u8 * 4),
            sound: "minecraft:entity.drowned.shoot",
        }),
        ..ZOMBIE.hostile.unwrap()
    }),
    hooks: MobHooks {
        land_stroll: LandStroll::Level,
        suffer: Some(crate::game::Game::hurt_reinforcing_mob),
        raids_eggs: true,
        breaks_doors: true,
        melee_check_interval: 20,
        aquatic_hunter: true,
        seeks_shore: true,
        goal: Some(crate::game::Game::seek_pool),
        preferred_weapons: Some(tags::item::DROWNED_PREFERRED_WEAPONS),
        metadata: Some(|mob, values| values.push((16, EntityData::Bool(mob.age < 0)))),
        read_field: Some(|mob, key, tag| match key {
            "IsBaby" | "CanBreakDoors" => ZOMBIE.hooks.read_field.unwrap()(mob, key, tag),
            _ => false,
        }),
        write_fields: Some(|mob, data| {
            data.insert("IsBaby", mob.age < 0);
            data.insert("CanBreakDoors", false);
        }),
        generated: Some(|mob, _, _, rng| {
            use std::sync::{Arc, OnceLock};
            static SETS: [OnceLock<Arc<Compound>>; 6] = [const { OnceLock::new() }; 6];
            let hand = if rng.next_f32() <= 0.9 {
                0
            } else if rng.below(16) < 10 {
                1
            } else {
                2
            };
            let shell = rng.next_f32() < 0.03;
            if hand == 0 && !shell {
                return;
            }
            let set = SETS[hand + 3 * usize::from(shell)].get_or_init(|| {
                let mut gear = Compound::new();
                let mut data = Compound::new();
                let item = |id: &'static str| Compound::new().with("id", id).with("count", 1_i32);
                if hand != 0 {
                    gear.insert(
                        "mainhand",
                        item(if hand == 1 {
                            "minecraft:trident"
                        } else {
                            "minecraft:fishing_rod"
                        }),
                    );
                }
                if shell {
                    gear.insert("offhand", item("minecraft:nautilus_shell"));
                    data.insert("drop_chances", Compound::new().with("offhand", 2.0_f32));
                }
                Arc::new(data.with("equipment", gear))
            });
            mob.extra = Some(Arc::clone(set));
        }),
        ..MobHooks::DEFAULT
    },
    ..ZOMBIE
};

// These mounts take their destination from the first passenger.
const MOUNT: MobType = MobType {
    attributes: &[TEMPT_RANGE],
    follow_range: 16.0,
    natural_spawn: None,
    initial_state: [0; 5],
    hostile: Some(Hostile {
        targeting: PlayerTargeting {
            search_interval: 0,
            unseen_updates: 0,
            min_range: 0.,
        },
        melee: None,
        ranged: None,
        burns_in_daylight: false,
        baby: None,
        armour: 0.0,
        experience: 0,
        ..ZOMBIE.hostile.unwrap()
    }),
    hooks: MobHooks {
        monster_rules: MonsterRules::Exempt,
        golem_target: GolemTarget::Never,
        experience: Some(|_, rng| 1 + rng.below(3) as i32),
        ..MobHooks::DEFAULT
    },
    ..ZOMBIE
};

pub(super) static CAMEL: MobType = MobType {
    translation: "entity.minecraft.camel_husk",
    navigation: &navigation::FARM_GROUND,
    max_health: 32.0,
    width: 1.7_f32 as f64,
    height: 2.375,
    eye_height: 2.275_f32 as f64,
    speed: 0.09_f32 as f64,
    sounds: &MobSounds {
        footstep: mounts::pads!(
            "minecraft:entity.camel_husk.step",
            "minecraft:entity.camel_husk.step_sand",
            0.4,
        ),
        noises: |_| &Noises {
            small_fall: "",
            big_fall: "",
            ..Noises::NEUTRAL
        },
        gentle: true,
        ..sounds!("camel_husk")
    },
    food: Some(tags::item::CAMEL_HUSK_FOOD),
    hostile: Some(Hostile {
        despawn: Despawn {
            in_peaceful: false,
            ..Despawn::MONSTER
        },
        ..MOUNT.hostile.unwrap()
    }),
    riding: &Riding {
        follows_rider: true,
        ..mounts::camel_riding("minecraft:entity.camel_husk.saddle")
    },
    hooks: MobHooks {
        land_stroll: LandStroll::Roam,
        comfort: Some(Comfort::Home(glowberry_data::block::GRASS_BLOCK)),
        heavy_landing: Some(mounts::LANDING),
        write_fields: Some(|_, nbt| {
            nbt.insert("Tame", true);
        }),
        group_age_roll: true,
        young_chance: 0.,
        cluster_limit: 6,
        alert: true,
        mount: Some(mounts::Kind::Husk),
        dark_spawner: true,
        metadata: Some(mounts::metadata),
        loot_table: Some("minecraft:entities/camel_husk"),
        ..MOUNT.hooks
    },
    ..MOUNT
};

pub(super) static NAUTILUS: MobType = MobType {
    attributes: &[
        (Attribute::AttackDamage, 3.),
        (Attribute::StepHeight, 0.6),
        TEMPT_RANGE,
    ],
    translation: "entity.minecraft.zombie_nautilus",
    max_health: 15.0,
    width: 0.875,
    height: 0.95_f32 as f64,
    eye_height: 0.2751_f32 as f64,
    speed: 1.1_f32 as f64,
    sounds: &MobSounds {
        noises: |_| &Noises {
            swim: "minecraft:entity.zombie_nautilus.swim",
            ..Noises::NEUTRAL
        },
        gentle: true,
        ..sounds!("zombie_nautilus", SILENT)
    },
    // A mount outlasts Peaceful, and its armour covers all of it.
    hostile: Some(Hostile {
        burns_in_daylight: true,
        despawn: Despawn {
            in_peaceful: false,
            ..Despawn::MONSTER
        },
        ..MOUNT.hostile.unwrap()
    }),
    riding: &Riding {
        follows_rider: true,
        ..nautilus::RIDING
    },
    navigation: &aquatic::OPEN_SEA,
    food: Some(tags::item::NAUTILUS_FOOD),
    appearance: Some(Variant {
        component: "minecraft:zombie_nautilus/variant",
        registry: "minecraft:zombie_nautilus_variant",
        default: "minecraft:temperate",
    }),
    hooks: MobHooks {
        group_age_roll: true,
        young_chance: 0.,
        lit_spawner: true,
        comfort: Some(Comfort::Anywhere),
        // As the living kind's, but it picks from a list of one first.
        first_waits: Some(|_, rng| {
            rng.below(1);
            rng.below(1201);
        }),
        knockback_resistance: 0.3_f32 as f64,
        swimmer: Some(&nautilus::UNDEAD),
        sterile_feeding: Some(nautilus::eating_sound),
        airborne_waypoint: Some(|mob, node| aquatic::nears(mob, node, 1.5)),
        holds_station: true,
        sunshade: Some("body"),
        goal: Some(crate::game::Game::nautilus_goal),
        metadata: Some(|mob, values| {
            nautilus::metadata(mob, values);
            values.push((21, EntityData::ZombieNautilusVariant(mob.variant)));
        }),
        loot_table: Some("minecraft:entities/zombie_nautilus"),
        ..MOUNT.hooks
    },
    ..MOUNT
};

// Conversion timers use bytes 0 to 3. Villager levels and frostbite flags
// occupy the low bits of byte 4. Replay the UUID stream for exact doubles.
const ROLLED: u8 = 0x40;
const LEADER: u8 = 0x80;

#[derive(Clone, Copy)]
pub(crate) struct SpawnBonuses {
    reinforcements: f64,
    resistance: f64,
    max_health: Option<f64>,
}

impl SpawnBonuses {
    fn start(mob: &Mob) -> (Self, CarverRandom) {
        let mut rng = CarverRandom::new(mob.uuid.as_u128() as i64);
        let reinforcements = if mob.type_id.name() == nether::ZOMBIFIED {
            0.
        } else {
            rng.next_f64() * 0.1
        };
        let resistance = rng.next_f64() * 0.05;
        (
            Self {
                reinforcements,
                resistance,
                max_health: None,
            },
            rng,
        )
    }

    pub fn apply(mob: &mut Mob, factor: f32) {
        let (_, mut rng) = Self::start(mob);
        let extra = rng.next_f64() * 1.5 * f64::from(factor);
        if extra > 1. {
            mob.follow_bonus += (1. + mob.follow_bonus) * extra;
        }
        mob.state[4] |= ROLLED;
        if rng.next_f32() < 0.05 * factor {
            mob.state[4] |= LEADER;
            mob.flags.set_breaks_doors(true);
            mob.health = mob.max_health();
        }
    }

    pub fn get(mob: &Mob) -> Option<Self> {
        if mob.state[4] & ROLLED == 0
            || !(infects(mob.type_id.name()) || mob.type_id.name() == nether::ZOMBIFIED)
        {
            return None;
        }
        Some(Self::roll(mob, mob.state[4] & LEADER != 0))
    }

    fn roll(mob: &Mob, leader: bool) -> Self {
        let (mut rolls, mut rng) = Self::start(mob);
        if leader {
            rng.next_f64(); // Follow range
            rng.next_f32(); // Leader chance
            rolls.reinforcements += 0.5 + 0.25 * rng.next_f64();
            rolls.max_health = Some(f64::from(mob.ty.max_health) * (2. + 3. * rng.next_f64()));
        }
        rolls
    }

    // Only discard NBT if we can reproduce every entry bit for bit.
    pub fn restore(mob: &mut Mob, entries: &[Tag]) -> bool {
        let leader = entries.len() == 3;
        if !matches!(entries.len(), 2 | 3) {
            return false;
        }
        let expected = Self::roll(mob, leader);
        for (entry, (id, base)) in entries.iter().zip(expected.entries()) {
            let Some(attr) = entry.as_compound() else {
                return false;
            };
            if attr.len() != 2
                || attr.str("id") != Some(id)
                || !matches!(attr.get("base"), Some(Tag::Double(value)) if value.to_bits() == base.to_bits())
            {
                return false;
            }
        }
        mob.state[4] |= ROLLED | if leader { LEADER } else { 0 };
        true
    }

    pub fn entries(self) -> impl Iterator<Item = (&'static str, f64)> {
        self.max_health
            .map(|value| ("minecraft:max_health", value))
            .into_iter()
            .chain([
                ("minecraft:spawn_reinforcements", self.reinforcements),
                ("minecraft:knockback_resistance", self.resistance),
            ])
    }
}

pub const INFECTED: &str = "minecraft:zombie_villager";

pub fn infects(name: &str) -> bool {
    matches!(
        name,
        "minecraft:zombie"
            | "minecraft:husk"
            | "minecraft:drowned"
            | INFECTED
            | "minecraft:frostbite"
    )
}

// Zombie villagers have no appearance or sound variants. The last state
// byte follows the two conversion timers. Level zero means unset.
const FINALIZED: u8 = 8;

pub(crate) fn set_infected(mob: &mut Mob, kind: u8, profession: u8, level: i32, finalized: bool) {
    mob.voice = kind;
    mob.variant = profession;
    mob.state[4] = (mob.state[4] & (ROLLED | LEADER))
        | level.clamp(1, 5) as u8
        | if finalized { FINALIZED } else { 0 };
}

pub(crate) fn infected_level(mob: &Mob) -> i32 {
    i32::from((mob.state[4] & 7).max(1))
}

pub(crate) fn finalized(mob: &Mob) -> bool {
    mob.state[4] & FINALIZED != 0
}

pub(crate) fn settle_infected(mob: &mut Mob, biome: u16, roll: impl FnOnce(usize) -> usize) {
    use crate::entity::mob::villager::{biome_name, kind_for_biome, registry_id};
    if mob.state[4] & 7 != 0
        || mob
            .extra
            .as_ref()
            .is_some_and(|n| n.contains("VillagerData"))
    {
        return;
    }
    let jobs = glowberry_data::StaticRegistry::get("minecraft:villager_profession")
        .unwrap()
        .entries;
    let kind = registry_id("minecraft:villager_type", kind_for_biome(biome_name(biome))).unwrap();
    set_infected(mob, kind, roll(jobs.len()) as u8, 1, true);
}

pub(crate) fn keeps_villager(mob: &Mob) -> bool {
    mob.extra.as_ref().is_some_and(|n| {
        mob.type_id.name() == INFECTED
            && (n.int("ConversionTime").is_some_and(|t| t >= 0) || n.int("Xp").unwrap_or(0) > 0)
    })
}

pub(super) const ZOMBIE_VILLAGER: MobType = MobType {
    translation: "entity.minecraft.zombie_villager",
    sounds: &sounds!("zombie_villager"),
    hooks: MobHooks {
        tidy: super::villager::VILLAGER.hooks.tidy,
        item_components: &[MobComponent(
            "minecraft:villager/variant",
            "VillagerData",
            |mob| i32::from(mob.voice),
            |mob, value| mob.voice = value as u8,
        )],
        water_conversion: None,
        read_field: Some(|mob, key, value| match key {
            "VillagerData" => {
                use crate::entity::mob::villager::registry_id;
                let Some(data) = value.as_compound() else {
                    return false;
                };
                let (Some(kind), Some(job)) = (
                    registry_id(
                        "minecraft:villager_type",
                        data.str("type").unwrap_or("minecraft:plains"),
                    ),
                    registry_id(
                        "minecraft:villager_profession",
                        data.str("profession").unwrap_or("minecraft:none"),
                    ),
                ) else {
                    return false;
                };
                let level = data.int("level").unwrap_or(1);
                set_infected(mob, kind, job, level, finalized(mob));
                data.len() == 3 && (1..=5).contains(&level)
            }
            "VillagerDataFinalized" => {
                if value.as_byte() == Some(1) {
                    mob.state[4] |= FINALIZED;
                }
                matches!(value, Tag::Byte(0 | 1))
            }
            "Xp" => value.as_int() == Some(0),
            "ConversionTime" => value.as_int() == Some(-1),
            _ => ZOMBIE.hooks.read_field.unwrap()(mob, key, value),
        }),
        write_fields: Some(|mob, nbt| {
            use crate::entity::mob::villager::registry_name;
            ZOMBIE.hooks.write_fields.unwrap()(mob, nbt);
            nbt.insert(
                "VillagerData",
                Compound::new()
                    .with("type", registry_name("minecraft:villager_type", mob.voice))
                    .with(
                        "profession",
                        registry_name("minecraft:villager_profession", mob.variant),
                    )
                    .with("level", infected_level(mob)),
            );
            nbt.insert("VillagerDataFinalized", finalized(mob));
            nbt.insert("ConversionTime", -1);
            nbt.insert("Xp", 0);
        }),
        generated: Some(|mob, biome, difficulty, rng| {
            ZOMBIE.hooks.generated.unwrap()(mob, biome, difficulty, rng);
            settle_infected(mob, biome, |len| rng.below(len as i32) as usize);
        }),
        metadata: Some(|mob, values| {
            ZOMBIE.hooks.metadata.unwrap()(mob, values);
            let nbt = mob.extra.as_deref();
            values.push((22, EntityData::Bool(finalized(mob))));
            values.push((
                20,
                EntityData::Bool(
                    nbt.and_then(|n| n.int("ConversionTime"))
                        .is_some_and(|t| t >= 0),
                ),
            ));
            values.push((
                21,
                EntityData::VillagerData {
                    kind: mob.voice,
                    profession: mob.variant,
                    level: infected_level(mob),
                },
            ));
        }),
        ..ZOMBIE.hooks
    },
    ..ZOMBIE
};
