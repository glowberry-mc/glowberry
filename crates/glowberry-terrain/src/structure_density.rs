//! Density adjustments around structure pieces and their junctions, fitted
//! to samples of vanilla's density function on synthetic boxes and points.

use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Adjustment {
    Thin,
    Box,
    Bury,
    Encapsulate,
}

/// The parts near one chunk. Templates and pieces stay in the structure
/// crate, and a chunk with no adjustments needs no scratch column.
pub struct StructureDensity {
    pieces: Vec<Piece>,
    junctions: Vec<[i32; 3]>,
    min_y: i32,
    max_y: i32,
}

impl Default for StructureDensity {
    fn default() -> Self {
        Self {
            pieces: Vec::new(),
            junctions: Vec::new(),
            min_y: i32::MAX,
            max_y: i32::MIN,
        }
    }
}

struct Piece {
    min: [i32; 3],
    max: [i32; 3],
    floor: i32,
    adjustment: Adjustment,
}

const REACH: i32 = 12;
const LAST: i32 = REACH - 1;
const LAST_SQUARE: usize = (REACH * REACH * 2 + REACH * LAST) as usize;
static GAUSSIAN: LazyLock<[f32; LAST_SQUARE + 1]> = LazyLock::new(|| {
    std::array::from_fn(|distance| (-(distance as f64 + 0.25) / 16.0).exp() as f32)
});
const MAX_LATERAL: usize = (REACH * REACH * 2) as usize;
const BEARD_SPAN: usize = (REACH + LAST + 1) as usize;
static BEARD_THIN: LazyLock<Box<[[f32; BEARD_SPAN]; MAX_LATERAL + 1]>> = LazyLock::new(|| {
    let mut table = vec![[0.0f32; BEARD_SPAN]; MAX_LATERAL + 1];
    for (lateral, row) in table.iter_mut().enumerate() {
        for (i, slot) in row.iter_mut().enumerate() {
            let d = i as i32 - REACH;
            *slot = beard(lateral as i32, d, d);
        }
    }
    table.into_boxed_slice().try_into().unwrap()
});

impl StructureDensity {
    pub fn add_piece(&mut self, min: [i32; 3], max: [i32; 3], floor: i32, adjustment: Adjustment) {
        let (from, to) = match adjustment {
            Adjustment::Thin | Adjustment::Bury => (floor - REACH, floor + LAST),
            Adjustment::Box => (floor - LAST, max[1] + LAST),
            Adjustment::Encapsulate => (min[1] - LAST, max[1] + LAST),
        };
        self.min_y = self.min_y.min(from);
        self.max_y = self.max_y.max(to);
        self.pieces.push(Piece {
            min,
            max,
            floor,
            adjustment,
        });
    }

    pub fn add_junction(&mut self, position: [i32; 3]) {
        self.min_y = self.min_y.min(position[1] - REACH);
        self.max_y = self.max_y.max(position[1] + LAST);
        self.junctions.push(position);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.pieces.is_empty() && self.junctions.is_empty()
    }

    /// Highest world y any piece or junction in this chunk can adjust.
    #[inline]
    pub(crate) fn max_y(&self) -> i32 {
        self.max_y
    }

    /// Computes this chunk's structure density adjustment into `blend` for the
    /// column `(x, z)` starting at `bottom`, returning the inclusive index
    /// span `[lo, hi]` touched (or `None` when no piece or junction reaches it).
    /// Only entries within `lo..=hi` are written; callers must pass a zeroed
    /// slice or clear `lo..=hi` afterwards.
    pub(crate) fn sample_column_into(
        &self,
        x: i32,
        z: i32,
        bottom: i32,
        blend: &mut [f32],
    ) -> Option<(usize, usize)> {
        if blend.is_empty() {
            return None;
        }
        let top = bottom + blend.len() as i32 - 1;
        if self.max_y < bottom || self.min_y > top {
            return None;
        }
        let mut touched_lo = usize::MAX;
        let mut touched_hi = 0usize;
        let mut mark = |lo: usize, hi: usize| {
            touched_lo = touched_lo.min(lo);
            touched_hi = touched_hi.max(hi);
        };
        for piece in &self.pieces {
            let dx = outside(x, piece.min[0], piece.max[0]);
            let dz = outside(z, piece.min[2], piece.max[2]);
            if dx > LAST || dz > LAST {
                continue;
            }
            let lateral = dx * dx + dz * dz;
            let (from, to) = match piece.adjustment {
                Adjustment::Thin | Adjustment::Bury => (piece.floor - REACH, piece.floor + LAST),
                Adjustment::Box => (piece.floor - LAST, piece.max[1] + LAST),
                Adjustment::Encapsulate => (piece.min[1] - LAST, piece.max[1] + LAST),
            };
            let lo_y = from.max(bottom);
            let hi_y = to.min(top);
            if lo_y > hi_y {
                continue;
            }
            let lo = (lo_y - bottom) as usize;
            let hi = (hi_y - bottom) as usize;
            mark(lo, hi);
            match piece.adjustment {
                Adjustment::Thin => {
                    let row = &BEARD_THIN[lateral as usize];
                    for (slot, y) in blend[lo..=hi].iter_mut().zip(lo_y..=hi_y) {
                        *slot += row[(y - piece.floor + REACH) as usize] * 0.8;
                    }
                }
                Adjustment::Box => {
                    for (slot, y) in blend[lo..=hi].iter_mut().zip(lo_y..=hi_y) {
                        let above_floor = y - piece.floor;
                        let distance = outside(y, piece.floor, piece.max[1]);
                        *slot += beard(lateral, distance, above_floor) * 0.8;
                    }
                }
                Adjustment::Bury => {
                    for (slot, y) in blend[lo..=hi].iter_mut().zip(lo_y..=hi_y) {
                        let above_floor = y - piece.floor;
                        *slot += fade(lateral, above_floor as f32 * 0.5, 6.0);
                    }
                }
                Adjustment::Encapsulate => {
                    for (slot, y) in blend[lo..=hi].iter_mut().zip(lo_y..=hi_y) {
                        let distance = outside(y, piece.min[1], piece.max[1]);
                        *slot += fade(lateral, distance as f32, REACH as f32) * 0.8;
                    }
                }
            }
        }
        for &[jx, jy, jz] in &self.junctions {
            let (dx, dz) = (x - jx, z - jz);
            if !(-REACH..=LAST).contains(&dx) || !(-REACH..=LAST).contains(&dz) {
                continue;
            }
            let lo_y = (jy - REACH).max(bottom);
            let hi_y = (jy + LAST).min(top);
            if lo_y > hi_y {
                continue;
            }
            let lo = (lo_y - bottom) as usize;
            let hi = (hi_y - bottom) as usize;
            mark(lo, hi);
            let row = &BEARD_THIN[(dx * dx + dz * dz) as usize];
            for (slot, y) in blend[lo..=hi].iter_mut().zip(lo_y..=hi_y) {
                *slot += row[(y - jy + REACH) as usize] * 0.4;
            }
        }
        (touched_lo <= touched_hi).then_some((touched_lo, touched_hi))
    }

    /// Adds to a column of densities running up from `bottom`, at most
    /// the overworld's height of them.
    pub(crate) fn add_column(&self, x: i32, z: i32, bottom: i32, densities: &mut [f32]) {
        let mut blend = [0.0; crate::column::LEN];
        let blend = &mut blend[..densities.len()];
        if let Some((lo, hi)) = self.sample_column_into(x, z, bottom, blend) {
            for (density, &adjustment) in densities[lo..=hi].iter_mut().zip(&blend[lo..=hi]) {
                *density += adjustment;
            }
        }
    }
}

fn outside(value: i32, near: i32, far: i32) -> i32 {
    (near - value).max(value - far).max(0)
}

fn fade(lateral: i32, vertical: f32, reach: f32) -> f32 {
    1.0 - ((lateral as f32 + vertical * vertical).sqrt() / reach).min(1.0)
}

/// The vertical pull towards the ground, attenuated by a Gaussian.
fn beard(lateral: i32, distance_y: i32, above_floor: i32) -> f32 {
    let y = f64::from(above_floor) + 0.5;
    let distance = (f64::from(lateral) + y * y) / 2.0;
    // One iteration of fast inverse square root, with the rounding observed
    // in the probe's samples. The Gaussian uses the distance to the box.
    let estimate = f64::from_bits(0x5FE6_EB50_C7B5_37AA - (distance.to_bits() >> 1));
    let inverse = (estimate * (1.5 - distance * 0.5 * estimate * estimate)) as f32;
    let gaussian = GAUSSIAN[(lateral + distance_y * (distance_y + 1)) as usize];
    (-0.5 * y) as f32 * inverse * gaussian
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structure_density_matches_vanilla() {
        let Some(directory) = std::env::var_os("GLOWBERRY_STRUCTURE_PROBE") else {
            return;
        };
        let path = std::path::PathBuf::from(directory).join("density.txt");
        let Ok(text) = std::fs::read_to_string(path) else {
            return;
        };
        let modes = [
            ("BEARD_THIN", Adjustment::Thin),
            ("BEARD_BOX", Adjustment::Box),
            ("BURY", Adjustment::Bury),
            ("ENCAPSULATE", Adjustment::Encapsulate),
        ];
        let mut pieces: std::collections::BTreeMap<_, _> = modes
            .into_iter()
            .map(|(name, mode)| {
                let mut density = StructureDensity::default();
                density.add_piece([0, 0, 0], [3, 5, 4], 2, mode);
                (name, density)
            })
            .collect();
        let mut junction = StructureDensity::default();
        junction.add_junction([0, 2, 0]);
        pieces.insert("junction", junction);
        let mut sampled = 0;
        for line in text.lines() {
            let fields: Vec<_> = line.split_whitespace().collect();
            let Some(density) = fields.first().and_then(|name| pieces.get(name)) else {
                continue;
            };
            let [x, y, z] = std::array::from_fn(|axis| fields[axis + 1].parse().unwrap());
            let mut column = [0.0];
            density.add_column(x, z, y, &mut column);
            assert_eq!(column[0], fields[4].parse::<f32>().unwrap(), "{line}");
            sampled += 1;
        }
        assert!(sampled > 30_000);
    }
}
