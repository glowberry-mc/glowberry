//! Block facts features ask about: states from JSON, tags, and what a
//! state's shape supports.

use std::sync::OnceLock;

use patinamc_data::{Aabb, BlockId, BlockState, FluidId, TAGS};
use serde_json::Value;

/// A block state as the data writes one: a bare id, or an object with
/// `id` (or `Name`) and `properties`.
pub fn state(json: &Value) -> BlockState {
    let (name, properties) = match json {
        Value::String(name) => (name.as_str(), None),
        _ => (
            json.get("id")
                .or_else(|| json.get("Name"))
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("a block state without an id: {json}")),
            json.get("properties").or_else(|| json.get("Properties")),
        ),
    };
    let block = block(name);
    let mut state = block.default_state();
    if let Some(Value::Object(properties)) = properties {
        for (key, value) in properties {
            let value = value.as_str().expect("property values are strings");
            state = state
                .with_str(key, value)
                .unwrap_or_else(|| panic!("{name} has no {key}={value}"));
        }
    }
    state
}

pub fn block(name: &str) -> BlockId {
    BlockId::from_name(name).unwrap_or_else(|| panic!("unknown block {name}"))
}

pub(crate) fn is_water(state: BlockState) -> bool {
    static WATER: OnceLock<[FluidId; 2]> = OnceLock::new();
    let water = WATER.get_or_init(|| {
        ["minecraft:water", "minecraft:flowing_water"].map(|name| FluidId::from_name(name).unwrap())
    });
    water.contains(&state.data().fluid.kind())
}

pub fn supports_seagrass(state: BlockState) -> bool {
    state.block() != patinamc_data::block::MAGMA_BLOCK.block()
}

/// A set of blocks: a tag, or a list in the data.
#[derive(Clone, Debug)]
pub struct Blocks(Box<[u16]>);

impl Blocks {
    pub fn tag(name: &str) -> Self {
        let name = name.trim_start_matches('#');
        let ids = TAGS
            .iter()
            .find(|tags| tags.registry == "minecraft:block")
            .and_then(|tags| tags.tags.iter().find(|tag| tag.name == name))
            .unwrap_or_else(|| panic!("no block tag {name}"))
            .ids;
        Self(ids.iter().map(|&id| id as u16).collect())
    }

    /// A tag (`#name`), one block or a list of blocks.
    pub fn parse(json: &Value) -> Self {
        match json {
            Value::String(name) if name.starts_with('#') => Self::tag(name),
            Value::String(name) => Self(Box::new([block(name).0])),
            Value::Array(names) => Self(
                names
                    .iter()
                    .map(|name| block(name.as_str().expect("a block id")).0)
                    .collect(),
            ),
            _ => panic!("not a block list: {json}"),
        }
    }

    /// A tag (`#name`), one block or a list of blocks, preserving vanilla's
    /// JSON tag declaration order for indexed picks such as `random_block`.
    pub fn parse_ordered(json: &Value) -> Self {
        match json {
            Value::String(name) if name.starts_with('#') => {
                let name = name.trim_start_matches('#');
                let ids = crate::data::BLOCK_TAG_ORDER
                    .binary_search_by_key(&name, |&(k, _)| k)
                    .map(|idx| crate::data::BLOCK_TAG_ORDER[idx].1)
                    .unwrap_or_else(|_| panic!("no block tag {name}"));
                Self(ids.into())
            }
            _ => Self::parse(json),
        }
    }

    pub fn contains(&self, state: BlockState) -> bool {
        self.0.contains(&state.block().0)
    }

    pub fn ids(&self) -> &[u16] {
        &self.0
    }
}

/// The six faces, in vanilla's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Down,
    Up,
    North,
    South,
    West,
    East,
}

impl Direction {
    pub const ALL: [Self; 6] = [
        Self::Down,
        Self::Up,
        Self::North,
        Self::South,
        Self::West,
        Self::East,
    ];
    pub const HORIZONTAL: [Self; 4] = [Self::North, Self::East, Self::South, Self::West];

    pub fn parse(name: &str) -> Self {
        match name {
            "down" => Self::Down,
            "up" => Self::Up,
            "north" => Self::North,
            "south" => Self::South,
            "west" => Self::West,
            "east" => Self::East,
            _ => panic!("unknown direction {name}"),
        }
    }

    pub fn offset(self) -> [i32; 3] {
        match self {
            Self::Down => [0, -1, 0],
            Self::Up => [0, 1, 0],
            Self::North => [0, 0, -1],
            Self::South => [0, 0, 1],
            Self::West => [-1, 0, 0],
            Self::East => [1, 0, 0],
        }
    }

    pub fn opposite(self) -> Self {
        match self {
            Self::Down => Self::Up,
            Self::Up => Self::Down,
            Self::North => Self::South,
            Self::South => Self::North,
            Self::West => Self::East,
            Self::East => Self::West,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Down => "down",
            Self::Up => "up",
            Self::North => "north",
            Self::South => "south",
            Self::West => "west",
            Self::East => "east",
        }
    }
}

/// Whether a state counts as solid for placement: it blocks motion, or is
/// one of the blocks vanilla treats as solid without a full shape (signs,
/// cobwebs and bamboo shoots).
pub fn is_solid(state: BlockState) -> bool {
    use patinamc_data::block::{BAMBOO_SAPLING, COBWEB};
    static SIGNS: OnceLock<[Blocks; 2]> = OnceLock::new();
    let block = state.block();
        || block == COBWEB.block()
        || block == BAMBOO_SAPLING.block()
        || SIGNS
            .get_or_init(|| {
                [
                    Blocks::tag("minecraft:standing_signs"),
                    Blocks::tag("minecraft:wall_signs"),
                ]
            })
            .iter()
            .any(|signs| signs.contains(state))
}

pub(crate) fn is_full_occluder(state: BlockState) -> bool {
    let data = state.data();
        && matches!(data.occlusion.boxes(), [bounds] if bounds.min == [0.0; 3] && bounds.max == [1.0; 3])
}

/// Whether `state` fully supports face `direction`, so something can hang
/// from or stand on it. That is its collision shape covering the face,
/// apart from the few blocks whose support shape differs.
    use patinamc_data::block::{CHORUS_FLOWER, MUD, SNOW, SOUL_SAND};
    static LEAVES: OnceLock<Blocks> = OnceLock::new();
    let block = state.block();
    if block == SOUL_SAND.block() || block == MUD.block() {
        return true;
    }
    if block == SNOW.block() {
        return direction == Direction::Down || state.get_str("layers") == Some("8");
    }
    if block == CHORUS_FLOWER.block()
        || LEAVES
            .get_or_init(|| Blocks::tag("minecraft:leaves"))
            .contains(state)
    {
        return false;
    }
    covers_face(state.data().collision.boxes(), direction)
}

/// Refreshes one side of a fence after a neighbouring block changes.
pub fn fence_side(
    state: BlockState,
    side: Direction,
    neighbour: impl FnOnce() -> BlockState,
) -> Option<BlockState> {
    if matches!(side, Direction::Up | Direction::Down) {
        return None;
    }
    static TAGS: OnceLock<[Blocks; 4]> = OnceLock::new();
    let [fences, wooden, gates, shulkers] = TAGS.get_or_init(|| {
        [
            "minecraft:fences",
            "minecraft:wooden_fences",
            "minecraft:fence_gates",
            "minecraft:shulker_boxes",
        ]
        .map(Blocks::tag)
    });
    if !fences.contains(state) {
        return None;
    }
    let neighbour = neighbour();
    let joined = if fences.contains(neighbour) {
        wooden.contains(state) == wooden.contains(neighbour)
    } else if gates.contains(neighbour) {
        let along_z = matches!(neighbour.get_str("facing"), Some("north" | "south"));
        along_z == matches!(side, Direction::East | Direction::West)
    } else {
        use patinamc_data::block::{BARRIER, CARVED_PUMPKIN, JACK_O_LANTERN, MELON, PUMPKIN};
        let refused = [BARRIER, CARVED_PUMPKIN, JACK_O_LANTERN, MELON, PUMPKIN];
        !refused
            .iter()
            .any(|state| state.block() == neighbour.block())
            && !shulkers.contains(neighbour)
    };
    state.with_str(side.name(), if joined { "true" } else { "false" })
}

/// Whether `boxes` cover the whole of one face of the block.
pub fn covers_face(boxes: &[Aabb], direction: Direction) -> bool {
    let (axis, at_max) = match direction {
        Direction::Down => (1, false),
        Direction::Up => (1, true),
        Direction::North => (2, false),
        Direction::South => (2, true),
        Direction::West => (0, false),
        Direction::East => (0, true),
    };
    let (u, v) = match axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    };
    // Shapes are on a sixteenth grid: mark the face's cells each box covers.
    let mut covered = [0_u16; 16];
    for b in boxes {
        let touches = if at_max {
            b.max[axis] >= 1.0
        } else {
            b.min[axis] <= 0.0
        };
        if !touches {
            continue;
        }
        let cells = |lo: f64, hi: f64| {
            (
                (lo * 16.0).round().max(0.0) as usize,
                (hi * 16.0).round().min(16.0) as usize,
            )
        };
        let (u0, u1) = cells(b.min[u], b.max[u]);
        let (v0, v1) = cells(b.min[v], b.max[v]);
        for row in &mut covered[u0..u1] {
            for cell in v0..v1 {
                *row |= 1 << cell;
            }
        }
    }
    covered.iter().all(|&row| row == u16::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Solidity and sturdy faces for every state, against a `states` dump.
    #[test]
    fn shapes_match_vanilla() {
        let Ok(dir) = std::env::var("PATINAMC_FEATURE_PROBE") else {
            return;
        };
        let text = std::fs::read_to_string(format!("{dir}/states.txt")).unwrap();
        let mut wrong = Vec::new();
        for line in text.lines().filter(|l| l.starts_with("state ")) {
            let fields: Vec<&str> = line.split(' ').collect();
            let state = BlockState(fields[1].parse().unwrap());
            let solid: bool = fields[2].parse().unwrap();
            let faces: u32 = fields[3].parse().unwrap();
            let ours = Direction::ALL
                .iter()
                .enumerate()
                .fold(0, |bits, (i, _)| bits | 1 << i);
            if is_solid(state) != solid || ours != faces {
                wrong.push(format!(
                    "{} solid {solid} faces {faces:06b} ours {} {ours:06b}",
                    fields[4],
                    is_solid(state)
                ));
            }
        }
        for line in wrong.iter().take(40) {
            eprintln!("{line}");
        }
        assert!(wrong.is_empty(), "{} states differ", wrong.len());
    }
}
