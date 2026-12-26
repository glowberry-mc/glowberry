//! Ocean ruins: one building, sometimes a large one with small ones
//! scattered round it. Cold ruins lay three variants of a building over one
//! another, each keeping a share of its blocks.
//!
//! What a start draws was recorded by `tools/structure-probe draws` and the
//! small ruins' spots fitted to 200 tries over 120 seeds. Placement was
//! read off `place` traces:
//!
//! - Every chunk a piece is placed in looks for its ground afresh: the sea
//!   floor at its first block, then, column by column under the piece,
//!   down through water, air and ice to something else. Where enough
//!   columns go more than two blocks deeper, the piece drops to stand on
//!   the lowest. The layers of a cold ruin are placed one after another,
//!   so a later layer finds the earlier ones' gravel in the way.
//! - The template is worn down as [`Decay`] has it.
//! - A `chest` marker becomes a chest, holding water if it is under it.
//!   A `drowned` marker becomes a drowned that never despawns
//!   ([`spawn::drowned`]), and the marker's block is filled in with
//!   water, even where the ruin has sunk into stone.

use std::sync::OnceLock;

use glowberry_data::{BlockState, block};
use glowberry_features::{
    block::Blocks,
    decoration::Heightmap,
    random::{CarverRandom, FeatureRandom},
};
use glowberry_nbt::Compound;

use super::placed;
use crate::{
    World, spawn,
    start::{Bounds, Piece, PieceKind, Placed},
    template::{Decay, Laying},
    transform::{Mirror, Rotation},
};

/// Ruins turn about their first block.
const PIVOT: [i32; 2] = [0, 0];
/// How far a small ruin reaches from its first block before it is turned.
const SMALL_REACH: [i32; 2] = [5, 6];
/// Where small ruins may stand round a large one: from the lowest corner
/// of the large one's box, how far off at least, and how many blocks the
/// start's two draws for each spot range over.
const SPOTS: [([i32; 2], [i32; 2]); 8] = [
    ([-15, 17], [8, 7]),
    ([-15, 1], [8, 7]),
    ([-15, -12], [8, 5]),
    ([1, 17], [7, 7]),
    ([1, -12], [7, 3]),
    ([17, 19], [7, 6]),
    ([17, 1], [7, 7]),
    ([17, -12], [7, 5]),
];

/// The numbers the large templates carry, in the order a start draws them.
const LARGE_COLD: [u8; 4] = [1, 2, 3, 8];
const LARGE_WARM: [u8; 4] = [4, 5, 6, 7];

/// One ruin at `origin`: a single warm building, or the three layers of a
/// cold one.
fn ruin(
    pieces: &mut Vec<Piece>,
    random: &mut CarverRandom,
    origin: [i32; 3],
    rotation: Rotation,
    warm: bool,
    large: bool,
) {
    let number = if large {
        let numbers = if warm { LARGE_WARM } else { LARGE_COLD };
        numbers[random.below(4) as usize]
    } else {
        random.below(8) as u8 + 1
    };
    let size = if large { "big_" } else { "" };
    let mut layer = |material: &str, integrity: f32| {
        let (placed, bounds) = placed(
            &format!("minecraft:underwater_ruin/{size}{material}_{number}"),
            rotation,
            origin,
            [0, 0],
        );
        pieces.push(Piece {
            bounds,
            kind: PieceKind::OceanRuin {
                placed,
                warm,
                large,
                integrity,
            },
        });
    };
    if warm {
        layer("warm", if large { 0.9 } else { 0.8 });
    } else {
        layer("brick", if large { 0.9 } else { 0.8 });
        layer("cracked", 0.7);
        layer("mossy", 0.5);
    }
}

/// An ocean ruin's pieces from its start's draws. A large ruin may have
/// small ones round it: every spot is drawn, then four to eight tries each
/// take one of the spots left and a way to face, and build there unless
/// the small ruin would reach into the large one's box.
pub fn pieces(
    random: &mut CarverRandom,
    corner: [i32; 3],
    warm: bool,
    large_chance: f32,
    cluster_chance: f32,
) -> Vec<Piece> {
    let rotation = Rotation::ALL[random.below(4) as usize];
    let large = random.next_f32() <= large_chance;
    let mut pieces = Vec::new();
    ruin(&mut pieces, random, corner, rotation, warm, large);
    if large && random.next_f32() <= cluster_chance {
        let centre = pieces[0].bounds;
        let mut spots: Vec<[i32; 3]> = SPOTS
            .iter()
            .map(|&([x, z], [across, along])| {
                let x = centre.min[0] + x + random.below(across);
                [x, corner[1], centre.min[2] + z + random.below(along)]
            })
            .collect();
        for _ in 0..4 + random.below(5) {
            let spot = spots.remove(random.below(spots.len() as i32) as usize);
            let rotation = Rotation::ALL[random.below(4) as usize];
            let [x, z] = rotation.turn(SMALL_REACH, PIVOT);
            let reach = Bounds::spanning(spot, [spot[0] + x, spot[1], spot[2] + z]);
            if !reach.touches(&centre) {
                ruin(&mut pieces, random, spot, rotation, warm, false);
            }
        }
    }
    pieces
}

/// Whether a ruin looking for its ground carries on down through a block.
fn open(state: BlockState) -> bool {
    static ICE: OnceLock<Blocks> = OnceLock::new();
    let data = state.data();
    data.is_air()
        || data.fluid.is_water()
        || ICE
            .get_or_init(|| Blocks::tag("minecraft:ice"))
            .contains(state)
}

/// The height a ruin whose first block is at `origin` stands at, given the
/// ground under the box it reaches across to `far`.
fn ground(world: &impl World, origin: [i32; 3], far: [i32; 2]) -> i32 {
    let top = origin[1] - 1;
    let reach = Bounds::spanning(origin, [far[0], origin[1], far[1]]);
    let (mut lowest, mut deep) = (top, 0);
    for z in reach.min[2]..=reach.max[2] {
        for x in reach.min[0]..=reach.max[0] {
            let mut y = top;
            while open(world.block(x, y, z)) && y > MIN_SEARCH {
                y -= 1;
            }
            lowest = lowest.min(y);
            deep += i32::from(y < top - 2);
        }
    }
    if top - lowest > 2 && deep > (origin[0] - far[0]).abs() - 2 {
        lowest + 1
    } else {
        origin[1]
    }
}

/// The lowest a ruin looks for its ground.
const MIN_SEARCH: i32 = -63;

/// Places the part of one piece inside `clip`.
pub fn place(
    world: &mut impl World,
    random: &mut FeatureRandom,
    clip: &Bounds,
    bounds: &mut Bounds,
    placed: &mut Placed,
    (warm, large, integrity): (bool, bool, f32),
) {
    let template = placed.template.get();
    let [x, _, z] = placed.origin;
    let floor = world.height(Heightmap::OceanFloorWg, x, z);
    let [across, _, along] = template.size.map(i32::from);
    let [far_x, far_z] = placed.rotation.turn([across - 1, along - 1], PIVOT);
    let height = ground(world, [x, floor, z], [x + far_x, z + far_z]);
    placed.origin = [x, height, z];
    *bounds = template.bounds(placed.origin, placed.rotation, PIVOT);
    let laying = Laying {
        origin: placed.origin,
        mirror: Mirror::None,
        rotation: placed.rotation,
        pivot: PIVOT,
        clip,
        known_shape: false,
        whole: false,
        keep_jigsaws: false,
        palette: None,
        keep_water: true,
    };
    let decay = if warm {
        Decay {
            integrity,
            loose: block::SAND,
            suspicious: block::SUSPICIOUS_SAND,
            loot: "minecraft:archaeology/ocean_ruin_warm",
            limit: 5,
        }
    } else {
        Decay {
            integrity,
            loose: block::GRAVEL,
            suspicious: block::SUSPICIOUS_GRAVEL,
            loot: "minecraft:archaeology/ocean_ruin_cold",
            limit: 5,
        }
    };
    let water = block::WATER.data().fluid;
    template.place(
        world,
        random,
        &laying,
        Some(&decay),
        |world, random, name, [x, y, z]| match name {
            "chest" => {
                let wet = world.block(x, y, z).data().fluid == water;
                let chest = block::CHEST
                    .with_str("waterlogged", if wet { "true" } else { "false" })
                    .expect("a chest holds water");
                world.set_block(x, y, z, chest);
                let loot = if large {
                    "minecraft:chests/underwater_ruin_big"
                } else {
                    "minecraft:chests/underwater_ruin_small"
                };
                let data = Compound::new()
                    .with("LootTable", loot)
                    .with("LootTableSeed", random.next_i64());
                world.set_block_entity([x, y, z], "minecraft:chest", data);
            }
            // On peaceful the marker is left as it lies: no drowned and
            // no water in its place, as a real peaceful world showed where
            // a ruin had sunk into stone.
            "drowned" => {
                if let Some(drowned) = spawn::drowned(world, [x, y, z]) {
                    world.add_entity(drowned);
                    let dry = y > world.sea_level();
                    world.set_block(x, y, z, if dry { block::AIR } else { block::WATER });
                }
            }
            _ => {}
        },
    );
}
