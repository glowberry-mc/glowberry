//! World state, owned by the game thread.

pub mod chunk;
pub mod flat;
pub mod palette;

use std::collections::HashMap;

use chunk::{Chunk, ChunkPos};
use flat::FlatGenerator;

pub struct World {
    chunks: HashMap<ChunkPos, Chunk>,
    pub generator: FlatGenerator,
}

impl World {
    pub fn new(generator: FlatGenerator) -> Self {
        Self {
            chunks: HashMap::new(),
            generator,
        }
    }

    pub fn chunk(&mut self, pos: ChunkPos) -> &Chunk {
        self.chunks
            .entry(pos)
            .or_insert_with(|| self.generator.generate())
    }

    pub fn loaded_chunks(&self) -> usize {
        self.chunks.len()
    }

    /// Drops every chunk `keep` says no one needs. Nothing is saved yet:
    /// flat chunks regenerate identically, and edits come with Anvil saving.
    pub fn unload_unless(&mut self, mut keep: impl FnMut(ChunkPos) -> bool) {
        self.chunks.retain(|&pos, _| keep(pos));
    }
}
