//! Block predicates: the tests placements and features make of the blocks
//! around a position, and whether a block would survive somewhere.

use std::sync::OnceLock;

use glowberry_data::{
    BlockState, FluidId,
    block::{CACTUS, SUGAR_CANE, TALL_SEAGRASS, WATER},
};
use serde_json::Value;

use crate::{
    block::{self, Blocks, Direction},
    decoration::{FeatureWorld, Heightmap},
    value::Anchor,
};

#[derive(Clone, Debug)]
pub enum BlockPredicate {
    True,
    Blocks([i32; 3], Blocks),
    Fluids([i32; 3], Box<[FluidId]>, Option<bool>),
    Solid([i32; 3]),
    Replaceable([i32; 3]),
    WouldSurvive([i32; 3], BlockState),
    Sturdy([i32; 3], Direction),
    InsideWorld([i32; 3]),
    BelowHeightmap([i32; 3], Heightmap),
    /// Between two heights, either of which may be left open.
    Height([i32; 3], Option<Edge>, Option<Edge>),
    All(Box<[BlockPredicate]>),
    Any(Box<[BlockPredicate]>),
    Not(Box<BlockPredicate>),
    /// Kinds the overworld's features don't use. Never true.
    Unsupported(Box<str>),
}

/// One end of a height range: an anchor, or so far above sea level.
#[derive(Clone, Copy, Debug)]
pub enum Edge {
    Anchor(Anchor),
    SeaLevel(i32),
}

impl Edge {
    fn parse(json: &Value) -> Self {
        match json.get("relative_to_sea_level").and_then(Value::as_i64) {
            Some(dy) => Self::SeaLevel(dy as i32),
            None => Self::Anchor(Anchor::parse(json)),
        }
    }

    fn resolve(self, level: &impl FeatureWorld) -> i32 {
        match self {
            Self::Anchor(anchor) => anchor.resolve(level.generation()),
            Self::SeaLevel(dy) => level.sea_level() + dy,
        }
    }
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
            "minecraft:below_heightmap" => {
                Self::BelowHeightmap(at, Heightmap::parse(&json["heightmap"]))
            }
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
                let source = json["state"].get("source").map(|s| {
                    s.as_str()
                        .expect("source property")
                        .parse()
                        .expect("boolean source property")
                });
                Self::Fluids(at, names.iter().map(|name| fluid(name)).collect(), source)
            }
            "minecraft:solid" => Self::Solid(at),
            "minecraft:replaceable" => Self::Replaceable(at),
            "minecraft:would_survive" => Self::WouldSurvive(at, block::state(&json["state"])),
            "minecraft:has_sturdy_face" => {
                Self::Sturdy(at, Direction::parse(json["direction"].as_str().unwrap()))
            }
            "minecraft:inside_world_bounds" => Self::InsideWorld(at),
            "minecraft:height_range" => {
                let edge = |key: &str| json.get(key).map(Edge::parse);
                Self::Height(at, edge("min_inclusive"), edge("max_inclusive"))
            }
            "minecraft:all_of" => Self::All(list("predicates")),
            "minecraft:any_of" => Self::Any(list("predicates")),
            "minecraft:not" => Self::Not(Box::new(Self::parse(&json["predicate"]))),
            other => Self::Unsupported(other.into()),
        }
    }

    pub fn test(&self, level: &impl FeatureWorld, [x, y, z]: [i32; 3]) -> bool {
        let at = |[dx, dy, dz]: [i32; 3]| [x + dx, y + dy, z + dz];
        let block = |d: [i32; 3]| {
            let [x, y, z] = at(d);
            level.block(x, y, z)
        };
        match self {
            Self::True => true,
            Self::Blocks(d, blocks) => blocks.contains(block(*d)),
            Self::Fluids(d, fluids, source) => {
                let fluid = block(*d).data().fluid;
                fluids.contains(&fluid.kind())
                    && source.is_none_or(|wanted| fluid.is_source() == wanted)
            }
            Self::Solid(d) => block::is_solid(block(*d)),
            Self::Replaceable(d) => block(*d).data().is_replaceable(),
            Self::WouldSurvive(d, state) => survives(*state, level, at(*d)),
            Self::Sturdy(d, direction) => block::supports_on(block(*d), *direction),
            Self::BelowHeightmap(d, heightmap) => {
                let [x, y, z] = at(*d);
                y < level.height(*heightmap, x, z)
            }
            Self::InsideWorld(d) => level.bounds().contains(at(*d)[1]),
            Self::Height(d, min, max) => {
                let y = at(*d)[1];
                min.is_none_or(|min| y >= min.resolve(level))
                    && max.is_none_or(|max| y <= max.resolve(level))
            }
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
    SturdyTop,
    WallCoral,
    SeaPickle,
    Seagrass,
    SporeBlossom,
    /// The top half of a two-block plant, over its own bottom half.
    UpperHalf,
}

struct SupportTable {
    saplings: Blocks,
    small_flowers: Blocks,
    vegetation: Support,
    corals: Blocks,
    wall_corals: Blocks,
    corals_support: Support,
    wall_corals_support: Support,
    /// Literal rules split at `mid_count`: indices `< mid_count` sit before
    /// `corals`/`wall_corals`, indices `>= mid_count` sit after.
    literal_rules: Vec<Support>,
    mid_count: u8,
    /// Direct lookup by `BlockId` for literal rules (`u8::MAX` if absent).
    by_block: Box<[u8]>,
}

/// The survival rules features rely on, by block. Blocks not listed
/// survive anywhere. Matched against the probe's `survival` dump.
fn support(state: BlockState) -> Option<&'static Support> {
    static TABLE: OnceLock<SupportTable> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let tag = Blocks::tag;
        let vegetation = || Support::On(tag("minecraft:supports_vegetation"));
        let mid: Vec<(Blocks, Support)> = vec![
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
                Support::SturdyTop,
            ),
            (
                Blocks::parse(&serde_json::json!("minecraft:leaf_litter")),
                Support::SturdyTop,
            ),
            (
                Blocks::parse(&serde_json::json!("minecraft:crimson_fungus")),
                Support::On(tag("minecraft:supports_crimson_fungus")),
            ),
            (
                Blocks::parse(&serde_json::json!("minecraft:warped_fungus")),
                Support::On(tag("minecraft:supports_warped_fungus")),
            ),
            (
                Blocks::parse(&serde_json::json!("minecraft:crimson_roots")),
                Support::On(tag("minecraft:supports_crimson_roots")),
            ),
            (
                Blocks::parse(&serde_json::json!("minecraft:warped_roots")),
                Support::On(tag("minecraft:supports_warped_roots")),
            ),
            (
                Blocks::parse(&serde_json::json!("minecraft:nether_sprouts")),
                Support::On(tag("minecraft:supports_nether_sprouts")),
            ),
            (
                Blocks::parse(&serde_json::json!("minecraft:soul_fire")),
                Support::On(tag("minecraft:soul_fire_base_blocks")),
            ),
        ];
        let late: Vec<(Blocks, Support)> = vec![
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
        ];
        let mid_count = u8::try_from(mid.len()).expect("rule count fits u8");
        let all: Vec<(Blocks, Support)> = mid.into_iter().chain(late).collect();
        let max_id = all
            .iter()
            .flat_map(|(blocks, _)| blocks.ids().iter().copied())
            .max()
            .map_or(0, |id| usize::from(id) + 1);
        let mut by_block = vec![u8::MAX; max_id];
        let mut literal_rules = Vec::with_capacity(all.len());
        for (rule_idx, (blocks, support)) in all.into_iter().enumerate() {
            let slot = u8::try_from(rule_idx).expect("rule index fits u8");
            for &id in blocks.ids() {
                if by_block[usize::from(id)] == u8::MAX {
                    by_block[usize::from(id)] = slot;
                }
            }
            literal_rules.push(support);
        }
        SupportTable {
            saplings: tag("minecraft:saplings"),
            small_flowers: tag("minecraft:small_flowers"),
            vegetation: vegetation(),
            corals: tag("minecraft:corals"),
            wall_corals: tag("minecraft:wall_corals"),
            corals_support: Support::SturdyTop,
            wall_corals_support: Support::WallCoral,
            literal_rules,
            mid_count,
            by_block: by_block.into_boxed_slice(),
        }
    });
    if table.saplings.contains(state) || table.small_flowers.contains(state) {
        return Some(&table.vegetation);
    }
    let slot = table
        .by_block
        .get(usize::from(state.block().0))
        .copied()
        .unwrap_or(u8::MAX);
    if slot < table.mid_count {
        return Some(&table.literal_rules[usize::from(slot)]);
    }
    if table.corals.contains(state) {
        return Some(&table.corals_support);
    }
    if table.wall_corals.contains(state) {
        return Some(&table.wall_corals_support);
    }
    (slot != u8::MAX).then(|| &table.literal_rules[usize::from(slot)])
}

/// Whether `state` would stay put at `pos`.
pub fn survives(state: BlockState, level: &impl FeatureWorld, [x, y, z]: [i32; 3]) -> bool {
    if state.block() == glowberry_data::block::SMALL_DRIPLEAF.block() {
        return crate::cave::small_dripleaf_survives(state, level, [x, y, z]);
    }
    if state.block() == glowberry_data::block::SNOW.block() {
        return crate::surface::supports_snow(level.block(x, y - 1, z));
    }
    let Some(rule) = support(state) else {
        return true;
    };
    let below = level.block(x, y - 1, z);
    match rule {
        Support::On(ground) => ground.contains(below),
        Support::LilyPad(ground) => {
            let fluid = below.data().fluid;
            ((fluid.is_source() && block::is_water(below)) || ground.contains(below))
                && level.block(x, y, z).data().fluid.is_empty()
        }
        Support::SugarCane { ground, neighbours } => {
            below.block() == SUGAR_CANE.block()
                || ground.contains(below)
                    && [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().any(|&(dx, dz)| {
                        let side = level.block(x + dx, y - 1, z + dz);
                        block::is_water(side) || neighbours.contains(side)
                    })
        }
        Support::Cactus(ground) => {
            (below.block() == CACTUS.block() || ground.contains(below))
                && level.block(x, y + 1, z).data().fluid.is_empty()
                && Direction::HORIZONTAL.into_iter().all(|side| {
                    let [dx, dy, dz] = side.offset();
                    let neighbour = level.block(x + dx, y + dy, z + dz);
                    !block::is_solid(neighbour) && !neighbour.data().fluid.is_lava()
                })
        }
        Support::SturdyTop => block::supports_on(below, Direction::Up),
        Support::WallCoral => {
            let facing = Direction::parse(state.get_str("facing").unwrap_or("north"));
            let [dx, dy, dz] = facing.opposite().offset();
            block::supports_on(level.block(x + dx, y + dy, z + dz), facing)
        }
        Support::SeaPickle => {
            block::supports_on(below, Direction::Up)
                || below
                    .data()
                    .collision
                    .boxes()
                    .iter()
                    .any(|shape| shape.min[1] <= 1.0 && shape.max[1] >= 1.0)
        }
        Support::Seagrass => match state.get(glowberry_data::property::DOUBLE_BLOCK_HALF) {
            Some(glowberry_data::property::TallHalf::Upper) => below == TALL_SEAGRASS,
            half => {
                block::supports_seagrass(below)
                    && (half.is_none() || level.block(x, y, z).data().fluid == WATER.data().fluid)
            }
        },
        Support::SporeBlossom => {
            block::supports_on(level.block(x, y + 1, z), Direction::Down)
                && !block::is_water(level.block(x, y, z))
        }
        Support::UpperHalf => {
            if state.get(glowberry_data::property::DOUBLE_BLOCK_HALF)
                == Some(glowberry_data::property::TallHalf::Upper)
            {
                below.block() == state.block()
                    && below.get(glowberry_data::property::DOUBLE_BLOCK_HALF)
                        == Some(glowberry_data::property::TallHalf::Lower)
            } else {
                static VEGETATION: OnceLock<Blocks> = OnceLock::new();
                VEGETATION
                    .get_or_init(|| Blocks::tag("minecraft:supports_vegetation"))
                    .contains(below)
            }
        }
    }
}
