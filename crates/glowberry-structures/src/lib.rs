//! Vanilla 26.4 structure starts, pieces and block placement. Checked against
//! `tools/structure-probe` and vanilla worlds.

mod bake;
pub mod command;
pub mod definition;
pub mod pieces;
pub mod placement;
mod rings;
pub mod saved;
mod shape;
pub mod spawn;
pub mod start;
pub mod template;
pub mod transform;

use glowberry_data::BlockState;
use glowberry_features::{block::Direction, decoration::FeatureWorld};
use glowberry_nbt::Compound;
use glowberry_terrain::random::{Xoroshiro, XoroshiroSeeder};

pub use bake::{IMAGE, all_names, is_set, locate_offset, named};
pub use placement::{Structures, Terrain};
pub use shape::dry_wall;
pub use start::{Bounds, Piece, PieceKind, Start};

fn registry_key(id: &str) -> (&str, &str) {
    let (namespace, path) = id.split_once(':').expect("namespaced structure id");
    (path, namespace)
}

/// What placing a structure needs of the world beyond what features do.
pub trait World: FeatureWorld {
    /// Adds an entity from its save data, which holds its `id` and `Pos`.
    /// The world gives it an identity of its own.
    fn add_entity(&mut self, data: Compound);
    /// The level's own random, which a few pieces draw from instead of
    /// the one their placement is handed. A chunk's decoration has one,
    /// made by [`LevelRandoms`].
    fn random(&mut self) -> &mut Xoroshiro;
    /// Whether the world is on peaceful difficulty, where a structure's
    /// hostile mobs never appear.
    fn peaceful(&self) -> bool;
    /// Clears the way for a block that holds data, so it arrives as new.
    /// Only a running world has neighbours to notice.
    fn set_aside(&mut self, _pos: [i32; 3]) {}
    /// What the block at `pos` makes of `neighbour` on its `side`, asking for
    /// any tick that takes. A running world has its own rules for this.
    fn reshape(
        &mut self,
        pos: [i32; 3],
        state: BlockState,
        side: Direction,
        neighbour: BlockState,
    ) -> BlockState
    where
        Self: Sized,
    {
        shape::updated(self, pos, state, side, neighbour)
    }
    /// Whether a corridor already placed its cave spider spawner in one of these spots.
    fn has_cave_spider_spawner(&self, _spots: impl Iterator<Item = [i32; 3]>) -> bool {
        false
    }
    /// Two outer chunks of one corridor can reach placement concurrently.
    fn claim_cave_spider_spawner(
        &self,
        _at: [i32; 3],
        _spots: impl Iterator<Item = [i32; 3]>,
    ) -> bool {
        true
    }
}

/// Makes the random a level hands out while one chunk is decorated.
///
/// `tools/structure-probe` gave its fake level this random and a real
/// vanilla world agreed on what a desert pyramid drew from it: the world
/// seed's positional random named `minecraft:worldgen_region_random`, at
/// the chunk's lowest corner and y 0.
#[derive(Clone, Copy, Debug)]
pub struct LevelRandoms(XoroshiroSeeder);

impl LevelRandoms {
    pub fn new(seed: i64) -> Self {
        Self(
            Xoroshiro::from_seed(seed)
                .draw_position_seeder()
                .from_name("minecraft:worldgen_region_random")
                .draw_position_seeder(),
        )
    }

    /// The random for the decoration of `chunk`.
    pub fn of_chunk(&self, chunk: (i32, i32)) -> Xoroshiro {
        self.0.at(chunk.0 * 16, 0, chunk.1 * 16)
    }
}
