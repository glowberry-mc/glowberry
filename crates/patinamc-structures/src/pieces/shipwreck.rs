//! Shipwrecks: one template of a ship, whole or in part, any way up.

use patinamc_features::random::CarverRandom;

use super::placed;
use crate::{
    start::{Piece, PieceKind},
    transform::Rotation,
};

/// Every ship turns about the same point.
const PIVOT: [i32; 2] = [4, 15];

/// The ships found at sea, in the order a start draws among them.
const AT_SEA: [&str; 20] = [
    "with_mast",
    "upsidedown_full",
    "upsidedown_fronthalf",
    "upsidedown_backhalf",
    "sideways_full",
    "sideways_fronthalf",
    "sideways_backhalf",
    "rightsideup_full",
    "rightsideup_fronthalf",
    "rightsideup_backhalf",
    "with_mast_degraded",
    "upsidedown_full_degraded",
    "upsidedown_fronthalf_degraded",
    "upsidedown_backhalf_degraded",
    "sideways_full_degraded",
    "sideways_fronthalf_degraded",
    "sideways_backhalf_degraded",
    "rightsideup_full_degraded",
    "rightsideup_fronthalf_degraded",
    "rightsideup_backhalf_degraded",
];

/// The ships found on beaches: none of them upside down.
const BEACHED: [&str; 11] = [
    "with_mast",
    "sideways_full",
    "sideways_fronthalf",
    "sideways_backhalf",
    "rightsideup_full",
    "rightsideup_fronthalf",
    "rightsideup_backhalf",
    "with_mast_degraded",
    "rightsideup_full_degraded",
    "rightsideup_fronthalf_degraded",
    "rightsideup_backhalf_degraded",
];

/// A shipwreck's one piece from its start's draws.
pub fn piece(random: &mut CarverRandom, corner: [i32; 3], beached: bool) -> Piece {
    let rotation = Rotation::ALL[random.below(4) as usize];
    let ships: &[&str] = if beached { &BEACHED } else { &AT_SEA };
    let ship = ships[random.below(ships.len() as i32) as usize];
    let (placed, bounds) = placed(
        &format!("minecraft:shipwreck/{ship}"),
        rotation,
        corner,
        PIVOT,
    );
    Piece {
        bounds,
        kind: PieceKind::Shipwreck {
            placed,
            beached,
            settled: false,
        },
    }
}
