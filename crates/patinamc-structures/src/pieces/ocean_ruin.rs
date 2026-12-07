//! Ocean ruins: one building, sometimes a large one with small ones
//! scattered round it. Cold ruins lay three variants of a building over one
//! another, each keeping a share of its blocks.

use patinamc_features::random::CarverRandom;

use super::placed;
use crate::{
    start::{Piece, PieceKind},
    transform::Rotation,
};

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

/// An ocean ruin's pieces from its start's draws.
pub fn pieces(
    random: &mut CarverRandom,
    corner: [i32; 3],
    warm: bool,
    large_chance: f32,
    _cluster_chance: f32,
) -> Vec<Piece> {
    let rotation = Rotation::ALL[random.below(4) as usize];
    let large = random.next_f32() <= large_chance;
    let mut pieces = Vec::new();
    ruin(&mut pieces, random, corner, rotation, warm, large);
    pieces
}
