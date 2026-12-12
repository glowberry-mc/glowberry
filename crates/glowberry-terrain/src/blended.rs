//! The legacy "blended" 3D noise the overworld's base terrain is built on.
//!
//! Two stacks of sixteen gradient octaves give a lower and an upper limit,
//! and an eight-octave selector blends between them. Its y axis is smeared:
//! within each lattice cell the gradients see y snapped down to a grid, so
//! the terrain grows horizontal ledges. The single-precision steps were
//! matched against vanilla point by point.

use crate::{
    noise::{Gradient, wrap},
    random::Rng,
};

/// Scales block coordinates into the limit noises' space.
const BASE_SCALE: f64 = 684.412;

#[derive(Clone, Debug)]
pub struct Blended {
    lower: Box<[Gradient]>,
    upper: Box<[Gradient]>,
    selector: Box<[Gradient]>,
    xz_scale: f64,
    y_scale: f64,
    xz_factor: f64,
    y_factor: f64,
    smear: f64,
}

/// The JSON fields of an `old_blended_noise`.
#[derive(Clone, Copy, Debug)]
pub struct BlendedParams {
    pub xz_scale: f64,
    pub y_scale: f64,
    pub xz_factor: f64,
    pub y_factor: f64,
    pub smear_scale_multiplier: f64,
}

impl Blended {
    pub fn new(random: &mut impl Rng, params: BlendedParams) -> Self {
        let mut layers = |n| (0..n).map(|_| Gradient::new(random)).collect();
        let lower = layers(16);
        let upper = layers(16);
        let selector = layers(8);
        let y_scale = BASE_SCALE * params.y_scale;
        Self {
            lower,
            upper,
            selector,
            xz_scale: BASE_SCALE * params.xz_scale,
            y_scale,
            xz_factor: params.xz_factor,
            y_factor: params.y_factor,
            smear: y_scale * params.smear_scale_multiplier,
        }
    }

    pub fn sample(&self, x: i32, y: i32, z: i32) -> f32 {
        let (bx, by, bz) = (f64::from(x), f64::from(y), f64::from(z));
        // The selector's scale is folded into one factor per axis first, which
        // rounds differently from scaling twice once coordinates are large.
        let (sxz, sy_scale) = (self.xz_scale / self.xz_factor, self.y_scale / self.y_factor);
        let (sx, sy, sz) = (bx * sxz, by * sy_scale, bz * sxz);
        let (x, y, z) = (bx * self.xz_scale, by * self.y_scale, bz * self.xz_scale);
        let selector_smear = self.smear / self.y_factor;
        let no_wrap = x
            .abs()
            .max(y.abs())
            .max(z.abs())
            .max(sx.abs())
            .max(sy.abs())
            .max(sz.abs())
            <= 8_388_608.0;

        // The selector folds each octave's weight, a twentieth of its
        // amplitude, into one rounded factor, and centres on a half.
        let mut select = 0.0f32;
        let mut frequency = 1.0;
        let mut inv_freq = 1.0;
        for layer in &self.selector {
            let (px, py, pz) = if no_wrap {
                (sx * frequency, sy * frequency, sz * frequency)
            } else {
                (
                    wrap(sx * frequency),
                    wrap(sy * frequency),
                    wrap(sz * frequency),
                )
            };
            let smear = selector_smear * frequency;
            let v = if smear == 0.0 || smear >= 1.000_001 {
                layer.sample_wrapped(px, py, pz)
            } else {
                layer.sample_smeared_wrapped(px, py, pz, smear, sy * frequency)
            };
            select += v * (0.05 * inv_freq) as f32;
            frequency *= 0.5;
            inv_freq *= 2.0;
        }
        let select = select + 0.5;

        let sample_limit = |layer: &Gradient, px: f64, py: f64, pz: f64, smear: f64, cap: f64| {
            if smear == 0.0 || smear >= 1.000_001 {
                layer.sample_wrapped(px, py, pz)
            } else {
                layer.sample_smeared_wrapped(px, py, pz, smear, cap)
            }
        };

        let value = if select <= 0.0 {
            let mut lower = 0.0f32;
            let mut frequency = 1.0;
            let mut weight = 1.0f32;
            for low in &self.lower {
                let (px, py, pz) = if no_wrap {
                    (x * frequency, y * frequency, z * frequency)
                } else {
                    (
                        wrap(x * frequency),
                        wrap(y * frequency),
                        wrap(z * frequency),
                    )
                };
                lower += sample_limit(low, px, py, pz, self.smear * frequency, y * frequency)
                    * weight;
                frequency *= 0.5;
                weight *= 2.0;
            }
            lower / 512.0
        } else if select >= 1.0 {
            let mut upper = 0.0f32;
            let mut frequency = 1.0;
            let mut weight = 1.0f32;
            for high in &self.upper {
                let (px, py, pz) = if no_wrap {
                    (x * frequency, y * frequency, z * frequency)
                } else {
                    (
                        wrap(x * frequency),
                        wrap(y * frequency),
                        wrap(z * frequency),
                    )
                };
                upper += sample_limit(high, px, py, pz, self.smear * frequency, y * frequency)
                    * weight;
                frequency *= 0.5;
                weight *= 2.0;
            }
            upper / 512.0
        } else {
            let (mut lower, mut upper) = (0.0f32, 0.0f32);
            let mut frequency = 1.0;
            let mut weight = 1.0f32;
            for (low, high) in self.lower.iter().zip(&self.upper) {
                let (px, py, pz) = if no_wrap {
                    (x * frequency, y * frequency, z * frequency)
                } else {
                    (
                        wrap(x * frequency),
                        wrap(y * frequency),
                        wrap(z * frequency),
                    )
                };
                let (smear, cap) = (self.smear * frequency, y * frequency);
                if smear == 0.0 || smear >= 1.000_001 {
                    lower += low.sample_wrapped(px, py, pz) * weight;
                    upper += high.sample_wrapped(px, py, pz) * weight;
                } else {
                    lower += low.sample_smeared_wrapped(px, py, pz, smear, cap) * weight;
                    upper += high.sample_smeared_wrapped(px, py, pz, smear, cap) * weight;
                }
                frequency *= 0.5;
                weight *= 2.0;
            }
            let (lower, upper) = (lower / 512.0, upper / 512.0);
            lower + select * (upper - lower)
        };
        value / 128.0
    }
}
