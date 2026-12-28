//! Block facts features ask about: states from JSON, tags, and what a
//! state's shape supports.

use glowberry_data::{Aabb, BlockId, BlockState, TagKey, property, tags::block as tags};
use serde_json::Value;

/// Generated blocks that request a gravity check on a shape update.
pub fn falling(id: BlockId) -> bool {
    use glowberry_data::block;
    [
        block::SAND,
        block::RED_SAND,
        block::GRAVEL,
        block::SUSPICIOUS_SAND,
        block::SUSPICIOUS_GRAVEL,
        block::ANVIL,
        block::CHIPPED_ANVIL,
        block::DAMAGED_ANVIL,
    ]
    .iter()
    .any(|state| state.block() == id)
}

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
    state.data().fluid.is_water()
}

/// A leaf already the right distance from a log via this neighbour
/// needs no scheduled check when a feature or template touches it.
pub fn supports_leaf_distance(neighbour: BlockState, distance: u8) -> bool {
    if distance == 1 {
        tags::LOGS.contains(neighbour.block().0)
    } else {
        neighbour.data().is_leaves()
            && neighbour
                .get(property::DISTANCE)
                .is_some_and(|d| d + 1 == distance)
    }
}

pub fn supports_seagrass(state: BlockState) -> bool {
    state.block() != glowberry_data::block::MAGMA_BLOCK.block() && supports_on(state, Direction::Up)
}

/// Compact membership table for a literal list of blocks.
#[derive(Clone, Debug)]
enum FastSet {
    Empty,
    /// Up to four block ids, unused lanes padded with `ids[0]` for branchless checks.
    Small([u16; 4]),
    /// Compact bitset covering `min..=max`.
    Bits {
        min: u16,
        max: u16,
        words: Box<[u64]>,
    },
}

impl FastSet {
    fn from_ids(ids: &[u16]) -> Self {
        match ids.len() {
            0 => Self::Empty,
            1..=4 => {
                let first = ids[0];
                let mut small = [first; 4];
                small[..ids.len()].copy_from_slice(ids);
                Self::Small(small)
            }
            _ => {
                let mut min = u16::MAX;
                let mut max = 0u16;
                for &id in ids {
                    min = min.min(id);
                    max = max.max(id);
                }
                let span = usize::from(max - min) + 1;
                let mut words = vec![0u64; span.div_ceil(64)].into_boxed_slice();
                for &id in ids {
                    let off = usize::from(id - min);
                    words[off >> 6] |= 1u64 << (off & 63);
                }
                Self::Bits { min, max, words }
            }
        }
    }

    #[inline]
    fn contains(&self, id: u16) -> bool {
        match self {
            Self::Empty => false,
            Self::Small(s) => id == s[0] || id == s[1] || id == s[2] || id == s[3],
            Self::Bits { min, max, words } => {
                if id < *min || id > *max {
                    return false;
                }
                let off = usize::from(id - *min);
                (words[off >> 6] >> (off & 63)) & 1 != 0
            }
        }
    }
}

/// Literal lists are immutable. Both operations on tags must resolve the
/// key at the time of use, including after a data pack changes membership.
#[derive(Clone, Debug)]
pub struct Blocks(BlocksSource);

#[derive(Clone, Debug)]
enum BlocksSource {
    Tag(TagKey),
    List(Box<[u16]>, FastSet),
}

impl Blocks {
    pub fn tag(name: &str) -> Self {
        let name = name.trim_start_matches('#');
        let key = TagKey::lookup("minecraft:block", name)
            .unwrap_or_else(|| panic!("no block tag {name}"));
        Self(BlocksSource::Tag(key))
    }

    /// A tag (`#name`), one block or a list of blocks.
    pub fn parse(json: &Value) -> Self {
        match json {
            Value::String(name) if name.starts_with('#') => Self::tag(name),
            Value::String(name) => {
                let id = block(name).0;
                Self(BlocksSource::List(Box::new([id]), FastSet::Small([id; 4])))
            }
            Value::Array(names) => {
                let ids: Box<[u16]> = names
                    .iter()
                    .map(|name| block(name.as_str().expect("a block id")).0)
                    .collect();
                let fast = FastSet::from_ids(&ids);
                Self(BlocksSource::List(ids, fast))
            }
            _ => panic!("not a block list: {json}"),
        }
    }

    #[inline]
    pub fn contains(&self, state: BlockState) -> bool {
        let id = state.block().0;
        match &self.0 {
            BlocksSource::Tag(key) => key.contains(id),
            BlocksSource::List(_, fast) => fast.contains(id),
        }
    }

    /// The blocks in the data's order, a tag's as vanilla lists them:
    /// `random_block` picks one by its place.
    pub fn ids(&self) -> &[u16] {
        match &self.0 {
            BlocksSource::Tag(key) => key.ids(),
            BlocksSource::List(ids, _) => ids,
        }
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
    use glowberry_data::block::{BAMBOO_SAPLING, COBWEB};
    let block = state.block();
    state.data().stops_movement()
        || block == COBWEB.block()
        || block == BAMBOO_SAPLING.block()
        || tags::STANDING_SIGNS.contains(block.0)
        || tags::WALL_SIGNS.contains(block.0)
}

pub(crate) fn is_full_occluder(state: BlockState) -> bool {
    let data = state.data();
    data.has_occlusion()
        && matches!(data.occlusion.boxes(), [bounds] if bounds.min == [0.0; 3] && bounds.max == [1.0; 3])
}

/// Whether `state` fully supports face `direction`, so something can hang
/// from or stand on it. That is its collision shape covering the face,
/// apart from the few blocks whose support shape differs.
pub fn supports_on(state: BlockState, direction: Direction) -> bool {
    support(state, direction, false)
}

/// A torch needs only the two central pixels in each direction.
pub(crate) fn supports_torch(state: BlockState) -> bool {
    support(state, Direction::Up, true)
}

fn support(state: BlockState, direction: Direction, centre: bool) -> bool {
    use glowberry_data::block::{CHORUS_FLOWER, HONEY_BLOCK, MUD, SNOW, SOUL_SAND};
    let block = state.block();
    if [SOUL_SAND.block(), MUD.block(), HONEY_BLOCK.block()].contains(&block) {
        return true;
    }
    if block == SNOW.block() {
        return direction == Direction::Down || state.get(property::LAYERS) == Some(8);
    }
    if block == CHORUS_FLOWER.block() || tags::LEAVES.contains(block.0) {
        return false;
    }
    covers(state.data().collision.boxes(), direction, centre)
}

/// Vines and pale moss can also cling to leaves by their collision face.
pub(crate) fn supports_climber(state: BlockState, face: Direction) -> bool {
    supports_on(state, face) || covers_face(state.data().collision.boxes(), face)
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
    let id = state.block().0;
    if !tags::FENCES.contains(id) {
        return None;
    }
    let neighbour = neighbour();
    let other = neighbour.block().0;
    let joined = if tags::FENCES.contains(other) {
        tags::WOODEN_FENCES.contains(id) == tags::WOODEN_FENCES.contains(other)
    } else if tags::FENCE_GATES.contains(other) {
        let along_z = matches!(
            neighbour.get(property::FACING),
            Some(property::Direction::North | property::Direction::South)
        );
        along_z == matches!(side, Direction::East | Direction::West)
    } else {
        use glowberry_data::block::{BARRIER, CARVED_PUMPKIN, JACK_O_LANTERN, MELON, PUMPKIN};
        let refused = [BARRIER, CARVED_PUMPKIN, JACK_O_LANTERN, MELON, PUMPKIN];
        !refused
            .iter()
            .any(|state| state.block() == neighbour.block())
            && !tags::SHULKER_BOXES.contains(other)
            && supports_on(neighbour, side.opposite())
    };
    let prop = match side {
        Direction::North => property::FENCE_NORTH,
        Direction::South => property::FENCE_SOUTH,
        Direction::East => property::FENCE_EAST,
        Direction::West => property::FENCE_WEST,
        Direction::Up | Direction::Down => unreachable!(),
    };
    state.with(prop, joined)
}

/// Whether `boxes` cover the whole of one face of the block.
pub fn covers_face(boxes: &[Aabb], direction: Direction) -> bool {
    covers(boxes, direction, false)
}

fn covers(boxes: &[Aabb], direction: Direction, centre: bool) -> bool {
    if boxes.is_empty() {
        return false;
    }
    if let [b] = boxes
        && b.min == [0.0; 3]
        && b.max == [1.0; 3]
    {
        return true;
    }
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
    if centre {
        const CENTRE: u16 = 3 << 7;
        covered[7..9].iter().all(|row| row & CENTRE == CENTRE)
    } else {
        covered.iter().all(|&row| row == u16::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Solidity and sturdy faces for every state, against a `states` dump.
    #[test]
    fn shapes_match_vanilla() {
        let Ok(dir) = std::env::var("GLOWBERRY_FEATURE_PROBE") else {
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
                .filter(|(_, d)| supports_on(state, **d))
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
