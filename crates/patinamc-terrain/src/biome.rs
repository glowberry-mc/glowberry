//! A chunk's biomes, the ring of neighbouring cells around it, and the
//! "zoom" that gives each block the biome of a nearby cell.
//!
//! Vanilla looks each cell up starting from the previous lookup's answer,
//! which only matters on an exact tie (see [`crate::climate`]). A chunk's
//! own cells are looked up in vanilla's order. A neighbour's cell that is
//! tied is worked out by stepping back through that chunk's order to the
//! last cell whose answer can't depend on what came before.

use crate::{climate::BiomeSearch, generator::Generator, random::hash};

/// Quart cells per chunk side, and the quart range of the world's height.
const SIDE: i32 = 4;
const MIN_QY: i32 = -16;
const QUARTS_Y: i32 = 96;
/// The zoom reaches one cell beyond the chunk on the low side and one on
/// the high side.
const RING: i32 = SIDE + 2;
const UNKNOWN: u16 = u16::MAX;

/// The entries chosen for a chunk's cells and its ring of neighbours.
pub struct ChunkBiomes {
    /// The lowest quart x and z of the ring.
    origin: [i32; 2],
    /// Parameter list entries, indexed `(qy * RING + z) * RING + x`.
    entries: Vec<u16>,
}

impl ChunkBiomes {
    /// Looks up the chunk's own cells in vanilla's order.
    pub fn new(generator: &Generator, chunk_x: i32, chunk_z: i32) -> Self {
        let mut this = Self {
            origin: [chunk_x * SIDE - 1, chunk_z * SIDE - 1],
            entries: vec![UNKNOWN; (RING * RING * QUARTS_Y) as usize],
        };
        let mut last = None;
        for section in 0..QUARTS_Y / SIDE {
            for x in 0..SIDE {
                for y in 0..SIDE {
                    for z in 0..SIDE {
                        let q = [chunk_x * SIDE + x, section * SIDE + y, chunk_z * SIDE + z];
                        let entry = generator.biome_entry(q, &mut last);
                        let index = this.index(q);
                        this.entries[index] = entry;
                    }
                }
            }
        }
        this
    }

    fn index(&self, [qx, qyi, qz]: [i32; 3]) -> usize {
        ((qyi * RING + (qz - self.origin[1])) * RING + (qx - self.origin[0])) as usize
    }

    /// The parameter list entry of a cell in or next to the chunk, `qyi`
    /// counted from the bottom.
    pub fn entry(&mut self, generator: &Generator, q: [i32; 3]) -> u16 {
        let index = self.index(q);
        if self.entries[index] == UNKNOWN {
            self.entries[index] = neighbour_entry(generator, q);
        }
        self.entries[index]
    }

    /// The biome, as an index into [`crate::climate::NAMES`], vanilla gives
    /// the block at `x`, `y`, `z`.
    pub fn at_block(&mut self, generator: &Generator, x: i32, y: i32, z: i32) -> usize {
        let [qx, qy, qz] = zoom(generator.zoom_seed, x, y, z);
        let qyi = (qy - MIN_QY).clamp(0, QUARTS_Y - 1);
        BiomeSearch::biome_of(self.entry(generator, [qx, qyi, qz]))
    }
}

/// A cell's entry as its own chunk's lookup order would give it.
fn neighbour_entry(generator: &Generator, q: [i32; 3]) -> u16 {
    // Step back until a cell whose answer doesn't depend on the one before.
    let mut chain = vec![q];
    let mut start = None;
    loop {
        let cell = *chain.last().unwrap();
        let (entry, tied) = generator.biome_entry_alone(cell);
        if !tied {
            start = Some(entry);
            chain.pop();
            break;
        }
        match previous(cell) {
            Some(before) => chain.push(before),
            None => break,
        }
    }
    let mut last = start;
    for &cell in chain.iter().rev() {
        let entry = generator.biome_entry(cell, &mut last);
        last = Some(entry);
    }
    last.expect("a cell was looked up")
}

/// The cell looked up just before `q` in its chunk: sections from the
/// bottom, then x, then y, then z.
fn previous([qx, qyi, qz]: [i32; 3]) -> Option<[i32; 3]> {
    let (cx, cz) = (qx.div_euclid(SIDE) * SIDE, qz.div_euclid(SIDE) * SIDE);
    let (x, z) = (qx - cx, qz - cz);
    let (section, y) = (qyi / SIDE, qyi % SIDE);
    let order = ((section * SIDE + x) * SIDE + y) * SIDE + z;
    if order == 0 {
        return None;
    }
    let order = order - 1;
    let (z, y, x, section) = (
        order % SIDE,
        order / SIDE % SIDE,
        order / (SIDE * SIDE) % SIDE,
        order / (SIDE * SIDE * SIDE),
    );
    Some([cx + x, section * SIDE + y, cz + z])
}

/// The quart cell whose biome a block takes. Each of the eight cells
/// around the block, measured from two blocks below and behind it, is
/// jittered by a hash of the world and its position, and the nearest wins.
pub fn zoom(seed: i64, x: i32, y: i32, z: i32) -> [i32; 3] {
    let p = [x - 2, y - 2, z - 2];
    let base = p.map(|v| v >> 2);
    let fraction = p.map(|v| f64::from(v & 3) / 4.0);
    let mut best = (f64::INFINITY, base);
    for corner in 0..8 {
        let bits = [corner >> 2 & 1, corner >> 1 & 1, corner & 1];
        let cell: [i32; 3] = std::array::from_fn(|i| base[i] + bits[i]);
        let mut h = seed;
        for _ in 0..2 {
            for v in cell {
                h = step(h, i64::from(v));
            }
        }
        let mut offset = [0.0; 3];
        for (axis, o) in offset.iter_mut().enumerate() {
            if axis > 0 {
                h = step(h, seed);
            }
            let jitter = ((h >> 24).rem_euclid(1024) as f64 / 1024.0 - 0.5) * 0.9;
            *o = fraction[axis] - f64::from(bits[axis]) + jitter;
        }
        // Summed z first, as the rounding must match.
        let distance = offset[2] * offset[2] + offset[1] * offset[1] + offset[0] * offset[0];
        if distance < best.0 {
            best = (distance, cell);
        }
    }
    best.1
}

/// One step of the hash the zoom mixes positions with: a 64 bit linear
/// congruential generator (Knuth's MMIX constants) folded with a value.
fn step(h: i64, v: i64) -> i64 {
    h.wrapping_mul(
        h.wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407),
    )
    .wrapping_add(v)
}

/// The seed [`zoom`] wants for a world seed.
pub fn zoom_seed(seed: i64) -> i64 {
    hash::zoom_seed(seed)
}
