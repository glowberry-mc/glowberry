//! Gradient noise and the octave stacks built from it.
//!
//! Everything here was matched against vanilla's output for chosen inputs
//! (see the crate README). Perlin and blended noise use double precision
//! through the coordinate split, then single precision. Simplex keeps its
//! corner contributions in double precision until the final sum.

use crate::random::{Legacy, Rng, Xoroshiro};

/// The sixteen gradient directions, as `(x, y, z)` signs. The last four
/// repeat earlier ones so a 4-bit hash picks one.
const GRADIENTS: [[f32; 3]; 16] = [
    [1.0, 1.0, 0.0],
    [-1.0, 1.0, 0.0],
    [1.0, -1.0, 0.0],
    [-1.0, -1.0, 0.0],
    [1.0, 0.0, 1.0],
    [-1.0, 0.0, 1.0],
    [1.0, 0.0, -1.0],
    [-1.0, 0.0, -1.0],
    [0.0, 1.0, 1.0],
    [0.0, -1.0, 1.0],
    [0.0, 1.0, -1.0],
    [0.0, -1.0, -1.0],
    [1.0, 1.0, 0.0],
    [0.0, -1.0, 1.0],
    [-1.0, 1.0, 0.0],
    [0.0, -1.0, -1.0],
];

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

/// Split a coordinate into its lattice index and fraction.
#[inline(always)]
fn split_coordinate(v: f64) -> (i32, f64) {
    if v.abs() < 1_073_741_824.0 {
        // Around 3 × 2^51 consecutive doubles are one unit apart.
        // The bias has zero low bits, so these bits encode the rounded integer.
        const BIAS: f64 = (3_u64 << 51) as f64;
        let nearest = (v + BIAS).to_bits() as i32;
        let index = nearest - i32::from(f64::from(nearest) > v);
        (index, v - f64::from(index))
    } else {
        let base = floor(v);
        (base as i32, v - base)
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
        let ((ix, tx), (iy, ty), (iz, tz)) = (
            split_coordinate(x),
            split_coordinate(y),
            split_coordinate(z),
        );
        self.sample_cell([ix, iy, iz], tx as f32, ty as f32, tz as f32, ty as f32)
    }

    /// The noise with its y axis smeared: the gradients see y snapped down
    /// to a multiple of `y_step` (after capping it at `y_cap` when that is
    /// non-negative), while the fade still follows the true y.
    pub fn sample_smeared(&self, x: f64, y: f64, z: f64, y_step: f64, y_cap: f64) -> f32 {
        let (x, y, z) = (x + self.offset[0], y + self.offset[1], z + self.offset[2]);
        let ((ix, tx), (iy, ty), (iz, tz)) = (
            split_coordinate(x),
            split_coordinate(y),
            split_coordinate(z),
        );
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
        self.sample_cell(
            [ix, iy, iz],
            tx as f32,
            (ty - snap) as f32,
            tz as f32,
            ty as f32,
        )
    }

    /// The noise within one cell, fading along y by the unsmeared fraction.
    // Keeping one kernel gives the compiler the same four-lane loop for
    // normal and blended noise.
    #[inline(never)]
    fn sample_cell(&self, [ix, iy, iz]: [i32; 3], x: f32, y: f32, z: f32, fade_y: f32) -> f32 {
        let a = i32::from(self.hash(ix));
        let b = i32::from(self.hash(ix + 1));
        let aa = i32::from(self.hash(a + iy));
        let ab = i32::from(self.hash(a + iy + 1));
        let ba = i32::from(self.hash(b + iy));
        let bb = i32::from(self.hash(b + iy + 1));
        let (x1, y1, z1) = (x - 1.0, y - 1.0, z - 1.0);
        // Lanes are the four (y, z) pairs. Keep the dot product's addition
        // order and interpolate along x before reducing along y and z.
        let low = [aa + iz, ab + iz, aa + iz + 1, ab + iz + 1];
        let high = [ba + iz, bb + iz, ba + iz + 1, bb + iz + 1];
        let ys = [y, y1, y, y1];
        let zs = [z, z, z1, z1];
        let u = fade(x);
        let d: [f32; 4] = std::array::from_fn(|i| {
            let [lx, ly, lz] = GRADIENTS[usize::from(self.hash(low[i]) & 15)];
            let [hx, hy, hz] = GRADIENTS[usize::from(self.hash(high[i]) & 15)];
            let a = (lx * x + ly * ys[i]) + lz * zs[i];
            let b = (hx * x1 + hy * ys[i]) + hz * zs[i];
            lerp(u, a, b)
        });
        let v = fade(fade_y);
        lerp(fade(z), lerp(v, d[0], d[1]), lerp(v, d[2], d[3]))
    }
}

/// Two-dimensional gradient noise over equilateral triangles.
#[derive(Clone, Debug)]
pub struct Simplex {
    lattice: [u8; 256],
}

impl Simplex {
    pub fn new(random: &mut impl Rng) -> Self {
        // These samplers ignore their offsets, but still draw them before the shuffle.
        let Gradient { lattice, .. } = Gradient::new(random);
        Self { lattice }
    }

    pub fn sample(&self, x: f64, y: f64) -> f32 {
        const ROOT_THREE: f64 = 1.732_050_807_568_877_2;
        const TO_GRID: f64 = (ROOT_THREE - 1.0) / 2.0;
        const FROM_GRID: f64 = (3.0 - ROOT_THREE) / 6.0;

        let skew = (x + y) * TO_GRID;
        let i = floor(x + skew) as i32;
        let j = floor(y + skew) as i32;
        let unskew = (f64::from(i) + f64::from(j)) * FROM_GRID;
        let dx = x - (f64::from(i) - unskew);
        let dy = y - (f64::from(j) - unskew);
        let middle = if dx > dy { (1, 0) } else { (0, 1) };

        let [first, middle, last] = [(0, 0), middle, (1, 1)].map(|(u, v)| {
            let unskew = f64::from(u + v) * FROM_GRID;
            let x = dx - f64::from(u) + unskew;
            let y = dy - f64::from(v) + unskew;
            let weight = 0.5 - x * x - y * y;
            if weight < 0.0 {
                return 0.0;
            }
            let row = i32::from(self.lattice[((j + v) & 255) as usize]);
            let hash = self.lattice[((i + u + row) & 255) as usize];
            let [gx, gy, _] = GRADIENTS[usize::from(hash % 12)];
            let square = weight * weight;
            square * square * (f64::from(gx) * x + f64::from(gy) * y)
        });
        (70.0 * (first + middle + last)) as f32
    }
}

/// Keeps a coordinate within 2^25 of the origin, where doubles still have
/// fractional precision to spare. Vanilla does the same before sampling each
/// octave, so far coordinates repeat rather than degrade.
#[inline(always)]
pub fn wrap(v: f64) -> f64 {
    const PERIOD: f64 = 33_554_432.0;
    // In this interval the computed period count is exactly zero.
    if v.abs() <= PERIOD / 4.0 {
        v
    } else {
        v - floor(v / PERIOD + 0.5) * PERIOD
    }
}

/// A noise's shape as the data pack gives it.
#[derive(Clone, Debug, PartialEq)]
pub struct NoiseParams {
    pub base_amplitude: f64,
    pub base_octave: i32,
    /// One per octave, lowest frequency first. Zero skips the octave.
    pub amplitude_modifiers: Vec<f64>,
}

/// Each octave's amplitude in paired gradient noise. The weights halve per octave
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

/// One octave of paired gradient noise: two gradient layers at slightly different
/// scales.
#[derive(Clone, Debug)]
struct Octave {
    frequency: f64,
    amplitude: f32,
    first: Gradient,
    second: Gradient,
}

/// Gradient noise with two layers per octave. The second layer is
/// stretched so the lattice artefacts fall at different positions.
#[derive(Clone, Debug)]
pub struct PairedGradientNoise {
    octaves: Box<[Octave]>,
    /// Whether every first layer is added before any second layer, as the
    /// Nether's climate noises do, rather than octave by octave.
    stacked: bool,
}

/// How much the second layer of each octave is stretched.
const STRETCH: f64 = 1.018_126_888_217_522_7;

impl PairedGradientNoise {
    /// Builds the noise from `random`, the generator vanilla derives for the
    /// noise's name.
    pub fn new(random: &mut Xoroshiro, params: &NoiseParams) -> Self {
        Self::build(params, || {
            let positional = random.draw_position_seeder();
            move |name: &str| Gradient::new(&mut positional.from_name(name))
        })
    }

    /// Noise seeded independently of the world, as used by block state providers.
    pub fn new_legacy(seed: i64, params: &NoiseParams) -> Self {
        Self::from_legacy(&mut Legacy::new(seed), params)
    }

    /// As [`Self::new`] in a world on the legacy random source, such as the
    /// Nether: `random` is the generator its positional random gives the
    /// noise's name.
    pub fn from_legacy(random: &mut Legacy, params: &NoiseParams) -> Self {
        Self::build(params, || {
            let positional = random.draw_position_seeder();
            move |name: &str| Gradient::new(&mut positional.from_name(name))
        })
    }

    /// The Nether's two climate noises as its noise router samples them.
    /// They keep the way noise was seeded before octaves had names: each
    /// stack's layers come off one sequence, from octave zero downwards,
    /// and an octave the noise doesn't use still takes its share of it.
    /// The probe's `nnnether` showed two more differences: an octave's
    /// amplitude is the product of two rounded factors, and the first
    /// layers are all added before the second.
    pub fn new_sequential(random: &mut Legacy, params: &NoiseParams) -> Self {
        /// What one unused layer takes: three offsets and 256 swaps.
        const LAYER_DRAWS: usize = 262;
        let modifiers = &params.amplitude_modifiers;
        let amplitudes: Vec<f32> = {
            // The same weights as `octave_amplitudes`, split in two: what
            // the whole noise is scaled by, and each octave's share.
            const SINGLE: f64 = (5.0 / 6.0) / 0.955_388_882_960_065;
            let n = modifiers.len() as i32;
            let weight = |i: usize| modifiers[i] * f64::from(1u32 << (n - 1 - i as i32));
            let weights: Vec<f64> = (0..modifiers.len()).map(weight).collect();
            let sum: f64 = weights.iter().sum();
            let rms = weights.iter().map(|w| w * w).sum::<f64>().sqrt();
            let full = f64::from((1u32 << n) - 1);
            let scale = (params.base_amplitude * SINGLE * sum / rms) as f32;
            weights.iter().map(|w| scale * (w / full) as f32).collect()
        };
        let stack = |random: &mut Legacy| {
            let mut layers: Vec<Option<Gradient>> = vec![None; modifiers.len()];
            for octave in (params.base_octave.min(0)..=0).rev() {
                let used = usize::try_from(octave - params.base_octave)
                    .ok()
                    .filter(|&i| modifiers.get(i).is_some_and(|&m| m != 0.0));
                match used {
                    Some(i) => layers[i] = Some(Gradient::new(random)),
                    // Octave zero is always made, used or not.
                    None if octave == 0 => drop(Gradient::new(random)),
                    None => random.skip(LAYER_DRAWS),
                }
            }
            layers
        };
        let first = stack(random);
        let second = stack(random);
        let octaves = first
            .into_iter()
            .zip(second)
            .enumerate()
            .filter_map(|(i, pair)| match pair {
                (Some(first), Some(second)) => Some(Octave {
                    frequency: 2f64.powi(params.base_octave + i as i32),
                    amplitude: amplitudes[i],
                    first,
                    second,
                }),
                _ => None,
            })
            .collect();
        Self {
            octaves,
            stacked: true,
        }
    }

    fn build<G: FnMut(&str) -> Gradient>(
        params: &NoiseParams,
        mut seed_stack: impl FnMut() -> G,
    ) -> Self {
        let amplitudes = octave_amplitudes(params);
        let mut layers = || {
            let mut gradient = seed_stack();
            params
                .amplitude_modifiers
                .iter()
                .enumerate()
                .filter(|&(_, &m)| m != 0.0)
                .map(move |(i, _)| {
                    let octave = params.base_octave + i as i32;
                    (i, gradient(&format!("octave_{octave}")))
                })
        };
        let first: Vec<_> = layers().collect();
        let second = layers();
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
        Self {
            octaves,
            stacked: false,
        }
    }

    /// Strict upper bound on `|self.sample(..)|` across all coordinates.
    pub(crate) fn max_abs(&self) -> f32 {
        // Each unsmeared Perlin gradient layer is bounded in [-1, 1], with a
        // small margin for rounding across octaves.
        let sum: f64 = self
            .octaves
            .iter()
            .map(|octave| f64::from(octave.amplitude.abs()) * 2.002)
            .sum();
        (sum as f32).next_up()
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
        if self.stacked {
            for octave in &self.octaves {
                let f = octave.frequency;
                total +=
                    octave.amplitude * octave.first.sample(wrap(x * f), wrap(y * f), wrap(z * f));
            }
            for octave in &self.octaves {
                let f = octave.frequency;
                total += octave.amplitude
                    * octave
                        .second
                        .sample(wrap(sx * f), wrap(sy * f), wrap(sz * f));
            }
            return total;
        }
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

    #[test]
    fn simplex_matches_vanilla() {
        let Some(text) = reference("simplex.txt") else {
            return;
        };
        let mut stacks = std::collections::HashMap::new();
        for line in text.lines() {
            let (input, expected) = line.split_once(" : ").unwrap();
            let mut fields = input.split_whitespace();
            let seed = fields.next().unwrap().parse().unwrap();
            let layer: usize = fields.next().unwrap().parse().unwrap();
            let x = fields.next().unwrap().parse().unwrap();
            let z = fields.next().unwrap().parse().unwrap();
            let layers: &[_; 3] = stacks.entry(seed).or_insert_with(|| {
                let mut random = Legacy::new(seed);
                std::array::from_fn(|_| Simplex::new(&mut random))
            });
            assert_eq!(
                layers[layer].sample(x, z).to_bits(),
                u32::from_str_radix(expected, 16).unwrap(),
                "{line}"
            );
        }
    }

    pub fn data_dir() -> std::path::PathBuf {
        std::env::var_os("GLOWBERRY_DATA_DIR").map_or_else(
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
    fn coordinate_split_preserves_floor_and_fraction() {
        let limit = 1_073_741_824.0;
        for v in [
            -limit - 0.5,
            -limit + 0.5,
            -1.000_000_000_000_000_2,
            -0.5,
            -f64::EPSILON,
            -0.0,
            0.0,
            f64::EPSILON,
            0.5,
            0.999_999_999_999_999_9,
            limit - 0.5,
            limit + 0.5,
        ] {
            let base = floor(v);
            let (index, fraction) = split_coordinate(v);
            assert_eq!(index, base as i32, "{v}");
            assert_eq!(fraction.to_bits(), (v - base).to_bits(), "{v}");
        }
    }

    #[test]
    fn noise_matches_vanilla() {
        let Some(text) = reference("noise.txt") else {
            return;
        };
        let mut cache: std::collections::HashMap<(i64, String), PairedGradientNoise> =
            Default::default();
        let mut checked = 0;
        for line in text.lines() {
            let (head, expected) = line.split_once(" : ").unwrap();
            let w: Vec<&str> = head.split(' ').collect();
            let seed: i64 = w[1].parse().unwrap();
            let name = w[2];
            let noise = cache.entry((seed, name.to_owned())).or_insert_with(|| {
                let positional = Xoroshiro::from_seed(seed).draw_position_seeder();
                let params = params(name.strip_prefix("minecraft:").unwrap());
                PairedGradientNoise::new(&mut positional.from_name(name), &params)
            });
            let coord = |s: &str| f64::from_bits(u64::from_str_radix(s, 16).unwrap());
            let value = noise.sample(coord(w[3]), coord(w[4]), coord(w[5]));
            assert_eq!(format!("{:x}", value.to_bits()), expected, "{line}");
            checked += 1;
        }
        assert!(checked > 2000);
    }

    /// Every noise as the Nether's legacy random source seeds it by name.
    /// Its router's two climate noises are seeded another way, which the
    /// Nether's point test covers.
    #[test]
    fn nether_noise_matches_vanilla() {
        let Some(text) = reference("nether/noise.txt") else {
            return;
        };
        let mut cache: std::collections::HashMap<(i64, String), PairedGradientNoise> =
            Default::default();
        let mut wrong = Vec::new();
        let mut checked = 0;
        for line in text.lines() {
            let (head, expected) = line.split_once(" : ").unwrap();
            let w: Vec<&str> = head.split(' ').collect();
            let seed: i64 = w[1].parse().unwrap();
            let name = w[2];
            if name.starts_with("minecraft:nether/") {
                continue;
            }
            let noise = cache.entry((seed, name.to_owned())).or_insert_with(|| {
                let params = params(name.strip_prefix("minecraft:").unwrap());
                crate::random::WorldRandom::legacy(seed).noise(name, &params)
            });
            let coord = |s: &str| f64::from_bits(u64::from_str_radix(s, 16).unwrap());
            let value = noise.sample(coord(w[3]), coord(w[4]), coord(w[5]));
            if format!("{:x}", value.to_bits()) != expected {
                wrong.push(format!("{line} ours {:x}", value.to_bits()));
            }
            checked += 1;
        }
        assert!(checked > 2000);
        let names: std::collections::BTreeSet<&str> =
            wrong.iter().map(|l| l.split(' ').nth(2).unwrap()).collect();
        assert!(wrong.is_empty(), "{} wrong: {names:?}", wrong.len());
    }
}
