//! Igloos: a snow dome, and under half of them a ladder shaft down to a
//! basement laboratory.

//!
//! Placement, from `tools/structure-probe place` traces: every piece reads
//! the terrain's surface at one point under the dome's doorway and moves
//! down by as much as the dome must to sit with its floor in the ground.
//! The basement's data marker fills the chest under it. A dome with no
//! ladder under its trapdoor loses the trapdoor to a snow block, unless
//! there is only air below: a real vanilla world showed the first, a probe
//! over a hole the second.

use glowberry_data::block;
use glowberry_features::{
    decoration::Heightmap,
    random::{CarverRandom, FeatureRandom},
};
use glowberry_nbt::Compound;

use super::{LAYOUT_Y, placed};
use crate::{
    World,
    start::{Bounds, Piece, PieceKind, Placed},
    template::Laying,
    transform::{Mirror, Rotation},
};

/// The point each template turns about.
const TOP_PIVOT: [i32; 2] = [3, 5];
const MIDDLE_PIVOT: [i32; 2] = [1, 1];
const BOTTOM_PIVOT: [i32; 2] = [3, 7];
/// The trapdoor in the dome's floor.
const TRAPDOOR: [i32; 3] = [3, 0, 5];

/// How far each template's first block is from the dome's, across the
/// ground, and the point it turns about.
fn layout(template: &str) -> ([i32; 2], [i32; 2]) {
    match template {
        "minecraft:igloo/top" => ([0, 0], TOP_PIVOT),
        "minecraft:igloo/middle" => ([2, 4], MIDDLE_PIVOT),
        "minecraft:igloo/bottom" => ([0, -2], BOTTOM_PIVOT),
        other => panic!("{other} is no part of an igloo"),
    }
}

/// Places the part of one piece inside `clip`, and returns the box the
/// piece turned out to fill.
pub fn place(
    world: &mut impl World,
    random: &mut FeatureRandom,
    placed: &Placed,
    clip: &Bounds,
) -> Bounds {
    let ([offset_x, offset_z], pivot) = layout(placed.template.name());
    // The dome's doorway, wherever this piece is.
    let [door_x, door_z] = placed.rotation.turn([3, 0], TOP_PIVOT);
    let surface = world.height(
        Heightmap::WorldSurfaceWg,
        placed.origin[0] - offset_x + door_x,
        placed.origin[2] - offset_z + door_z,
    );
    let mut origin = placed.origin;
    origin[1] += surface - 1 - LAYOUT_Y;
    let template = placed.template.get();
    let laying = Laying {
        origin,
        mirror: Mirror::None,
        rotation: placed.rotation,
        pivot,
        clip,
        known_shape: false,
        whole: false,
        keep_jigsaws: false,
        palette: None,
        keep_water: true,
    };
    template.place(
        world,
        random,
        &laying,
        None,
        |world, random, name, [x, y, z]| {
            if name == "chest" {
                world.set_block(x, y, z, block::AIR);
                let chest = Compound::new()
                    .with("LootTable", "minecraft:chests/igloo_chest")
                    .with("LootTableSeed", random.next_i64());
                world.set_block_entity([x, y - 1, z], "minecraft:chest", chest);
            }
        },
    );
    let [x, y, z] = laying.block(TRAPDOOR);
    if placed.template.name() == "minecraft:igloo/top" && clip.contains([x, y, z]) {
        let below = world.block(x, y - 1, z);
        if !below.data().is_air() && below.block() != block::LADDER.block() {
            world.set_block(x, y, z, block::SNOW_BLOCK);
        }
    }
    template.bounds(origin, placed.rotation, pivot)
}

/// An igloo's pieces from its start's draws: the basement and the shaft's
/// sections if it has them, then the dome.
pub fn pieces(random: &mut CarverRandom, corner: [i32; 3]) -> Vec<Piece> {
    let rotation = Rotation::ALL[random.below(4) as usize];
    let at = |[x, y, z]: [i32; 3]| [corner[0] + x, corner[1] + y, corner[2] + z];
    let piece = |name: &str, offset: [i32; 3], pivot: [i32; 2]| {
        let (placed, bounds) = placed(name, rotation, at(offset), pivot);
        Piece {
            bounds,
            kind: PieceKind::Igloo(placed),
        }
    };
    let mut pieces = Vec::new();
    if random.next_f64() < 0.5 {
        let sections = random.below(8) + 4;
        pieces.push(piece(
            "minecraft:igloo/bottom",
            [0, -3 * sections - 3, -2],
            BOTTOM_PIVOT,
        ));
        for section in 0..sections - 1 {
            pieces.push(piece(
                "minecraft:igloo/middle",
                [2, -3 - 3 * section, 4],
                MIDDLE_PIVOT,
            ));
        }
    }
    pieces.push(piece("minecraft:igloo/top", [0, 0, 0], TOP_PIVOT));
    pieces
}
