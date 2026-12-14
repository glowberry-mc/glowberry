//! Placement modifiers: how a placed feature turns one origin into the
//! positions its feature runs at.
//!
//! A chain runs depth first: each position a modifier yields goes through
//! the rest of the chain, and the feature runs there, before the modifier
//! yields the next. Draws therefore interleave with the feature's own, as
//! the probe's traces showed.

use glowberry_data::{
    BlockState,
    block::{BEDROCK, LAVA, WATER},
};
use serde_json::Value;

use crate::{
    block::Direction,
    decoration::{FeatureWorld, Heightmap},
    feature::InBiome,
    noise,
    predicate::BlockPredicate,
    random::FeatureRandom,
    value::{HeightProvider, IntProvider},
};

#[derive(Clone, Debug)]
pub enum Modifier {
    Count(IntProvider),
    InSquare,
    Fixed(Box<[[i32; 3]]>),
    Heightmap(Heightmap),
    /// Keeps positions whose biome lists the placed feature being run.
    Biome,
    Filter(BlockPredicate),
    /// Keeps one position in this many.
    Rarity(i32),
    Chance(f32),
    SurfaceWaterDepth(i32),
    HeightRange(HeightProvider),
    Offset([IntProvider; 3]),
    NoiseThresholdCount {
        level: f64,
        below: i32,
        above: i32,
    },
    NoiseBasedCount {
        ratio: i32,
        factor: f64,
        offset: f64,
    },
    EnvironmentScan {
        step: [i32; 3],
        target: BlockPredicate,
        allowed: BlockPredicate,
        steps: i32,
    },
    SurfaceRelative {
        heightmap: Heightmap,
        min: i32,
        max: i32,
    },
    Cuboid {
        xz: IntProvider,
        y: IntProvider,
        edges: bool,
        interior: bool,
    },
    OneOf(Box<[Modifier]>),
    /// So many random columns for each floor of the world, from the top
    /// one down, until a floor yields nothing.
    CountOnEveryLayer(IntProvider),
    /// Kinds no dimension uses yet. They yield nothing.
    Unsupported(Box<str>),
}

impl Modifier {
    pub fn parse(json: &Value) -> Self {
        let int = |key: &str| IntProvider::parse(&json[key]);
        let number = |key: &str| {
            json[key]
                .as_f64()
                .unwrap_or_else(|| panic!("{key} in {json}"))
        };
        match json["type"].as_str().expect("a modifier type") {
            "minecraft:count" => Self::Count(int("count")),
            "minecraft:in_square" => Self::InSquare,
            "minecraft:fixed_placement" => Self::Fixed(
                serde_json::from_value(json["positions"].clone()).expect("fixed block positions"),
            ),
            "minecraft:heightmap" => Self::Heightmap(Heightmap::parse(&json["heightmap"])),
            "minecraft:biome" => Self::Biome,
            "minecraft:block_predicate_filter" => {
                Self::Filter(BlockPredicate::parse(&json["predicate"]))
            }
            "minecraft:rarity_filter" => Self::Rarity(number("chance") as i32),
            "minecraft:random_chance" => Self::Chance(number("chance") as f32),
            "minecraft:surface_water_depth_filter" => {
                Self::SurfaceWaterDepth(number("max_water_depth") as i32)
            }
            "minecraft:height_range" => Self::HeightRange(HeightProvider::parse(&json["height"])),
            "minecraft:offset" => Self::Offset([int("x"), int("y"), int("z")]),
            "minecraft:noise_threshold_count" => Self::NoiseThresholdCount {
                level: number("noise_level"),
                below: number("below_noise") as i32,
                above: number("above_noise") as i32,
            },
            "minecraft:noise_based_count" => Self::NoiseBasedCount {
                ratio: number("noise_to_count_ratio") as i32,
                factor: number("noise_factor"),
                offset: json
                    .get("noise_offset")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0),
            },
            "minecraft:environment_scan" => Self::EnvironmentScan {
                step: Direction::parse(json["direction_of_search"].as_str().unwrap()).offset(),
                target: BlockPredicate::parse(&json["target_condition"]),
                allowed: json
                    .get("allowed_search_condition")
                    .map_or(BlockPredicate::True, BlockPredicate::parse),
                steps: number("max_steps") as i32,
            },
            "minecraft:surface_relative_threshold_filter" => Self::SurfaceRelative {
                heightmap: Heightmap::parse(&json["heightmap"]),
                min: json
                    .get("min_inclusive")
                    .and_then(Value::as_i64)
                    .map_or(i32::MIN, |v| v as i32),
                max: json
                    .get("max_inclusive")
                    .and_then(Value::as_i64)
                    .map_or(i32::MAX, |v| v as i32),
            },
            "minecraft:cuboid" => Self::Cuboid {
                xz: int("xz_size"),
                y: int("y_size"),
                edges: json["include_edges"].as_bool().unwrap_or(false),
                interior: json["include_interior"].as_bool().unwrap_or(false),
            },
            "minecraft:count_on_every_layer" => Self::CountOnEveryLayer(int("count")),
            "minecraft:randomly_selected" => Self::OneOf(
                json["placements"]
                    .as_array()
                    .expect("placements")
                    .iter()
                    .map(Self::parse)
                    .collect(),
            ),
            other => Self::Unsupported(other.into()),
        }
    }

    /// Calls `next` with each position this modifier makes of `pos`.
    /// `in_biome` says whether a position's biome lists the placed feature.
    pub fn apply<L: FeatureWorld>(
        &self,
        level: &mut L,
        random: &mut FeatureRandom,
        [x, y, z]: [i32; 3],
        in_biome: InBiome<'_, L>,
        next: &mut impl FnMut(&mut L, &mut FeatureRandom, [i32; 3]),
    ) {
        let pos = [x, y, z];
        match self {
            Self::Count(count) => {
                for _ in 0..count.sample(random) {
                    next(level, random, pos);
                }
            }
            Self::Fixed(positions) => {
                for &[px, py, pz] in positions {
                    if (px >> 4, pz >> 4) == (x >> 4, z >> 4) {
                        next(level, random, [px, py, pz]);
                    }
                }
            }
            Self::InSquare => {
                let dx = random.below(16);
                let dz = random.below(16);
                next(level, random, [x + dx, y, z + dz]);
            }
            Self::Heightmap(heightmap) => {
                let top = level.height(*heightmap, x, z);
                if top > level.bounds().min_y {
                    next(level, random, [x, top, z]);
                }
            }
            Self::Biome => {
                if in_biome(level, pos) {
                    next(level, random, pos);
                }
            }
            Self::Filter(predicate) => {
                if predicate.test(level, pos) {
                    next(level, random, pos);
                }
            }
            Self::Rarity(chance) => {
                if random.next_f32() < 1.0 / *chance as f32 {
                    next(level, random, pos);
                }
            }
            Self::Chance(chance) => {
                if random.next_f32() < *chance {
                    next(level, random, pos);
                }
            }
            Self::SurfaceWaterDepth(max) => {
                let floor = level.height(Heightmap::OceanFloor, x, z);
                let surface = level.height(Heightmap::WorldSurface, x, z);
                if surface - floor <= *max {
                    next(level, random, pos);
                }
            }
            Self::HeightRange(height) => {
                let y = height.sample(random, level.generation());
                next(level, random, [x, y, z]);
            }
            Self::Offset([dx, dy, dz]) => {
                let dx = dx.sample(random);
                let dy = dy.sample(random);
                let dz = dz.sample(random);
                next(level, random, [x + dx, y + dy, z + dz]);
            }
            Self::NoiseThresholdCount {
                level: threshold,
                below,
                above,
            } => {
                let noise =
                    f64::from(noise::biome_info().get(f64::from(x) / 200.0, f64::from(z) / 200.0));
                let count = if noise < *threshold { *below } else { *above };
                for _ in 0..count {
                    next(level, random, pos);
                }
            }
            Self::NoiseBasedCount {
                ratio,
                factor,
                offset,
            } => {
                let noise = f64::from(
                    noise::biome_info().get(f64::from(x) / factor, f64::from(z) / factor),
                );
                let count = ((noise + offset) * f64::from(*ratio)).ceil() as i32;
                for _ in 0..count {
                    next(level, random, pos);
                }
            }
            Self::EnvironmentScan {
                step,
                target,
                allowed,
                steps,
            } => {
                let mut at = pos;
                if !allowed.test(level, at) {
                    return;
                }
                for _ in 0..*steps {
                    if target.test(level, at) {
                        next(level, random, at);
                        return;
                    }
                    at = [at[0] + step[0], at[1] + step[1], at[2] + step[2]];
                    if !allowed.test(level, at) {
                        break;
                    }
                }
                if target.test(level, at) {
                    next(level, random, at);
                }
            }
            Self::SurfaceRelative {
                heightmap,
                min,
                max,
            } => {
                let surface = level.height(*heightmap, x, z);
                if (*min..=*max).contains(&(y - surface)) {
                    next(level, random, pos);
                }
            }
            Self::Cuboid {
                xz,
                y: height,
                edges,
                interior,
            } => {
                let sy = height.sample(random);
                let sx = xz.sample(random);
                let sz = xz.sample(random);
                for dx in 0..sx {
                    for dy in 0..sy {
                        for dz in 0..sz {
                            let bounds = [
                                dx == 0 || dx + 1 == sx,
                                dy == 0 || dy + 1 == sy,
                                dz == 0 || dz + 1 == sz,
                            ];
                            let wanted = match bounds.iter().filter(|&&b| b).count() {
                                0 => *interior,
                                1 => true,
                                _ => *edges,
                            };
                            if wanted {
                                next(level, random, [x + dx, y + dy, z + dz]);
                            }
                        }
                    }
                }
            }
            Self::OneOf(modifiers) => {
                let pick = random.below(modifiers.len() as i32) as usize;
                modifiers[pick].apply(level, random, pos, in_biome, next);
            }
            Self::CountOnEveryLayer(count) => {
                // Every floor's positions are found before any is used, so
                // what is placed on one floor can't hide the next.
                let mut found = Vec::new();
                for layer in 0.. {
                    let before = found.len();
                    // The count is drawn again before every column.
                    let mut tried = 0;
                    while tried < count.sample(random) {
                        let x = x + random.below(16);
                        let z = z + random.below(16);
                        let top = level.height(Heightmap::MotionBlocking, x, z);
                        if let Some(y) = floor(level, [x, top, z], layer) {
                            found.push([x, y, z]);
                        }
                        tried += 1;
                    }
                    if found.len() == before {
                        break;
                    }
                }
                for pos in found {
                    next(level, random, pos);
                }
            }
            Self::Unsupported(_) => {}
        }
    }
}

/// The y of open space resting on the `layer`th floor at or below `top`,
/// counting floors from the top. Air, water and lava are open, and bedrock
/// is no floor.
fn floor(level: &impl FeatureWorld, [x, top, z]: [i32; 3], layer: i32) -> Option<i32> {
    let open = |state: BlockState| {
        state.data().is_air() || state.block() == WATER.block() || state.block() == LAVA.block()
    };
    let mut seen = 0;
    let mut above = level.block(x, top, z);
    for y in (level.bounds().min_y + 1..=top).rev() {
        let below = level.block(x, y - 1, z);
        if !open(below) && open(above) && below.block() != BEDROCK.block() {
            if seen == layer {
                return Some(y);
            }
            seen += 1;
        }
        above = below;
    }
    None
}

/// Runs `chain` from `origin`, calling `place` at every position that
/// comes out of it.
pub fn run<L: FeatureWorld>(
    chain: &[Modifier],
    level: &mut L,
    random: &mut FeatureRandom,
    origin: [i32; 3],
    in_biome: InBiome<'_, L>,
    place: &mut impl FnMut(&mut L, &mut FeatureRandom, [i32; 3]),
) {
    match chain.split_first() {
        None => place(level, random, origin),
        Some((first, rest)) => first.apply(
            level,
            random,
            origin,
            in_biome,
            &mut |level, random, pos| {
                run(rest, level, random, pos, in_biome, place);
            },
        ),
    }
}
