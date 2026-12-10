//! Ore veins: a string of overlapping blobs along a short random segment,
//! replacing whatever each target accepts.
//!
//! Matched against the probe's `place` traces (draw order, which columns
//! it checks first, which blocks it changes).

use std::f32::consts::PI;

use glowberry_data::BlockState;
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

/// One of the balls a vein is made of.
struct Blob {
    centre: [f64; 3],
    radius: f64,
}

impl Blob {
    /// Whether the middle of the block at `cell` is inside the ball.
    fn holds(&self, cell: [i32; 3]) -> bool {
        let reach: f64 = (0..3)
            .map(|axis| {
                let off = (f64::from(cell[axis]) + 0.5 - self.centre[axis]) / self.radius;
                off * off
            })
            .sum();
        reach < 1.0
    }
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
        // The ends lie along the angle by its sine and cosine in double
        // precision: `places/ore_edge.txt` has veins where single precision
        // would move a block on the edge.
        let (dx, dz) = (
            f64::from(angle).sin() * f64::from(spread),
            f64::from(angle).cos() * f64::from(spread),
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
        // The box every ball fits in.
        let margin = self.ball_reach();
        let reach = spread.ceil() as i32 + margin;
        let low = [x - reach, y - 2 - margin, z - reach];
        let width = 2 * reach;
        let height = 2 * (2 + margin);
        // A vein entirely above the ground is skipped.
        let buried = (low[0]..low[0] + width).any(|bx| {
            (low[2]..low[2] + width)
                .any(|bz| low[1] <= level.height(Heightmap::OceanFloorWg, bx, bz))
        });
        if !buried {
            return false;
        }
        self.fill(level, random, ends, low, [width, height])
    }

    /// Strings `size` balls from one end of the vein to the other, fattest
    /// half way, then offers each block inside any of them to the targets
    /// once. Every ball fits in the box from `low` that is `width` across
    /// and `height` tall. Says whether any block was placed.
    ///
    /// From the probe's traces: each ball draws one double for its girth,
    /// all before a block is looked at, and the blocks go in x, then z, then
    /// y order, which decides which air exposure draw each one gets. A ball
    /// sits its fraction of the way along in single precision and swells by
    /// the quantised sine plus one, also in single precision:
    /// `places/ore_sine.txt` and `places/ore_edge.txt` hold veins where any
    /// other rounding moves a block. A ball inside another changes nothing,
    /// so none are left out.
    fn fill(
        &self,
        random: &mut FeatureRandom,
        [from, to]: [[f64; 3]; 2],
        low: [i32; 3],
        [width, height]: [i32; 2],
    ) -> bool {
        // One bit per block of the box, in the order they are visited.
        let (width, height) = (width as usize, height as usize);
        let index = |[x, y, z]: [i32; 3]| {
            let [x, y, z] = [x - low[0], y - low[1], z - low[2]].map(|n| n as usize);
            (x * width + z) * height + y
        };
        let mut inside = vec![0_u64; (width * width * height).div_ceil(64)];
        let girth = f64::from(self.size) / 16.0;
        for i in 0..self.size {
            let along = i as f32 / self.size as f32;
            let swell = f64::from(trig::sin(f64::from(PI * along)) + 1.0);
            let ball = Blob {
                centre: std::array::from_fn(|axis| {
                    from[axis] + (to[axis] - from[axis]) * f64::from(along)
                }),
                radius: (swell * (random.next_f64() * girth) + 1.0) / 2.0,
            };
            let span = |axis: usize| {
                let (middle, r) = (ball.centre[axis], ball.radius);
                (middle - r).floor() as i32..=(middle + r).floor() as i32
            };
            for x in span(0) {
                for y in span(1) {
                    for z in span(2) {
                        if ball.holds([x, y, z]) {
                            let bit = index([x, y, z]);
                            inside[bit / 64] |= 1 << (bit % 64);
                        }
                    }
                }
            }
        }
        let bounds = level.bounds();
        let mut placed = false;
        for bit in (0..width * width * height).filter(|bit| inside[bit / 64] >> (bit % 64) & 1 == 1)
        {
            let (column, y) = (bit / height, bit % height);
            let pos = [
                low[0] + (column / width) as i32,
                low[1] + y as i32,
                low[2] + (column % width) as i32,
            ];
            let [x, y, z] = pos;
            if !(bounds.min_y..=bounds.max_y).contains(&y) {
                continue;
            }
            // Only the first target that takes the block is tried: one
            // that loses the exposure draw doesn't hand it to the next.
            let current = level.block(x, y, z);
            let Some((_, state)) = self.targets.iter().find(|(rule, _)| rule.test(current, y))
            else {
                continue;
            };
            if self.keeps(level, random, pos) {
                level.set_block(x, y, z, *state);
                placed = true;
            }
        }
        placed
    }

    /// How far past its centre the fattest ball of the vein can reach, in
    /// whole blocks. A ball's radius is under `size / 16 + 1/2`, so that
    /// rounded up is enough for the box `place` checks and fills.
    fn ball_reach(&self) -> i32 {
        (self.size as f32 / 16.0 + 0.5).ceil() as i32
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The box margin for every size vanilla accepts, 0 to 64, as recorded
    /// from the expression this replaced, which the `places` replays pin.
    #[test]
    fn ball_reach_covers_every_size() {
        for size in 0..=64 {
            let ore = Ore {
                size,
                discard_on_air: 0.0,
                targets: Box::new([]),
                scattered: false,
            };
            let expected = match size {
                0..=8 => 1,
                9..=24 => 2,
                25..=40 => 3,
                41..=56 => 4,
                _ => 5,
            };
            assert_eq!(ore.ball_reach(), expected, "size {size}");
        }
    }
}
