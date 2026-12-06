//! A chunk's biomes, the ring of neighbouring cells around it, and the
//! "zoom" that gives each block the biome of a nearby cell.
//!
//! Vanilla looks each cell up starting from the previous lookup's answer,
//! which only matters on an exact tie (see [`crate::climate`]). A chunk's
//! own cells are looked up in vanilla's order. A neighbour's cell that is
//! tied is worked out by stepping back through that chunk's order to the
//! last cell whose answer can't depend on what came before.

use crate::{climate::BiomeSearch, density::Memo, generator::Generator, random::hash};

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
    /// Climate values per column, for one-block sampling.
    memo: Memo,
}

impl ChunkBiomes {
    /// Looks up the chunk's own cells in vanilla's order.
    pub fn new(generator: &Generator, chunk_x: i32, chunk_z: i32) -> Self {
        let mut this = Self {
            origin: [chunk_x * SIDE - 1, chunk_z * SIDE - 1],
            entries: vec![UNKNOWN; (RING * RING * QUARTS_Y) as usize],
            memo: Memo::new(generator.graph()),
        };
        let mut last = None;
        for section in 0..QUARTS_Y / SIDE {
            for x in 0..SIDE {
                for y in 0..SIDE {
                    for z in 0..SIDE {
                        let q = [chunk_x * SIDE + x, section * SIDE + y, chunk_z * SIDE + z];
                        let entry = generator.biome_entry(q, &mut last, &this.memo);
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
            self.entries[index] = self.neighbour_entry(generator, q);
        }
        self.entries[index]
    }

    /// The ring slot for a cell, if the ring covers it.
    fn ring_index(&self, [qx, qyi, qz]: [i32; 3]) -> Option<usize> {
        let inside = |v: i32, from: i32| (from..from + RING).contains(&v);
        (inside(qx, self.origin[0]) && inside(qz, self.origin[1]) && (0..QUARTS_Y).contains(&qyi))
            .then(|| self.index([qx, qyi, qz]))
    }

    /// A neighbouring chunk's cell, as that chunk's lookup order gives it.
    /// Steps back through the order until a cell whose answer is already
    /// known or can't depend on the one before, then forward again, keeping
    /// each answer the ring has room for.
    fn neighbour_entry(&mut self, generator: &Generator, q: [i32; 3]) -> u16 {
        let mut chain = vec![q];
        let mut start = None;
        loop {
            let cell = *chain.last().unwrap();
            if let Some(i) = self.ring_index(cell)
                && self.entries[i] != UNKNOWN
            {
                start = Some(self.entries[i]);
                chain.pop();
                break;
            }
            // The chunk's own cell nearest this one is known, and likely
            // near in climate too, which narrows the search.
            let hint = self.entries[self.index([
                cell[0].clamp(self.origin[0] + 1, self.origin[0] + SIDE),
                cell[1],
                cell[2].clamp(self.origin[1] + 1, self.origin[1] + SIDE),
            ])];
            let (entry, tied) = generator.biome_entry_alone(cell, hint, &self.memo);
            if !tied {
                start = Some(entry);
                chain.pop();
                if let Some(i) = self.ring_index(cell) {
                    self.entries[i] = entry;
                }
                break;
            }
            match previous(cell) {
                Some(before) => chain.push(before),
                None => break,
            }
        }
        let mut last = start;
        for &cell in chain.iter().rev() {
            let entry = generator.biome_entry(cell, &mut last, &self.memo);
            if let Some(i) = self.ring_index(cell) {
                self.entries[i] = entry;
            }
        }
        last.expect("a cell was looked up")
    }

    /// The biome, as an index into [`crate::climate::NAMES`], of each block
    /// in the column at `x`, `z` from `bottom` up, one per slot of `out`.
    /// The same as [`Self::at_block`] for each, but each cell's jitter is
    /// worked out once rather than for every block near it.
    pub fn column(&mut self, generator: &Generator, [x, bottom, z]: [i32; 3], out: &mut [usize]) {
        let seed = generator.zoom_seed;
        let (bx, bz) = ((x - 2) >> 2, (z - 2) >> 2);
        let (wx, wz) = ((x - 2) & 3, (z - 2) & 3);
        let lowest = (bottom - 2) >> 2;
        // Jitters by cell y from `lowest`, for the four corner columns.
        let mut jitters: Vec<[[f64; 3]; 4]> = Vec::with_capacity(out.len() / 4 + 2);
        // The biome all eight cells around share, per cell y.
        let mut shared = (i32::MIN, None);
        for (i, biome) in out.iter_mut().enumerate() {
            let y = bottom + i as i32 - 2;
            let by = y >> 2;
            if shared.0 != by {
                let mut agreed = None;
                let mut all = true;
                for c in 0..8 {
                    let q = [bx + (c >> 2), by + (c >> 1 & 1), bz + (c & 1)];
                    let qyi = (q[1] - MIN_QY).clamp(0, QUARTS_Y - 1);
                    let entry = self.entries[self.index([q[0], qyi, q[2]])];
                    // Only cells already worked out: a neighbour's cell can
                    // cost more than finding the nearest.
                    if entry == UNKNOWN {
                        all = false;
                        break;
                    }
                    let b = BiomeSearch::biome_of(entry);
                    all &= *agreed.get_or_insert(b) == b;
                }
                shared = (by, agreed.filter(|_| all));
            }
            // Where they agree, which one is nearest doesn't matter.
            if let Some(b) = shared.1 {
                *biome = b;
                continue;
            }
            while jitters.len() <= (by + 1 - lowest) as usize {
                let cy = lowest + jitters.len() as i32;
                jitters.push(std::array::from_fn(|c| {
                    jitter(seed, [bx + (c >> 1) as i32, cy, bz + (c & 1) as i32])
                }));
            }
            let [qx, qy, qz] = nearest([bx, by, bz], [wx, y & 3, wz], |[cx, cy, cz]| {
                jitters[(by + cy - lowest) as usize][(cx * 2 + cz) as usize]
            });
            let qyi = (qy - MIN_QY).clamp(0, QUARTS_Y - 1);
            *biome = BiomeSearch::biome_of(self.entry(generator, [qx, qyi, qz]));
        }
    }

    /// The biome, as an index into [`crate::climate::NAMES`], vanilla gives
    /// the block at `x`, `y`, `z`.
    pub fn at_block(&mut self, generator: &Generator, x: i32, y: i32, z: i32) -> usize {
        let [qx, qy, qz] = zoom(generator.zoom_seed, x, y, z);
        let qyi = (qy - MIN_QY).clamp(0, QUARTS_Y - 1);
        BiomeSearch::biome_of(self.entry(generator, [qx, qyi, qz]))
    }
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
    nearest(base, p.map(|v| v & 3), |bits| {
        jitter(seed, std::array::from_fn(|i| base[i] + bits[i]))
    })
}

/// The corner nearest a block whose position within its cell is `within`
/// (0 to 3 on each axis), given each corner's jitter.
#[inline]
fn nearest(
    base: [i32; 3],
    within: [i32; 3],
    mut jitter: impl FnMut([i32; 3]) -> [f64; 3],
) -> [i32; 3] {
    let fraction = within.map(|v| f64::from(v) / 4.0);
    let mut best = (f64::INFINITY, base);
    for corner in 0..8 {
        let bits = [corner >> 2 & 1, corner >> 1 & 1, corner & 1];
        let j = jitter(bits);
        let offset: [f64; 3] = std::array::from_fn(|i| fraction[i] - f64::from(bits[i]) + j[i]);
        // Summed z first, as the rounding must match.
        let distance = offset[2] * offset[2] + offset[1] * offset[1] + offset[0] * offset[0];
        if distance < best.0 {
            best = (distance, std::array::from_fn(|i| base[i] + bits[i]));
        }
    }
    best.1
}

/// How far a cell's point is pushed from its corner, on each axis.
fn jitter(seed: i64, cell: [i32; 3]) -> [f64; 3] {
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
        *o = ((h >> 24).rem_euclid(1024) as f64 / 1024.0 - 0.5) * 0.9;
    }
    offset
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
