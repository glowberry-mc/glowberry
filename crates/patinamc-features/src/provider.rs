//! Block state providers: how a feature picks the block it places.

use patinamc_data::BlockState;
use serde_json::Value;

use crate::{
    block::{self, Direction},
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
            other => Self::Unsupported(other.into()),
        }
    }

    /// The state to place at `pos`, or `None` when the provider has
    /// nothing for it.
    pub fn pick(
        &self,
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
            Self::Unsupported(_) => None,
        }
    }
}
