//! Vanilla 26.3 structures: where they start, the pieces they are made of
//! `tools/structure-probe`; the README records the method.

pub mod definition;
pub mod pieces;
pub mod placement;
mod shape;
pub mod start;
pub mod template;
pub mod transform;

use patinamc_nbt::Compound;

pub use placement::{Structures, Terrain};
pub use start::{Bounds, Piece, PieceKind, Start};

/// What placing a structure needs of the world beyond what features do.
    /// Adds an entity from its save data, which holds its `id` and `Pos`.
    /// The world gives it an identity of its own.
    fn add_entity(&mut self, data: Compound);
}
