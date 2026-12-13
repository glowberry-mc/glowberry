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
        #[cfg(target_arch = "x86_64")]
        if std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: Runtime check above guarantees AVX2 support.
            #[allow(unsafe_code)]
            return unsafe { self.sample_avx2(x, y, z) };
        }
        self.sample_scalar(x, y, z)
    }

    /// Evaluates eight vertical heights at a fixed `(x, z)`, bit-identical to
    /// eight scalar `sample` calls.
    pub fn sample_8y(&self, x: i32, z: i32, ys: [i32; 8]) -> [f32; 8] {
        #[cfg(target_arch = "x86_64")]
        if std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: Runtime check above guarantees AVX2 support.
            #[allow(unsafe_code)]
            return unsafe { self.sample_8y_avx2(x, z, ys) };
        }
        ys.map(|y| self.sample_scalar(x, y, z))
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    #[allow(unsafe_code)]
    unsafe fn sample_8y_avx2(&self, x: i32, z: i32, ys: [i32; 8]) -> [f32; 8] {
        use std::arch::x86_64::*;

        let (bx, bz) = (f64::from(x), f64::from(z));
        let (sxz, sy_scale) = (self.xz_scale / self.xz_factor, self.y_scale / self.y_factor);
        let (sx, sz) = (bx * sxz, bz * sxz);
        let sys = ys.map(|y| f64::from(y) * sy_scale);
        let (x, z) = (bx * self.xz_scale, bz * self.xz_scale);
        let ys_scaled = ys.map(|y| f64::from(y) * self.y_scale);
        let selector_smear = self.smear / self.y_factor;

        let max_xz = x.abs().max(z.abs()).max(sx.abs()).max(sz.abs());
        let mut max_y = 0.0f64;
        for (&yv, &syv) in ys_scaled.iter().zip(&sys) {
            max_y = max_y.max(yv.abs()).max(syv.abs());
        }
        let no_wrap_xz = max_xz <= 8_388_608.0;
        let no_wrap_y = max_y <= 8_388_608.0;
        let coord_xz = |v: f64, f: f64| if no_wrap_xz { v * f } else { wrap(v * f) };

        let sy_lo = unsafe { _mm256_loadu_pd(sys.as_ptr()) };
        let sy_hi = unsafe { _mm256_loadu_pd(sys.as_ptr().add(4)) };
        let y_lo = unsafe { _mm256_loadu_pd(ys_scaled.as_ptr()) };
        let y_hi = unsafe { _mm256_loadu_pd(ys_scaled.as_ptr().add(4)) };

        let mut select_v = _mm256_setzero_ps();
        let mut frequency = 1.0;
        let mut inv_freq = 1.0;
        for layer in &self.selector {
            let px = coord_xz(sx, frequency);
            let pz = coord_xz(sz, frequency);
            let smear = selector_smear * frequency;
            let v = if no_wrap_y {
                let fv = _mm256_set1_pd(frequency);
                let py_lo = _mm256_mul_pd(sy_lo, fv);
                let py_hi = _mm256_mul_pd(sy_hi, fv);
                if smear == 0.0 || smear >= 1.000_001 {
                    unsafe { layer.sample_wrapped_8y_regs_avx2(px, py_lo, py_hi, pz) }
                } else {
                    unsafe {
                        layer.sample_smeared_wrapped_8y_regs_avx2(
                            px, py_lo, py_hi, pz, smear, py_lo, py_hi,
                        )
                    }
                }
            } else {
                let pys = sys.map(|y| wrap(y * frequency));
                if smear == 0.0 || smear >= 1.000_001 {
                    unsafe { layer.sample_wrapped_8y_avx2(px, pys, pz) }
                } else {
                    let caps = sys.map(|y| y * frequency);
                    unsafe { layer.sample_smeared_wrapped_8y_avx2(px, pys, pz, smear, caps) }
                }
            };
            let w = _mm256_set1_ps((0.05 * inv_freq) as f32);
            select_v = _mm256_add_ps(select_v, _mm256_mul_ps(v, w));
            frequency *= 0.5;
            inv_freq *= 2.0;
        }
        select_v = _mm256_add_ps(select_v, _mm256_set1_ps(0.5));

        let mut select = [0.0f32; 8];
        // SAFETY: `select` holds 8 `f32` values.
        unsafe { _mm256_storeu_ps(select.as_mut_ptr(), select_v) };
        let need_lower = select.iter().any(|&s| s < 1.0);
        let need_upper = select.iter().any(|&s| s > 0.0);

        let sample_stack = |stack: &[Gradient]| -> [f32; 8] {
            let mut acc = _mm256_setzero_ps();
            let mut frequency = 1.0;
            let mut weight = 1.0f32;
            for layer in stack {
                let px = coord_xz(x, frequency);
                let pz = coord_xz(z, frequency);
                let smear = self.smear * frequency;
                let v = if no_wrap_y {
                    let fv = _mm256_set1_pd(frequency);
                    let py_lo = _mm256_mul_pd(y_lo, fv);
                    let py_hi = _mm256_mul_pd(y_hi, fv);
                    if smear == 0.0 || smear >= 1.000_001 {
                        unsafe { layer.sample_wrapped_8y_regs_avx2(px, py_lo, py_hi, pz) }
                    } else {
                        unsafe {
                            layer.sample_smeared_wrapped_8y_regs_avx2(
                                px, py_lo, py_hi, pz, smear, py_lo, py_hi,
                            )
                        }
                    }
                } else {
                    let pys = ys_scaled.map(|y| wrap(y * frequency));
                    if smear == 0.0 || smear >= 1.000_001 {
                        unsafe { layer.sample_wrapped_8y_avx2(px, pys, pz) }
                    } else {
                        let caps = ys_scaled.map(|y| y * frequency);
                        unsafe { layer.sample_smeared_wrapped_8y_avx2(px, pys, pz, smear, caps) }
                    }
                };
                acc = _mm256_add_ps(acc, _mm256_mul_ps(v, _mm256_set1_ps(weight)));
                frequency *= 0.5;
                weight *= 2.0;
            }
            let scaled = _mm256_div_ps(acc, _mm256_set1_ps(512.0));
            let mut out = [0.0f32; 8];
            // SAFETY: `out` holds 8 `f32` values.
            unsafe { _mm256_storeu_ps(out.as_mut_ptr(), scaled) };
            out
        };

        let lower = if need_lower {
            sample_stack(&self.lower)
        } else {
            [0.0; 8]
        };
        let upper = if need_upper {
            sample_stack(&self.upper)
        } else {
            [0.0; 8]
        };

        std::array::from_fn(|k| {
            let s = select[k];
            let value = if s <= 0.0 {
                lower[k]
            } else if s >= 1.0 {
                upper[k]
            } else {
                lower[k] + s * (upper[k] - lower[k])
            };
            value / 128.0
        })
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    #[allow(unsafe_code)]
    unsafe fn sample_avx2(&self, x: i32, y: i32, z: i32) -> f32 {
        let (bx, by, bz) = (f64::from(x), f64::from(y), f64::from(z));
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

        #[target_feature(enable = "avx2")]
        #[inline]
        #[allow(clippy::too_many_arguments)]
        unsafe fn sample_pair(
            la: &Gradient,
            pxa: f64,
            pya: f64,
            pza: f64,
            smear_a: f64,
            cap_a: f64,
            lb: &Gradient,
            pxb: f64,
            pyb: f64,
            pzb: f64,
            smear_b: f64,
            cap_b: f64,
        ) -> (f32, f32) {
            let unsmeared_a = smear_a == 0.0 || smear_a >= 1.000_001;
            let unsmeared_b = smear_b == 0.0 || smear_b >= 1.000_001;
            if unsmeared_a && unsmeared_b {
                // SAFETY: Caller verified AVX2.
                unsafe { la.sample_wrapped_pair_avx2(pxa, pya, pza, lb, pxb, pyb, pzb) }
            } else if !unsmeared_a && !unsmeared_b {
                // SAFETY: Caller verified AVX2.
                unsafe {
                    la.sample_smeared_wrapped_pair_avx2(
                        pxa, pya, pza, smear_a, cap_a, lb, pxb, pyb, pzb, smear_b, cap_b,
                    )
                }
            } else {
                let va = if unsmeared_a {
                    la.sample_wrapped(pxa, pya, pza)
                } else {
                    la.sample_smeared_wrapped(pxa, pya, pza, smear_a, cap_a)
                };
                let vb = if unsmeared_b {
                    lb.sample_wrapped(pxb, pyb, pzb)
                } else {
                    lb.sample_smeared_wrapped(pxb, pyb, pzb, smear_b, cap_b)
                };
                (va, vb)
            }
        }

        let coords = |cx: f64, cy: f64, cz: f64, f: f64| {
            if no_wrap {
                (cx * f, cy * f, cz * f)
            } else {
                (wrap(cx * f), wrap(cy * f), wrap(cz * f))
            }
        };

        let mut select = 0.0f32;
        let mut frequency = 1.0;
        let mut inv_freq = 1.0;
        let (sel_pairs, sel_rem) = self.selector.as_chunks::<2>();
        for pair in sel_pairs {
            let f0 = frequency;
            let f1 = frequency * 0.5;
            let (px0, py0, pz0) = coords(sx, sy, sz, f0);
            let (px1, py1, pz1) = coords(sx, sy, sz, f1);
            // SAFETY: Caller verified AVX2.
            let (v0, v1) = unsafe {
                sample_pair(
                    &pair[0],
                    px0,
                    py0,
                    pz0,
                    selector_smear * f0,
                    sy * f0,
                    &pair[1],
                    px1,
                    py1,
                    pz1,
                    selector_smear * f1,
                    sy * f1,
                )
            };
            select += v0 * (0.05 * inv_freq) as f32;
            inv_freq *= 2.0;
            select += v1 * (0.05 * inv_freq) as f32;
            inv_freq *= 2.0;
            frequency *= 0.25;
        }
        for layer in sel_rem {
            let (px, py, pz) = coords(sx, sy, sz, frequency);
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

        let value = if select <= 0.0 || select >= 1.0 {
            let stack = if select <= 0.0 {
                &self.lower
            } else {
                &self.upper
            };
            let mut acc = 0.0f32;
            let mut frequency = 1.0;
            let mut weight = 1.0f32;
            let (pairs, rem) = stack.as_chunks::<2>();
            for pair in pairs {
                let f0 = frequency;
                let f1 = frequency * 0.5;
                let (px0, py0, pz0) = coords(x, y, z, f0);
                let (px1, py1, pz1) = coords(x, y, z, f1);
                // SAFETY: Caller verified AVX2.
                let (v0, v1) = unsafe {
                    sample_pair(
                        &pair[0],
                        px0,
                        py0,
                        pz0,
                        self.smear * f0,
                        y * f0,
                        &pair[1],
                        px1,
                        py1,
                        pz1,
                        self.smear * f1,
                        y * f1,
                    )
                };
                acc += v0 * weight;
                weight *= 2.0;
                acc += v1 * weight;
                weight *= 2.0;
                frequency *= 0.25;
            }
            for layer in rem {
                let (px, py, pz) = coords(x, y, z, frequency);
                let smear = self.smear * frequency;
                let v = if smear == 0.0 || smear >= 1.000_001 {
                    layer.sample_wrapped(px, py, pz)
                } else {
                    layer.sample_smeared_wrapped(px, py, pz, smear, y * frequency)
                };
                acc += v * weight;
                frequency *= 0.5;
                weight *= 2.0;
            }
            acc / 512.0
        } else {
            let (mut lower, mut upper) = (0.0f32, 0.0f32);
            let mut frequency = 1.0;
            let mut weight = 1.0f32;
            for (low, high) in self.lower.iter().zip(&self.upper) {
                let (px, py, pz) = coords(x, y, z, frequency);
                let (smear, cap) = (self.smear * frequency, y * frequency);
                // SAFETY: Caller verified AVX2.
                let (vl, vh) = unsafe {
                    if smear == 0.0 || smear >= 1.000_001 {
                        low.sample_wrapped_pair_avx2(px, py, pz, high, px, py, pz)
                    } else {
                        low.sample_smeared_wrapped_pair_avx2(
                            px, py, pz, smear, cap, high, px, py, pz, smear, cap,
                        )
                    }
                };
                lower += vl * weight;
                upper += vh * weight;
                frequency *= 0.5;
                weight *= 2.0;
            }
            let (lower, upper) = (lower / 512.0, upper / 512.0);
            lower + select * (upper - lower)
        };
        value / 128.0
    }

    fn sample_scalar(&self, x: i32, y: i32, z: i32) -> f32 {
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
                lower +=
                    sample_limit(low, px, py, pz, self.smear * frequency, y * frequency) * weight;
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
                upper +=
                    sample_limit(high, px, py, pz, self.smear * frequency, y * frequency) * weight;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::random::Xoroshiro;

    #[test]
    #[allow(unsafe_code)]
    fn blended_avx2_matches_scalar_and_stays_within_bounds() {
        let mut rng = Xoroshiro::from_seed(0x0bad_f00d_dead_beef);
        let configs = [
            // Vanilla overworld sloped_cheese Blended parameters.
            (0.25, 0.125, 80.0, 160.0, 8.0),
            // No smear and large scale to exercise wrap boundaries.
            (1.0, 1.0, 80.0, 160.0, 0.0),
            // Intermediate smear across octave thresholds.
            (0.5, 0.25, 40.0, 80.0, 4.0),
        ];

        #[cfg(target_arch = "x86_64")]
        let has_avx2 = std::arch::is_x86_feature_detected!("avx2");

        // Individual permutations can span a narrow range. Check the spread
        // over all permutations of each configuration.
        let mut maxima = [0.0f32; 3];
        for (cfg_idx, &(xz_scale, y_scale, xz_factor, y_factor, smear)) in
            configs.iter().cycle().take(12).enumerate()
        {
            let blended = Blended::new(
                &mut rng,
                BlendedParams {
                    xz_scale,
                    y_scale,
                    xz_factor,
                    y_factor,
                    smear_scale_multiplier: smear,
                },
            );
            let max_abs = &mut maxima[cfg_idx % configs.len()];
            for i in 0..1_000 {
                let (x, z) = match i % 5 {
                    0 => (
                        rng.next_int_below(2_048) - 1_024,
                        rng.next_int_below(2_048) - 1_024,
                    ),
                    1 => (
                        rng.next_int_below(60_000_000) - 30_000_000,
                        rng.next_int_below(60_000_000) - 30_000_000,
                    ),
                    2 => (
                        // Near cell / wrap boundaries.
                        (rng.next_int_below(16) - 8) * 1_048_576 + (rng.next_int_below(9) - 4),
                        (rng.next_int_below(16) - 8) * 1_048_576 + (rng.next_int_below(9) - 4),
                    ),
                    3 => (-rng.next_int_below(500_000), -rng.next_int_below(500_000)),
                    _ => (0, 0),
                };
                let base_y = match i % 4 {
                    0 => -64 + rng.next_int_below(384),
                    1 => -10_000 + rng.next_int_below(20_000),
                    2 => -64,
                    _ => 256,
                };
                let ys = std::array::from_fn(|k| base_y + k as i32 * 8);
                let scalars = ys.map(|y| blended.sample_scalar(x, y, z));
                for &v in &scalars {
                    *max_abs = max_abs.max(v.abs());
                    assert!(
                        v.abs() < 1.51,
                        "Blended value {v} exceeded 1.51 bound (cfg {cfg_idx}, x={x}, z={z})"
                    );
                }
                #[cfg(target_arch = "x86_64")]
                if has_avx2 {
                    let batch = unsafe { blended.sample_8y_avx2(x, z, ys) };
                    for (k, &y) in ys.iter().enumerate() {
                        let single = unsafe { blended.sample_avx2(x, y, z) };
                        assert_eq!(
                            single.to_bits(),
                            scalars[k].to_bits(),
                            "Blended sample_avx2 mismatch cfg={cfg_idx} ({x}, {y}, {z})"
                        );
                        assert_eq!(
                            batch[k].to_bits(),
                            scalars[k].to_bits(),
                            "Blended sample_8y_avx2 mismatch cfg={cfg_idx} ({x}, {y}, {z})"
                        );
                    }
                }
            }
        }
        for max_abs in maxima {
            assert!(max_abs > 0.5, "expected non-trivial Blended range");
        }
    }
}
