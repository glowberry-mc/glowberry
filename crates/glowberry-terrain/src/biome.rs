//! A chunk's biomes, the ring of neighbouring cells around it, and the
//! "zoom" that gives each block the biome of a nearby cell.
//!
//! Vanilla looks each cell up starting from the previous lookup's answer,
//! which only matters on an exact tie (see [`crate::climate`]). A chunk's
//! own cells are looked up in vanilla's order. A neighbour's cell that is
//! tied is worked out by stepping back through that chunk's order to the
//! last cell whose answer can't depend on what came before.

use crate::{
    climate::BiomeSearch,
    density::Memo,
    generator::{ColumnClimateData, Generator},
    random::hash,
};

/// Quart cells per chunk side, and the quart range of the world's height.
const SIDE: i32 = 4;
const MIN_QY: i32 = -16;
const QUARTS_Y: i32 = 96;
/// The zoom reaches one cell beyond the chunk on the low side and one on
/// the high side.
const RING: i32 = SIDE + 2;
const UNKNOWN: u16 = u16::MAX;
const MIXED: u16 = u16::MAX - 1;

/// The entries chosen for a chunk's cells and its ring of neighbours.
pub struct ChunkBiomes {
    /// The lowest quart x and z of the ring.
    origin: [i32; 2],
    /// Parameter list entries, indexed `(qy * RING + z) * RING + x`.
    entries: Vec<u16>,
    /// The biome shared by all eight corners of each zoom cell, when known.
    shared: Box<[u16]>,
    /// Pre-evaluated 2D climate and depth-band solver for each `(qx, qz)` column
    /// in the 6 by 6 ring.
    columns: [Option<ColumnClimateData>; (RING * RING) as usize],
    /// Last matched 6D climate box across columns in this chunk.
    box_hint: Option<u16>,
}

impl ChunkBiomes {
    /// Looks up the chunk's own cells in vanilla's order.
    pub fn new(generator: &Generator, chunk_x: i32, chunk_z: i32, memo: &Memo) -> Self {
        let mut this = Self {
            origin: [chunk_x * SIDE - 1, chunk_z * SIDE - 1],
            entries: vec![UNKNOWN; (RING * RING * QUARTS_Y) as usize],
            shared: vec![UNKNOWN; ((QUARTS_Y + 1) * (RING - 1) * (RING - 1)) as usize]
                .into_boxed_slice(),
            columns: [None; (RING * RING) as usize],
            box_hint: None,
        };
        this.populate(generator, chunk_x, chunk_z, memo);
        this
    }

    /// Reuses existing allocations for another chunk on the same generator graph.
    pub fn reset(&mut self, generator: &Generator, chunk_x: i32, chunk_z: i32, memo: &Memo) {
        self.origin = [chunk_x * SIDE - 1, chunk_z * SIDE - 1];
        self.entries.fill(UNKNOWN);
        self.shared.fill(UNKNOWN);
        self.columns = [None; (RING * RING) as usize];
        self.box_hint = None;
        self.populate(generator, chunk_x, chunk_z, memo);
    }

    fn populate(&mut self, generator: &Generator, chunk_x: i32, chunk_z: i32, memo: &Memo) {
        generator.prefill_biome_ring(self.origin[0], self.origin[1], memo);
        let biomes = generator.biomes();
        let mut last = None;
        for section in 0..QUARTS_Y / SIDE {
            for x in 0..SIDE {
                for y in 0..SIDE {
                    for z in 0..SIDE {
                        let q = [chunk_x * SIDE + x, section * SIDE + y, chunk_z * SIDE + z];
                        let entry = if let Some(col) = self.column_data(generator, q[0], q[2], memo)
                        {
                            col.nearest_entry(biomes, q[1], &mut last)
                        } else {
                            generator.biome_entry(q, &mut last, memo)
                        };
                        let index = self.index(q);
                        self.entries[index] = entry;
                    }
                }
            }
        }
    }

    #[inline]
    fn column_slot(&self, qx: i32, qz: i32) -> Option<usize> {
        let dx = qx - self.origin[0];
        let dz = qz - self.origin[1];
        ((0..RING).contains(&dx) && (0..RING).contains(&dz)).then_some((dz * RING + dx) as usize)
    }

    #[inline]
    fn column_data(
        &mut self,
        generator: &Generator,
        qx: i32,
        qz: i32,
        memo: &Memo,
    ) -> Option<ColumnClimateData> {
        let slot = self.column_slot(qx, qz)?;
        if let Some(col) = self.columns[slot] {
            return Some(col);
        }
        let col = generator.column_climate(qx, qz, &mut self.box_hint, memo)?;
        self.columns[slot] = Some(col);
        Some(col)
    }

    fn index(&self, [qx, qyi, qz]: [i32; 3]) -> usize {
        ((qyi * RING + (qz - self.origin[1])) * RING + (qx - self.origin[0])) as usize
    }

    /// The parameter list entry of a cell in or next to the chunk, `qyi`
    /// counted from the bottom.
    pub fn entry(&mut self, generator: &Generator, q: [i32; 3], memo: &Memo) -> u16 {
        let index = self.index(q);
        if self.entries[index] == UNKNOWN {
            self.entries[index] = self.neighbour_entry(generator, q, memo);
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
    fn neighbour_entry(&mut self, generator: &Generator, q: [i32; 3], memo: &Memo) -> u16 {
        // Most neighbour cells have no climate tie, so check the requested cell
        // directly before allocating a back-step chain.
        let (entry, tied) = if let Some(col) = self.column_data(generator, q[0], q[2], memo) {
            col.nearest_alone(q[1])
        } else {
            let hint = self.entries[self.index([
                q[0].clamp(self.origin[0] + 1, self.origin[0] + SIDE),
                q[1],
                q[2].clamp(self.origin[1] + 1, self.origin[1] + SIDE),
            ])];
            generator.biome_entry_alone(q, hint, memo)
        };
        if !tied {
            if let Some(i) = self.ring_index(q) {
                self.entries[i] = entry;
            }
            return entry;
        }
        let mut chain = vec![q];
        if let Some(before) = previous(q) {
            chain.push(before);
        } else {
            let mut last = None;
            let entry = if let Some(col) = self.column_data(generator, q[0], q[2], memo) {
                col.nearest_entry(generator.biomes(), q[1], &mut last)
            } else {
                generator.biome_entry(q, &mut last, memo)
            };
            if let Some(i) = self.ring_index(q) {
                self.entries[i] = entry;
            }
            return entry;
        }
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
            let (entry, tied) =
                if let Some(col) = self.column_data(generator, cell[0], cell[2], memo) {
                    col.nearest_alone(cell[1])
                } else {
                    // The chunk's own cell nearest this one is known, and likely
                    // near in climate too, which narrows the search.
                    let hint = self.entries[self.index([
                        cell[0].clamp(self.origin[0] + 1, self.origin[0] + SIDE),
                        cell[1],
                        cell[2].clamp(self.origin[1] + 1, self.origin[1] + SIDE),
                    ])];
                    generator.biome_entry_alone(cell, hint, memo)
                };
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
        let biomes = generator.biomes();
        let mut last = start;
        for &cell in chain.iter().rev() {
            let entry = if let Some(col) = self.column_data(generator, cell[0], cell[2], memo) {
                col.nearest_entry(biomes, cell[1], &mut last)
            } else {
                generator.biome_entry(cell, &mut last, memo)
            };
            if let Some(i) = self.ring_index(cell) {
                self.entries[i] = entry;
            }
        }
        last.expect("a cell was looked up")
    }

    /// A common biome lets every block in this zoom cell skip the jitter.
    fn shared_biome(&mut self, [bx, by, bz]: [i32; 3]) -> Option<usize> {
        let x = bx - self.origin[0];
        let z = bz - self.origin[1];
        let y = by - MIN_QY + 1;
        let index = ((y * (RING - 1) + z) * (RING - 1) + x) as usize;
        if self.shared[index] == UNKNOWN {
            let mut biome = None;
            for corner in 0..8 {
                let qx = bx + (corner >> 2);
                let qyi = (by + (corner >> 1 & 1) - MIN_QY).clamp(0, QUARTS_Y - 1);
                let qz = bz + (corner & 1);
                let entry = self.entries[self.index([qx, qyi, qz])];
                if entry == UNKNOWN {
                    // Looking up a neighbour just to skip the jitter can
                    // cost more than choosing a corner first.
                    return None;
                }
                let found = BiomeSearch::biome_of(entry) as u16;
                if *biome.get_or_insert(found) != found {
                    self.shared[index] = MIXED;
                    return None;
                }
            }
            self.shared[index] = biome.expect("at least one corner");
        }
        (self.shared[index] != MIXED).then(|| usize::from(self.shared[index]))
    }

    /// The biome at each height in one section of the block column.
    /// A zoom cell's corner jitters are reused by the blocks inside it.
    pub fn column(
        &mut self,
        generator: &Generator,
        [x, bottom, z]: [i32; 3],
        out: &mut [usize; 16],
        memo: &Memo,
    ) {
        let seed = generator.zoom_seed;
        let (bx, bz) = ((x - 2) >> 2, (z - 2) >> 2);
        let (wx, wz) = ((x - 2) & 3, (z - 2) & 3);
        let mut y = bottom - 2;
        let lowest = y >> 2;
        // A section can reach six quart layers after the zoom's offset.
        let mut jitters = [None; 6];
        let mut remaining = &mut out[..];
        while !remaining.is_empty() {
            let by = y >> 2;
            let within_y = y & 3;
            let take = ((4 - within_y) as usize).min(remaining.len());
            let (blocks, rest) = remaining.split_at_mut(take);
            if let Some(biome) = self.shared_biome([bx, by, bz]) {
                blocks.fill(biome);
            } else {
                let offset = (by - lowest) as usize;
                let make_layer = |cy| {
                    std::array::from_fn::<_, 4, _>(|c| {
                        jitter(seed, [bx + (c >> 1) as i32, cy, bz + (c & 1) as i32])
                    })
                };
                let [low, high] = &mut jitters[offset..offset + 2] else {
                    unreachable!()
                };
                let layers = [
                    low.get_or_insert_with(|| make_layer(by)),
                    high.get_or_insert_with(|| make_layer(by + 1)),
                ];
                for (i, biome) in blocks.iter_mut().enumerate() {
                    let [qx, qy, qz] = nearest(
                        [bx, by, bz],
                        [wx, within_y + i as i32, wz],
                        |[cx, cy, cz]| layers[cy as usize][(cx * 2 + cz) as usize],
                    );
                    let qyi = (qy - MIN_QY).clamp(0, QUARTS_Y - 1);
                    *biome = BiomeSearch::biome_of(self.entry(generator, [qx, qyi, qz], memo));
                }
            }
            y += take as i32;
            remaining = rest;
        }
    }

    /// The biome, as an index into [`crate::climate::NAMES`], vanilla gives
    /// the block at `x`, `y`, `z`.
    pub fn at_block(
        &mut self,
        generator: &Generator,
        x: i32,
        y: i32,
        z: i32,
        memo: &Memo,
    ) -> usize {
        let [qx, qy, qz] = zoom(generator.zoom_seed, x, y, z);
        let qyi = (qy - MIN_QY).clamp(0, QUARTS_Y - 1);
        BiomeSearch::biome_of(self.entry(generator, [qx, qyi, qz], memo))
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

/// The biome of every block of the section whose lowest corner is block
/// `origin`, from `cell`, which gives the biome of a quart cell (its y not
/// yet clamped to the dimension). The zoom reaches one cell past the section
/// on every side, so `cell` is asked about 6 by 6 by 6 cells, some of them
/// in neighbouring chunks.
pub fn zoom_section(
    seed: i64,
    origin: [i32; 3],
    mut cell: impl FnMut([i32; 3]) -> u16,
) -> crate::BlockBiomes {
    // The lowest cell the zoom can reach, measured as the zoom measures:
    // from two blocks below and behind.
    let low = origin.map(|v| (v - 2) >> 2);
    let at = |[x, y, z]: [i32; 3]| (((y - low[1]) * 6 + (z - low[2])) * 6 + (x - low[0])) as usize;
    let mut biomes = [0u16; 216];
    for (i, biome) in biomes.iter_mut().enumerate() {
        let (x, z, y) = (i % 6, i / 6 % 6, i / 36);
        *biome = cell([low[0] + x as i32, low[1] + y as i32, low[2] + z as i32]);
    }
    if biomes.iter().all(|&biome| biome == biomes[0]) {
        return crate::BlockBiomes::Uniform(biomes[0]);
    }
    // Precompute once per 5x5x5 zoom cell whether all eight corners agree,
    // and only compute corner jitters for corners touched by a mixed cell.
    let mut shared_cell = [false; 125];
    let mut need_jitter = [false; 216];
    for cy in 0..5 {
        for cz in 0..5 {
            for cx in 0..5 {
                let corner = (cy * 6 + cz) * 6 + cx;
                let first = biomes[corner];
                let shared = [1, 6, 7, 36, 37, 42, 43]
                    .iter()
                    .all(|&step| biomes[corner + step] == first);
                shared_cell[(cy * 5 + cz) * 5 + cx] = shared;
                if !shared {
                    for step in [0, 1, 6, 7, 36, 37, 42, 43] {
                        need_jitter[corner + step] = true;
                    }
                }
            }
        }
    }
    let mut jitters = [[0.0f64; 3]; 216];
    for (i, slot) in jitters.iter_mut().enumerate() {
        if need_jitter[i] {
            let (x, z, y) = (i % 6, i / 6 % 6, i / 36);
            *slot = jitter(
                seed,
                [low[0] + x as i32, low[1] + y as i32, low[2] + z as i32],
            );
        }
    }
    let mut out = Box::new([0u16; 4096]);
    // Iterate by 5x5x5 zoom cell (at most 4x4x4 blocks each). Because `origin` is a
    // multiple of 16, `(origin[axis] - 2) & 3 == 2`, so cell 0 spans local coords
    // 0..2, cells 1..4 span 4 coords each, and cell 4 spans 14..16.
    const CELL_SPAN: [(usize, usize, usize); 5] =
        [(0, 2, 2), (2, 6, 0), (6, 10, 0), (10, 14, 0), (14, 16, 0)];
    let aligned = origin.iter().all(|&v| (v & 3) == 0);
    if aligned {
        const CORNER_OFFSETS: [usize; 8] = [0, 6, 36, 42, 1, 7, 37, 43];
        const CORNER_BITS: [[f64; 3]; 8] = [
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 1.0, 0.0],
            [0.0, 1.0, 1.0],
            [1.0, 0.0, 0.0],
            [1.0, 0.0, 1.0],
            [1.0, 1.0, 0.0],
            [1.0, 1.0, 1.0],
        ];
        for (cy, &(y_lo, y_hi, wy0)) in CELL_SPAN.iter().enumerate() {
            for (cz, &(z_lo, z_hi, wz0)) in CELL_SPAN.iter().enumerate() {
                for (cx, &(x_lo, x_hi, wx0)) in CELL_SPAN.iter().enumerate() {
                    let corner = (cy * 6 + cz) * 6 + cx;
                    if shared_cell[(cy * 5 + cz) * 5 + cx] {
                        let b = biomes[corner];
                        for y in y_lo..y_hi {
                            let y_off = y << 8;
                            for z in z_lo..z_hi {
                                let row = y_off | (z << 4);
                                out[row + x_lo..row + x_hi].fill(b);
                            }
                        }
                        continue;
                    }
                    // Preload the eight corners' jitters and biomes once for the cell.
                    let mut cj = [[0.0f64; 3]; 8];
                    let mut cb = [0u16; 8];
                    for c in 0..8 {
                        let idx = corner + CORNER_OFFSETS[c];
                        cj[c] = jitters[idx];
                        cb[c] = biomes[idx];
                    }
                    for y in y_lo..y_hi {
                        let fy = ((wy0 + (y - y_lo)) as f64) * 0.25;
                        let mut dy2 = [0.0f64; 8];
                        for c in 0..8 {
                            let dy = (fy - CORNER_BITS[c][1]) + cj[c][1];
                            dy2[c] = dy * dy;
                        }
                        let y_off = y << 8;
                        for z in z_lo..z_hi {
                            let fz = ((wz0 + (z - z_lo)) as f64) * 0.25;
                            let mut dz2_dy2 = [0.0f64; 8];
                            for c in 0..8 {
                                let dz = (fz - CORNER_BITS[c][2]) + cj[c][2];
                                // Summed z first, then y, matching `nearest`.
                                dz2_dy2[c] = dz * dz + dy2[c];
                            }
                            let row = y_off | (z << 4);
                            for x in x_lo..x_hi {
                                let fx = ((wx0 + (x - x_lo)) as f64) * 0.25;
                                let mut best_d = f64::INFINITY;
                                let mut best_b = cb[0];
                                for c in 0..8 {
                                    let dx = (fx - CORNER_BITS[c][0]) + cj[c][0];
                                    let d = dz2_dy2[c] + dx * dx;
                                    if d < best_d {
                                        best_d = d;
                                        best_b = cb[c];
                                    }
                                }
                                out[row + x] = best_b;
                            }
                        }
                    }
                }
            }
        }
        return crate::BlockBiomes::Mixed(out);
    }
    for (i, biome) in out.iter_mut().enumerate() {
        let (x, z, y) = (i & 15, i >> 4 & 15, i >> 8);
        let p = [
            origin[0] + x as i32 - 2,
            origin[1] + y as i32 - 2,
            origin[2] + z as i32 - 2,
        ];
        let base = p.map(|v| v >> 2);
        let cx = (base[0] - low[0]) as usize;
        let cy = (base[1] - low[1]) as usize;
        let cz = (base[2] - low[2]) as usize;
        let corner = (cy * 6 + cz) * 6 + cx;
        *biome = if shared_cell[(cy * 5 + cz) * 5 + cx] {
            biomes[corner]
        } else {
            biomes[at(nearest(base, p.map(|v| v & 3), |bits| {
                let idx =
                    corner + (bits[1] as usize) * 36 + (bits[2] as usize) * 6 + (bits[0] as usize);
                jitters[idx]
            }))]
        };
    }
    crate::BlockBiomes::Mixed(out)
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The section shortcuts (a jitter per cell, corners that agree) give
    /// what zooming each block on its own gives.
    #[test]
    fn section_zoom_matches_the_zoom_of_each_block() {
        let seed = zoom_seed(42);
        // Cells in bands, so some zoom cells agree on all corners and some don't.
        let cell = |[x, y, z]: [i32; 3]| ((x.div_euclid(3) + 2 * y.div_euclid(2) + z) & 3) as u16;
        for origin in [[0, -64, 0], [-16, 32, 48], [160, 0, -320]] {
            let crate::BlockBiomes::Mixed(blocks) = zoom_section(seed, origin, cell) else {
                panic!("the cells are mixed")
            };
            for (i, &biome) in blocks.iter().enumerate() {
                let (x, z, y) = (i & 15, i >> 4 & 15, i >> 8);
                let at = zoom(
                    seed,
                    origin[0] + x as i32,
                    origin[1] + y as i32,
                    origin[2] + z as i32,
                );
                assert_eq!(biome, cell(at), "{origin:?} block {i}");
            }
        }
        let uniform = zoom_section(seed, [0, 0, 0], |_| 7);
        assert!(matches!(uniform, crate::BlockBiomes::Uniform(7)));
    }
}
