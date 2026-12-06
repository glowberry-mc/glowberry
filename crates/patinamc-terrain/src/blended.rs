//! The legacy "blended" 3D noise the overworld's base terrain is built on.
//!
//! Two stacks of sixteen gradient octaves give a lower and an upper limit,
//! and an eight-octave selector blends between them. Its y axis is smeared:
//! within each lattice cell the gradients see y snapped down to a grid, so
//! the terrain grows horizontal ledges. The single-precision steps were
//! matched against vanilla point by point.

use crate::{
    noise::{Gradient, wrap},
    random::Xoroshiro,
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
    pub fn new(random: &mut Xoroshiro, params: BlendedParams) -> Self {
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

        // The selector folds each octave's weight, a twentieth of its
        // amplitude, into one rounded factor, and centres on a half.
        let mut select = 0.0f32;
        let mut frequency = 1.0;
        for layer in &self.selector {
            let v = layer.sample_smeared(
                wrap(sx * frequency),
                wrap(sy * frequency),
                wrap(sz * frequency),
                selector_smear * frequency,
                sy * frequency,
            );
            select += v * (0.05 / frequency) as f32;
            frequency /= 2.0;
        }
        let select = select + 0.5;

        let (mut lower, mut upper) = (0.0f32, 0.0f32);
        let mut frequency = 1.0;
        for (low, high) in self.lower.iter().zip(&self.upper) {
            let (px, py, pz) = (
                wrap(x * frequency),
                wrap(y * frequency),
                wrap(z * frequency),
            );
            let (smear, cap) = (self.smear * frequency, y * frequency);
            let weight = (1.0 / frequency) as f32;
            if select < 1.0 {
                lower += low.sample_smeared(px, py, pz, smear, cap) * weight;
            }
            if select > 0.0 {
                upper += high.sample_smeared(px, py, pz, smear, cap) * weight;
            }
            frequency /= 2.0;
        }
        let (lower, upper) = (lower / 512.0, upper / 512.0);
        let value = if select <= 0.0 {
            lower
        } else if select >= 1.0 {
            upper
        } else {
            lower + select * (upper - lower)
        };
        value / 128.0
    }
}
