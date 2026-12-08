//! Ore veins: a string of overlapping blobs along a short random segment,
//! replacing whatever each target accepts.
//!
//! Matched against the probe's `place` traces (draw order, which columns
//! it checks first, which blocks it changes).

use std::f32::consts::PI;

use patinamc_data::BlockState;
use serde_json::Value;

use crate::{
    block::{self, Blocks, Direction},
    random::FeatureRandom,
    trig,
};

/// What an ore target replaces.
#[derive(Clone, Debug)]
enum Rule {
    Always,
    Block(Blocks),
    Tag(Blocks),
    State(BlockState),
    Height { min: i32, max: i32 },
    All(Box<[Rule]>),
    Any(Box<[Rule]>),
    Not(Box<Rule>),
    Unsupported,
}

impl Rule {
    fn parse(json: &Value) -> Self {
        let list = |key: &str| {
            json[key]
                .as_array()
                .expect("rules")
                .iter()
                .map(Self::parse)
                .collect()
        };
        match json["predicate_type"].as_str().expect("a rule type") {
            "minecraft:always_true" => Self::Always,
            "minecraft:block_match" => Self::Block(Blocks::parse(&json["block"])),
            "minecraft:tag_match" => Self::Tag(Blocks::tag(json["tag"].as_str().unwrap())),
            "minecraft:blockstate_match" => Self::State(block::state(&json["block_state"])),
            "minecraft:height_match" => Self::Height {
                min: json["min_inclusive"].as_i64().unwrap() as i32,
                max: json["max_inclusive"].as_i64().unwrap() as i32,
            },
            "minecraft:all_of" => Self::All(list("rules")),
            "minecraft:any_of" => Self::Any(list("rules")),
            "minecraft:not" => Self::Not(Box::new(Self::parse(&json["rule"]))),
            _ => Self::Unsupported,
        }
    }

    fn test(&self, state: BlockState, y: i32) -> bool {
        match self {
            Self::Always => true,
            Self::Block(blocks) | Self::Tag(blocks) => blocks.contains(state),
            Self::State(wanted) => state == *wanted,
            Self::Height { min, max } => (*min..=*max).contains(&y),
            Self::All(rules) => rules.iter().all(|r| r.test(state, y)),
            Self::Any(rules) => rules.iter().any(|r| r.test(state, y)),
            Self::Not(rule) => !rule.test(state, y),
            Self::Unsupported => false,
        }
    }
}

#[derive(Debug)]
pub struct Ore {
    size: i32,
    /// The chance a block that would touch air is left out.
    discard_on_air: f32,
    targets: Box<[(Rule, BlockState)]>,
    /// Single blocks scattered about the origin in place of a vein.
    scattered: bool,
}


impl Ore {
    pub fn parse(json: &Value) -> Self {
        Self {
            scattered: json["type"] == "minecraft:scattered_ore",
            size: json["size"].as_i64().expect("an ore size") as i32,
            discard_on_air: json["discard_chance_on_air_exposure"]
                .as_f64()
                .unwrap_or(0.0) as f32,
            targets: json["targets"]
                .as_array()
                .expect("ore targets")
                .iter()
                .map(|t| (Rule::parse(&t["target"]), block::state(&t["state"])))
                .collect(),
        }
    }

    pub fn place(
        &self,
        random: &mut FeatureRandom,
        [x, y, z]: [i32; 3],
    ) -> bool {
        if self.scattered {
            return self.scatter(level, random, [x, y, z]);
        }
        let size = self.size as f32;
        let angle = random.next_f32() * PI;
        let spread = size / 8.0;
        let (dx, dz) = (
            f64::from(angle.sin() * spread),
            f64::from(angle.cos() * spread),
        );
        let ends = [
            [
                f64::from(x) + dx,
                f64::from(y + random.below(3) - 2),
                f64::from(z) + dz,
            ],
            [
                f64::from(x) - dx,
                f64::from(y + random.below(3) - 2),
                f64::from(z) - dz,
            ],
        ];
        // The box every blob fits in.
        let margin = ((size / 16.0 * 2.0 + 1.0) / 2.0).ceil() as i32;
        let reach = spread.ceil() as i32 + margin;
        let low = [x - reach, y - 2 - margin, z - reach];
        let width = 2 * reach;
        let height = 2 * (2 + margin);
        // A vein entirely above the ground is skipped.
        let buried = (low[0]..=low[0] + width).any(|bx| {
            (low[2]..=low[2] + width)
                .any(|bz| low[1] <= level.height(Heightmap::OceanFloorWg, bx, bz))
        });
        if !buried {
            return false;
        }
        self.fill(level, random, ends, low, [width, height])
    }


    /// Up to `size` single blocks. Each may land one block further from
    /// the origin than the one before, up to seven.
    fn scatter(
        &self,
        random: &mut FeatureRandom,
        origin: [i32; 3],
    ) -> bool {
        for reach in 0..random.below(self.size + 1) {
            let reach = reach.min(7) as f32;
            let [x, y, z] = origin.map(|at| {
                let offset = (random.next_f32() - random.next_f32()) * reach;
                at + (offset + 0.5).floor() as i32
            });
            let current = level.block(x, y, z);
            for (rule, state) in &self.targets {
                if rule.test(current, y) && self.keeps(level, random, [x, y, z]) {
                    level.set_block(x, y, z, *state);
                    break;
                }
            }
        }
        true
    }

    /// Whether a block that a target accepts goes in: one that touches air
    /// may be left out, by chance.
        let exempt = if self.discard_on_air <= 0.0 {
            true
        } else if self.discard_on_air >= 1.0 {
            false
        } else {
            random.next_f32() >= self.discard_on_air
        };
        exempt
            || !Direction::ALL.iter().any(|d| {
                let [dx, dy, dz] = d.offset();
                level.block(x + dx, y + dy, z + dz).data().is_air()
            })
    }
}
