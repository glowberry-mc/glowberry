//! Running a chunk's carvers and turning the cells they hand out into
//! blocks.
//!
//! The walks of every carver that starts within eight chunks only mark
//! cells. Then each column is carved top down: a marked block becomes what
//! the aquifer holds there, and dirt left under a run of marked blocks that
//! began at grass or mycelium gets its surface block back. Bedrock and the
//! two lowest layers are never carved.
//!
//! The order, the seeding and what a carved cell becomes were matched
//! against vanilla worlds generated without features (see
//! `tools/feature-probe/README.md`).

use patinamc_data::{BlockState, TAGS, block};

use crate::{
    carver::{Carver, Target},
    data,
    random::CarverRandom,
    value::Bounds,
};

/// How far away, in chunks, a carver may start and still reach a chunk.
const REACH: i32 = 8;

/// The terrain a chunk's carvers cut into, in chunk-local x and z and world y.
pub trait Carvable {
    fn block(&self, x: i32, y: i32, z: i32) -> u16;
    fn set_block(&mut self, x: i32, y: i32, z: i32, state: u16);
    /// What a carved-out block holds: air, water or lava, or `None` where
    /// it stays solid.
    fn opened(&mut self, x: i32, y: i32, z: i32) -> Option<u16>;
    /// The surface block to restore over dirt a carver exposed.
    fn top_material(&mut self, x: i32, y: i32, z: i32, under_fluid: bool) -> Option<u16>;
}

/// A dimension's carvers, in the order a biome lists them.
pub struct Carvers {
    carvers: Box<[Carver]>,
    /// Block ids carvers leave alone.
    uncarvable: Box<[u32]>,
}

impl Carvers {
    /// Every overworld biome lists the same carvers in 26.3, so they are
    /// read once from plains.
    pub fn overworld() -> Self {
        Self::of("minecraft:plains")
    }

    /// The Nether's biomes all list its one carver.
    pub fn nether() -> Self {
        Self::of("minecraft:nether_wastes")
    }

    fn of(biome: &str) -> Self {
        let data = data::worldgen();
        // One carver is written as its id alone.
        let listed = &data["biome"][biome]["carvers"];
        let carvers = listed
            .as_array()
            .map_or(std::slice::from_ref(listed), Vec::as_slice)
            .iter()
            .map(|name| {
                let name = name.as_str().expect("a carver id");
                Carver::parse(&data["carver"][name])
            })
            .collect();
        let uncarvable = TAGS
            .iter()
            .find(|tags| tags.registry == "minecraft:block")
            .and_then(|tags| {
                tags.tags
                    .iter()
                    .find(|tag| tag.name == "minecraft:uncarvable")
            })
            .map_or(&[][..], |tag| tag.ids)
            .into();
        Self {
            carvers,
            uncarvable,
        }
    }

    /// Carves the chunk at `chunk` of a world with `seed`.
    pub fn carve(&self, seed: i64, chunk: (i32, i32), bounds: Bounds, terrain: &mut impl Carvable) {
        let height = (bounds.max_y - bounds.min_y + 1) as usize;
        let col_words = height.div_ceil(64);
        let total_words = 256 * col_words;
        // Stack buffer covers vanilla overworld height (384 = 6 words/column);
        // taller modded dimensions fall back to the heap.
        const STACK_WORDS: usize = 256 * 6;
        let mut stack_carved = [0u64; STACK_WORDS];
        let mut heap_carved = Vec::new();
        let carved: &mut [u64] = if total_words <= STACK_WORDS {
            &mut stack_carved[..total_words]
        } else {
            heap_carved.resize(total_words, 0);
            &mut heap_carved
        };
        let mut any_carved = false;
        let mut mark = |x: i32, y: i32, z: i32| {
            let col = ((x as usize) << 4) | (z as usize);
            let dy = (y - bounds.min_y) as usize;
            carved[col * col_words + (dy >> 6)] |= 1u64 << (dy & 63);
            any_carved = true;
        };
        let mut target = Target {
            chunk,
            bounds,
            // The top seven layers the generator fills are never carved,
            // which only the Nether's roof is low enough to show.
            top: bounds.max_y - 7,
            carve: &mut mark,
        };
        let mut random = CarverRandom::default();
        for origin_x in chunk.0 - REACH..=chunk.0 + REACH {
            for origin_z in chunk.1 - REACH..=chunk.1 + REACH {
                for (index, carver) in self.carvers.iter().enumerate() {
                    random.chunk_seed(seed.wrapping_add(index as i64), origin_x, origin_z);
                    if carver.starts(&mut random) {
                        carver.carve(&mut random, (origin_x, origin_z), &mut target);
                    }
                }
            }
        }
        if !any_carved {
            return;
        }
        for x in 0..16 {
            for z in 0..16 {
                let col = ((x as usize) << 4) | (z as usize);
                let words = &carved[col * col_words..(col + 1) * col_words];
                if words.iter().all(|&w| w == 0) {
                    continue;
                }
                // Grass met on the way down means the dirt under the hole
                // needs its surface back.
                let mut surface = false;
                // Vanilla never carves the two lowest layers of the world.
                for w_idx in (0..col_words).rev() {
                    let word = words[w_idx];
                    if word == 0 {
                        surface = false;
                        continue;
                    }
                    let dy_lo = (w_idx * 64).max(2);
                    let dy_hi = ((w_idx + 1) * 64).min(height);
                    for dy in (dy_lo..dy_hi).rev() {
                        if word & (1u64 << (dy & 63)) != 0 {
                            let y = bounds.min_y + dy as i32;
                            self.carve_block(chunk, terrain, [x, y, z], &mut surface);
                        } else {
                            surface = false;
                        }
                    }
                }
            }
        }
    }

    fn carve_block(
        &self,
        chunk: (i32, i32),
        terrain: &mut impl Carvable,
        [x, y, z]: [i32; 3],
        surface: &mut bool,
    ) {
        let block = BlockState(terrain.block(x, y, z)).block();
        if self.uncarvable.contains(&u32::from(block.0)) {
            return;
        }
        if block == block::GRASS_BLOCK.block() || block == block::MYCELIUM.block() {
            *surface = true;
        }
        let (world_x, world_z) = (chunk.0 * 16 + x, chunk.1 * 16 + z);
        let Some(new) = terrain.opened(world_x, y, world_z) else {
            return;
        };
        terrain.set_block(x, y, z, new);
        if *surface && terrain.block(x, y - 1, z) == block::DIRT.0 {
            let under_fluid = !BlockState(new).data().fluid.is_empty();
            if let Some(top) = terrain.top_material(world_x, y - 1, world_z, under_fluid) {
                terrain.set_block(x, y - 1, z, top);
            }
        }
    }
}
