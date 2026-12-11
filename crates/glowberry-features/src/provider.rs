//! Block state providers: how a feature picks the block it places.

use glowberry_data::{BlockId, BlockState};
use glowberry_terrain::{noise::PairedGradientNoise, noise_params};
use serde_json::Value;

use crate::{
    block::{self, Blocks, Direction},
    decoration::FeatureWorld,
    predicate::BlockPredicate,
    random::FeatureRandom,
    value::IntProvider,
};

#[derive(Clone, Debug)]
pub enum StateProvider {
    Simple(BlockState),
    /// Entries with cumulative weights, picked by one draw below the total.
    Weighted(Box<[(StateProvider, i32)]>, i32),
    /// Turned to face `direction`, or along a random facing's axis.
    Rotated(Box<StateProvider>, Option<Direction>),
    /// `source` with one integer property drawn.
    RandomizedInt {
        source: Box<StateProvider>,
        property: Box<str>,
        values: IntProvider,
    },
    /// The first rule whose predicate holds, or the fallback.
    Rules(
        Box<[(BlockPredicate, StateProvider)]>,
        Option<Box<StateProvider>>,
    ),
    Noise(Box<NoiseProvider>),
    /// A uniform random block from a set (tag or list), in its default state.
    RandomBlock(Blocks),
    /// Kinds not done yet. They place nothing.
    Unsupported(Box<str>),
}

impl StateProvider {
    pub fn parse(json: &Value, providers: &Value) -> Self {
        if let Value::String(name) = json
            && let Some(named) = providers.get(name)
        {
            return Self::parse(named, providers);
        }
        let Some(kind) = json.get("type").and_then(Value::as_str) else {
            return Self::Simple(block::state(json));
        };
        match kind {
            "minecraft:simple_state_provider" => Self::Simple(block::state(&json["state"])),
            "minecraft:weighted" => {
                let mut total = 0;
                let entries = json["entries"]
                    .as_array()
                    .expect("weighted entries")
                    .iter()
                    .map(|entry| {
                        total += entry["weight"].as_i64().expect("a weight") as i32;
                        (Self::parse(&entry["data"], providers), total)
                    })
                    .collect();
                Self::Weighted(entries, total)
            }
            "minecraft:rotated" => Self::Rotated(
                Box::new(Self::parse(&json["state"], providers)),
                json.get("direction")
                    .and_then(Value::as_str)
                    .map(Direction::parse),
            ),
            "minecraft:randomized_int" => Self::RandomizedInt {
                source: Box::new(Self::parse(&json["source"], providers)),
                property: json["property"].as_str().expect("a property").into(),
                values: IntProvider::parse(&json["values"]),
            },
            "minecraft:rule_based" => Self::Rules(
                json["rules"]
                    .as_array()
                    .expect("rules")
                    .iter()
                    .map(|rule| {
                        (
                            BlockPredicate::parse(&rule["if_true"]),
                            Self::parse(&rule["then"], providers),
                        )
                    })
                    .collect(),
                json.get("fallback")
                    .map(|f| Box::new(Self::parse(f, providers))),
            ),
            "minecraft:noise" | "minecraft:noise_threshold" | "minecraft:dual_noise" => {
                Self::Noise(Box::new(NoiseProvider::parse(json, kind)))
            }
            "minecraft:random_block" => Self::RandomBlock(Blocks::parse(&json["blocks"])),
            other => Self::Unsupported(other.into()),
        }
    }

    /// The state to place at `pos`, or `None` when the provider has
    /// nothing for it.
    pub fn pick(
        &self,
        level: &impl FeatureWorld,
        random: &mut FeatureRandom,
        pos: [i32; 3],
    ) -> Option<BlockState> {
        match self {
            Self::Simple(state) => Some(*state),
            Self::Weighted(entries, total) => {
                let roll = random.below(*total);
                let (entry, _) = entries.iter().find(|(_, upto)| roll < *upto)?;
                entry.pick(level, random, pos)
            }
            Self::Rotated(inner, Some(direction)) => {
                let state = inner.pick(level, random, pos)?;
                Some(state.with_str("facing", direction.name()).unwrap_or(state))
            }
            Self::Rotated(inner, None) => {
                let state = inner.pick(level, random, pos)?;
                let axis = match Direction::ALL[random.below(6) as usize] {
                    Direction::Down | Direction::Up => "y",
                    Direction::North | Direction::South => "z",
                    Direction::West | Direction::East => "x",
                };
                Some(state.with_str("axis", axis).unwrap_or(state))
            }
            Self::RandomizedInt {
                source,
                property,
                values,
            } => {
                let state = source.pick(level, random, pos)?;
                let value = values.sample(random);
                Some(
                    state
                        .with_str(property, &value.to_string())
                        .unwrap_or(state),
                )
            }
            Self::Rules(rules, fallback) => {
                match rules.iter().find(|(test, _)| test.test(level, pos)) {
                    Some((_, provider)) => provider.pick(level, random, pos),
                    None => fallback.as_ref()?.pick(level, random, pos),
                }
            }
            Self::Noise(provider) => Some(provider.pick(random, pos)),
            Self::RandomBlock(blocks) => {
                let ids = blocks.ids();
                if ids.is_empty() {
                    return None;
                }
                let pick = random.below(ids.len() as i32) as usize;
                Some(BlockId(ids[pick]).default_state())
            }
            Self::Unsupported(_) => None,
        }
    }
}

/// Spatial choices seeded by the provider, independently of the world and feature.
#[derive(Clone, Debug)]
pub struct NoiseProvider {
    noise: ScaledNoise,
    choice: NoiseChoice,
}

#[derive(Clone, Debug)]
struct ScaledNoise {
    noise: PairedGradientNoise,
    scale: f64,
}

impl ScaledNoise {
    fn parse(seed: i64, noise: &Value, scale: &Value) -> Self {
        Self {
            noise: PairedGradientNoise::new_legacy(
                seed,
                &noise_params(noise).expect("noise parameters"),
            ),
            scale: f64::from(scale.as_f64().expect("noise scale") as f32),
        }
    }

    fn sample(&self, pos: [i32; 3]) -> f32 {
        let [x, y, z] = pos.map(|coord| f64::from(coord) * self.scale);
        self.noise.sample(x, y, z)
    }
}

#[derive(Clone, Debug)]
enum NoiseChoice {
    States(Box<[BlockState]>),
    Threshold {
        threshold: f32,
        high_chance: f32,
        default: BlockState,
        low: Box<[BlockState]>,
        high: Box<[BlockState]>,
    },
    Dual {
        slow: ScaledNoise,
        variety: [i32; 2],
        states: Box<[BlockState]>,
    },
}

impl NoiseProvider {
    fn parse(json: &Value, kind: &str) -> Self {
        let seed = json["seed"].as_i64().expect("noise seed");
        let noise = ScaledNoise::parse(seed, &json["noise"], &json["scale"]);
        let states = |key: &str| {
            json[key]
                .as_array()
                .expect("noise provider states")
                .iter()
                .map(block::state)
                .collect()
        };
        let choice = match kind {
            "minecraft:noise_threshold" => NoiseChoice::Threshold {
                threshold: json["threshold"].as_f64().expect("noise threshold") as f32,
                high_chance: json["high_chance"].as_f64().expect("high chance") as f32,
                default: block::state(&json["default_state"]),
                low: states("low_states"),
                high: states("high_states"),
            },
            "minecraft:dual_noise" => NoiseChoice::Dual {
                slow: ScaledNoise::parse(seed, &json["slow_noise"], &json["slow_scale"]),
                variety: [0, 1].map(|i| json["variety"][i].as_i64().expect("variety bound") as i32),
                states: states("states"),
            },
            _ => NoiseChoice::States(states("states")),
        };
        Self { noise, choice }
    }

    fn pick(&self, random: &mut FeatureRandom, pos: [i32; 3]) -> BlockState {
        let value = self.noise.sample(pos);
        match &self.choice {
            NoiseChoice::States(states) => states[noise_index(value, states.len())],
            NoiseChoice::Threshold {
                threshold,
                high_chance,
                default,
                low,
                high,
            } => {
                if value < *threshold {
                    low[random.below(low.len() as i32) as usize]
                } else if random.next_f32() < *high_chance {
                    high[random.below(high.len() as i32) as usize]
                } else {
                    *default
                }
            }
            NoiseChoice::Dual {
                slow,
                variety: [min, max],
                states,
            } => {
                let count =
                    *min + (noise_fraction(slow.sample(pos)) * (max + 1 - min) as f32) as i32;
                let i = noise_index(value, count as usize) as i32;
                // Each choice in the local palette is drawn from a different point
                // on the slow noise. Only sample the one the fast noise picks.
                let [x, y, z] = pos;
                let choice = slow.sample([
                    x.wrapping_add(i.wrapping_mul(54_545)),
                    y,
                    z.wrapping_add(i.wrapping_mul(34_234)),
                ]);
                states[noise_index(choice, states.len())]
            }
        }
    }
}

fn noise_fraction(value: f32) -> f32 {
    (value * 0.5 + 0.5).clamp(0.0, 1.0)
}

fn noise_index(value: f32, len: usize) -> usize {
    ((noise_fraction(value) * len as f32) as usize).min(len - 1)
}
