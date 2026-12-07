//! Shapes that follow a block's neighbours.
//!
//! Vanilla sets a built piece's fences unjoined and joins them to whatever
//! stands beside them once the chunk is finished. A real vanilla world shows
//! the result; `tools/structure-probe` stops before it.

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
