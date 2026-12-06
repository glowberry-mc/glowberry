//! Gradient noise and the octave stacks built from it.
//!
//! Everything here was matched against vanilla's output for chosen inputs
//! (see the crate README). The lattice and offsets are kept in double
//! precision; the fractional position and everything after it are single
//! precision, so each step rounds to `f32` exactly where vanilla's does.

use crate::random::{Rng, Xoroshiro};

/// The sixteen gradient directions, as `(x, y, z)` signs. The last four
/// repeat earlier ones so a 4-bit hash picks one.
const GRADIENTS: [[i8; 3]; 16] = [
    [1, 1, 0],
    [-1, 1, 0],
    [1, -1, 0],
    [-1, -1, 0],
    [1, 0, 1],
    [-1, 0, 1],
    [1, 0, -1],
    [-1, 0, -1],
    [0, 1, 1],
    [0, -1, 1],
    [0, 1, -1],
    [0, -1, -1],
    [1, 1, 0],
    [0, -1, 1],
    [-1, 1, 0],
    [0, -1, -1],
];

/// The dot product of a gradient with an offset. The gradients are 0 or ±1,
/// so this is at most two exact sign flips and one rounding addition.
#[inline(always)]
fn dot(hash: u8, x: f32, y: f32, z: f32) -> f32 {
    let [gx, gy, gz] = GRADIENTS[usize::from(hash & 15)];
    f32::from(gx) * x + f32::from(gy) * y + f32::from(gz) * z
}

/// `v.floor()` without the library call baseline x86-64 makes for it. Exact
/// for anything within `i64`'s range, which every noise coordinate is.
#[inline(always)]
pub(crate) fn floor(v: f64) -> f64 {
    let truncated = v as i64 as f64;
    if truncated > v {
        truncated - 1.0
    } else {
        truncated
    }
}

/// Perlin's quintic fade, `6t^5 - 15t^4 + 10t^3`, in vanilla's grouping.
#[inline(always)]
pub(crate) fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

#[inline(always)]
pub(crate) fn lerp(t: f32, a: f32, b: f32) -> f32 {
    a + t * (b - a)
}

/// One layer of Perlin's improved noise: a shuffled lattice and a random
/// offset.
#[derive(Clone, Debug)]
pub struct Gradient {
    offset: [f64; 3],
    lattice: [u8; 256],
}

impl Gradient {
    pub fn new(random: &mut impl Rng) -> Self {
        let offset = std::array::from_fn(|_| random.next_double() * 256.0);
        let mut lattice: [u8; 256] = std::array::from_fn(|i| i as u8);
        for i in 0..256 {
            let j = i + random.next_int_below(256 - i as i32) as usize;
            lattice.swap(i, j);
        }
        Self { offset, lattice }
    }

    #[inline(always)]
    fn hash(&self, i: i32) -> u8 {
        self.lattice[(i & 255) as usize]
    }

    /// The noise at a point.
    pub fn sample(&self, x: f64, y: f64, z: f64) -> f32 {
        let (x, y, z) = (x + self.offset[0], y + self.offset[1], z + self.offset[2]);
        let (fx, fy, fz) = (floor(x), floor(y), floor(z));
        let (ix, iy, iz) = (fx as i32, fy as i32, fz as i32);
        self.sample_cell(
            [ix, iy, iz],
            [(x - fx) as f32, (y - fy) as f32, (z - fz) as f32],
        )
    }

    /// The noise with its y axis smeared: the gradients see y snapped down
    /// to a multiple of `y_step` (after capping it at `y_cap` when that is
    /// non-negative), while the fade still follows the true y.
    pub fn sample_smeared(&self, x: f64, y: f64, z: f64, y_step: f64, y_cap: f64) -> f32 {
        let (x, y, z) = (x + self.offset[0], y + self.offset[1], z + self.offset[2]);
        let (fx, fy, fz) = (floor(x), floor(y), floor(z));
        let (ix, iy, iz) = (fx as i32, fy as i32, fz as i32);
        let ty = y - fy;
        let snap = if y_step == 0.0 {
            0.0
        } else {
            let capped = if y_cap >= 0.0 && y_cap < ty {
                y_cap
            } else {
                ty
            };
            floor(capped / y_step + 1.0e-7) * y_step
        };
        self.sample_cell_fade(
            [ix, iy, iz],
            [(x - fx) as f32, (ty - snap) as f32, (z - fz) as f32],
            ty as f32,
        )
    }

    /// The noise at an offset `t` within the lattice cell `cell`.
    #[inline(always)]
    fn sample_cell(&self, cell: [i32; 3], t: [f32; 3]) -> f32 {
        self.sample_cell_fade(cell, t, t[1])
    }

    /// As `sample_cell`, fading along y by `fade_y` rather than `t`'s y.
    #[inline(always)]
    fn sample_cell_fade(&self, [ix, iy, iz]: [i32; 3], [x, y, z]: [f32; 3], fade_y: f32) -> f32 {
        let a = i32::from(self.hash(ix));
        let b = i32::from(self.hash(ix + 1));
        let aa = i32::from(self.hash(a + iy));
        let ab = i32::from(self.hash(a + iy + 1));
        let ba = i32::from(self.hash(b + iy));
        let bb = i32::from(self.hash(b + iy + 1));
        let (x1, y1, z1) = (x - 1.0, y - 1.0, z - 1.0);
        let d000 = dot(self.hash(aa + iz), x, y, z);
        let d100 = dot(self.hash(ba + iz), x1, y, z);
        let d010 = dot(self.hash(ab + iz), x, y1, z);
        let d110 = dot(self.hash(bb + iz), x1, y1, z);
        let d001 = dot(self.hash(aa + iz + 1), x, y, z1);
        let d101 = dot(self.hash(ba + iz + 1), x1, y, z1);
        let d011 = dot(self.hash(ab + iz + 1), x, y1, z1);
        let d111 = dot(self.hash(bb + iz + 1), x1, y1, z1);
        let (u, v, w) = (fade(x), fade(fade_y), fade(z));
        lerp(
            w,
            lerp(v, lerp(u, d000, d100), lerp(u, d010, d110)),
            lerp(v, lerp(u, d001, d101), lerp(u, d011, d111)),
        )
    }
}


/// Keeps a coordinate within 2^25 of the origin, where doubles still have
/// fractional precision to spare. Vanilla does the same before sampling each
/// octave, so far coordinates repeat rather than degrade.
#[inline(always)]
pub fn wrap(v: f64) -> f64 {
    const PERIOD: f64 = 33_554_432.0;
    v - floor(v / PERIOD + 0.5) * PERIOD
}

/// A noise's shape as the data pack gives it.
#[derive(Clone, Debug, PartialEq)]
pub struct NoiseParams {
    pub base_amplitude: f64,
    pub base_octave: i32,
    /// One per octave, lowest frequency first. Zero skips the octave.
    pub amplitude_modifiers: Vec<f64>,
}

/// Each octave's amplitude in a normal noise. The weights halve per octave
/// and are scaled by their own root mean square and by the share of the
/// full weight they carry, then by a constant that maps a single octave to
/// the target deviation.
fn octave_amplitudes(params: &NoiseParams) -> Vec<f32> {
    // What one lone octave pair is scaled by, base amplitude included.
    const SINGLE: f64 = (5.0 / 6.0) / 0.955_388_882_960_065;
    let n = params.amplitude_modifiers.len() as i32;
    let weights: Vec<f64> = params
        .amplitude_modifiers
        .iter()
        .enumerate()
        .map(|(i, m)| m * f64::from(1u32 << (n - 1 - i as i32)))
        .collect();
    let sum: f64 = weights.iter().sum();
    let rms = weights.iter().map(|w| w * w).sum::<f64>().sqrt();
    let full = f64::from((1u32 << n) - 1);
    weights
        .iter()
        .map(|w| (params.base_amplitude * SINGLE * w * sum / (full * rms)) as f32)
        .collect()
}

/// One octave of a normal noise: two gradient layers at slightly different
/// scales.
#[derive(Clone, Debug)]
struct Octave {
    frequency: f64,
    amplitude: f32,
    first: Gradient,
    second: Gradient,
}

/// Vanilla's "normal noise": octaves of gradient noise, each sampled twice
/// with the second copy stretched, so lattice artefacts don't line up.
#[derive(Clone, Debug)]
    octaves: Box<[Octave]>,
}

/// How much the second layer of each octave is stretched.
const STRETCH: f64 = 1.018_126_888_217_522_7;

    /// Builds the noise from `random`, the generator vanilla derives for the
    /// noise's name.
    pub fn new(random: &mut Xoroshiro, params: &NoiseParams) -> Self {
        let amplitudes = octave_amplitudes(params);
        let layers = |random: &mut Xoroshiro| {
            params
                .amplitude_modifiers
                .iter()
                .enumerate()
                .filter(|&(_, &m)| m != 0.0)
                .map(|(i, _)| {
                    let octave = params.base_octave + i as i32;
                    (
                        i,
                        Gradient::new(&mut positional.from_name(&format!("octave_{octave}"))),
                    )
                })
                .collect::<Vec<_>>()
        };
        let first = layers(random);
        let second = layers(random);
        let octaves = first
            .into_iter()
            .zip(second)
            .map(|((i, first), (_, second))| Octave {
                frequency: 2f64.powi(params.base_octave + i as i32),
                amplitude: amplitudes[i],
                first,
                second,
            })
            .collect();
        Self { octaves }
    }

    pub fn sample(&self, x: f64, y: f64, z: f64) -> f32 {
        self.sample_both([x, y, z], [x * STRETCH, y * STRETCH, z * STRETCH])
    }

    /// The noise at a block scaled by `xz_scale` and `y_scale`, as vanilla's
    /// volume path computes it: the second layer's stretch is folded into
    /// the scale before the block coordinate is multiplied, which rounds
    /// differently from stretching the scaled coordinate.
    pub fn sample_scaled(&self, [x, y, z]: [i32; 3], xz_scale: f64, y_scale: f64) -> f32 {
        let (x, y, z) = (f64::from(x), f64::from(y), f64::from(z));
        let (sxz, sy) = (xz_scale * STRETCH, y_scale * STRETCH);
        self.sample_both(
            [x * xz_scale, y * y_scale, z * xz_scale],
            [x * sxz, y * sy, z * sxz],
        )
    }

    fn sample_both(&self, [x, y, z]: [f64; 3], [sx, sy, sz]: [f64; 3]) -> f32 {
        let mut total = 0.0f32;
        for octave in &self.octaves {
            let f = octave.frequency;
            let a = octave.first.sample(wrap(x * f), wrap(y * f), wrap(z * f));
            total += octave.amplitude * a;
            let b = octave
                .second
                .sample(wrap(sx * f), wrap(sy * f), wrap(sz * f));
            total += octave.amplitude * b;
        }
        total
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::random::Xoroshiro;
    use crate::test_util::reference;

    pub fn data_dir() -> std::path::PathBuf {
        std::env::var_os("PATINAMC_DATA_DIR").map_or_else(
            || concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/generated").into(),
            Into::into,
        )
    }

    pub fn params(name: &str) -> NoiseParams {
        let path = data_dir().join(format!("data/minecraft/worldgen/noise/{name}.json"));
        let text = std::fs::read_to_string(path).unwrap();
        crate::data::noise_params(&serde_json::from_str(&text).unwrap()).unwrap()
    }

    #[test]
    fn noise_matches_vanilla() {
        let Some(text) = reference("noise.txt") else {
            return;
        };
        let mut checked = 0;
        for line in text.lines() {
            let (head, expected) = line.split_once(" : ").unwrap();
            let w: Vec<&str> = head.split(' ').collect();
            let seed: i64 = w[1].parse().unwrap();
            let name = w[2];
            let noise = cache.entry((seed, name.to_owned())).or_insert_with(|| {
                let params = params(name.strip_prefix("minecraft:").unwrap());
            });
            let coord = |s: &str| f64::from_bits(u64::from_str_radix(s, 16).unwrap());
            let value = noise.sample(coord(w[3]), coord(w[4]), coord(w[5]));
            assert_eq!(format!("{:x}", value.to_bits()), expected, "{line}");
            checked += 1;
        }
        assert!(checked > 2000);
    }
}
