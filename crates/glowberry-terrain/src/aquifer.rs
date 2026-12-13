//! Aquifers: which open blocks underground hold water, lava or air.
//!
//! Worked out clean room from the Minecraft Wiki's description and from
//! vanilla treated as a black box through `tools/worldgen-harness`.
//!
//! The world is cut into cells 16 blocks wide and 12 high, each with a
//! centre at a random spot inside it. Every centre gets a fluid level and
//! kind from the noises and the surface around it. An open block takes the
//! fluid of its nearest centre, and where two centres are close to
//! equidistant and disagree, a "pressure" can wall the block in stone.

use crate::{
    density::{Graph, Memo, Mode, NodeId},
    generator::{HEIGHT, MIN_Y},
    random::{Rng, XoroshiroSeeder},
};

/// The level of a centre with no fluid at all.
const DRY: i32 = -32512;
/// Below this, the world outside aquifers is a sea of lava.
const LAVA_LEVEL: i32 = -54;

/// Cell sizes, and how far each block's grid is shifted from the world's.
const CELL_XZ: i32 = 16;
const CELL_Y: i32 = 12;
const SHIFT_XZ: i32 = 5;
const SHIFT_Y: i32 = 1;

/// The chunks, relative to a centre, whose surface height its fluid
/// depends on. The centre's own chunk comes first.
const SURFACE_CHUNKS: [[i32; 2]; 13] = [
    [0, 0],
    [-2, -1],
    [-1, -1],
    [0, -1],
    [1, -1],
    [-3, 0],
    [-2, 0],
    [-1, 0],
    [1, 0],
    [-2, 1],
    [-1, 1],
    [0, 1],
    [1, 1],
];

/// What an open block holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Substance {
    Air,
    /// The dimension's default fluid: water in the overworld.
    Fluid,
    Lava,
    /// A barrier between aquifers: the default block.
    Solid,
}

/// A body of fluid: everything below `level` is the fluid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Fluid {
    level: i32,
    lava: bool,
}

impl Fluid {
    fn outside_aquifers(sea_level: i32, y: i32) -> Self {
        // Lower sea levels move the boundary down, without changing the lava's level.
        let lava = y < sea_level.min(LAVA_LEVEL);
        Self {
            level: if lava { LAVA_LEVEL } else { sea_level },
            lava,
        }
    }

    fn at(self, y: i32) -> Substance {
        match (y < self.level, self.lava) {
            (false, _) => Substance::Air,
            (true, false) => Substance::Fluid,
            (true, true) => Substance::Lava,
        }
    }
}

/// The density functions an aquifer reads, from the noise settings.
pub struct AquiferFunctions {
    pub barrier: NodeId,
    pub floodedness: NodeId,
    pub spread: NodeId,
    pub lava: NodeId,
    pub exclusion: NodeId,
    pub surface: NodeId,
}

/// Reusable working storage for [`AquiferSampler`].
#[derive(Default)]
pub(crate) struct AquiferScratch {
    /// Cached key `(chunk_x, chunk_z, sea_level, random)` when warm.
    key: Option<(i32, i32, i32, XoroshiroSeeder)>,
    cells: Vec<Option<([i32; 3], Option<Fluid>)>>,
    uniform: Vec<Option<Option<Fluid>>>,
    surfaces: Vec<((i32, i32), i32)>,
}

/// One chunk's aquifer, remembering the centres it has worked out.
pub struct AquiferSampler<'a> {
    graph: &'a Graph,
    memo: &'a Memo,
    functions: &'a AquiferFunctions,
    random: XoroshiroSeeder,
    sea_level: i32,
    chunk: [i32; 2],
    /// The lowest cell this chunk can reach, and how many there are in x and z.
    min: [i32; 3],
    size: [usize; 2],
    /// Per cell, the centre and its fluid once worked out.
    cells: Vec<Option<([i32; 3], Option<Fluid>)>>,
    /// Per cell, as the lowest of the twelve around a block: whether all
    /// twelve hold the same fluid, once known.
    uniform: Vec<Option<Option<Fluid>>>,
    /// Surface heights by quart column.
    surfaces: Vec<((i32, i32), i32)>,
}

impl<'a> AquiferSampler<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn with_scratch(
        graph: &'a Graph,
        memo: &'a Memo,
        functions: &'a AquiferFunctions,
        random: XoroshiroSeeder,
        sea_level: i32,
        chunk_x: i32,
        chunk_z: i32,
        mut scratch: AquiferScratch,
    ) -> Self {
        let grid = |v: i32, shift: i32, cell: i32| (v - shift).div_euclid(cell);
        let min = [
            grid(chunk_x * 16, SHIFT_XZ, CELL_XZ),
            grid(MIN_Y, -SHIFT_Y, CELL_Y) - 1,
            grid(chunk_z * 16, SHIFT_XZ, CELL_XZ),
        ];
        let max = [
            grid(chunk_x * 16 + 15, SHIFT_XZ, CELL_XZ) + 1,
            grid(MIN_Y + HEIGHT - 1, -SHIFT_Y, CELL_Y) + 1,
            grid(chunk_z * 16 + 15, SHIFT_XZ, CELL_XZ) + 1,
        ];
        let size = [
            (max[0] - min[0] + 1) as usize,
            (max[2] - min[2] + 1) as usize,
        ];
        let count = size[0] * size[1] * (max[1] - min[1] + 1) as usize;
        let key = (chunk_x, chunk_z, sea_level, random);
        if scratch.key != Some(key) || scratch.cells.len() != count {
            scratch.cells.clear();
            scratch.cells.resize(count, None);
            scratch.uniform.clear();
            scratch.uniform.resize(count, None);
            scratch.surfaces.clear();
        }
        Self {
            graph,
            memo,
            functions,
            random,
            sea_level,
            chunk: [chunk_x, chunk_z],
            min,
            size,
            cells: scratch.cells,
            uniform: scratch.uniform,
            surfaces: scratch.surfaces,
        }
    }

    pub(crate) fn into_scratch(self) -> AquiferScratch {
        AquiferScratch {
            key: Some((self.chunk[0], self.chunk[1], self.sea_level, self.random)),
            cells: self.cells,
            uniform: self.uniform,
            surfaces: self.surfaces,
        }
    }

    fn sample(&self, id: NodeId, p: [i32; 3]) -> f32 {
        self.graph.sample_with(id, p, Mode::Point, self.memo)
    }

    /// What the block holds, and whether it needs a fluid update after generation.
    pub fn substance(&mut self, p: [i32; 3], density: f32) -> (Substance, bool) {
        let [x, y, z] = p;
        if let Some(substance) = self.without_centres(y, density) {
            return (substance, false);
        }
        let base = [
            (x - SHIFT_XZ).div_euclid(CELL_XZ),
            (y + SHIFT_Y).div_euclid(CELL_Y) - 1,
            (z - SHIFT_XZ).div_euclid(CELL_XZ),
        ];
        let origin = self.index(base);
        match self.uniform(base, origin) {
            Some(fluid) if !self.meets_lava_floor(y, fluid.at(y)) => (fluid.at(y), false),
            _ => self.between_centres(p, density, origin),
        }
    }

    /// Highest y below which open blocks outside aquifers are always lava.
    #[inline(always)]
    pub(crate) fn lava_floor(&self) -> i32 {
        LAVA_LEVEL.min(self.sea_level)
    }

    /// As [`Self::substance`] for one column. The fill pass's aquifer cells
    /// change only once per vertical slab, so look them up once per slab.
    pub fn column(&mut self, x: i32, z: i32) -> impl FnMut(i32, f32) -> (Substance, bool) + '_ {
        let gx = (x - SHIFT_XZ).div_euclid(CELL_XZ);
        let gz = (z - SHIFT_XZ).div_euclid(CELL_XZ);
        let mut slab = MIN_Y..MIN_Y;
        let mut origin = 0;
        let mut uniform = None;
        let mut slab_cells: Option<[(i32, i32, Fluid); 12]> = None;
        move |y, density| {
            if let Some(substance) = self.without_centres(y, density) {
                return (substance, false);
            }
            if !slab.contains(&y) {
                let gy = (y + SHIFT_Y).div_euclid(CELL_Y);
                let bottom = gy * CELL_Y - SHIFT_Y;
                slab = bottom..bottom + CELL_Y;
                let base = [gx, gy - 1, gz];
                origin = self.index(base);
                uniform = self.uniform(base, origin);
                slab_cells = None;
            }
            match uniform {
                Some(fluid) if !self.meets_lava_floor(y, fluid.at(y)) => (fluid.at(y), false),
                _ => {
                    let cells = *slab_cells.get_or_insert_with(|| self.gather_slab(origin, x, z));
                    self.between_slab_centres([x, y, z], density, &cells)
                }
            }
        }
    }

    /// Lowest multiple of 8 at or above `min_y_clear.max(self.sea_level)` (and
    /// at most `MIN_Y + HEIGHT`) such that every aquifer slab in this chunk at
    /// or above that height is uniform air with no fluid updates.
    pub(crate) fn chunk_sky_y(&mut self, min_y_clear: i32) -> i32 {
        let top = MIN_Y + HEIGHT;
        let base_clear = min_y_clear.max(self.sea_level);
        // Round up to a multiple of 8 relative to MIN_Y.
        let y_clear = MIN_Y + (base_clear - MIN_Y + 7).div_euclid(8) * 8;
        if y_clear >= top {
            return top;
        }
        let gx_end = self.min[0] + self.size[0] as i32 - 1;
        let gz_end = self.min[2] + self.size[1] as i32 - 1;
        let gy_top = (top - 1 + SHIFT_Y).div_euclid(CELL_Y);
        let gy_min = (y_clear + SHIFT_Y).div_euclid(CELL_Y);
        let lava_floor = LAVA_LEVEL.min(self.sea_level);

        for gy in (gy_min..=gy_top).rev() {
            let slab_bottom = (gy * CELL_Y - SHIFT_Y).max(y_clear);
            let mut ok = slab_bottom > lava_floor;
            if ok {
                'bases: for gx in self.min[0]..gx_end {
                    for gz in self.min[2]..gz_end {
                        let base = [gx, gy - 1, gz];
                        let origin = self.index(base);
                        match self.uniform(base, origin) {
                            Some(fluid) if !fluid.lava && fluid.level <= slab_bottom => {}
                            _ => {
                                ok = false;
                                break 'bases;
                            }
                        }
                    }
                }
            }
            if !ok {
                let above = (gy + 1) * CELL_Y - SHIFT_Y;
                let aligned = MIN_Y + (above - MIN_Y + 7).div_euclid(8) * 8;
                return aligned.max(y_clear).min(top);
            }
        }
        y_clear
    }

    /// Single-column version of [`Self::chunk_sky_y`] for `base_height_with`.
    pub(crate) fn column_sky_y(&mut self, x: i32, z: i32, min_y_clear: i32) -> i32 {
        let top = MIN_Y + HEIGHT;
        let base_clear = min_y_clear.max(self.sea_level);
        let y_clear = MIN_Y + (base_clear - MIN_Y + 7).div_euclid(8) * 8;
        if y_clear >= top {
            return top;
        }
        let gx = (x - SHIFT_XZ).div_euclid(CELL_XZ);
        let gz = (z - SHIFT_XZ).div_euclid(CELL_XZ);
        let gy_top = (top - 1 + SHIFT_Y).div_euclid(CELL_Y);
        let gy_min = (y_clear + SHIFT_Y).div_euclid(CELL_Y);
        let lava_floor = LAVA_LEVEL.min(self.sea_level);

        for gy in (gy_min..=gy_top).rev() {
            let slab_bottom = (gy * CELL_Y - SHIFT_Y).max(y_clear);
            let base = [gx, gy - 1, gz];
            let origin = self.index(base);
            let ok = slab_bottom > lava_floor
                && matches!(
                    self.uniform(base, origin),
                    Some(fluid) if !fluid.lava && fluid.level <= slab_bottom
                );
            if !ok {
                let above = (gy + 1) * CELL_Y - SHIFT_Y;
                let aligned = MIN_Y + (above - MIN_Y + 7).div_euclid(8) * 8;
                return aligned.max(y_clear).min(top);
            }
        }
        y_clear
    }

    /// Stateful checker for one `(x, z)` column that reports whether a block
    /// known to have `density <= 0.0` still needs the exact negative density
    /// magnitude (non-uniform aquifer slab or lava-floor boundary).
    pub(crate) fn needs_negative_density(
        &mut self,
        x: i32,
        z: i32,
    ) -> impl FnMut(i32) -> bool + '_ {
        let gx = (x - SHIFT_XZ).div_euclid(CELL_XZ);
        let gz = (z - SHIFT_XZ).div_euclid(CELL_XZ);
        let lava_floor = LAVA_LEVEL.min(self.sea_level);
        let mut slab = MIN_Y..MIN_Y;
        let mut non_uniform = false;
        move |y| {
            if y < lava_floor {
                return false;
            }
            if y == lava_floor {
                return true;
            }
            if !slab.contains(&y) {
                let gy = (y + SHIFT_Y).div_euclid(CELL_Y);
                let bottom = gy * CELL_Y - SHIFT_Y;
                slab = bottom..bottom + CELL_Y;
                let base = [gx, gy - 1, gz];
                let origin = self.index(base);
                non_uniform = self.uniform(base, origin).is_none();
            }
            non_uniform
        }
    }

    /// Collects the twelve neighbouring centres' horizontal squared distance, y
    /// and fluid for a fixed `(x, z)` column slab. `uniform` has already
    /// populated every centre and fluid in the slab.
    fn gather_slab(&self, origin: usize, x: i32, z: i32) -> [(i32, i32, Fluid); 12] {
        let stride_z = self.size[0];
        let stride_y = stride_z * self.size[1];
        let mut out = [(
            0,
            0,
            Fluid {
                level: 0,
                lava: false,
            },
        ); 12];
        let mut k = 0;
        for dx in 0..2 {
            for dy in 0..3 {
                for dz in 0..2 {
                    let index = origin + dx + dy * stride_y + dz * stride_z;
                    let ([cx, cy, cz], fluid) = self.cells[index].expect("uniform found centre");
                    let ddx = cx - x;
                    let ddz = cz - z;
                    out[k] = (
                        ddx * ddx + ddz * ddz,
                        cy,
                        fluid.expect("uniform found fluid"),
                    );
                    k += 1;
                }
            }
        }
        out
    }

    fn between_slab_centres(
        &self,
        p: [i32; 3],
        density: f32,
        cells: &[(i32, i32, Fluid); 12],
    ) -> (Substance, bool) {
        let y = p[1];
        // Pack `(distance, 15 - i)` into a unique u64 key so a later cell in
        // x, y, z order has a strictly smaller key on distance ties. Find the
        // two nearest cells branchlessly first; only scan for the 3rd and 4th
        // when wall pressure can actually activate (`d2 - d1 < 25`).
        let mut keys = [0u64; 12];
        let mut k0 = u64::MAX;
        let mut k1 = u64::MAX;
        for (i, &(horiz, cy, _)) in cells.iter().enumerate() {
            let dy = cy - y;
            let distance = (horiz + dy * dy) as u64;
            let key = (distance << 4) | (15 - i as u64);
            keys[i] = key;
            if key < k0 {
                k1 = k0;
                k0 = key;
            } else if key < k1 {
                k1 = key;
            }
        }
        let d1 = (k0 >> 4) as i32;
        let c1 = (15 - (k0 & 15)) as usize;
        let d2 = (k1 >> 4) as i32;
        let c2 = (15 - (k1 & 15)) as usize;
        let first = cells[c1].2;
        let substance = first.at(y);
        const UPDATE_DISTANCE: i32 = 44;
        if d2 - d1 >= 25 {
            let update = d2 - d1 <= UPDATE_DISTANCE && first != cells[c2].2;
            return (substance, update);
        }
        let similar12 = similarity(d1, d2);
        if self.meets_lava_floor(y, substance) {
            return (Substance::Fluid, true);
        }
        let mut barrier = None;
        let density = f64::from(density);
        let second = cells[c2].2;
        let mut walled = |a: Fluid, b: Fluid, weight: f64| {
            let pressure = self.pressure(p, &mut barrier, a, b);
            density + weight * pressure > 0.0
        };
        if walled(first, second, similar12) {
            return (Substance::Solid, false);
        }
        let mut k2 = u64::MAX;
        let mut k3 = u64::MAX;
        for &key in &keys {
            if key > k1 {
                if key < k2 {
                    k3 = k2;
                    k2 = key;
                } else if key < k3 {
                    k3 = key;
                }
            }
        }
        let d3 = (k2 >> 4) as i32;
        let c3 = (15 - (k2 & 15)) as usize;
        let d4 = (k3 >> 4) as i32;
        let c4 = (15 - (k3 & 15)) as usize;
        let third = cells[c3].2;
        let similar13 = similarity(d1, d3);
        if similar13 > 0.0 && walled(first, third, similar12 * similar13) {
            return (Substance::Solid, false);
        }
        let similar23 = similarity(d2, d3);
        if similar23 > 0.0 && walled(second, third, similar12 * similar23) {
            return (Substance::Solid, false);
        }
        let update = first != second
            || (d3 - d2 <= UPDATE_DISTANCE && second != third)
            || (d4 - d1 <= UPDATE_DISTANCE && first != cells[c4].2);
        (substance, update)
    }

    #[inline]
    fn without_centres(&self, y: i32, density: f32) -> Option<Substance> {
        if density > 0.0 {
            Some(Substance::Solid)
        } else if y < LAVA_LEVEL.min(self.sea_level) {
            Some(Substance::Lava)
        } else {
            None
        }
    }

    /// The closest centres still decide whether water meets the lava.
    fn meets_lava_floor(&self, y: i32, substance: Substance) -> bool {
        y == LAVA_LEVEL.min(self.sea_level) && substance == Substance::Fluid
    }

    fn between_centres(&mut self, p: [i32; 3], density: f32, origin: usize) -> (Substance, bool) {
        let [x, y, z] = p;
        // The four nearest of the twelve centres around the block. On a
        // tie the later cell, in x then y then z order, counts as nearer.
        let stride_z = self.size[0];
        let stride_y = stride_z * self.size[1];
        let mut nearest = [(i32::MAX, 0); 4];
        for dx in 0..2 {
            for dy in 0..3 {
                for dz in 0..2 {
                    let index = origin + dx + dy * stride_y + dz * stride_z;
                    // The uniform check has already found these centres.
                    let ([cx, cy, cz], _) = self.cells[index].unwrap();
                    let (dx, dy, dz) = (cx - x, cy - y, cz - z);
                    let distance = dx * dx + dy * dy + dz * dz;
                    let candidate = (distance, index);
                    let [n0, n1, n2, _] = nearest;
                    if distance <= n0.0 {
                        nearest = [candidate, n0, n1, n2];
                    } else if distance <= n1.0 {
                        nearest = [n0, candidate, n1, n2];
                    } else if distance <= n2.0 {
                        nearest = [n0, n1, candidate, n2];
                    } else if distance <= nearest[3].0 {
                        nearest[3] = candidate;
                    }
                }
            }
        }
        let [(d1, c1), (d2, c2), (d3, c3), (d4, c4)] = nearest;
        let first = self.fluid(c1);
        let substance = first.at(y);
        let similar12 = similarity(d1, d2);
        // An open block near the edge between two different aquifers
        // needs a fluid update once the surrounding terrain is ready.
        const UPDATE_DISTANCE: i32 = 44;
        if similar12 <= 0.0 {
            let update = d2 - d1 <= UPDATE_DISTANCE && first != self.fluid(c2);
            return (substance, update);
        }
        // Water directly over the global lava does not get walled in by
        // another centre's pressure. The fluid update resolves the contact.
        if self.meets_lava_floor(y, substance) {
            return (Substance::Fluid, true);
        }
        let mut barrier = None;
        let density = f64::from(density);
        let second = self.fluid(c2);
        let mut walled = |this: &mut Self, a: Fluid, b: Fluid, weight: f64| {
            let pressure = this.pressure(p, &mut barrier, a, b);
            density + weight * pressure > 0.0
        };
        if walled(self, first, second, similar12) {
            return (Substance::Solid, false);
        }
        let third = self.fluid(c3);
        let similar13 = similarity(d1, d3);
        if similar13 > 0.0 && walled(self, first, third, similar12 * similar13) {
            return (Substance::Solid, false);
        }
        let similar23 = similarity(d2, d3);
        if similar23 > 0.0 && walled(self, second, third, similar12 * similar23) {
            return (Substance::Solid, false);
        }
        let update = first != second
            || (d3 - d2 <= UPDATE_DISTANCE && second != third)
            || (d4 - d1 <= UPDATE_DISTANCE && first != self.fluid(c4));
        (substance, update)
    }

    /// The fluid all twelve cells from `base` hold, if they agree. With no
    /// wall pressure, there is then no need to find the nearest centre.
    fn uniform(&mut self, base: [i32; 3], index: usize) -> Option<Fluid> {
        if let Some(known) = self.uniform[index] {
            return known;
        }
        let mut agreed = None;
        let mut all = true;
        for gx in base[0]..base[0] + 2 {
            for gy in base[1]..base[1] + 3 {
                for gz in base[2]..base[2] + 2 {
                    let cell = self.index([gx, gy, gz]);
                    self.centre(cell, [gx, gy, gz]);
                    let fluid = self.fluid(cell);
                    all &= *agreed.get_or_insert(fluid) == fluid;
                }
            }
        }
        let known = agreed.filter(|_| all);
        self.uniform[index] = Some(known);
        known
    }

    fn index(&self, [gx, gy, gz]: [i32; 3]) -> usize {
        let x = (gx - self.min[0]) as usize;
        let y = (gy - self.min[1]) as usize;
        let z = (gz - self.min[2]) as usize;
        (y * self.size[1] + z) * self.size[0] + x
    }

    fn centre(&mut self, index: usize, [gx, gy, gz]: [i32; 3]) -> [i32; 3] {
        if let Some((c, _)) = self.cells[index] {
            return c;
        }
        let mut r = self.random.at(gx, gy, gz);
        let c = [
            gx * CELL_XZ + r.next_int_below(10),
            gy * CELL_Y + r.next_int_below(9),
            gz * CELL_XZ + r.next_int_below(10),
        ];
        self.cells[index] = Some((c, None));
        c
    }

    fn fluid(&mut self, index: usize) -> Fluid {
        let (c, fluid) = self.cells[index].expect("centre worked out first");
        fluid.unwrap_or_else(|| {
            let fluid = self.centre_fluid(c);
            self.cells[index] = Some((c, Some(fluid)));
            fluid
        })
    }

    /// The surface height used for the quart column holding `x`, `z`.
    fn surface(&mut self, x: i32, z: i32) -> i32 {
        let key = (x & !3, z & !3);
        if let Some(&(_, s)) = self.surfaces.iter().find(|(k, _)| *k == key) {
            return s;
        }
        let s = self.sample(self.functions.surface, [key.0, 0, key.1]) as i32;
        self.surfaces.push((key, s));
        s
    }

    /// The fluid of the centre at `c`.
    fn centre_fluid(&mut self, [x, y, z]: [i32; 3]) -> Fluid {
        let global = Fluid::outside_aquifers(self.sea_level, y);
        let mut lowest = i32::MAX;
        let mut own = 0;
        for (i, [dx, dz]) in SURFACE_CHUNKS.into_iter().enumerate() {
            let surface = self.surface(x + dx * 16, z + dz * 16) + 8;
            if i == 0 {
                own = surface;
                // The whole cell is above ground.
                if y - 12 > surface {
                    return global;
                }
            }
            // The cell reaches up into the sea.
            if surface < self.sea_level && y + 12 > surface {
                return global;
            }
            lowest = lowest.min(surface);
        }
        let dry = Fluid {
            level: DRY,
            lava: global.lava,
        };
        if self.sample(self.functions.exclusion, [x, y, z]) > 0.0 {
            return dry;
        }
        // Under the sea floor, cells flood easily; deep down or inland,
        // rarely.
        let depth = if own >= self.sea_level {
            1.0
        } else {
            (f64::from(lowest - y) / 64.0).clamp(0.0, 1.0)
        };
        let flood = f64::from(
            self.sample(self.functions.floodedness, [x, y, z])
                .clamp(-1.0, 1.0),
        );
        if flood > lerp(depth, -0.3, 0.8) {
            return global;
        }
        if flood <= lerp(depth, -0.8, 0.4) {
            return dry;
        }
        // Partly flooded: a level near the middle of this 40 block band.
        let band = y.div_euclid(40);
        let spread = self.sample(
            self.functions.spread,
            [x.div_euclid(16), band, z.div_euclid(16)],
        );
        let offset = (f64::from(spread) * 10.0 / 3.0).floor() as i32 * 3;
        let level = (band * 40 + 20 + offset).min(lowest - 8);
        let lava = global.lava
            || (level <= -10
                && self
                    .sample(
                        self.functions.lava,
                        [x.div_euclid(64), band, z.div_euclid(64)],
                    )
                    .abs()
                    > 0.3);
        Fluid { level, lava }
    }

    /// How strongly the block at `p` is walled off between two bodies of
    /// fluid: positive between their levels, falling away above and below.
    /// `barrier` holds the barrier noise once sampled.
    fn pressure(&self, p: [i32; 3], barrier: &mut Option<f64>, a: Fluid, b: Fluid) -> f64 {
        let y = p[1];
        let (at_a, at_b) = (a.at(y), b.at(y));
        // Water never touches lava.
        if matches!(
            (at_a, at_b),
            (Substance::Fluid, Substance::Lava) | (Substance::Lava, Substance::Fluid)
        ) {
            return 2.0;
        }
        if a.level == b.level {
            return 0.0;
        }
        let middle = f64::from(a.level + b.level) / 2.0;
        let half_gap = f64::from((a.level - b.level).abs()) / 2.0;
        let above = f64::from(y) + 0.5 - middle;
        let inside = half_gap - above.abs();
        let base = if above > 0.0 {
            if inside > 0.0 {
                inside / 1.5
            } else {
                inside / 2.5
            }
        } else {
            let lifted = 3.0 + inside;
            if lifted > 0.0 {
                lifted / 3.0
            } else {
                lifted / 10.0
            }
        };
        if base > -2.0 && base < 2.0 {
            let noise =
                *barrier.get_or_insert_with(|| f64::from(self.sample(self.functions.barrier, p)));
            2.0 * (base + noise)
        } else {
            2.0 * base
        }
    }
}

/// How close to equidistant two squared distances are: 1 when equal, 0 or
/// below once they differ by 25 or more.
fn similarity(nearer: i32, further: i32) -> f64 {
    1.0 - (further - nearer) as f64 / 25.0
}

fn lerp(t: f64, a: f64, b: f64) -> f64 {
    a + t * (b - a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fluid_picker_matches_vanilla() {
        let Some(text) = crate::test_util::reference("fluids.txt") else {
            return;
        };
        for line in text.lines() {
            let (input, expected) = line.split_once(" : ").unwrap();
            let mut fields = input.split_whitespace();
            let sea = fields.next().unwrap().parse().unwrap();
            let y = fields.nth(1).unwrap().parse().unwrap();
            let (level, kind) = expected.split_once(' ').unwrap();
            let fluid = Fluid::outside_aquifers(sea, y);
            assert_eq!(fluid.level, level.parse::<i32>().unwrap(), "{line}");
            assert_eq!(
                if fluid.lava {
                    "minecraft:lava"
                } else {
                    "minecraft:water"
                },
                kind,
                "{line}"
            );
        }
    }
}
