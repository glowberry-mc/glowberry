//! `data/minecraft/game_rules.dat`: vanilla's persisted game rules.
//!
//! Each rule is stored under its namespaced id (`minecraft:advance_time`, etc.)
//! as a byte (boolean) or int tag inside `data`. Unknown keys are kept on save.

use std::{
    fs::{self, File},
    io::{BufReader, ErrorKind, Write},
    path::{Path, PathBuf},
};

use glowberry_nbt::{Compound, Limits, Tag};

use crate::{Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleKind {
    Bool(bool),
    Int {
        default: i32,
        min: i32,
        max: Option<i32>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleValue {
    Bool(bool),
    Int(i32),
}

impl RuleValue {
    /// Numeric result returned by `/gamerule` for `execute store result`.
    pub fn as_result(self) -> i32 {
        match self {
            Self::Bool(v) => i32::from(v),
            Self::Int(v) => v,
        }
    }
}

impl std::fmt::Display for RuleValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Self::Bool(v) => write!(f, "{v}"),
            Self::Int(v) => write!(f, "{v}"),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RuleDef {
    /// Short name without namespace, e.g. `"advance_time"`.
    pub name: &'static str,
    /// Namespaced key stored in `game_rules.dat`, e.g. `"minecraft:advance_time"`.
    pub id: &'static str,
    pub kind: RuleKind,
    /// Feature flag that must be enabled for this rule to be active, if any.
    pub feature: Option<&'static str>,
}

impl RuleDef {
    /// Whether this rule is active when `has_feature` reports enabled features.
    pub fn enabled(&self, has_feature: impl Fn(&str) -> bool) -> bool {
        self.feature.is_none_or(has_feature)
    }

    /// Parses a wire or text representation, enforcing the rule's bounds.
    pub fn parse(&self, raw: &str) -> Option<RuleValue> {
        match self.kind {
            RuleKind::Bool(_) => match raw {
                "true" => Some(RuleValue::Bool(true)),
                "false" => Some(RuleValue::Bool(false)),
                _ => None,
            },
            RuleKind::Int { min, max, .. } => {
                if raw.starts_with('+') {
                    return None;
                }
                let value = raw.parse::<i32>().ok()?;
                if value < min || max.is_some_and(|limit| value > limit) {
                    return None;
                }
                Some(RuleValue::Int(value))
            }
        }
    }
}

macro_rules! bool_rule {
    ($name:literal, $default:expr) => {
        RuleDef {
            name: $name,
            id: concat!("minecraft:", $name),
            kind: RuleKind::Bool($default),
            feature: None,
        }
    };
}

macro_rules! int_rule {
    ($name:literal, $default:expr, $min:expr) => {
        RuleDef {
            name: $name,
            id: concat!("minecraft:", $name),
            kind: RuleKind::Int {
                default: $default,
                min: $min,
                max: None,
            },
            feature: None,
        }
    };
    ($name:literal, $default:expr, $min:expr, $max:expr) => {
        RuleDef {
            name: $name,
            id: concat!("minecraft:", $name),
            kind: RuleKind::Int {
                default: $default,
                min: $min,
                max: Some($max),
            },
            feature: None,
        }
    };
    ($name:literal, $default:expr, $min:expr, $max:expr, $feature:literal) => {
        RuleDef {
            name: $name,
            id: concat!("minecraft:", $name),
            kind: RuleKind::Int {
                default: $default,
                min: $min,
                max: Some($max),
            },
            feature: Some($feature),
        }
    };
}

/// Every game rule in vanilla 26.4, with its default value and bounds.
pub const VANILLA_RULES: &[RuleDef] = &[
    bool_rule!("advance_time", true),
    bool_rule!("advance_weather", true),
    bool_rule!("allow_entering_nether_using_portals", true),
    bool_rule!("block_drops", true),
    bool_rule!("block_explosion_drop_decay", true),
    bool_rule!("command_block_output", true),
    bool_rule!("command_blocks_work", true),
    bool_rule!("drowning_damage", true),
    bool_rule!("elytra_movement_check", true),
    bool_rule!("ender_pearls_vanish_on_death", true),
    bool_rule!("entity_drops", true),
    bool_rule!("fall_damage", true),
    bool_rule!("fire_damage", true),
    int_rule!("fire_spread_radius_around_player", 128, -1),
    bool_rule!("forgive_dead_players", true),
    bool_rule!("freeze_damage", true),
    bool_rule!("global_sound_events", true),
    bool_rule!("immediate_respawn", false),
    bool_rule!("keep_inventory", false),
    bool_rule!("lava_source_conversion", false),
    bool_rule!("limited_crafting", false),
    bool_rule!("locator_bar", true),
    bool_rule!("log_admin_commands", true),
    int_rule!("max_block_modifications", 32768, 1),
    int_rule!("max_command_forks", 65536, 0),
    int_rule!("max_command_sequence_length", 65536, 0),
    int_rule!("max_entity_cramming", 24, 0),
    int_rule!(
        "max_minecart_speed",
        8,
        1,
        1000,
        "minecraft:minecart_improvements"
    ),
    int_rule!("max_snow_accumulation_height", 1, 0, 8),
    bool_rule!("mob_drops", true),
    bool_rule!("mob_explosion_drop_decay", true),
    bool_rule!("mob_griefing", true),
    bool_rule!("natural_health_regeneration", true),
    bool_rule!("player_movement_check", true),
    int_rule!("players_nether_portal_creative_delay", 0, 0),
    int_rule!("players_nether_portal_default_delay", 80, 0),
    int_rule!("players_sleeping_percentage", 100, 0),
    bool_rule!("projectiles_can_break_blocks", true),
    bool_rule!("pvp", true),
    bool_rule!("raids", true),
    int_rule!("random_tick_speed", 3, 0),
    bool_rule!("reduced_debug_info", false),
    int_rule!("respawn_radius", 10, 0),
    bool_rule!("send_command_feedback", true),
    bool_rule!("show_advancement_messages", true),
    bool_rule!("show_death_messages", true),
    bool_rule!("spawn_mobs", true),
    bool_rule!("spawn_monsters", true),
    bool_rule!("spawn_patrols", true),
    bool_rule!("spawn_phantoms", true),
    bool_rule!("spawn_wandering_traders", true),
    bool_rule!("spawn_wardens", true),
    bool_rule!("spawner_blocks_work", true),
    bool_rule!("spectators_generate_chunks", true),
    bool_rule!("spread_vines", true),
    bool_rule!("tnt_explodes", true),
    bool_rule!("tnt_explosion_drop_decay", false),
    bool_rule!("universal_anger", false),
    bool_rule!("water_source_conversion", true),
];

pub fn find_rule(name: &str) -> Option<&'static RuleDef> {
    let bare = name.strip_prefix("minecraft:").unwrap_or(name);
    VANILLA_RULES.iter().find(|rule| rule.name == bare)
}

#[derive(Clone, Debug, PartialEq)]
pub struct GameRules {
    pub data: Compound,
    pub data_version: i32,
}

impl GameRules {
    pub fn new(data_version: i32) -> Self {
        let mut data = Compound::new();
        for rule in VANILLA_RULES {
            match rule.kind {
                RuleKind::Bool(default) => {
                    data.insert(rule.id, default);
                }
                RuleKind::Int { default, .. } => {
                    data.insert(rule.id, default);
                }
            }
        }
        Self { data, data_version }
    }

    fn path(world: &Path) -> PathBuf {
        world.join("data/minecraft/game_rules.dat")
    }

    pub fn read(world: &Path) -> Result<Option<Self>> {
        let path = Self::path(world);
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let (_, root) = glowberry_nbt::read_disk_gzip(BufReader::new(file), Limits::level_data())?;
        let mut root = root
            .into_compound()
            .ok_or_else(|| Error::corrupt(format!("{} is not a compound", path.display())))?;
        let data_version = root.int("DataVersion").unwrap_or(0);
        let data = root
            .remove("data")
            .and_then(Tag::into_compound)
            .ok_or_else(|| Error::corrupt(format!("{} has no data compound", path.display())))?;
        Ok(Some(Self { data, data_version }))
    }

    pub fn write(&self, world: &Path) -> Result<()> {
        let path = Self::path(world);
        let dir = path.parent().expect("path has parent");
        fs::create_dir_all(dir)?;
        let temp = path.with_extension("dat.tmp");
        let root = Compound::new()
            .with("data", self.data.clone())
            .with("DataVersion", self.data_version);
        let mut file = File::create(&temp)?;
        glowberry_nbt::write_disk_gzip(&mut file, "", &Tag::compound(root))?;
        file.flush()?;
        file.sync_all()?;
        fs::rename(&temp, &path)?;
        File::open(dir)?.sync_all()?;
        Ok(())
    }

    pub fn get(&self, rule: &RuleDef) -> RuleValue {
        match rule.kind {
            RuleKind::Bool(default) => RuleValue::Bool(self.data.bool(rule.id).unwrap_or(default)),
            RuleKind::Int { default, .. } => {
                RuleValue::Int(self.data.int(rule.id).unwrap_or(default))
            }
        }
    }

    pub fn set(&mut self, rule: &RuleDef, value: RuleValue) -> bool {
        if self.get(rule) == value {
            return false;
        }
        match value {
            RuleValue::Bool(v) => {
                self.data.insert(rule.id, v);
            }
            RuleValue::Int(v) => {
                self.data.insert(rule.id, v);
            }
        }
        true
    }

    pub fn get_bool(&self, id: &str, default: bool) -> bool {
        self.data.bool(id).unwrap_or(default)
    }

    pub fn get_int(&self, id: &str, default: i32) -> i32 {
        self.data.int(id).unwrap_or(default)
    }

    pub fn advance_time(&self) -> bool {
        self.get_bool("minecraft:advance_time", true)
    }

    pub fn advance_weather(&self) -> bool {
        self.get_bool("minecraft:advance_weather", true)
    }

    pub fn max_block_modifications(&self) -> i32 {
        self.get_int("minecraft:max_block_modifications", 32768)
            .max(1)
    }

    pub fn send_command_feedback(&self) -> bool {
        self.get_bool("minecraft:send_command_feedback", true)
    }

    pub fn reduced_debug_info(&self) -> bool {
        self.get_bool("minecraft:reduced_debug_info", false)
    }

    pub fn immediate_respawn(&self) -> bool {
        self.get_bool("minecraft:immediate_respawn", false)
    }

    pub fn limited_crafting(&self) -> bool {
        self.get_bool("minecraft:limited_crafting", false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gamerules_round_trip_in_vanilla_26_3_format() {
        let dir = std::env::temp_dir().join(format!("glowberry-gamerules-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut rules = GameRules::new(5023);
        assert_eq!(VANILLA_RULES.len(), 59);
        assert_eq!(rules.max_block_modifications(), 32768);
        assert!(rules.advance_time());
        assert!(!rules.reduced_debug_info());

        let keep_inv = find_rule("keep_inventory").unwrap();
        assert!(rules.set(keep_inv, RuleValue::Bool(true)));
        assert!(!rules.set(keep_inv, RuleValue::Bool(true)));
        rules.write(&dir).unwrap();

        let read = GameRules::read(&dir).unwrap().unwrap();
        assert_eq!(read.data.bool("minecraft:keep_inventory"), Some(true));
        assert_eq!(
            read.data.int("minecraft:max_block_modifications"),
            Some(32768)
        );
        assert_eq!(read, rules);
        fs::remove_dir_all(dir).unwrap();
    }
}
