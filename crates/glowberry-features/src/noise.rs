//! Two-dimensional simplex noise, as features read it to vary how many
//! plants a patch gets.
//!
//! The algorithm is the public one (Perlin's simplex grid, as Gustavson
//! describes it). What is vanilla's, and was matched against the probe's
//! `simplex` dump: the permutation is shuffled from a legacy random after
//! three offset draws, sums are done in `f64` and rounded to `f32` once,
//! and the biome info noise leaves its offsets unused.

use std::sync::OnceLock;

use crate::random::CarverRandom;

/// The twelve edge directions of a cube; 2D noise uses their x and y.
const GRADIENTS: [[f64; 2]; 12] = [
    [1.0, 1.0],
    [-1.0, 1.0],
    [1.0, -1.0],
    [-1.0, -1.0],
    [1.0, 0.0],
    [-1.0, 0.0],
    [1.0, 0.0],
    [-1.0, 0.0],
    [0.0, 1.0],
    [0.0, -1.0],
    [0.0, 1.0],
    [0.0, -1.0],
];

pub struct Simplex {
    permutation: [u8; 256],
    /// Added to the input when the noise uses them.
    offset: Option<[f64; 2]>,
}

impl Simplex {
    /// Builds the noise from `random`, as vanilla's constructor draws.
    pub fn new(random: &mut CarverRandom, use_offset: bool) -> Self {
        let offset = [
            random.next_f64() * 256.0,
            random.next_f64() * 256.0,
            random.next_f64() * 256.0,
        ];
        let mut permutation: [u8; 256] = std::array::from_fn(|i| i as u8);
        for i in 0..256 {
            let j = random.below(256 - i as i32) as usize + i;
            permutation.swap(i, j);
        }
        Self {
            permutation,
            offset: use_offset.then_some([offset[0], offset[1]]),
        }
    }

    fn permute(&self, i: i32) -> i32 {
        i32::from(self.permutation[(i & 255) as usize])
    }

    pub fn get(&self, x: f64, y: f64) -> f32 {
        let [x, y] = match self.offset {
            Some([ox, oy]) => [x + ox, y + oy],
            None => [x, y],
        };
        let skew = 0.5 * (3.0_f64.sqrt() - 1.0);
        let unskew = (3.0 - 3.0_f64.sqrt()) / 6.0;
        let s = (x + y) * skew;
        let i = (x + s).floor() as i32;
        let j = (y + s).floor() as i32;
        let t = f64::from(i.wrapping_add(j)) * unskew;
        let x0 = x - (f64::from(i) - t);
        let y0 = y - (f64::from(j) - t);
        let (i1, j1) = if x0 > y0 { (1, 0) } else { (0, 1) };
        let corners = [
            (x0, y0, 0, 0),
            (
                x0 - f64::from(i1) + unskew,
                y0 - f64::from(j1) + unskew,
                i1,
                j1,
            ),
            (x0 - 1.0 + 2.0 * unskew, y0 - 1.0 + 2.0 * unskew, 1, 1),
        ];
        let (ii, jj) = (i & 255, j & 255);
        let mut total = 0.0;
        for (dx, dy, ci, cj) in corners {
            let gradient = self.permute(ii + ci + self.permute(jj + cj)) % 12;
            let falloff = 0.5 - dx * dx - dy * dy;
            if falloff >= 0.0 {
                let [gx, gy] = GRADIENTS[gradient as usize];
                let falloff = falloff * falloff;
                total += falloff * falloff * (gx * dx + gy * dy);
            }
        }
        (70.0 * total) as f32
    }
}

/// The noise placements and providers read to vary plant patches across a
/// world: the same in every world.
pub fn biome_info() -> &'static Simplex {
    static NOISE: OnceLock<Simplex> = OnceLock::new();
    NOISE.get_or_init(|| Simplex::new(&mut CarverRandom::new(2345), false))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every value of a `simplex` dump, bit for bit.
    #[test]
    fn matches_vanilla() {
        let Ok(dir) = std::env::var("GLOWBERRY_FEATURE_PROBE") else {
            return;
        };
        let text = std::fs::read_to_string(format!("{dir}/simplex.txt")).unwrap();
        let mut noises = std::collections::HashMap::new();
        let mut checked = 0;
        for line in text.lines() {
            if !line.starts_with("value ") && !line.starts_with("info ") {
                continue;
            }
            let (input, output) = line.split_once(" : ").unwrap();
            let fields: Vec<i64> = input
                .split(' ')
                .skip(1)
                .map(|f| f.parse().unwrap())
                .collect();
            let expected: Vec<u32> = output
                .split(' ')
                .map(|f| f.parse::<i32>().unwrap() as u32)
                .collect();
            if line.starts_with("value ") {
                let noise = noises
                    .entry(fields[0])
                    .or_insert_with(|| Simplex::new(&mut CarverRandom::new(fields[0]), true));
                let (x, z) = (
                    f64::from_bits(fields[1] as u64),
                    f64::from_bits(fields[2] as u64),
                );
                assert_eq!(noise.get(x, z).to_bits(), expected[0], "{line}");
                checked += 1;
            } else if line.starts_with("info ") {
                let (x, z) = (
                    f64::from_bits(fields[0] as u64),
                    f64::from_bits(fields[1] as u64),
                );
                assert_eq!(biome_info().get(x, z).to_bits(), expected[0], "{line}");
                checked += 1;
            }
        }
        assert!(checked > 1000);
    }
}
