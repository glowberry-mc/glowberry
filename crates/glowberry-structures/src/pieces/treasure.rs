//! Buried treasure: one chest under a beach.
//!
//! From `tools/structure-probe place` traces over sand, gravel, dirt, bare
//! stone, holes, water, lava and sea plants: the chest goes down its column
//! from the ocean floor to the first block resting on stone or sandstone,
//! and whatever is open around it is packed so it stays buried.

use glowberry_data::{BlockState, block};
use glowberry_features::{decoration::Heightmap, random::FeatureRandom};
use glowberry_nbt::Compound;

use crate::{World, shape, start::Bounds};

/// The blocks treasure rests on. Deepslate isn't one: over it the search
/// runs out at bedrock and nothing is placed.
fn bears(state: BlockState) -> bool {
    [
        block::SANDSTONE,
        block::STONE,
        block::ANDESITE,
        block::GRANITE,
        block::DIORITE,
    ]
    .iter()
    .any(|rock| rock.block() == state.block())
}

/// Air, water or lava: what the chest must not be left beside. A plant in
/// water is neither, and stays.
fn open(state: BlockState) -> bool {
    state.data().is_air()
        || [block::WATER, block::LAVA, block::BUBBLE_COLUMN]
            .iter()
            .any(|liquid| liquid.block() == state.block())
}

/// Buries the chest if its column is in `clip`, and moves the piece's box
/// to it.
pub fn place(
    world: &mut impl World,
    random: &mut FeatureRandom,
    bounds: &mut Bounds,
    clip: &Bounds,
) {
    let [x, _, z] = bounds.min;
    if !clip.contains([x, clip.min[1], z]) {
        return;
    }
    let mut y = world.height(Heightmap::OceanFloorWg, x, z);
    while y > world.bounds().min_y {
        let (here, below) = (world.block(x, y, z), world.block(x, y - 1, z));
        if bears(below) {
            // What the chest takes the place of also fills in around it.
            let packing = if open(here) { block::SAND } else { here };
            let sides = [
                [0, -1, 0],
                [0, 1, 0],
                [0, 0, -1],
                [0, 0, 1],
                [-1, 0, 0],
                [1, 0, 0],
            ];
            for [dx, dy, dz] in sides {
                let [sx, sy, sz] = [x + dx, y + dy, z + dz];
                if !open(world.block(sx, sy, sz)) {
                    continue;
                }
                // Over a gap the packing would fall, so the rock under the
                // chest goes there. The block on top rests on the chest.
                let unsupported = dy != 1 && open(world.block(sx, sy - 1, sz));
                world.set_block(sx, sy, sz, if unsupported { below } else { packing });
            }
            let chest = shape::face_chest(world, [x, y, z], block::CHEST);
            world.set_block(x, y, z, chest);
            let loot = Compound::new()
                .with("LootTable", "minecraft:chests/buried_treasure")
                .with("LootTableSeed", random.next_i64());
            world.set_block_entity([x, y, z], "minecraft:chest", loot);
            *bounds = Bounds::spanning([x, y, z], [x, y, z]);
            return;
        }
        y -= 1;
    }
}
