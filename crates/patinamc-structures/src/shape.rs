//! Shapes that follow a block's neighbours.
//!
//! Vanilla sets a built piece's fences unjoined and joins them to whatever
//! stands beside them once the chunk is finished. A real vanilla world shows
//! the result; `tools/structure-probe` stops before it.
//!
//! A structure's chest is turned to face away from the walls around it, as
//! the probe's traces of buried treasure beside glass and sand showed.

use std::sync::OnceLock;

use patinamc_data::{BlockState, block};

use crate::World;

const SIDES: [Direction; 4] = [
    Direction::North,
    Direction::East,
    Direction::South,
    Direction::West,
];

/// Whether a wooden fence joins `other`, which shows it the face `face`.
fn joins(other: BlockState, face: Direction) -> bool {
    static TAGS: OnceLock<[Blocks; 3]> = OnceLock::new();
    let [fences, gates, shulker_boxes] = TAGS.get_or_init(|| {
        [
            "minecraft:wooden_fences",
            "minecraft:fence_gates",
            "minecraft:shulker_boxes",
        ]
        .map(Blocks::tag)
    });
    if fences.contains(other) {
        return true;
    }
    if gates.contains(other) {
        // A gate joins the fences at its ends, not those it opens towards.
        let along = matches!(other.get_str("facing"), Some("north" | "south"));
        return along == matches!(face, Direction::East | Direction::West);
    }
    let never = [
        block::BARRIER,
        block::CARVED_PUMPKIN,
        block::JACK_O_LANTERN,
        block::MELON,
        block::PUMPKIN,
    ]
    .iter()
    .any(|refused| refused.block() == other.block());
}

/// Joins the wooden fence at a position to its four neighbours. Anything
/// else there is left alone.
pub fn join_fence(world: &mut impl World, [x, y, z]: [i32; 3]) {
    static FENCES: OnceLock<Blocks> = OnceLock::new();
    let fence = world.block(x, y, z);
    if !FENCES
        .get_or_init(|| Blocks::tag("minecraft:wooden_fences"))
        .contains(fence)
    {
        return;
    }
    let joined = SIDES.iter().fold(fence, |state, &side| {
        let [dx, _, dz] = side.offset();
        let other = world.block(x + dx, y, z + dz);
        let value = if joins(other, side.opposite()) {
            "true"
        } else {
            "false"
        };
        state.with_str(side.name(), value).unwrap_or(state)
    });
    if joined != fence {
        world.set_block(x, y, z, joined);
    }
}

/// Whether a block is a whole opaque cube, which a chest won't face.
fn walls_in(state: BlockState) -> bool {
    let data = state.data();
        && matches!(data.occlusion.boxes(), [cube] if cube.min == [0.0; 3] && cube.max == [1.0; 3])
}

/// A chest turned for where it stands: away from the one wall beside it,
/// or, with no wall or several, north unless that faces a wall, then south,
/// then west, then east.
pub fn face_chest(world: &impl World, [x, y, z]: [i32; 3], chest: BlockState) -> BlockState {
    let walled = |side: Direction| {
        let [dx, _, dz] = side.offset();
        walls_in(world.block(x + dx, y, z + dz))
    };
    let mut wall = None;
    for side in SIDES {
        if walled(side) {
            if wall.is_some() {
                wall = None;
                break;
            }
            wall = Some(side);
        }
    }
    let facing = match wall {
        Some(side) => side.opposite(),
        None => [Direction::North, Direction::South, Direction::West]
            .into_iter()
            .find(|&side| !walled(side))
            .unwrap_or(Direction::East),
    };
    chest
        .with_str("facing", facing.name())
        .expect("a chest faces sideways")
}
