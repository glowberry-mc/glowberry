//! Underground vegetation and mineral formations, measured with feature-probe.

mod column_order;
mod dripstone;
mod growth;
mod vegetation;

pub(crate) use vegetation::Patch;

use std::sync::OnceLock;

use glowberry_data::{BlockState, block::WATER};
use serde_json::Value;

use crate::{
    block::{Blocks, Direction},
    decoration::FeatureWorld,
    feature::{InBiome, Registries},
    predicate::BlockPredicate,
    provider::StateProvider,
    random::FeatureRandom,
    value::IntProvider,
};

#[derive(Debug)]
pub enum Cave {
    Column(Box<Column>),
    Vegetation(Box<vegetation::Patch>),
    Roots(Box<vegetation::Roots>),
    Multiface(Box<growth::Multiface>),
    Point(Box<dripstone::Point>),
    Cluster(Box<dripstone::Cluster>),
    Large(Box<dripstone::Large>),
}

impl Cave {
    pub fn parse(kind: &str, json: &Value, registries: &Registries<'_>) -> Self {
        match kind {
            "minecraft:block_column" => Self::Column(Box::new(Column::parse(json, registries))),
            "minecraft:vegetation_patch" | "minecraft:waterlogged_vegetation_patch" => {
                Self::Vegetation(Box::new(vegetation::Patch::parse(
                    json,
                    registries,
                    kind.starts_with("minecraft:waterlogged"),
                )))
            }
            "minecraft:root_system" => {
                Self::Roots(Box::new(vegetation::Roots::parse(json, registries)))
            }
            "minecraft:multiface_growth" => {
                Self::Multiface(Box::new(growth::Multiface::parse(json)))
            }
            "minecraft:speleothem" => Self::Point(Box::new(dripstone::Point::parse(json))),
            "minecraft:speleothem_cluster" => {
                Self::Cluster(Box::new(dripstone::Cluster::parse(json)))
            }
            "minecraft:large_speleothem" => Self::Large(Box::new(dripstone::Large::parse(json))),
            _ => unreachable!(),
        }
    }

    pub fn place<L: FeatureWorld>(
        &self,
        level: &mut L,
        random: &mut FeatureRandom,
        pos: [i32; 3],
        in_biome: InBiome<'_, L>,
    ) -> bool {
        match self {
            Self::Column(column) => column.place(level, random, pos),
            Self::Vegetation(patch) => patch.place(level, random, pos, in_biome),
            Self::Roots(roots) => roots.place(level, random, pos, in_biome),
            Self::Multiface(growth) => growth.place(level, random, pos),
            Self::Point(point) => point.place(level, random, pos),
            Self::Cluster(cluster) => cluster.place(level, random, pos),
            Self::Large(large) => large.place(level, random, pos),
        }
    }
}

#[derive(Debug)]
pub struct Column {
    direction: Direction,
    allowed: BlockPredicate,
    layers: Box<[(IntProvider, StateProvider)]>,
    prioritise_tip: bool,
}

impl Column {
    fn parse(json: &Value, registries: &Registries<'_>) -> Self {
        Self {
            direction: Direction::parse(json["direction"].as_str().unwrap()),
            allowed: BlockPredicate::parse(&json["allowed_placement"]),
            layers: json["layers"]
                .as_array()
                .unwrap()
                .iter()
                .map(|layer| {
                    (
                        IntProvider::parse(&layer["height"]),
                        registries.provider(&layer["provider"]),
                    )
                })
                .collect(),
            prioritise_tip: json["prioritize_tip"].as_bool().unwrap_or(false),
        }
    }

    fn place(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        origin: [i32; 3],
    ) -> bool {
        let mut inline = [0; 8];
        let mut overflow;
        let heights = if self.layers.len() <= inline.len() {
            &mut inline[..self.layers.len()]
        } else {
            overflow = vec![0; self.layers.len()];
            &mut overflow[..]
        };
        for (height, (provider, _)) in heights.iter_mut().zip(self.layers.iter()) {
            *height = provider.sample(random);
        }
        let total = heights.iter().sum::<i32>();
        if total == 0 {
            return false;
        }

        // The scan starts one step beyond the origin, leaving room beyond the tip.
        let step = self.direction.offset();
        let mut scan = add(origin, step);
        for available in 0..total {
            if !self.allowed.test(level, scan) {
                let mut excess = total - available;
                for index in 0..heights.len() {
                    let index = if self.prioritise_tip {
                        index
                    } else {
                        heights.len() - index - 1
                    };
                    let removed = heights[index].min(excess);
                    heights[index] -= removed;
                    excess -= removed;
                    if excess == 0 {
                        break;
                    }
                }
                break;
            }
            scan = add(scan, step);
        }

        let mut pos = origin;
        for (&height, (_, provider)) in heights.iter().zip(self.layers.iter()) {
            for _ in 0..height {
                if let Some(state) = provider.pick(level, random, pos) {
                    set(level, pos, state);
                }
                pos = add(pos, step);
            }
        }
        true
    }
}

pub fn small_dripleaf_survives(
    state: BlockState,
    level: &impl FeatureWorld,
    pos: [i32; 3],
) -> bool {
    static DRY: OnceLock<Blocks> = OnceLock::new();
    static WET: OnceLock<Blocks> = OnceLock::new();
    let below = get(level, add(pos, [0, -1, 0]));
    if state.get_str("half") == Some("upper") {
        return below.block() == state.block() && below.get_str("half") == Some("lower");
    }
    DRY.get_or_init(|| Blocks::tag("minecraft:supports_small_dripleaf"))
        .contains(below)
        || get(level, pos).data().fluid == WATER.data().fluid
            && WET
                .get_or_init(|| Blocks::tag("minecraft:supports_vegetation"))
                .contains(below)
}

pub fn place_small_dripleaf(
    level: &mut impl FeatureWorld,
    pos: [i32; 3],
    state: BlockState,
) -> bool {
    let top = add(pos, [0, 1, 0]);
    let above = get(level, top);
    if !(above.data().is_replaceable() && above.data().fluid.is_empty() || above == WATER) {
        return false;
    }
    let waterlog = |state: BlockState, replaced: BlockState| {
        let wet = if replaced.data().fluid == WATER.data().fluid {
            "true"
        } else {
            "false"
        };
        state.with_str("waterlogged", wet).unwrap()
    };
    let lower = waterlog(state, get(level, pos));
    set(level, pos, lower);
    let upper = state.with_str("half", "upper").unwrap();
    set(level, top, waterlog(upper, above));
    true
}

fn add([x, y, z]: [i32; 3], [dx, dy, dz]: [i32; 3]) -> [i32; 3] {
    [x + dx, y + dy, z + dz]
}

fn get(level: &impl FeatureWorld, [x, y, z]: [i32; 3]) -> BlockState {
    level.block(x, y, z)
}

fn set(level: &mut impl FeatureWorld, [x, y, z]: [i32; 3], state: BlockState) {
    level.set_block(x, y, z, state);
}

fn in_world(level: &impl FeatureWorld, y: i32) -> bool {
    level.bounds().contains(y)
}

fn integer(json: &Value, field: &str) -> i32 {
    json[field]
        .as_i64()
        .unwrap_or_else(|| panic!("missing {field} in {json}")) as i32
}

fn number(json: &Value, field: &str) -> f32 {
    json[field]
        .as_f64()
        .unwrap_or_else(|| panic!("missing {field} in {json}")) as f32
}
