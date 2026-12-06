//! The superflat generator, with vanilla's default layers.

use patinamc_data::{BlockState, SyncedRegistry, block};

use super::chunk::{Chunk, MIN_Y};

#[derive(Clone)]
pub struct FlatGenerator {
    /// Layers from the bottom of the world up.
    layers: Vec<BlockState>,
    biome: u16,
}

impl FlatGenerator {
    /// Bedrock, two dirt, grass, in plains: vanilla's "Classic Flat".
    pub fn classic() -> Self {
        let biome = SyncedRegistry::get("minecraft:worldgen/biome")
            .and_then(|biomes| biomes.id_of("minecraft:plains"))
            .expect("vanilla has plains") as u16;
        Self {
            layers: vec![block::BEDROCK, block::DIRT, block::DIRT, block::GRASS_BLOCK],
            biome,
        }
    }

    /// The y a player stands at on top of the layers.
    pub fn surface_y(&self) -> i32 {
        MIN_Y + self.layers.len() as i32
    }

    pub fn generate(&self) -> Chunk {
        let mut chunk = Chunk::empty();
        chunk.fill_biome(self.biome);
        for (i, &state) in self.layers.iter().enumerate() {
            for x in 0..16 {
                for z in 0..16 {
                    chunk.set_block(x, MIN_Y + i as i32, z, state);
                }
            }
        }
        chunk.prime_heightmaps([true; 4]);
        chunk
    }
}
