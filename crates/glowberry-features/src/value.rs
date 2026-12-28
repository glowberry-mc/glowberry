//! Numbers worldgen data draws at random: integer, float and height
//! providers, parsed from their JSON.
//!
//! How each kind spends its draws was read off `tools/feature-probe
//! providers`, which samples every provider in vanilla's worldgen data.

use serde_json::Value;

use crate::random::{Bits, Random};

/// The world's vertical extent, for heights given relative to it.
#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    pub min_y: i32,
    /// The highest buildable y.
    pub max_y: i32,
}

impl Bounds {
    pub fn contains(self, y: i32) -> bool {
        (self.min_y..=self.max_y).contains(&y)
    }
}

pub const OVERWORLD: Bounds = Bounds {
    min_y: -64,
    max_y: 319,
};

#[derive(Clone, Debug)]
pub enum IntProvider {
    Constant(i32),
    Uniform(i32, i32),
    /// A uniform draw whose own bound is a uniform draw: low values win.
    Biased(i32, i32),
    /// The same nested once more.
    VeryBiased(i32, i32),
    Clamped(Box<IntProvider>, i32, i32),
    ClampedNormal {
        mean: f32,
        deviation: f32,
        min: i32,
        max: i32,
    },
    /// Two uniform draws added: a triangle, or a trapezoid with a plateau.
    Trapezoid {
        min: i32,
        max: i32,
        plateau: i32,
    },
    Weighted(Box<[(IntProvider, i32)]>, i32),
}

fn int(json: &Value, key: &str) -> i32 {
    json[key]
        .as_i64()
        .unwrap_or_else(|| panic!("{key} is not an integer in {json}")) as i32
}

fn float(json: &Value, key: &str) -> f32 {
    json[key]
        .as_f64()
        .unwrap_or_else(|| panic!("{key} is not a number in {json}")) as f32
}

fn kind(json: &Value) -> &str {
    json["type"]
        .as_str()
        .unwrap_or_else(|| panic!("no type in {json}"))
        .trim_start_matches("minecraft:")
}

impl IntProvider {
    pub fn parse(json: &Value) -> Self {
        if let Some(n) = json.as_i64() {
            return Self::Constant(n as i32);
        }
        let range = |json| (int(json, "min_inclusive"), int(json, "max_inclusive"));
        match kind(json) {
            "constant" => Self::Constant(int(json, "value")),
            "uniform" => {
                let (min, max) = range(json);
                Self::Uniform(min, max)
            }
            "biased_to_bottom" => {
                let (min, max) = range(json);
                Self::Biased(min, max)
            }
            "very_biased_to_bottom" => {
                let (min, max) = range(json);
                Self::VeryBiased(min, max)
            }
            "clamped" => {
                let (min, max) = range(json);
                Self::Clamped(Box::new(Self::parse(&json["source"])), min, max)
            }
            "clamped_normal" => Self::ClampedNormal {
                mean: float(json, "mean"),
                deviation: float(json, "deviation"),
                min: int(json, "min_inclusive"),
                max: int(json, "max_inclusive"),
            },
            "trapezoid" => Self::Trapezoid {
                min: int(json, "min"),
                max: int(json, "max"),
                plateau: json.get("plateau").map_or(0, |_| int(json, "plateau")),
            },
            "weighted_list" => {
                let entries: Box<[(IntProvider, i32)]> = json["distribution"]
                    .as_array()
                    .expect("a weighted list without a distribution")
                    .iter()
                    .map(|entry| (Self::parse(&entry["data"]), int(entry, "weight")))
                    .collect();
                let total = entries.iter().map(|(_, weight)| weight).sum();
                Self::Weighted(entries, total)
            }
            other => panic!("unknown int provider {other}"),
        }
    }

    pub fn sample<B: Bits>(&self, random: &mut Random<B>) -> i32 {
        match *self {
            Self::Constant(n) => n,
            Self::Uniform(min, max) => random.between(min, max),
            Self::Biased(min, max) => {
                let bound = random.below(max - min + 1);
                min + random.below(bound + 1)
            }
            Self::VeryBiased(min, max) => {
                let first = random.below(max - min + 1);
                let second = random.below(first + 1);
                min + random.below(second + 1)
            }
            Self::Clamped(ref source, min, max) => source.sample(random).clamp(min, max),
            Self::ClampedNormal {
                mean,
                deviation,
                min,
                max,
            } => {
                let value = mean + random.next_gaussian() as f32 * deviation;
                (value.clamp(min as f32, max as f32)) as i32
            }
            Self::Trapezoid { min, max, plateau } => {
                if plateau == 0 {
                    // A triangle centred on the middle of the range.
                    let half = (max - min) / 2;
                    let up = random.below(half + 1);
                    let down = random.below(half + 1);
                    min + half + up - down
                } else {
                    let range = max - min;
                    let slope = (range - plateau) / 2;
                    let first = random.below(range - slope + 1);
                    min + first + random.below(slope + 1)
                }
            }
            Self::Weighted(ref entries, total) => {
                let mut pick = random.below(total);
                for (provider, weight) in entries {
                    pick -= weight;
                    if pick < 0 {
                        return provider.sample(random);
                    }
                }
                unreachable!("weights add up to the total")
            }
        }
    }

    /// The smallest value it can give.
    pub fn min(&self) -> i32 {
        match *self {
            Self::Constant(n) => n,
            Self::Uniform(min, _) | Self::Biased(min, _) | Self::VeryBiased(min, _) => min,
            Self::Clamped(ref source, min, max) => source.min().clamp(min, max),
            Self::ClampedNormal { min, .. } | Self::Trapezoid { min, .. } => min,
            Self::Weighted(ref entries, _) => {
                entries.iter().map(|(p, _)| p.min()).min().unwrap_or(0)
            }
        }
    }

    /// The largest value it can give.
    pub fn max(&self) -> i32 {
        match *self {
            Self::Constant(n) => n,
            Self::Uniform(_, max) | Self::Biased(_, max) | Self::VeryBiased(_, max) => max,
            Self::Clamped(ref source, min, max) => source.max().clamp(min, max),
            Self::ClampedNormal { max, .. } | Self::Trapezoid { max, .. } => max,
            Self::Weighted(ref entries, _) => {
                entries.iter().map(|(p, _)| p.max()).max().unwrap_or(0)
            }
        }
    }
}

#[derive(Clone, Debug)]
pub enum FloatProvider {
    Constant(f32),
    /// `min` inclusive, `max` exclusive.
    Uniform(f32, f32),
    ClampedNormal {
        mean: f32,
        deviation: f32,
        min: f32,
        max: f32,
    },
    Trapezoid {
        min: f32,
        max: f32,
        plateau: f32,
    },
}

impl FloatProvider {
    pub fn parse(json: &Value) -> Self {
        if let Some(n) = json.as_f64() {
            return Self::Constant(n as f32);
        }
        match kind(json) {
            "constant" => Self::Constant(float(json, "value")),
            "uniform" => Self::Uniform(float(json, "min_inclusive"), float(json, "max_exclusive")),
            "clamped_normal" => Self::ClampedNormal {
                mean: float(json, "mean"),
                deviation: float(json, "deviation"),
                min: float(json, "min"),
                max: float(json, "max"),
            },
            "trapezoid" => Self::Trapezoid {
                min: float(json, "min"),
                max: float(json, "max"),
                plateau: float(json, "plateau"),
            },
            other => panic!("unknown float provider {other}"),
        }
    }

    pub fn sample<B: Bits>(&self, random: &mut Random<B>) -> f32 {
        match *self {
            Self::Constant(n) => n,
            Self::Uniform(min, max) => min + random.next_f32() * (max - min),
            Self::ClampedNormal {
                mean,
                deviation,
                min,
                max,
            } => (mean + random.next_gaussian() as f32 * deviation).clamp(min, max),
            Self::Trapezoid { min, max, plateau } => {
                let range = max - min;
                let slope = (range - plateau) / 2.0;
                let first = random.next_f32() * (range - slope);
                min + first + random.next_f32() * slope
            }
        }
    }
}

/// A y given absolutely or from the top or bottom of the world.
#[derive(Clone, Copy, Debug)]
pub enum Anchor {
    Absolute(i32),
    AboveBottom(i32),
    BelowTop(i32),
}

impl Anchor {
    pub fn parse(json: &Value) -> Self {
        if json.get("absolute").is_some() {
            Self::Absolute(int(json, "absolute"))
        } else if json.get("above_bottom").is_some() {
            Self::AboveBottom(int(json, "above_bottom"))
        } else {
            Self::BelowTop(int(json, "below_top"))
        }
    }

    pub fn resolve(self, bounds: Bounds) -> i32 {
        match self {
            Self::Absolute(y) => y,
            Self::AboveBottom(dy) => bounds.min_y + dy,
            Self::BelowTop(dy) => bounds.max_y - dy,
        }
    }
}

#[derive(Clone, Debug)]
pub enum HeightProvider {
    Constant(Anchor),
    Uniform(Anchor, Anchor),
    VeryBiased(Anchor, Anchor, i32),
    Trapezoid(Anchor, Anchor, i32),
}

impl HeightProvider {
    pub fn parse(json: &Value) -> Self {
        let range = |json: &Value| {
            (
                Anchor::parse(&json["min_inclusive"]),
                Anchor::parse(&json["max_inclusive"]),
            )
        };
        if json.get("type").is_none() {
            return Self::Constant(Anchor::parse(json));
        }
        match kind(json) {
            "constant" => Self::Constant(Anchor::parse(&json["value"])),
            "uniform" => {
                let (min, max) = range(json);
                Self::Uniform(min, max)
            }
            "very_biased_to_bottom" => {
                let (min, max) = range(json);
                Self::VeryBiased(
                    min,
                    max,
                    json.get("inner").map_or(1, |_| int(json, "inner")),
                )
            }
            "trapezoid" => {
                let (min, max) = range(json);
                Self::Trapezoid(
                    min,
                    max,
                    json.get("plateau").map_or(0, |_| int(json, "plateau")),
                )
            }
            other => panic!("unknown height provider {other}"),
        }
    }

    pub fn sample<B: Bits>(&self, random: &mut Random<B>, bounds: Bounds) -> i32 {
        match *self {
            Self::Constant(at) => at.resolve(bounds),
            Self::Uniform(min, max) => {
                let (min, max) = (min.resolve(bounds), max.resolve(bounds));
                if min > max {
                    min
                } else {
                    random.between(min, max)
                }
            }
            Self::VeryBiased(min, max, inner) => {
                let (min, max) = (min.resolve(bounds), max.resolve(bounds));
                let span = max - min - inner;
                if span < 0 {
                    return min;
                }
                let first = if span == 0 { 0 } else { random.below(span + 1) };
                let second = random.below(first + inner);
                min + random.below(second + inner)
            }
            Self::Trapezoid(min, max, plateau) => {
                let (min, max) = (min.resolve(bounds), max.resolve(bounds));
                let range = max - min;
                if range < 0 {
                    return min;
                }
                if plateau >= range {
                    return random.between(min, max);
                }
                let slope = (range - plateau) / 2;
                let first = random.below(range - slope + 1);
                min + first + random.below(slope + 1)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::random::FeatureRandom;

    // The next long distinguishes a skipped draw from a draw with bound one.
    #[test]
    fn short_height_draws() {
        use Anchor::Absolute as at;
        use HeightProvider::{Trapezoid, VeryBiased};
        for (provider, expected, after) in [
            (VeryBiased(at(0), at(7), 8), 0, -5025562857975149833),
            (VeryBiased(at(0), at(8), 8), 7, -5843495416241995736),
            (VeryBiased(at(0), at(9), 8), 8, 884324181205335268),
            (Trapezoid(at(0), at(-1), 7), 0, -5025562857975149833),
            (Trapezoid(at(0), at(0), 7), 0, 1008396158678580193),
            (Trapezoid(at(0), at(7), 7), 5, 1008396158678580193),
            (Trapezoid(at(0), at(8), 7), 8, -5843495416241995736),
        ] {
            let mut rng = crate::random::CarverRandom::new(42);
            let sample = provider.sample(&mut rng, OVERWORLD);
            assert_eq!((sample, rng.next_i64()), (expected, after), "{provider:?}");
        }
    }

    /// Every sample of a `providers` dump: the value, and the next long
    /// after it, which shows the draws were spent the same way.
    #[test]
    fn providers_match_vanilla() {
        let Ok(dir) = std::env::var("GLOWBERRY_FEATURE_PROBE") else {
            return;
        };
        let text = std::fs::read_to_string(format!("{dir}/providers.txt")).unwrap();
        let mut wrong = 0;
        for line in text.lines() {
            let (input, output) = line.split_once(" : ").unwrap();
            let mut fields = input.splitn(3, ' ').skip(1);
            let kind = fields.next().unwrap();
            let (json, seed) = fields.next().unwrap().rsplit_once(' ').unwrap();
            let json: Value = serde_json::from_str(json).unwrap();
            let mut random = FeatureRandom::new(seed.parse().unwrap());
            let value = match kind {
                "int" => IntProvider::parse(&json).sample(&mut random).to_string(),
                "float" => format!("{:?}", FloatProvider::parse(&json).sample(&mut random)),
                _ => HeightProvider::parse(&json)
                    .sample(&mut random, OVERWORLD)
                    .to_string(),
            };
            let after = random.next_i64();
            let expected = output.split(" | ").next().unwrap();
            let (expected_value, expected_after) = expected.split_once(' ').unwrap();
            // Java prints small floats in E notation.
            let same_value =
                value.parse::<f64>().unwrap() == expected_value.parse::<f64>().unwrap();
            let got = format!("{value} {after}");
            if !same_value || after.to_string() != expected_after {
                wrong += 1;
                if wrong < 10 {
                    eprintln!("{line}\n  got {got}");
                }
            }
        }
        assert_eq!(wrong, 0);
    }
}
