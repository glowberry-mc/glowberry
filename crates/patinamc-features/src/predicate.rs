//! Block predicates: the tests placements and features make of the blocks
//! around a position, and whether a block would survive somewhere.

use std::sync::OnceLock;

use patinamc_data::{
    BlockState, FluidId,
    block::{CACTUS, LAVA, MAGMA_BLOCK, SUGAR_CANE, TALL_SEAGRASS, WATER},
};
use serde_json::Value;

use crate::{
    block::{self, Blocks, Direction},
    value::OVERWORLD,
};

#[derive(Clone, Debug)]
pub enum BlockPredicate {
    True,
    Blocks([i32; 3], Blocks),
    Fluids([i32; 3], Box<[FluidId]>),
    Solid([i32; 3]),
    Replaceable([i32; 3]),
    WouldSurvive([i32; 3], BlockState),
    Sturdy([i32; 3], Direction),
    InsideWorld([i32; 3]),
    All(Box<[BlockPredicate]>),
    Any(Box<[BlockPredicate]>),
    Not(Box<BlockPredicate>),
    /// Kinds the overworld's features don't use. Never true.
    Unsupported(Box<str>),
}

fn offset(json: &Value) -> [i32; 3] {
    match json.get("offset") {
        Some(Value::Array(v)) => std::array::from_fn(|i| v[i].as_i64().expect("an offset") as i32),
        _ => [0; 3],
    }
}

impl BlockPredicate {
    pub fn parse(json: &Value) -> Self {
        let at = offset(json);
        let list = |key: &str| {
            json[key]
                .as_array()
                .expect("a predicate list")
                .iter()
                .map(Self::parse)
                .collect()
        };
        match json["type"].as_str().expect("a predicate type") {
            "minecraft:true" => Self::True,
            "minecraft:matching_blocks" => Self::Blocks(at, Blocks::parse(&json["blocks"])),
            "minecraft:matching_block_tag" => {
                Self::Blocks(at, Blocks::tag(json["tag"].as_str().unwrap()))
            }
            "minecraft:matching_fluids" => {
                let names: Vec<&str> = match &json["fluids"] {
                    Value::String(name) => vec![name],
                    Value::Array(names) => names.iter().map(|n| n.as_str().unwrap()).collect(),
                    other => panic!("not a fluid list: {other}"),
                };
                Self::Fluids(at, names.iter().map(|name| fluid(name)).collect())
            }
            "minecraft:solid" => Self::Solid(at),
            "minecraft:replaceable" => Self::Replaceable(at),
            "minecraft:would_survive" => Self::WouldSurvive(at, block::state(&json["state"])),
            "minecraft:has_sturdy_face" => {
                Self::Sturdy(at, Direction::parse(json["direction"].as_str().unwrap()))
            }
            "minecraft:inside_world_bounds" => Self::InsideWorld(at),
            "minecraft:all_of" => Self::All(list("predicates")),
            "minecraft:any_of" => Self::Any(list("predicates")),
            "minecraft:not" => Self::Not(Box::new(Self::parse(&json["predicate"]))),
            other => Self::Unsupported(other.into()),
        }
    }

        let at = |[dx, dy, dz]: [i32; 3]| [x + dx, y + dy, z + dz];
        let block = |d: [i32; 3]| {
            let [x, y, z] = at(d);
            level.block(x, y, z)
        };
        match self {
            Self::True => true,
            Self::Blocks(d, blocks) => blocks.contains(block(*d)),
            Self::Fluids(d, fluids) => fluids.contains(&block(*d).data().fluid.kind()),
            Self::Solid(d) => block::is_solid(block(*d)),
            Self::Replaceable(d) => block(*d).data().is_replaceable(),
            Self::WouldSurvive(d, state) => survives(*state, level, at(*d)),
            Self::InsideWorld(d) => (OVERWORLD.min_y..=OVERWORLD.max_y).contains(&at(*d)[1]),
            Self::All(all) => all.iter().all(|p| p.test(level, [x, y, z])),
            Self::Any(any) => any.iter().any(|p| p.test(level, [x, y, z])),
            Self::Not(inner) => !inner.test(level, [x, y, z]),
            Self::Unsupported(_) => false,
        }
    }
}

fn fluid(name: &str) -> FluidId {
    FluidId::from_name(name).unwrap_or_else(|| panic!("unknown fluid {name}"))
}

/// How a block decides whether it can stay where it is.
enum Support {
    /// On a block in this tag.
    On(Blocks),
    /// On water or a block in this tag, with no fluid occupying the pad.
    LilyPad(Blocks),
    SugarCane {
        ground: Blocks,
        neighbours: Blocks,
    },
    /// On cactus or a block in this tag, with no solid or lava neighbours and
    /// no fluid directly above.
    Cactus(Blocks),
    /// On a full opaque block in low light, or on a block in the tag that
    /// bypasses the light and shape checks.
    Mushroom(Blocks),
    SturdyTop,
    WallCoral,
    SeaPickle,
    Seagrass,
    SporeBlossom,
    /// The top half of a two-block plant, over its own bottom half.
    UpperHalf,
}

/// The survival rules features rely on, by block. Blocks not listed
/// survive anywhere. Matched against the probe's `survival` dump.
fn support(state: BlockState) -> Option<&'static Support> {
    static RULES: OnceLock<Vec<(Blocks, Support)>> = OnceLock::new();
    let rules = RULES.get_or_init(|| {
        let tag = Blocks::tag;
        let vegetation = || Support::On(tag("minecraft:supports_vegetation"));
        vec![
            (tag("minecraft:saplings"), vegetation()),
            (tag("minecraft:small_flowers"), vegetation()),
            (
                Blocks::parse(&serde_json::json!([
                    "minecraft:short_grass",
                    "minecraft:fern",
                    "minecraft:bush",
                    "minecraft:red_shrub",
                    "minecraft:firefly_bush",
                    "minecraft:sweet_berry_bush",
                    "minecraft:pink_petals",
                    "minecraft:wildflowers",
                ])),
                vegetation(),
            ),
            (
                Blocks::parse(&serde_json::json!([
                    "minecraft:dead_bush",
                    "minecraft:short_dry_grass",
                    "minecraft:tall_dry_grass",
                ])),
                Support::On(tag("minecraft:supports_dry_vegetation")),
            ),
            (
                Blocks::parse(&serde_json::json!([
                    "minecraft:azalea",
                    "minecraft:flowering_azalea"
                ])),
                Support::On(tag("minecraft:supports_azalea")),
            ),
            (
                Blocks::parse(&serde_json::json!("minecraft:bamboo_sapling")),
                Support::On(tag("minecraft:supports_bamboo")),
            ),
            (
                Blocks::parse(&serde_json::json!("minecraft:lily_pad")),
                Support::LilyPad(tag("minecraft:supports_lily_pad")),
            ),
            (
                Blocks::parse(&serde_json::json!("minecraft:sugar_cane")),
                Support::SugarCane {
                    ground: tag("minecraft:supports_sugar_cane"),
                    neighbours: tag("minecraft:supports_sugar_cane_adjacently"),
                },
            ),
            (
                Blocks::parse(&serde_json::json!("minecraft:cactus")),
                Support::Cactus(tag("minecraft:supports_cactus")),
            ),
            (
                Blocks::parse(&serde_json::json!([
                    "minecraft:brown_mushroom",
                    "minecraft:red_mushroom",
                ])),
                Support::Mushroom(tag("minecraft:overrides_mushroom_light_requirement")),
            ),
            (
                Blocks::parse(&serde_json::json!("minecraft:leaf_litter")),
                Support::SturdyTop,
            ),
            (tag("minecraft:corals"), Support::SturdyTop),
            (tag("minecraft:wall_corals"), Support::WallCoral),
            (
                Blocks::parse(&serde_json::json!("minecraft:sea_pickle")),
                Support::SeaPickle,
            ),
            (
                Blocks::parse(&serde_json::json!([
                    "minecraft:seagrass",
                    "minecraft:tall_seagrass",
                ])),
                Support::Seagrass,
            ),
            (
                Blocks::parse(&serde_json::json!("minecraft:spore_blossom")),
                Support::SporeBlossom,
            ),
            (
                Blocks::parse(&serde_json::json!([
                    "minecraft:sunflower",
                    "minecraft:lilac",
                    "minecraft:rose_bush",
                    "minecraft:peony",
                    "minecraft:tall_grass",
                    "minecraft:large_fern",
                ])),
                Support::UpperHalf,
            ),
        ]
    });
    rules
        .iter()
        .find(|(blocks, _)| blocks.contains(state))
        .map(|(_, support)| support)
}

/// Whether `state` would stay put at `pos`.
    if state.block() == patinamc_data::block::SMALL_DRIPLEAF.block() {
        return crate::cave::small_dripleaf_survives(state, level, [x, y, z]);
    }
    let below = level.block(x, y - 1, z);
    match support(state) {
        None => true,
        Some(Support::On(ground)) => ground.contains(below),
        Some(Support::LilyPad(ground)) => {
            (below.data().fluid.kind() == WATER.data().fluid.kind() || ground.contains(below))
                && level.block(x, y, z).data().fluid.is_empty()
        }
        Some(Support::SugarCane { ground, neighbours }) => {
            below.block() == SUGAR_CANE.block()
                || ground.contains(below)
                    && [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().any(|&(dx, dz)| {
                        let side = level.block(x + dx, y - 1, z + dz);
                        block::is_water(side) || neighbours.contains(side)
                    })
        }
        Some(Support::Cactus(ground)) => {
            (below.block() == CACTUS.block() || ground.contains(below))
                && level.block(x, y + 1, z).data().fluid.is_empty()
                && Direction::HORIZONTAL.into_iter().all(|side| {
                    let [dx, dy, dz] = side.offset();
                    let neighbour = level.block(x + dx, y + dy, z + dz);
                    !block::is_solid(neighbour)
                        && neighbour.data().fluid.kind() != LAVA.data().fluid.kind()
                })
        }
        Some(Support::Mushroom(ground)) => {
            let data = below.data();
            ground.contains(below)
                || level.light_level([x, y, z]) < 13
                    && matches!(data.occlusion.boxes(), [bounds] if bounds.min == [0.0; 3] && bounds.max == [1.0; 3])
        }
        Some(Support::WallCoral) => {
            let facing = Direction::parse(state.get_str("facing").unwrap_or("north"));
            let [dx, dy, dz] = facing.opposite().offset();
        }
        Some(Support::SeaPickle) => {
                || below
                    .data()
                    .collision
                    .boxes()
                    .iter()
                    .any(|shape| shape.min[1] <= 1.0 && shape.max[1] >= 1.0)
        }
        Some(Support::Seagrass) => match state.get_str("half") {
            Some("upper") => below == TALL_SEAGRASS,
            half => {
                below.block() != MAGMA_BLOCK.block()
                    && (half.is_none() || level.block(x, y, z).data().fluid == WATER.data().fluid)
            }
        },
        Some(Support::SporeBlossom) => {
                && !block::is_water(level.block(x, y, z))
        }
        Some(Support::UpperHalf) => {
            if state.get_str("half") == Some("upper") {
                below.block() == state.block() && below.get_str("half") == Some("lower")
            } else {
                static VEGETATION: OnceLock<Blocks> = OnceLock::new();
                VEGETATION
                    .get_or_init(|| Blocks::tag("minecraft:supports_vegetation"))
                    .contains(below)
            }
        }
    }
}
