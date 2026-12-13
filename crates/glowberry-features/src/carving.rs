//! Running a chunk's carvers and turning the cells they hand out into
//! blocks.
//!
//! The walks of every carver that starts within eight chunks only mark
//! cells. Then each column is carved top down: a marked block becomes what
//! the aquifer holds there, and dirt left under a run of marked blocks that
//! reached the original surface gets its surface block back. Bedrock and the
//! two lowest layers are never carved.
//!
//! The order, the seeding and what a carved cell becomes were matched
//! against vanilla worlds generated without features (see
//! `tools/feature-probe/README.md`).

use glowberry_data::{BlockState, block, tags};

use crate::{
    Worldgen,
    carver::{Carver, Target},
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
    fn floor_material(
        &mut self,
        position: [i32; 3],
        water: Option<i32>,
        stone_below: i32,
    ) -> Option<u16>;
}

/// A dimension's carvers, in the order a biome lists them.
pub struct Carvers {
    carvers: Box<[Carver]>,
}

impl Worldgen {
    /// Every overworld biome lists the same carvers, so they are
    /// read once from plains.
    pub fn overworld_carvers(&self) -> Carvers {
        self.carvers("minecraft:plains")
    }

    /// The Nether's biomes all list its one carver.
    pub fn nether_carvers(&self) -> Carvers {
        self.carvers("minecraft:nether_wastes")
    }

    fn carvers(&self, biome: &str) -> Carvers {
        let data = &self.0;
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
        Carvers { carvers }
    }
}

impl Carvers {
    /// Loads the overworld's carvers.
    /// To share definitions, use [`Worldgen::overworld_carvers`].
    pub fn overworld() -> Self {
        Worldgen::load().overworld_carvers()
    }

    /// Loads the Nether's carvers.
    /// To share definitions, use [`Worldgen::nether_carvers`].
    pub fn nether() -> Self {
        Worldgen::load().nether_carvers()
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
        let mut stack_seeders = [(0i64, (0i64, 0i64)); 8];
        let mut heap_seeders = Vec::new();
        let seeders: &mut [(i64, (i64, i64))] = if self.carvers.len() <= stack_seeders.len() {
            &mut stack_seeders[..self.carvers.len()]
        } else {
            heap_seeders.resize(self.carvers.len(), (0, (0, 0)));
            &mut heap_seeders
        };
        for (index, slot) in seeders.iter_mut().enumerate() {
            let carver_seed = seed.wrapping_add(index as i64);
            *slot = (carver_seed, random.chunk_seed_multipliers(carver_seed));
        }
        for origin_x in chunk.0 - REACH..=chunk.0 + REACH {
            for origin_z in chunk.1 - REACH..=chunk.1 + REACH {
                for (carver, &(carver_seed, mults)) in self.carvers.iter().zip(seeders.iter()) {
                    random.chunk_seed_with(carver_seed, mults, origin_x, origin_z);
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
                self.carve_column(terrain, [chunk.0 * 16 + x, chunk.1 * 16 + z], bounds, words);
            }
        }
    }

    fn carve_column(
        &self,
        terrain: &mut impl Carvable,
        [wx, wz]: [i32; 2],
        bounds: Bounds,
        words: &[u64],
    ) {
        let (x, z) = (wx & 15, wz & 15);
        let mut above = Cover::Rock;
        let mut previous = i32::MAX;
        let mut opened_above = false;
        for (index, &word) in words.iter().enumerate().rev() {
            let mut bits = word;
            while bits != 0 {
                let high = 63 - bits.leading_zeros();
                bits ^= 1 << high;
                let dy = index * 64 + high as usize;
                if dy < 2 {
                    continue;
                }
                let y = bounds.min_y + dy as i32;
                if previous != y + 1 {
                    above = Cover::above(terrain, x, y + 1, z, bounds.max_y);
                    opened_above = false;
                }
                previous = y;
                let state = BlockState(terrain.block(x, y, z));
                if state.data().is_air() {
                    above = Cover::Air;
                } else if !state.data().fluid.is_empty() && !matches!(above, Cover::Fluid(_)) {
                    above = Cover::Fluid(y + 1);
                }
                if !tags::block::UNCARVABLE.contains(state.block().0)
                    && let Some(new) = terrain.opened(wx, y, wz)
                {
                    terrain.set_block(x, y, z, new);
                    opened_above = true;
                    // A marked block below may still be kept by the aquifer.
                    // Leave it alone until we know whether it is the floor.
                    let below = dy - 1;
                    if dy == 2 || words[below >> 6] & (1 << (below & 63)) == 0 {
                        above.restore_floor(terrain, [wx, y - 1, wz], bounds.min_y);
                    }
                } else {
                    if opened_above {
                        above.restore_floor(terrain, [wx, y, wz], bounds.min_y);
                    }
                    opened_above = false;
                    if !state.data().is_air() && state.data().fluid.is_empty() {
                        above = Cover::Rock;
                    }
                }
            }
        }
    }
}

/// What covered a column before carving. The first solid block an aquifer
/// keeps ends an opening, even if the carving mask continues below it.
enum Cover {
    Rock,
    Air,
    Fluid(i32),
}

impl Cover {
    fn restore_floor(&self, terrain: &mut impl Carvable, pos @ [wx, y, wz]: [i32; 3], min_y: i32) {
        let water = match *self {
            Self::Rock => return,
            Self::Air => None,
            Self::Fluid(top) => Some(top),
        };
        let (x, z) = (wx & 15, wz & 15);
        if terrain.block(x, y, z) != block::DIRT.0 {
            return;
        }
        let mut bottom = y;
        while bottom > min_y {
            let state = BlockState(terrain.block(x, bottom - 1, z)).data();
            if state.is_air() || !state.fluid.is_empty() {
                break;
            }
            bottom -= 1;
        }
        let depth = if bottom == min_y {
            i32::MAX
        } else {
            y - bottom + 1
        };
        if let Some(top) = terrain.floor_material(pos, water, depth) {
            terrain.set_block(x, y, z, top);
        }
    }

    fn above(terrain: &impl Carvable, x: i32, y: i32, z: i32, max_y: i32) -> Self {
        if y > max_y {
            return Self::Air;
        }
        let state = BlockState(terrain.block(x, y, z)).data();
        if state.is_air() {
            return Self::Air;
        }
        if state.fluid.is_empty() {
            return Self::Rock;
        }
        let mut top = y + 1;
        while top <= max_y && !BlockState(terrain.block(x, top, z)).data().fluid.is_empty() {
            top += 1;
        }
        Self::Fluid(top)
    }
}
