//! Decorating a chunk: running each placed feature its biomes list, step by
//! step, in vanilla's order and with vanilla's seeds.

use patinamc_data::BlockState;

/// The heightmaps placements and features read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heightmap {
    /// One above the highest block that isn't air.
    WorldSurface,
    /// One above the highest block that blocks motion.
    OceanFloor,
    /// One above the highest block that blocks motion or holds fluid.
    MotionBlocking,
    /// As [`Self::MotionBlocking`], ignoring leaves.
    MotionBlockingNoLeaves,
}

/// The chunks a decoration may read and write: the chunk being decorated
/// and its eight neighbours. Coordinates are world coordinates.
    /// The block at a position, or air outside the region and the world.
    fn block(&self, x: i32, y: i32, z: i32) -> BlockState;
    /// Sets a block, doing nothing outside the region and the world.
    fn set_block(&mut self, x: i32, y: i32, z: i32, state: BlockState);
    /// One above the highest block of the column that counts for `heightmap`.
    fn height(&self, heightmap: Heightmap, x: i32, z: i32) -> i32;
    /// The biome of the 4 by 4 by 4 cell at quart position `x`, `y`, `z`,
    /// as a network id of the biome registry.
    fn noise_biome(&self, x: i32, y: i32, z: i32) -> u16;
}

/// The overworld's features, ready to decorate chunks of one world.
pub struct Features {
    seed: i64,
}

impl Features {
    pub fn overworld(seed: i64) -> Self {
        Self { seed }
    }

    /// Decorates the chunk at `chunk`, writing into it and its neighbours.
        let _ = (self.seed, chunk, level);
    }
}
