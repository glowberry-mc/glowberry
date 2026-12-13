//! Gradient noise and the octave stacks built from it.
//!
//! Everything here was matched against vanilla's output for chosen inputs
//! (see the crate README). Perlin and blended noise use double precision
//! through the coordinate split, then single precision. Simplex keeps its
//! corner contributions in double precision until the final sum.

use crate::random::{Legacy, Rng, Xoroshiro};

/// The sixteen gradient directions, padded to 16-byte lanes `[x, y, z, 0.0]` so
/// four corners load and transpose into axis vectors in 11 SSE2 instructions.
/// The last four repeat earlier ones so a 4-bit hash picks one.
#[repr(align(16))]
struct AlignedGradients([[f32; 4]; 16]);

const GRADIENTS: AlignedGradients = AlignedGradients([
    [1.0, 1.0, 0.0, 0.0],
    [-1.0, 1.0, 0.0, 0.0],
    [1.0, -1.0, 0.0, 0.0],
    [-1.0, -1.0, 0.0, 0.0],
    [1.0, 0.0, 1.0, 0.0],
    [-1.0, 0.0, 1.0, 0.0],
    [1.0, 0.0, -1.0, 0.0],
    [-1.0, 0.0, -1.0, 0.0],
    [0.0, 1.0, 1.0, 0.0],
    [0.0, -1.0, 1.0, 0.0],
    [0.0, 1.0, -1.0, 0.0],
    [0.0, -1.0, -1.0, 0.0],
    [1.0, 1.0, 0.0, 0.0],
    [0.0, -1.0, 1.0, 0.0],
    [-1.0, 1.0, 0.0, 0.0],
    [0.0, -1.0, -1.0, 0.0],
]);

#[cfg(target_arch = "x86_64")]
const GX_LO: [f32; 8] = [1.0, -1.0, 1.0, -1.0, 1.0, -1.0, 1.0, -1.0];
#[cfg(target_arch = "x86_64")]
const GX_HI: [f32; 8] = [0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -1.0, 0.0];
#[cfg(target_arch = "x86_64")]
const GY_LO: [f32; 8] = [1.0, 1.0, -1.0, -1.0, 0.0, 0.0, 0.0, 0.0];
#[cfg(target_arch = "x86_64")]
const GY_HI: [f32; 8] = [1.0, -1.0, 1.0, -1.0, 1.0, -1.0, 1.0, -1.0];
#[cfg(target_arch = "x86_64")]
const GZ_LO: [f32; 8] = [0.0, 0.0, 0.0, 0.0, 1.0, 1.0, -1.0, -1.0];
#[cfg(target_arch = "x86_64")]
const GZ_HI: [f32; 8] = [1.0, 1.0, -1.0, -1.0, 0.0, 1.0, 0.0, -1.0];

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[inline]
#[allow(unsafe_code)]
unsafe fn fade8_avx2(t: std::arch::x86_64::__m256) -> std::arch::x86_64::__m256 {
    use std::arch::x86_64::*;
    let t2 = _mm256_mul_ps(t, t);
    let t3 = _mm256_mul_ps(t2, t);
    let poly = _mm256_add_ps(
        _mm256_mul_ps(
            t,
            _mm256_sub_ps(_mm256_mul_ps(t, _mm256_set1_ps(6.0)), _mm256_set1_ps(15.0)),
        ),
        _mm256_set1_ps(10.0),
    );
    _mm256_mul_ps(t3, poly)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[inline]
#[allow(unsafe_code)]
unsafe fn lerp8_avx2(
    t: std::arch::x86_64::__m256,
    a: std::arch::x86_64::__m256,
    b: std::arch::x86_64::__m256,
) -> std::arch::x86_64::__m256 {
    use std::arch::x86_64::*;
    _mm256_add_ps(a, _mm256_mul_ps(t, _mm256_sub_ps(b, a)))
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[inline]
#[allow(unsafe_code, clippy::too_many_arguments)]
unsafe fn trilerp8_avx2(
    u: std::arch::x86_64::__m256,
    v: std::arch::x86_64::__m256,
    w: std::arch::x86_64::__m256,
    d000: std::arch::x86_64::__m256,
    d100: std::arch::x86_64::__m256,
    d010: std::arch::x86_64::__m256,
    d110: std::arch::x86_64::__m256,
    d001: std::arch::x86_64::__m256,
    d101: std::arch::x86_64::__m256,
    d011: std::arch::x86_64::__m256,
    d111: std::arch::x86_64::__m256,
) -> std::arch::x86_64::__m256 {
    // SAFETY: Caller has AVX2 enabled.
    unsafe {
        let c00 = lerp8_avx2(u, d000, d100);
        let c10 = lerp8_avx2(u, d010, d110);
        let c01 = lerp8_avx2(u, d001, d101);
        let c11 = lerp8_avx2(u, d011, d111);
        lerp8_avx2(w, lerp8_avx2(v, c00, c10), lerp8_avx2(v, c01, c11))
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[inline]
#[allow(unsafe_code)]
unsafe fn split_8_avx2(
    lo: std::arch::x86_64::__m256d,
    hi: std::arch::x86_64::__m256d,
    offset: f64,
) -> (std::arch::x86_64::__m256i, std::arch::x86_64::__m256) {
    use std::arch::x86_64::*;
    let off = _mm256_set1_pd(offset);
    let a = _mm256_add_pd(lo, off);
    let b = _mm256_add_pd(hi, off);
    let fa = _mm256_floor_pd(a);
    let fb = _mm256_floor_pd(b);
    let iv = _mm256_inserti128_si256::<1>(
        _mm256_castsi128_si256(_mm256_cvttpd_epi32(fa)),
        _mm256_cvttpd_epi32(fb),
    );
    let tv = _mm256_insertf128_ps::<1>(
        _mm256_castps128_ps256(_mm256_cvtpd_ps(_mm256_sub_pd(a, fa))),
        _mm256_cvtpd_ps(_mm256_sub_pd(b, fb)),
    );
    (iv, tv)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[inline]
#[allow(unsafe_code)]
unsafe fn lookup16_avx2(
    lo: std::arch::x86_64::__m256,
    hi: std::arch::x86_64::__m256,
    hv: std::arch::x86_64::__m256i,
    hi_mask: std::arch::x86_64::__m256,
) -> std::arch::x86_64::__m256 {
    use std::arch::x86_64::*;
    _mm256_blendv_ps(
        _mm256_permutevar8x32_ps(lo, hv),
        _mm256_permutevar8x32_ps(hi, hv),
        hi_mask,
    )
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

/// Split a coordinate into its lattice index and fraction when `|v| < 2^30`.
#[inline(always)]
fn split_coordinate_small(v: f64) -> (i32, f64) {
    // Around 3 × 2^51 consecutive doubles are one unit apart.
    // The bias has zero low bits, so these bits encode the rounded integer.
    const BIAS: f64 = (3_u64 << 51) as f64;
    let nearest = (v + BIAS).to_bits() as i32;
    let index = nearest - i32::from(f64::from(nearest) > v);
    (index, v - f64::from(index))
}

/// Split a coordinate into its lattice index and fraction.
#[inline(always)]
fn split_coordinate(v: f64) -> (i32, f64) {
    if v.abs() < 1_073_741_824.0 {
        split_coordinate_small(v)
    } else {
        let base = floor(v);
        (base as i32, v - base)
    }
}

/// Perlin's quintic fade, `6t^5 - 15t^4 + 10t^3`, in vanilla's grouping.
#[cfg_attr(
    any(
        all(target_arch = "x86_64", target_feature = "sse"),
        all(target_arch = "wasm32", target_feature = "simd128")
    ),
    allow(dead_code)
)]
#[inline(always)]
pub(crate) fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

#[inline(always)]
pub(crate) fn lerp(t: f32, a: f32, b: f32) -> f32 {
    a + t * (b - a)
}

/// One layer of Perlin's improved noise: a shuffled lattice and a random
/// offset. Element 256 duplicates element 0 so `(i & 255) + 1` reads the next
/// entry without another mask.
#[derive(Clone, Debug)]
pub struct Gradient {
    offset: [f64; 3],
    lattice: [u8; 257],
}

impl Gradient {
    pub fn new(random: &mut impl Rng) -> Self {
        let offset = std::array::from_fn(|_| random.next_double() * 256.0);
        let mut lattice = [0u8; 257];
        for (i, slot) in lattice[..256].iter_mut().enumerate() {
            *slot = i as u8;
        }
        for i in 0..256 {
            let j = i + random.next_int_below(256 - i as i32) as usize;
            lattice.swap(i, j);
        }
        lattice[256] = lattice[0];
        Self { offset, lattice }
    }

    /// The noise at a point.
    #[inline]
    pub fn sample(&self, x: f64, y: f64, z: f64) -> f32 {
        let (x, y, z) = (x + self.offset[0], y + self.offset[1], z + self.offset[2]);
        let ((ix, tx), (iy, ty), (iz, tz)) = (
            split_coordinate(x),
            split_coordinate(y),
            split_coordinate(z),
        );
        self.sample_cell(ix, iy, iz, tx as f32, ty as f32, tz as f32, ty as f32)
    }

    /// The noise at a point already wrapped into `[-2^24, 2^24]`.
    #[inline]
    pub(crate) fn sample_wrapped(&self, x: f64, y: f64, z: f64) -> f32 {
        let (x, y, z) = (x + self.offset[0], y + self.offset[1], z + self.offset[2]);
        let ((ix, tx), (iy, ty), (iz, tz)) = (
            split_coordinate_small(x),
            split_coordinate_small(y),
            split_coordinate_small(z),
        );
        self.sample_cell(ix, iy, iz, tx as f32, ty as f32, tz as f32, ty as f32)
    }

    /// The noise with its y axis smeared: the gradients see y snapped down
    /// to a multiple of `y_step` (after capping it at `y_cap` when that is
    /// non-negative), while the fade still follows the true y.
    #[inline]
    pub fn sample_smeared(&self, x: f64, y: f64, z: f64, y_step: f64, y_cap: f64) -> f32 {
        let (x, y, z) = (x + self.offset[0], y + self.offset[1], z + self.offset[2]);
        let ((ix, tx), (iy, ty), (iz, tz)) = (
            split_coordinate(x),
            split_coordinate(y),
            split_coordinate(z),
        );
        let snap = if y_step == 0.0 || y_step >= 1.000_001 {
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
            ix,
            iy,
            iz,
            tx as f32,
            (ty - snap) as f32,
            tz as f32,
            ty as f32,
        )
    }

    /// As [`Self::sample_smeared`] for coordinates already wrapped into `[-2^24, 2^24]`
    /// and a positive `y_step < 1.000_001`.
    #[inline]
    pub(crate) fn sample_smeared_wrapped(
        &self,
        x: f64,
        y: f64,
        z: f64,
        y_step: f64,
        y_cap: f64,
    ) -> f32 {
        let (x, y, z) = (x + self.offset[0], y + self.offset[1], z + self.offset[2]);
        let ((ix, tx), (iy, ty), (iz, tz)) = (
            split_coordinate_small(x),
            split_coordinate_small(y),
            split_coordinate_small(z),
        );
        let capped = if y_cap >= 0.0 && y_cap < ty {
            y_cap
        } else {
            ty
        };
        let snap = floor(capped / y_step + 1.0e-7) * y_step;
        self.sample_cell(
            ix,
            iy,
            iz,
            tx as f32,
            (ty - snap) as f32,
            tz as f32,
            ty as f32,
        )
    }

    /// Looks up the eight gradient indices (low-x and high-x four-tuples) for a cell.
    #[inline(always)]
    fn cell_hashes(&self, ix: i32, iy: i32, iz: i32) -> ([usize; 4], [usize; 4]) {
        let lat = &self.lattice;
        let ix = (ix & 255) as usize;
        let a = i32::from(lat[ix]);
        let b = i32::from(lat[ix + 1]);
        let ay = ((a + iy) & 255) as usize;
        let by = ((b + iy) & 255) as usize;
        let aa = i32::from(lat[ay]);
        let ab = i32::from(lat[ay + 1]);
        let ba = i32::from(lat[by]);
        let bb = i32::from(lat[by + 1]);
        let aa_z = ((aa + iz) & 255) as usize;
        let ab_z = ((ab + iz) & 255) as usize;
        let ba_z = ((ba + iz) & 255) as usize;
        let bb_z = ((bb + iz) & 255) as usize;

        let hl = [
            usize::from(lat[aa_z] & 15),
            usize::from(lat[ab_z] & 15),
            usize::from(lat[aa_z + 1] & 15),
            usize::from(lat[ab_z + 1] & 15),
        ];
        let hh = [
            usize::from(lat[ba_z] & 15),
            usize::from(lat[bb_z] & 15),
            usize::from(lat[ba_z + 1] & 15),
            usize::from(lat[bb_z + 1] & 15),
        ];
        (hl, hh)
    }

    /// The noise within one cell, fading along y by the unsmeared fraction.
    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn sample_cell(&self, ix: i32, iy: i32, iz: i32, x: f32, y: f32, z: f32, fade_y: f32) -> f32 {
        let (hl, hh) = self.cell_hashes(ix, iy, iz);
        cell_interp(hl, hh, x, y, z, fade_y)
    }

    /// Evaluates two wrapped gradient noises together using 8-lane AVX2.
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    #[inline]
    #[allow(unsafe_code, clippy::too_many_arguments)]
    pub(crate) unsafe fn sample_wrapped_pair_avx2(
        &self,
        xa: f64,
        ya: f64,
        za: f64,
        other: &Self,
        xb: f64,
        yb: f64,
        zb: f64,
    ) -> (f32, f32) {
        use std::arch::x86_64::*;

        let va = _mm256_set_pd(
            0.0,
            za + self.offset[2],
            ya + self.offset[1],
            xa + self.offset[0],
        );
        let vb = _mm256_set_pd(
            0.0,
            zb + other.offset[2],
            yb + other.offset[1],
            xb + other.offset[0],
        );
        let fla = _mm256_floor_pd(va);
        let flb = _mm256_floor_pd(vb);
        let fraca = _mm256_sub_pd(va, fla);
        let fracb = _mm256_sub_pd(vb, flb);
        let idxa = _mm256_cvttpd_epi32(fla);
        let idxb = _mm256_cvttpd_epi32(flb);
        let mut ia = [0i32; 4];
        let mut ib = [0i32; 4];
        // SAFETY: local 4-element arrays match 128-bit store widths.
        unsafe {
            _mm_storeu_si128(ia.as_mut_ptr().cast(), idxa);
            _mm_storeu_si128(ib.as_mut_ptr().cast(), idxb);
        }
        let (hl_a, hh_a) = self.cell_hashes(ia[0], ia[1], ia[2]);
        let (hl_b, hh_b) = other.cell_hashes(ib[0], ib[1], ib[2]);
        let tfa = _mm256_cvtpd_ps(fraca);
        let tfb = _mm256_cvtpd_ps(fracb);
        let t = _mm256_insertf128_ps::<1>(_mm256_castps128_ps256(tfa), tfb);
        cell_interp_pair_avx2(hl_a, hh_a, hl_b, hh_b, t, t)
    }

    /// Evaluates two smeared wrapped gradient noises together using 8-lane AVX2.
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    #[inline]
    #[allow(unsafe_code, clippy::too_many_arguments)]
    pub(crate) unsafe fn sample_smeared_wrapped_pair_avx2(
        &self,
        xa: f64,
        ya: f64,
        za: f64,
        y_step_a: f64,
        y_cap_a: f64,
        other: &Self,
        xb: f64,
        yb: f64,
        zb: f64,
        y_step_b: f64,
        y_cap_b: f64,
    ) -> (f32, f32) {
        use std::arch::x86_64::*;

        let va = _mm256_set_pd(
            0.0,
            za + self.offset[2],
            ya + self.offset[1],
            xa + self.offset[0],
        );
        let vb = _mm256_set_pd(
            0.0,
            zb + other.offset[2],
            yb + other.offset[1],
            xb + other.offset[0],
        );
        let fla = _mm256_floor_pd(va);
        let flb = _mm256_floor_pd(vb);
        let fraca = _mm256_sub_pd(va, fla);
        let fracb = _mm256_sub_pd(vb, flb);
        let idxa = _mm256_cvttpd_epi32(fla);
        let idxb = _mm256_cvttpd_epi32(flb);
        let mut ia = [0i32; 4];
        let mut ib = [0i32; 4];
        let mut fa = [0.0f64; 4];
        let mut fb = [0.0f64; 4];
        // SAFETY: local 4-element arrays match 128-bit and 256-bit store widths.
        unsafe {
            _mm_storeu_si128(ia.as_mut_ptr().cast(), idxa);
            _mm_storeu_si128(ib.as_mut_ptr().cast(), idxb);
            _mm256_storeu_pd(fa.as_mut_ptr(), fraca);
            _mm256_storeu_pd(fb.as_mut_ptr(), fracb);
        }
        let tya = fa[1];
        let tyb = fb[1];
        let snap_a = {
            let capped = if y_cap_a >= 0.0 && y_cap_a < tya {
                y_cap_a
            } else {
                tya
            };
            floor(capped / y_step_a + 1.0e-7) * y_step_a
        };
        let snap_b = {
            let capped = if y_cap_b >= 0.0 && y_cap_b < tyb {
                y_cap_b
            } else {
                tyb
            };
            floor(capped / y_step_b + 1.0e-7) * y_step_b
        };
        let (hl_a, hh_a) = self.cell_hashes(ia[0], ia[1], ia[2]);
        let (hl_b, hh_b) = other.cell_hashes(ib[0], ib[1], ib[2]);
        let t_fade = _mm256_insertf128_ps::<1>(
            _mm256_castps128_ps256(_mm256_cvtpd_ps(fraca)),
            _mm256_cvtpd_ps(fracb),
        );
        let t_grad = _mm256_set_ps(
            0.0,
            fb[2] as f32,
            (tyb - snap_b) as f32,
            fb[0] as f32,
            0.0,
            fa[2] as f32,
            (tya - snap_a) as f32,
            fa[0] as f32,
        );
        cell_interp_pair_avx2(hl_a, hh_a, hl_b, hh_b, t_grad, t_fade)
    }

    /// Evaluates eight vertical heights at a fixed wrapped `(x, z)` in 8-lane AVX2.
    /// Each lane holds one independent y coordinate, avoiding gradient transposes
    /// and horizontal reductions while reusing the shared `x` and `z` setup.
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    #[inline]
    #[allow(unsafe_code)]
    pub(crate) unsafe fn sample_wrapped_8y_avx2(
        &self,
        x: f64,
        ys: [f64; 8],
        z: f64,
    ) -> std::arch::x86_64::__m256 {
        use std::arch::x86_64::*;
        // SAFETY: `ys` holds 8 `f64` values; both 4-lane loads stay in bounds.
        let y_lo = unsafe { _mm256_loadu_pd(ys.as_ptr()) };
        let y_hi = unsafe { _mm256_loadu_pd(ys.as_ptr().add(4)) };
        unsafe { self.sample_wrapped_8y_regs_avx2(x, y_lo, y_hi, z) }
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    #[inline]
    #[allow(unsafe_code)]
    pub(crate) unsafe fn sample_wrapped_8y_regs_avx2(
        &self,
        x: f64,
        ys_lo: std::arch::x86_64::__m256d,
        ys_hi: std::arch::x86_64::__m256d,
        z: f64,
    ) -> std::arch::x86_64::__m256 {
        use std::arch::x86_64::*;

        let (ix, tx_d) = split_coordinate_small(x + self.offset[0]);
        let (iz, tz_d) = split_coordinate_small(z + self.offset[2]);
        let off_y = _mm256_set1_pd(self.offset[1]);
        let y_lo = _mm256_add_pd(ys_lo, off_y);
        let y_hi = _mm256_add_pd(ys_hi, off_y);
        let fl_lo = _mm256_floor_pd(y_lo);
        let fl_hi = _mm256_floor_pd(y_hi);
        let frac_lo = _mm256_sub_pd(y_lo, fl_lo);
        let frac_hi = _mm256_sub_pd(y_hi, fl_hi);
        let iy_lo = _mm256_cvttpd_epi32(fl_lo);
        let iy_hi = _mm256_cvttpd_epi32(fl_hi);
        let iy_v = _mm256_inserti128_si256::<1>(_mm256_castsi128_si256(iy_lo), iy_hi);
        let ty = _mm256_insertf128_ps::<1>(
            _mm256_castps128_ps256(_mm256_cvtpd_ps(frac_lo)),
            _mm256_cvtpd_ps(frac_hi),
        );
        self.cell_interp_8y_avx2(ix, iy_v, iz, tx_d as f32, ty, ty, tz_d as f32)
    }

    /// Evaluates eight vertical heights with y-smearing at a fixed wrapped `(x, z)`
    /// in 8-lane AVX2.
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    #[inline]
    #[allow(unsafe_code)]
    pub(crate) unsafe fn sample_smeared_wrapped_8y_avx2(
        &self,
        x: f64,
        ys: [f64; 8],
        z: f64,
        y_step: f64,
        y_caps: [f64; 8],
    ) -> std::arch::x86_64::__m256 {
        use std::arch::x86_64::*;
        // SAFETY: `ys` and `y_caps` hold 8 `f64` values each.
        let y_lo = unsafe { _mm256_loadu_pd(ys.as_ptr()) };
        let y_hi = unsafe { _mm256_loadu_pd(ys.as_ptr().add(4)) };
        let cap_lo = unsafe { _mm256_loadu_pd(y_caps.as_ptr()) };
        let cap_hi = unsafe { _mm256_loadu_pd(y_caps.as_ptr().add(4)) };
        unsafe {
            self.sample_smeared_wrapped_8y_regs_avx2(x, y_lo, y_hi, z, y_step, cap_lo, cap_hi)
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    #[inline]
    #[allow(unsafe_code, clippy::too_many_arguments)]
    pub(crate) unsafe fn sample_smeared_wrapped_8y_regs_avx2(
        &self,
        x: f64,
        ys_lo: std::arch::x86_64::__m256d,
        ys_hi: std::arch::x86_64::__m256d,
        z: f64,
        y_step: f64,
        cap_lo: std::arch::x86_64::__m256d,
        cap_hi: std::arch::x86_64::__m256d,
    ) -> std::arch::x86_64::__m256 {
        use std::arch::x86_64::*;

        let (ix, tx_d) = split_coordinate_small(x + self.offset[0]);
        let (iz, tz_d) = split_coordinate_small(z + self.offset[2]);
        let off_y = _mm256_set1_pd(self.offset[1]);
        let y_lo = _mm256_add_pd(ys_lo, off_y);
        let y_hi = _mm256_add_pd(ys_hi, off_y);
        let fl_lo = _mm256_floor_pd(y_lo);
        let fl_hi = _mm256_floor_pd(y_hi);
        let frac_lo = _mm256_sub_pd(y_lo, fl_lo);
        let frac_hi = _mm256_sub_pd(y_hi, fl_hi);
        let iy_lo = _mm256_cvttpd_epi32(fl_lo);
        let iy_hi = _mm256_cvttpd_epi32(fl_hi);
        let iy_v = _mm256_inserti128_si256::<1>(_mm256_castsi128_si256(iy_lo), iy_hi);
        let zero = _mm256_setzero_pd();
        let step_v = _mm256_set1_pd(y_step);
        let eps_v = _mm256_set1_pd(1.0e-7);
        let pick_lo = _mm256_and_pd(
            _mm256_cmp_pd::<_CMP_GE_OQ>(cap_lo, zero),
            _mm256_cmp_pd::<_CMP_LT_OQ>(cap_lo, frac_lo),
        );
        let pick_hi = _mm256_and_pd(
            _mm256_cmp_pd::<_CMP_GE_OQ>(cap_hi, zero),
            _mm256_cmp_pd::<_CMP_LT_OQ>(cap_hi, frac_hi),
        );
        let capped_lo = _mm256_blendv_pd(frac_lo, cap_lo, pick_lo);
        let capped_hi = _mm256_blendv_pd(frac_hi, cap_hi, pick_hi);
        let snap_lo = _mm256_mul_pd(
            _mm256_floor_pd(_mm256_add_pd(_mm256_div_pd(capped_lo, step_v), eps_v)),
            step_v,
        );
        let snap_hi = _mm256_mul_pd(
            _mm256_floor_pd(_mm256_add_pd(_mm256_div_pd(capped_hi, step_v), eps_v)),
            step_v,
        );
        let grad_lo = _mm256_sub_pd(frac_lo, snap_lo);
        let grad_hi = _mm256_sub_pd(frac_hi, snap_hi);
        let ty_grad = _mm256_insertf128_ps::<1>(
            _mm256_castps128_ps256(_mm256_cvtpd_ps(grad_lo)),
            _mm256_cvtpd_ps(grad_hi),
        );
        let ty_fade = _mm256_insertf128_ps::<1>(
            _mm256_castps128_ps256(_mm256_cvtpd_ps(frac_lo)),
            _mm256_cvtpd_ps(frac_hi),
        );
        self.cell_interp_8y_avx2(ix, iy_v, iz, tx_d as f32, ty_grad, ty_fade, tz_d as f32)
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    #[inline]
    #[allow(unsafe_code, clippy::too_many_arguments)]
    fn cell_interp_8y_avx2(
        &self,
        ix: i32,
        iy_v: std::arch::x86_64::__m256i,
        iz: i32,
        tx: f32,
        ty: std::arch::x86_64::__m256,
        fade_y: std::arch::x86_64::__m256,
        tz: f32,
    ) -> std::arch::x86_64::__m256 {
        use std::arch::x86_64::*;

        let u = _mm256_set1_ps(fade(tx));
        let w = _mm256_set1_ps(fade(tz));
        // SAFETY: Caller has AVX2 enabled.
        let v = unsafe { fade8_avx2(fade_y) };
        let ty1 = _mm256_sub_ps(ty, _mm256_set1_ps(1.0));
        let tx1 = tx - 1.0;
        let tz1 = tz - 1.0;

        let iy0 = _mm256_cvtsi256_si32(iy_v);
        if _mm256_movemask_epi8(_mm256_cmpeq_epi32(iy_v, _mm256_set1_epi32(iy0))) == -1 {
            let (hl, hh) = self.cell_hashes(ix, iy0, iz);
            let dot_uniform = |h: usize, cx: f32, cy: __m256, cz: f32| {
                let g = GRADIENTS.0[h];
                let xz = g[0] * cx + g[2] * cz;
                _mm256_add_ps(_mm256_set1_ps(xz), _mm256_mul_ps(_mm256_set1_ps(g[1]), cy))
            };
            // SAFETY: Caller has AVX2 enabled.
            return unsafe {
                trilerp8_avx2(
                    u,
                    v,
                    w,
                    dot_uniform(hl[0], tx, ty, tz),
                    dot_uniform(hh[0], tx1, ty, tz),
                    dot_uniform(hl[1], tx, ty1, tz),
                    dot_uniform(hh[1], tx1, ty1, tz),
                    dot_uniform(hl[2], tx, ty, tz1),
                    dot_uniform(hh[2], tx1, ty, tz1),
                    dot_uniform(hl[3], tx, ty1, tz1),
                    dot_uniform(hh[3], tx1, ty1, tz1),
                )
            };
        }

        let mut iy = [0i32; 8];
        // SAFETY: `iy` holds 8 `i32` values matching 256-bit store width.
        unsafe { _mm256_storeu_si256(iy.as_mut_ptr().cast(), iy_v) };

        let lat = &self.lattice;
        let ix_u = (ix & 255) as usize;
        let a = i32::from(lat[ix_u]);
        let b = i32::from(lat[ix_u + 1]);

        let mut h = [[0i32; 8]; 8];
        for k in 0..8 {
            if k > 0 && iy[k] == iy[k - 1] {
                for row in &mut h {
                    row[k] = row[k - 1];
                }
                continue;
            }
            let ay = ((a + iy[k]) & 255) as usize;
            let by = ((b + iy[k]) & 255) as usize;
            let aa_z = ((i32::from(lat[ay]) + iz) & 255) as usize;
            let ab_z = ((i32::from(lat[ay + 1]) + iz) & 255) as usize;
            let ba_z = ((i32::from(lat[by]) + iz) & 255) as usize;
            let bb_z = ((i32::from(lat[by + 1]) + iz) & 255) as usize;
            h[0][k] = i32::from(lat[aa_z] & 15);
            h[1][k] = i32::from(lat[ba_z] & 15);
            h[2][k] = i32::from(lat[ab_z] & 15);
            h[3][k] = i32::from(lat[bb_z] & 15);
            h[4][k] = i32::from(lat[aa_z + 1] & 15);
            h[5][k] = i32::from(lat[ba_z + 1] & 15);
            h[6][k] = i32::from(lat[ab_z + 1] & 15);
            h[7][k] = i32::from(lat[bb_z + 1] & 15);
        }

        // SAFETY: constant 8-element arrays match 256-bit load width.
        let (gx_lo_base, gx_hi_base, gy_lo, gy_hi, gz_lo_base, gz_hi_base) = unsafe {
            (
                _mm256_loadu_ps(GX_LO.as_ptr()),
                _mm256_loadu_ps(GX_HI.as_ptr()),
                _mm256_loadu_ps(GY_LO.as_ptr()),
                _mm256_loadu_ps(GY_HI.as_ptr()),
                _mm256_loadu_ps(GZ_LO.as_ptr()),
                _mm256_loadu_ps(GZ_HI.as_ptr()),
            )
        };
        let tx_v = _mm256_set1_ps(tx);
        let tx1_v = _mm256_set1_ps(tx1);
        let tz_v = _mm256_set1_ps(tz);
        let tz1_v = _mm256_set1_ps(tz1);
        let gx_tx_lo = _mm256_mul_ps(gx_lo_base, tx_v);
        let gx_tx_hi = _mm256_mul_ps(gx_hi_base, tx_v);
        let gx_tx1_lo = _mm256_mul_ps(gx_lo_base, tx1_v);
        let gx_tx1_hi = _mm256_mul_ps(gx_hi_base, tx1_v);
        let gz_tz_lo = _mm256_mul_ps(gz_lo_base, tz_v);
        let gz_tz_hi = _mm256_mul_ps(gz_hi_base, tz_v);
        let gz_tz1_lo = _mm256_mul_ps(gz_lo_base, tz1_v);
        let gz_tz1_hi = _mm256_mul_ps(gz_hi_base, tz1_v);
        // Every entry in `GRADIENTS` has at least one zero component, so
        // `(gx*tx + gz*tz) + gy*ty` is bit-identical to `(gx*tx + gy*ty) + gz*tz`.
        let gxz_00 = (
            _mm256_add_ps(gx_tx_lo, gz_tz_lo),
            _mm256_add_ps(gx_tx_hi, gz_tz_hi),
        );
        let gxz_10 = (
            _mm256_add_ps(gx_tx1_lo, gz_tz_lo),
            _mm256_add_ps(gx_tx1_hi, gz_tz_hi),
        );
        let gxz_01 = (
            _mm256_add_ps(gx_tx_lo, gz_tz1_lo),
            _mm256_add_ps(gx_tx_hi, gz_tz1_hi),
        );
        let gxz_11 = (
            _mm256_add_ps(gx_tx1_lo, gz_tz1_lo),
            _mm256_add_ps(gx_tx1_hi, gz_tz1_hi),
        );

        // SAFETY: Caller has AVX2 enabled and each `h[i]` holds 8 `i32` values.
        unsafe {
            let dot = |row: &[i32; 8], gxz: (__m256, __m256), y: __m256| {
                let hv = _mm256_loadu_si256(row.as_ptr().cast());
                let hi_mask = _mm256_castsi256_ps(_mm256_slli_epi32::<28>(hv));
                let xz = lookup16_avx2(gxz.0, gxz.1, hv, hi_mask);
                let gy = lookup16_avx2(gy_lo, gy_hi, hv, hi_mask);
                _mm256_add_ps(xz, _mm256_mul_ps(gy, y))
            };
            trilerp8_avx2(
                u,
                v,
                w,
                dot(&h[0], gxz_00, ty),
                dot(&h[1], gxz_10, ty),
                dot(&h[2], gxz_00, ty1),
                dot(&h[3], gxz_10, ty1),
                dot(&h[4], gxz_01, ty),
                dot(&h[5], gxz_11, ty),
                dot(&h[6], gxz_01, ty1),
                dot(&h[7], gxz_11, ty1),
            )
        }
    }

    /// Evaluates eight wrapped 2D samples in 8-lane AVX2: `(a, 0.0, b)` when
    /// `XY` is false, or `(a, b, 0.0)` when `XY` is true.
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    #[inline]
    #[allow(unsafe_code)]
    pub(crate) unsafe fn sample_plane_8_regs_avx2<const XY: bool>(
        &self,
        a_lo: std::arch::x86_64::__m256d,
        a_hi: std::arch::x86_64::__m256d,
        b_lo: std::arch::x86_64::__m256d,
        b_hi: std::arch::x86_64::__m256d,
    ) -> std::arch::x86_64::__m256 {
        use std::arch::x86_64::*;

        // SAFETY: Caller has AVX2 enabled.
        let (ix_v, tx) = unsafe { split_8_avx2(a_lo, a_hi, self.offset[0]) };
        let (ib_v, tb) = unsafe { split_8_avx2(b_lo, b_hi, self.offset[if XY { 1 } else { 2 }]) };
        let (ic, tc_d) = split_coordinate_small(self.offset[if XY { 2 } else { 1 }]);
        let tc = tc_d as f32;
        let tc1 = tc - 1.0;

        // SAFETY: Caller has AVX2 enabled.
        let (u, fb) = unsafe { (fade8_avx2(tx), fade8_avx2(tb)) };
        let fc = _mm256_set1_ps(fade(tc));
        let (v, w) = if XY { (fb, fc) } else { (fc, fb) };
        let one = _mm256_set1_ps(1.0);
        let tx1 = _mm256_sub_ps(tx, one);
        let tb1 = _mm256_sub_ps(tb, one);

        let ix0 = _mm256_cvtsi256_si32(ix_v);
        let ib0 = _mm256_cvtsi256_si32(ib_v);
        let same_cell = _mm256_movemask_epi8(_mm256_and_si256(
            _mm256_cmpeq_epi32(ix_v, _mm256_set1_epi32(ix0)),
            _mm256_cmpeq_epi32(ib_v, _mm256_set1_epi32(ib0)),
        )) == -1;
        if same_cell {
            let (hl, hh) = if XY {
                self.cell_hashes(ix0, ib0, ic)
            } else {
                self.cell_hashes(ix0, ic, ib0)
            };
            let dot_uniform = |h: usize, cx: __m256, cb: __m256, cc: f32| {
                let g = GRADIENTS.0[h];
                if XY {
                    let xy = _mm256_add_ps(
                        _mm256_mul_ps(_mm256_set1_ps(g[0]), cx),
                        _mm256_mul_ps(_mm256_set1_ps(g[1]), cb),
                    );
                    _mm256_add_ps(xy, _mm256_set1_ps(g[2] * cc))
                } else {
                    let xy = _mm256_add_ps(
                        _mm256_mul_ps(_mm256_set1_ps(g[0]), cx),
                        _mm256_set1_ps(g[1] * cc),
                    );
                    _mm256_add_ps(xy, _mm256_mul_ps(_mm256_set1_ps(g[2]), cb))
                }
            };
            // SAFETY: Caller has AVX2 enabled.
            return unsafe {
                if XY {
                    trilerp8_avx2(
                        u,
                        v,
                        w,
                        dot_uniform(hl[0], tx, tb, tc),
                        dot_uniform(hh[0], tx1, tb, tc),
                        dot_uniform(hl[1], tx, tb1, tc),
                        dot_uniform(hh[1], tx1, tb1, tc),
                        dot_uniform(hl[2], tx, tb, tc1),
                        dot_uniform(hh[2], tx1, tb, tc1),
                        dot_uniform(hl[3], tx, tb1, tc1),
                        dot_uniform(hh[3], tx1, tb1, tc1),
                    )
                } else {
                    trilerp8_avx2(
                        u,
                        v,
                        w,
                        dot_uniform(hl[0], tx, tb, tc),
                        dot_uniform(hh[0], tx1, tb, tc),
                        dot_uniform(hl[1], tx, tb, tc1),
                        dot_uniform(hh[1], tx1, tb, tc1),
                        dot_uniform(hl[2], tx, tb1, tc),
                        dot_uniform(hh[2], tx1, tb1, tc),
                        dot_uniform(hl[3], tx, tb1, tc1),
                        dot_uniform(hh[3], tx1, tb1, tc1),
                    )
                }
            };
        }

        let mut ix = [0i32; 8];
        let mut ib = [0i32; 8];
        // SAFETY: `ix` and `ib` hold 8 `i32` values each.
        unsafe {
            _mm256_storeu_si256(ix.as_mut_ptr().cast(), ix_v);
            _mm256_storeu_si256(ib.as_mut_ptr().cast(), ib_v);
        }
        let mut h = [[0i32; 8]; 8];
        for k in 0..8 {
            if k > 0 && ix[k] == ix[k - 1] && ib[k] == ib[k - 1] {
                for row in &mut h {
                    row[k] = row[k - 1];
                }
                continue;
            }
            let (hl, hh) = if XY {
                self.cell_hashes(ix[k], ib[k], ic)
            } else {
                self.cell_hashes(ix[k], ic, ib[k])
            };
            h[0][k] = hl[0] as i32;
            h[1][k] = hh[0] as i32;
            h[2][k] = hl[1] as i32;
            h[3][k] = hh[1] as i32;
            h[4][k] = hl[2] as i32;
            h[5][k] = hh[2] as i32;
            h[6][k] = hl[3] as i32;
            h[7][k] = hh[3] as i32;
        }

        // SAFETY: constant 8-element arrays match 256-bit load width.
        let (gx_lo, gx_hi, gy_lo, gy_hi, gz_lo, gz_hi) = unsafe {
            (
                _mm256_loadu_ps(GX_LO.as_ptr()),
                _mm256_loadu_ps(GX_HI.as_ptr()),
                _mm256_loadu_ps(GY_LO.as_ptr()),
                _mm256_loadu_ps(GY_HI.as_ptr()),
                _mm256_loadu_ps(GZ_LO.as_ptr()),
                _mm256_loadu_ps(GZ_HI.as_ptr()),
            )
        };
        let (gb_lo, gb_hi, gc_lo, gc_hi) = if XY {
            (gy_lo, gy_hi, gz_lo, gz_hi)
        } else {
            (gz_lo, gz_hi, gy_lo, gy_hi)
        };
        let gc0 = (
            _mm256_mul_ps(gc_lo, _mm256_set1_ps(tc)),
            _mm256_mul_ps(gc_hi, _mm256_set1_ps(tc)),
        );
        let gc1 = (
            _mm256_mul_ps(gc_lo, _mm256_set1_ps(tc1)),
            _mm256_mul_ps(gc_hi, _mm256_set1_ps(tc1)),
        );

        // SAFETY: Caller has AVX2 enabled and each `h[i]` holds 8 `i32` values.
        unsafe {
            let dot = |row: &[i32; 8], cx: __m256, cb: __m256, gc: (__m256, __m256)| {
                let hv = _mm256_loadu_si256(row.as_ptr().cast());
                let hi_mask = _mm256_castsi256_ps(_mm256_slli_epi32::<28>(hv));
                let gx = lookup16_avx2(gx_lo, gx_hi, hv, hi_mask);
                let gb = lookup16_avx2(gb_lo, gb_hi, hv, hi_mask);
                let c = lookup16_avx2(gc.0, gc.1, hv, hi_mask);
                if XY {
                    _mm256_add_ps(
                        _mm256_add_ps(_mm256_mul_ps(gx, cx), _mm256_mul_ps(gb, cb)),
                        c,
                    )
                } else {
                    _mm256_add_ps(
                        _mm256_add_ps(_mm256_mul_ps(gx, cx), c),
                        _mm256_mul_ps(gb, cb),
                    )
                }
            };
            if XY {
                trilerp8_avx2(
                    u,
                    v,
                    w,
                    dot(&h[0], tx, tb, gc0),
                    dot(&h[1], tx1, tb, gc0),
                    dot(&h[2], tx, tb1, gc0),
                    dot(&h[3], tx1, tb1, gc0),
                    dot(&h[4], tx, tb, gc1),
                    dot(&h[5], tx1, tb, gc1),
                    dot(&h[6], tx, tb1, gc1),
                    dot(&h[7], tx1, tb1, gc1),
                )
            } else {
                trilerp8_avx2(
                    u,
                    v,
                    w,
                    dot(&h[0], tx, tb, gc0),
                    dot(&h[1], tx1, tb, gc0),
                    dot(&h[2], tx, tb, gc1),
                    dot(&h[3], tx1, tb, gc1),
                    dot(&h[4], tx, tb1, gc0),
                    dot(&h[5], tx1, tb1, gc0),
                    dot(&h[6], tx, tb1, gc1),
                    dot(&h[7], tx1, tb1, gc1),
                )
            }
        }
    }
}

/// Evaluates two independent 3D Perlin cells side-by-side in 8-lane AVX2
/// without FMA, preserving exact IEEE-754 single-precision rounding order.
/// `t_grad` holds `[xa, ya, za, 0, xb, yb, zb, 0]` for gradient dot products
/// and `t_fade` holds `[xa, fade_ya, za, 0, xb, fade_yb, zb, 0]` for fade.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[inline]
#[allow(unsafe_code, clippy::too_many_arguments)]
fn cell_interp_pair_avx2(
    hl_a: [usize; 4],
    hh_a: [usize; 4],
    hl_b: [usize; 4],
    hh_b: [usize; 4],
    t_grad: std::arch::x86_64::__m256,
    t_fade: std::arch::x86_64::__m256,
) -> (f32, f32) {
    use std::arch::x86_64::*;

    #[target_feature(enable = "avx2")]
    #[inline]
    unsafe fn load8(ha: usize, hb: usize) -> __m256 {
        // SAFETY: `GRADIENTS` is 16-byte aligned with 16 entries and indices are masked to 0..16.
        let lo = unsafe { _mm_load_ps(GRADIENTS.0[ha & 15].as_ptr()) };
        let hi = unsafe { _mm_load_ps(GRADIENTS.0[hb & 15].as_ptr()) };
        _mm256_insertf128_ps::<1>(_mm256_castps128_ps256(lo), hi)
    }

    #[target_feature(enable = "avx2")]
    #[inline]
    unsafe fn dots8(ha: [usize; 4], hb: [usize; 4], xs: __m256, ys: __m256, zs: __m256) -> __m256 {
        // SAFETY: Caller has AVX2 enabled and gradient indices are masked inside `load8`.
        let (r0, r1, r2, r3) = unsafe {
            (
                load8(ha[0], hb[0]),
                load8(ha[1], hb[1]),
                load8(ha[2], hb[2]),
                load8(ha[3], hb[3]),
            )
        };
        let t0 = _mm256_unpacklo_ps(r0, r1);
        let t1 = _mm256_unpacklo_ps(r2, r3);
        let t2 = _mm256_unpackhi_ps(r0, r1);
        let t3 = _mm256_unpackhi_ps(r2, r3);
        let gx = _mm256_shuffle_ps::<0x44>(t0, t1);
        let gy = _mm256_shuffle_ps::<0xEE>(t0, t1);
        let gz = _mm256_shuffle_ps::<0x44>(t2, t3);
        let xy = _mm256_add_ps(_mm256_mul_ps(gx, xs), _mm256_mul_ps(gy, ys));
        _mm256_add_ps(xy, _mm256_mul_ps(gz, zs))
    }

    let t2 = _mm256_mul_ps(t_fade, t_fade);
    let t3 = _mm256_mul_ps(t2, t_fade);
    let poly = _mm256_add_ps(
        _mm256_mul_ps(
            t_fade,
            _mm256_sub_ps(
                _mm256_mul_ps(t_fade, _mm256_set1_ps(6.0)),
                _mm256_set1_ps(15.0),
            ),
        ),
        _mm256_set1_ps(10.0),
    );
    let f = _mm256_mul_ps(t3, poly);
    let u = _mm256_shuffle_ps::<0x00>(f, f);
    let v = _mm256_shuffle_ps::<0x55>(f, f);
    let w = _mm256_shuffle_ps::<0xAA>(f, f);

    let t1 = _mm256_sub_ps(t_grad, _mm256_set1_ps(1.0));
    let xs_lo = _mm256_shuffle_ps::<0x00>(t_grad, t_grad);
    let xs_hi = _mm256_shuffle_ps::<0x00>(t1, t1);
    let y_pair = _mm256_shuffle_ps::<0x55>(t_grad, t1);
    let ys = _mm256_shuffle_ps::<0x88>(y_pair, y_pair);
    let zs = _mm256_shuffle_ps::<0xAA>(t_grad, t1);
    // SAFETY: Caller has AVX2 enabled.
    let low = unsafe { dots8(hl_a, hl_b, xs_lo, ys, zs) };
    let high = unsafe { dots8(hh_a, hh_b, xs_hi, ys, zs) };
    let d = _mm256_add_ps(low, _mm256_mul_ps(u, _mm256_sub_ps(high, low)));
    let even = _mm256_shuffle_ps::<0x08>(d, d);
    let odd = _mm256_shuffle_ps::<0x0D>(d, d);
    let yz = _mm256_add_ps(even, _mm256_mul_ps(v, _mm256_sub_ps(odd, even)));
    let y1 = _mm256_shuffle_ps::<0x55>(yz, yz);
    let res = _mm256_add_ps(yz, _mm256_mul_ps(w, _mm256_sub_ps(y1, yz)));
    let a = _mm256_cvtss_f32(res);
    let b = _mm_cvtss_f32(_mm256_extractf128_ps::<1>(res));
    (a, b)
}

/// Evaluates all eight gradient dot products and the trilinear fade in four-wide
/// SIMD when available, keeping the exact scalar rounding order.
#[cfg(all(target_arch = "x86_64", target_feature = "sse"))]
#[inline]
#[allow(unsafe_code)]
fn cell_interp(hl: [usize; 4], hh: [usize; 4], x: f32, y: f32, z: f32, fade_y: f32) -> f32 {
    // SAFETY: This function is compiled only when `target_feature = "sse"` is
    // enabled on x86_64 (baseline for the target), so SSE instructions are
    // always supported.
    unsafe { cell_interp_sse(hl, hh, x, y, z, fade_y) }
}

#[cfg(all(target_arch = "x86_64", target_feature = "sse"))]
#[target_feature(enable = "sse")]
#[inline]
fn cell_interp_sse(hl: [usize; 4], hh: [usize; 4], x: f32, y: f32, z: f32, fade_y: f32) -> f32 {
    use std::arch::x86_64::*;

    #[target_feature(enable = "sse")]
    #[inline]
    fn load4(h: usize) -> __m128 {
        let g = GRADIENTS.0[h];
        _mm_set_ps(g[3], g[2], g[1], g[0])
    }

    #[target_feature(enable = "sse")]
    #[inline]
    fn dots(h: [usize; 4], xs: __m128, ys: __m128, zs: __m128) -> __m128 {
        let r0 = load4(h[0]);
        let r1 = load4(h[1]);
        let r2 = load4(h[2]);
        let r3 = load4(h[3]);
        let t0 = _mm_unpacklo_ps(r0, r1);
        let t1 = _mm_unpacklo_ps(r2, r3);
        let t2 = _mm_unpackhi_ps(r0, r1);
        let t3 = _mm_unpackhi_ps(r2, r3);
        let gx = _mm_movelh_ps(t0, t1);
        let gy = _mm_movehl_ps(t1, t0);
        let gz = _mm_movelh_ps(t2, t3);
        let xy = _mm_add_ps(_mm_mul_ps(gx, xs), _mm_mul_ps(gy, ys));
        _mm_add_ps(xy, _mm_mul_ps(gz, zs))
    }

    // Compute fade(x), fade(fade_y), fade(z) together in one 4-lane vector.
    let t = _mm_set_ps(0.0, z, fade_y, x);
    let t2 = _mm_mul_ps(t, t);
    let t3 = _mm_mul_ps(t2, t);
    let poly = _mm_add_ps(
        _mm_mul_ps(
            t,
            _mm_sub_ps(_mm_mul_ps(t, _mm_set1_ps(6.0)), _mm_set1_ps(15.0)),
        ),
        _mm_set1_ps(10.0),
    );
    let f = _mm_mul_ps(t3, poly);
    let u = _mm_shuffle_ps::<0x00>(f, f);
    let v = _mm_shuffle_ps::<0x55>(f, f);
    let w = _mm_cvtss_f32(_mm_shuffle_ps::<0xAA>(f, f));

    let (x1, y1, z1) = (x - 1.0, y - 1.0, z - 1.0);
    let ys = _mm_set_ps(y1, y, y1, y);
    let zs = _mm_set_ps(z1, z1, z, z);
    let low = dots(hl, _mm_set1_ps(x), ys, zs);
    let high = dots(hh, _mm_set1_ps(x1), ys, zs);
    let d = _mm_add_ps(low, _mm_mul_ps(u, _mm_sub_ps(high, low)));
    // Reduce along y: lane 0 = lerp(v, d[0], d[1]), lane 1 = lerp(v, d[2], d[3]).
    let even = _mm_shuffle_ps::<0x08>(d, d);
    let odd = _mm_shuffle_ps::<0x0D>(d, d);
    let yz = _mm_add_ps(even, _mm_mul_ps(v, _mm_sub_ps(odd, even)));
    let y0 = _mm_cvtss_f32(yz);
    let y1_val = _mm_cvtss_f32(_mm_shuffle_ps::<0x55>(yz, yz));
    lerp(w, y0, y1_val)
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[inline]
fn cell_interp(hl: [usize; 4], hh: [usize; 4], x: f32, y: f32, z: f32, fade_y: f32) -> f32 {
    use std::arch::wasm32::*;

    #[inline]
    fn dots(h: [usize; 4], xs: v128, ys: v128, zs: v128) -> v128 {
        let g0 = GRADIENTS.0[h[0]];
        let g1 = GRADIENTS.0[h[1]];
        let g2 = GRADIENTS.0[h[2]];
        let g3 = GRADIENTS.0[h[3]];
        let gx = f32x4(g0[0], g1[0], g2[0], g3[0]);
        let gy = f32x4(g0[1], g1[1], g2[1], g3[1]);
        let gz = f32x4(g0[2], g1[2], g2[2], g3[2]);
        let xy = f32x4_add(f32x4_mul(gx, xs), f32x4_mul(gy, ys));
        f32x4_add(xy, f32x4_mul(gz, zs))
    }

    let t = f32x4(x, fade_y, z, 0.0);
    let t2 = f32x4_mul(t, t);
    let t3 = f32x4_mul(t2, t);
    let poly = f32x4_add(
        f32x4_mul(
            t,
            f32x4_sub(f32x4_mul(t, f32x4_splat(6.0)), f32x4_splat(15.0)),
        ),
        f32x4_splat(10.0),
    );
    let f = f32x4_mul(t3, poly);
    let u = f32x4_splat(f32x4_extract_lane::<0>(f));
    let v = f32x4_splat(f32x4_extract_lane::<1>(f));
    let w = f32x4_extract_lane::<2>(f);

    let (x1, y1, z1) = (x - 1.0, y - 1.0, z - 1.0);
    let ys = f32x4(y, y1, y, y1);
    let zs = f32x4(z, z, z1, z1);
    let low = dots(hl, f32x4_splat(x), ys, zs);
    let high = dots(hh, f32x4_splat(x1), ys, zs);
    let d = f32x4_add(low, f32x4_mul(u, f32x4_sub(high, low)));
    let even = i32x4_shuffle::<0, 2, 0, 2>(d, d);
    let odd = i32x4_shuffle::<1, 3, 1, 3>(d, d);
    let yz = f32x4_add(even, f32x4_mul(v, f32x4_sub(odd, even)));
    lerp(w, f32x4_extract_lane::<0>(yz), f32x4_extract_lane::<1>(yz))
}

#[cfg(not(any(
    all(target_arch = "x86_64", target_feature = "sse"),
    all(target_arch = "wasm32", target_feature = "simd128")
)))]
#[inline]
fn cell_interp(hl: [usize; 4], hh: [usize; 4], x: f32, y: f32, z: f32, fade_y: f32) -> f32 {
    let (x1, y1, z1) = (x - 1.0, y - 1.0, z - 1.0);
    let ys = [y, y1, y, y1];
    let zs = [z, z, z1, z1];
    let u = fade(x);
    let mut d = [0.0f32; 4];
    for i in 0..4 {
        let [lx, ly, lz, _] = GRADIENTS.0[hl[i]];
        let [hx, hy, hz, _] = GRADIENTS.0[hh[i]];
        let low = (lx * x + ly * ys[i]) + lz * zs[i];
        let high = (hx * x1 + hy * ys[i]) + hz * zs[i];
        d[i] = lerp(u, low, high);
    }
    let v = fade(fade_y);
    lerp(fade(z), lerp(v, d[0], d[1]), lerp(v, d[2], d[3]))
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
        let mut copy = [0u8; 256];
        copy.copy_from_slice(&lattice[..256]);
        Self { lattice: copy }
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
            let hash = usize::from(self.lattice[((i + u + row) & 255) as usize] % 12);
            let [gx, gy, _, _] = GRADIENTS.0[hash];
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
        // Each corner sums two signed offsets of magnitude at most 1.
        // Exact fade is in [0, 1]. Its seven f32 operations on [0, 1]
        // have absolute error below 0.00001 (intermediates at most 15).
        // Each of three lerps therefore adds less than 0.0001 to the
        // magnitude bound, including rounding. Accumulate positive terms
        // in sample_both's order so rounding also bounds arbitrary stacks.
        let layers = self.octaves.iter().map(|o| 2.001 * o.amplitude.abs());
        if self.stacked {
            layers.clone().chain(layers).sum()
        } else {
            layers.flat_map(|v| [v, v]).sum()
        }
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
        #[cfg(target_arch = "x86_64")]
        if !self.stacked && std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: Runtime check above guarantees AVX2 support.
            #[allow(unsafe_code)]
            return unsafe { self.sample_both_avx2([x, y, z], [sx, sy, sz]) };
        }
        self.sample_both_scalar([x, y, z], [sx, sy, sz])
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    #[allow(unsafe_code)]
    unsafe fn sample_both_avx2(&self, [x, y, z]: [f64; 3], [sx, sy, sz]: [f64; 3]) -> f32 {
        let mut total = 0.0f32;
        let max_freq = self.octaves.last().map_or(0.0, |o| o.frequency);
        let max_coord = x
            .abs()
            .max(y.abs())
            .max(z.abs())
            .max(sx.abs())
            .max(sy.abs())
            .max(sz.abs());
        let no_wrap = max_coord * max_freq <= 8_388_608.0;
        if no_wrap {
            for octave in &self.octaves {
                let f = octave.frequency;
                // SAFETY: Caller verified AVX2.
                let (a, b) = unsafe {
                    octave.first.sample_wrapped_pair_avx2(
                        x * f,
                        y * f,
                        z * f,
                        &octave.second,
                        sx * f,
                        sy * f,
                        sz * f,
                    )
                };
                total += octave.amplitude * a;
                total += octave.amplitude * b;
            }
        } else {
            for octave in &self.octaves {
                let f = octave.frequency;
                // SAFETY: Caller verified AVX2.
                let (a, b) = unsafe {
                    octave.first.sample_wrapped_pair_avx2(
                        wrap(x * f),
                        wrap(y * f),
                        wrap(z * f),
                        &octave.second,
                        wrap(sx * f),
                        wrap(sy * f),
                        wrap(sz * f),
                    )
                };
                total += octave.amplitude * a;
                total += octave.amplitude * b;
            }
        }
        total
    }

    /// Evaluates eight vertical heights at a fixed `(x, z)` using the volume
    /// scaling convention (`sample_scaled`), bit-identical to eight scalar calls.
    pub fn sample_scaled_8y(
        &self,
        x: i32,
        z: i32,
        ys: [i32; 8],
        xz_scale: f64,
        y_scale: f64,
    ) -> [f32; 8] {
        #[cfg(target_arch = "x86_64")]
        if std::arch::is_x86_feature_detected!("avx2") {
            let (fx, fz) = (f64::from(x), f64::from(z));
            let (sxz, sy) = (xz_scale * STRETCH, y_scale * STRETCH);
            let y_first = ys.map(|y| f64::from(y) * y_scale);
            let y_second = ys.map(|y| f64::from(y) * sy);
            // SAFETY: Runtime check above guarantees AVX2 support.
            #[allow(unsafe_code)]
            return unsafe {
                self.sample_both_8y_avx2(
                    fx * xz_scale,
                    fz * xz_scale,
                    y_first,
                    fx * sxz,
                    fz * sxz,
                    y_second,
                )
            };
        }
        ys.map(|y| self.sample_scaled([x, y, z], xz_scale, y_scale))
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    #[allow(unsafe_code)]
    unsafe fn sample_both_8y_avx2(
        &self,
        x: f64,
        z: f64,
        ys: [f64; 8],
        sx: f64,
        sz: f64,
        sys: [f64; 8],
    ) -> [f32; 8] {
        use std::arch::x86_64::*;

        let mut total = _mm256_setzero_ps();
        let max_freq = self.octaves.last().map_or(0.0, |o| o.frequency);
        let max_xz = x.abs().max(z.abs()).max(sx.abs()).max(sz.abs());
        let mut max_y = 0.0f64;
        for (&y, &sy) in ys.iter().zip(&sys) {
            max_y = max_y.max(y.abs()).max(sy.abs());
        }
        let no_wrap_xz = max_xz * max_freq <= 8_388_608.0;
        let no_wrap_y = max_y * max_freq <= 8_388_608.0;

        let y_lo = unsafe { _mm256_loadu_pd(ys.as_ptr()) };
        let y_hi = unsafe { _mm256_loadu_pd(ys.as_ptr().add(4)) };
        let sy_lo = unsafe { _mm256_loadu_pd(sys.as_ptr()) };
        let sy_hi = unsafe { _mm256_loadu_pd(sys.as_ptr().add(4)) };

        let coord_xz = |v: f64, f: f64| if no_wrap_xz { v * f } else { wrap(v * f) };

        if self.stacked {
            if no_wrap_y {
                for octave in &self.octaves {
                    let f = octave.frequency;
                    let fv = _mm256_set1_pd(f);
                    let amp = _mm256_set1_ps(octave.amplitude);
                    let a = unsafe {
                        octave.first.sample_wrapped_8y_regs_avx2(
                            coord_xz(x, f),
                            _mm256_mul_pd(y_lo, fv),
                            _mm256_mul_pd(y_hi, fv),
                            coord_xz(z, f),
                        )
                    };
                    total = _mm256_add_ps(total, _mm256_mul_ps(amp, a));
                }
                for octave in &self.octaves {
                    let f = octave.frequency;
                    let fv = _mm256_set1_pd(f);
                    let amp = _mm256_set1_ps(octave.amplitude);
                    let b = unsafe {
                        octave.second.sample_wrapped_8y_regs_avx2(
                            coord_xz(sx, f),
                            _mm256_mul_pd(sy_lo, fv),
                            _mm256_mul_pd(sy_hi, fv),
                            coord_xz(sz, f),
                        )
                    };
                    total = _mm256_add_ps(total, _mm256_mul_ps(amp, b));
                }
            } else {
                for octave in &self.octaves {
                    let f = octave.frequency;
                    let amp = _mm256_set1_ps(octave.amplitude);
                    let a = unsafe {
                        octave.first.sample_wrapped_8y_avx2(
                            coord_xz(x, f),
                            ys.map(|y| wrap(y * f)),
                            coord_xz(z, f),
                        )
                    };
                    total = _mm256_add_ps(total, _mm256_mul_ps(amp, a));
                }
                for octave in &self.octaves {
                    let f = octave.frequency;
                    let amp = _mm256_set1_ps(octave.amplitude);
                    let b = unsafe {
                        octave.second.sample_wrapped_8y_avx2(
                            coord_xz(sx, f),
                            sys.map(|y| wrap(y * f)),
                            coord_xz(sz, f),
                        )
                    };
                    total = _mm256_add_ps(total, _mm256_mul_ps(amp, b));
                }
            }
        } else if no_wrap_y {
            for octave in &self.octaves {
                let f = octave.frequency;
                let fv = _mm256_set1_pd(f);
                let amp = _mm256_set1_ps(octave.amplitude);
                let a = unsafe {
                    octave.first.sample_wrapped_8y_regs_avx2(
                        coord_xz(x, f),
                        _mm256_mul_pd(y_lo, fv),
                        _mm256_mul_pd(y_hi, fv),
                        coord_xz(z, f),
                    )
                };
                total = _mm256_add_ps(total, _mm256_mul_ps(amp, a));
                let b = unsafe {
                    octave.second.sample_wrapped_8y_regs_avx2(
                        coord_xz(sx, f),
                        _mm256_mul_pd(sy_lo, fv),
                        _mm256_mul_pd(sy_hi, fv),
                        coord_xz(sz, f),
                    )
                };
                total = _mm256_add_ps(total, _mm256_mul_ps(amp, b));
            }
        } else {
            for octave in &self.octaves {
                let f = octave.frequency;
                let amp = _mm256_set1_ps(octave.amplitude);
                let a = unsafe {
                    octave.first.sample_wrapped_8y_avx2(
                        coord_xz(x, f),
                        ys.map(|y| wrap(y * f)),
                        coord_xz(z, f),
                    )
                };
                total = _mm256_add_ps(total, _mm256_mul_ps(amp, a));
                let b = unsafe {
                    octave.second.sample_wrapped_8y_avx2(
                        coord_xz(sx, f),
                        sys.map(|y| wrap(y * f)),
                        coord_xz(sz, f),
                    )
                };
                total = _mm256_add_ps(total, _mm256_mul_ps(amp, b));
            }
        }
        let mut out = [0.0f32; 8];
        // SAFETY: `out` holds 8 `f32` values matching 256-bit store width.
        unsafe { _mm256_storeu_ps(out.as_mut_ptr(), total) };
        out
    }

    /// Evaluates eight `(xs[k], 0.0, zs[k])` samples in 8-lane AVX2, bit-identical
    /// to eight scalar [`Self::sample`] calls.
    pub fn sample_xz_8(&self, xs: [f64; 8], zs: [f64; 8]) -> [f32; 8] {
        #[cfg(target_arch = "x86_64")]
        if self.can_avx2_plane(&xs, &zs) {
            // SAFETY: `can_avx2_plane` verified AVX2 support and wrap's no-op band.
            #[allow(unsafe_code)]
            return unsafe { self.sample_plane_8_avx2::<false>(xs, zs) };
        }
        std::array::from_fn(|k| self.sample(xs[k], 0.0, zs[k]))
    }

    /// Evaluates eight `(xs[k], ys[k], 0.0)` samples in 8-lane AVX2, bit-identical
    /// to eight scalar [`Self::sample`] calls.
    pub fn sample_xy_8(&self, xs: [f64; 8], ys: [f64; 8]) -> [f32; 8] {
        #[cfg(target_arch = "x86_64")]
        if self.can_avx2_plane(&xs, &ys) {
            // SAFETY: `can_avx2_plane` verified AVX2 support and wrap's no-op band.
            #[allow(unsafe_code)]
            return unsafe { self.sample_plane_8_avx2::<true>(xs, ys) };
        }
        std::array::from_fn(|k| self.sample(xs[k], ys[k], 0.0))
    }

    #[cfg(target_arch = "x86_64")]
    fn can_avx2_plane(&self, a: &[f64; 8], b: &[f64; 8]) -> bool {
        if !std::arch::is_x86_feature_detected!("avx2") {
            return false;
        }
        let max_freq = self.octaves.last().map_or(0.0, |o| o.frequency);
        let mut max_coord = 0.0f64;
        for (&u, &v) in a.iter().zip(b) {
            max_coord = max_coord.max(u.abs()).max(v.abs());
        }
        max_coord * STRETCH * max_freq <= 8_388_608.0
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    #[allow(unsafe_code)]
    unsafe fn sample_plane_8_avx2<const XY: bool>(&self, a: [f64; 8], b: [f64; 8]) -> [f32; 8] {
        use std::arch::x86_64::*;

        // SAFETY: `a` and `b` hold 8 `f64` values each.
        let (a_lo, a_hi, b_lo, b_hi) = unsafe {
            (
                _mm256_loadu_pd(a.as_ptr()),
                _mm256_loadu_pd(a.as_ptr().add(4)),
                _mm256_loadu_pd(b.as_ptr()),
                _mm256_loadu_pd(b.as_ptr().add(4)),
            )
        };
        let stretch = _mm256_set1_pd(STRETCH);
        let (sa_lo, sa_hi) = (_mm256_mul_pd(a_lo, stretch), _mm256_mul_pd(a_hi, stretch));
        let (sb_lo, sb_hi) = (_mm256_mul_pd(b_lo, stretch), _mm256_mul_pd(b_hi, stretch));

        let mut total = _mm256_setzero_ps();
        let mut eval =
            |g: &Gradient, f: f64, amp: f32, u0: __m256d, u1: __m256d, v0: __m256d, v1: __m256d| {
                let fv = _mm256_set1_pd(f);
                // SAFETY: Caller has AVX2 enabled.
                let s = unsafe {
                    g.sample_plane_8_regs_avx2::<XY>(
                        _mm256_mul_pd(u0, fv),
                        _mm256_mul_pd(u1, fv),
                        _mm256_mul_pd(v0, fv),
                        _mm256_mul_pd(v1, fv),
                    )
                };
                total = _mm256_add_ps(total, _mm256_mul_ps(_mm256_set1_ps(amp), s));
            };
        if self.stacked {
            for o in &self.octaves {
                eval(&o.first, o.frequency, o.amplitude, a_lo, a_hi, b_lo, b_hi);
            }
            for o in &self.octaves {
                eval(
                    &o.second,
                    o.frequency,
                    o.amplitude,
                    sa_lo,
                    sa_hi,
                    sb_lo,
                    sb_hi,
                );
            }
        } else {
            for o in &self.octaves {
                eval(&o.first, o.frequency, o.amplitude, a_lo, a_hi, b_lo, b_hi);
                eval(
                    &o.second,
                    o.frequency,
                    o.amplitude,
                    sa_lo,
                    sa_hi,
                    sb_lo,
                    sb_hi,
                );
            }
        }
        let mut out = [0.0f32; 8];
        // SAFETY: `out` holds 8 `f32` values matching 256-bit store width.
        unsafe { _mm256_storeu_ps(out.as_mut_ptr(), total) };
        out
    }

    fn sample_both_scalar(&self, [x, y, z]: [f64; 3], [sx, sy, sz]: [f64; 3]) -> f32 {
        let mut total = 0.0f32;
        // Octaves are sorted lowest frequency first, so the last octave has the
        // largest frequency. When its scaled coordinates stay within `wrap`'s
        // no-op window (2^23), every octave skips both `wrap` and the large
        // coordinate fallback in `split_coordinate`.
        let max_freq = self.octaves.last().map_or(0.0, |o| o.frequency);
        let max_coord = x
            .abs()
            .max(y.abs())
            .max(z.abs())
            .max(sx.abs())
            .max(sy.abs())
            .max(sz.abs());
        let no_wrap = max_coord * max_freq <= 8_388_608.0;
        if self.stacked {
            if no_wrap {
                for octave in &self.octaves {
                    let f = octave.frequency;
                    total += octave.amplitude * octave.first.sample_wrapped(x * f, y * f, z * f);
                }
                for octave in &self.octaves {
                    let f = octave.frequency;
                    total +=
                        octave.amplitude * octave.second.sample_wrapped(sx * f, sy * f, sz * f);
                }
            } else {
                for octave in &self.octaves {
                    let f = octave.frequency;
                    total += octave.amplitude
                        * octave
                            .first
                            .sample_wrapped(wrap(x * f), wrap(y * f), wrap(z * f));
                }
                for octave in &self.octaves {
                    let f = octave.frequency;
                    total += octave.amplitude
                        * octave
                            .second
                            .sample_wrapped(wrap(sx * f), wrap(sy * f), wrap(sz * f));
                }
            }
            return total;
        }
        if no_wrap {
            for octave in &self.octaves {
                let f = octave.frequency;
                let a = octave.first.sample_wrapped(x * f, y * f, z * f);
                total += octave.amplitude * a;
                let b = octave.second.sample_wrapped(sx * f, sy * f, sz * f);
                total += octave.amplitude * b;
            }
        } else {
            for octave in &self.octaves {
                let f = octave.frequency;
                let a = octave
                    .first
                    .sample_wrapped(wrap(x * f), wrap(y * f), wrap(z * f));
                total += octave.amplitude * a;
                let b = octave
                    .second
                    .sample_wrapped(wrap(sx * f), wrap(sy * f), wrap(sz * f));
                total += octave.amplitude * b;
            }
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
    fn paired_noise_bounds_include_gradients_above_one() {
        let mut lattice = std::array::from_fn(|i| i as u8);
        // Choose the eight corner gradients with a valid permutation.
        for (index, value) in [
            (0, 10),
            (1, 20),
            (10, 30),
            (11, 40),
            (20, 50),
            (21, 60),
            (30, 0),
            (31, 6),
            (40, 2),
            (41, 22),
            (50, 1),
            (51, 7),
            (60, 3),
            (61, 23),
        ] {
            let at = lattice[..256].iter().position(|&v| v == value).unwrap();
            lattice.swap(index, at);
        }
        lattice[256] = lattice[0];
        let first = Gradient {
            offset: [0.5, 0.5, 0.25],
            lattice,
        };
        let noise = PairedGradientNoise {
            octaves: Box::new([Octave {
                frequency: 1.0,
                amplitude: 1.0,
                second: first.clone(),
                first,
            }]),
            stacked: false,
        };
        let value = noise.sample(0.0, 0.0, 0.0);
        assert!(value > 2.01 && value <= noise.max_abs());
    }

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

    #[cfg(target_arch = "x86_64")]
    #[test]
    #[allow(unsafe_code)]
    fn avx2_gradient_paths_match_scalar_over_random_coordinates() {
        if !std::arch::is_x86_feature_detected!("avx2") {
            return;
        }
        let mut rng = Xoroshiro::from_seed(0x5eed_cafe_1234_5678);

        // Deterministic coordinate generator mixing small, negative, large,
        // wrap-threshold and cell-boundary values.
        let next_coord = |rng: &mut Xoroshiro, i: usize| -> f64 {
            match i % 7 {
                0 => (rng.next_double() - 0.5) * 200.0,
                1 => (rng.next_double() - 0.5) * 60_000_000.0,
                2 => {
                    let base = (rng.next_int_below(200_000) - 100_000) as f64;
                    let eps = match rng.next_int_below(5) {
                        0 => -1.0e-7,
                        1 => -f64::EPSILON,
                        2 => 0.0,
                        3 => f64::EPSILON,
                        _ => 1.0e-7,
                    };
                    base + eps
                }
                3 => {
                    let sign = if rng.next_int_below(2) == 0 {
                        1.0
                    } else {
                        -1.0
                    };
                    sign * (8_388_608.0 + (rng.next_double() - 0.5) * 16.0)
                }
                4 => -(rng.next_double() * 4_000_000.0),
                5 => -0.0,
                _ => (rng.next_int_below(512) - 256) as f64 + 0.5,
            }
        };

        for i in 0..4_000 {
            let a = Gradient::new(&mut rng);
            let b = Gradient::new(&mut rng);
            let (xa, ya, za) = (
                wrap(next_coord(&mut rng, i)),
                wrap(next_coord(&mut rng, i + 1)),
                wrap(next_coord(&mut rng, i + 2)),
            );
            let (xb, yb, zb) = (
                wrap(next_coord(&mut rng, i + 3)),
                wrap(next_coord(&mut rng, i + 4)),
                wrap(next_coord(&mut rng, i + 5)),
            );

            // Plain pair path.
            let (va, vb) = unsafe { a.sample_wrapped_pair_avx2(xa, ya, za, &b, xb, yb, zb) };
            assert_eq!(
                va.to_bits(),
                a.sample_wrapped(xa, ya, za).to_bits(),
                "pair a #{i}"
            );
            assert_eq!(
                vb.to_bits(),
                b.sample_wrapped(xb, yb, zb).to_bits(),
                "pair b #{i}"
            );

            // Smeared pair path.
            let smear_a = 0.01 + rng.next_double() * 0.98;
            let smear_b = 0.01 + rng.next_double() * 0.98;
            let cap_a = (rng.next_double() - 0.5) * 400.0;
            let cap_b = (rng.next_double() - 0.5) * 400.0;
            let (sa, sb) = unsafe {
                a.sample_smeared_wrapped_pair_avx2(
                    xa, ya, za, smear_a, cap_a, &b, xb, yb, zb, smear_b, cap_b,
                )
            };
            assert_eq!(
                sa.to_bits(),
                a.sample_smeared_wrapped(xa, ya, za, smear_a, cap_a)
                    .to_bits(),
                "smeared pair a #{i}"
            );
            assert_eq!(
                sb.to_bits(),
                b.sample_smeared_wrapped(xb, yb, zb, smear_b, cap_b)
                    .to_bits(),
                "smeared pair b #{i}"
            );

            // 8y vertical batch paths (plain and smeared), both mixed and uniform-cell.
            let ys = if i % 4 == 0 {
                let edge = (rng.next_int_below(1024) - 512) as f64 - a.offset[1];
                let next = edge + 1.0;
                [
                    edge.next_down(),
                    edge,
                    edge.next_up(),
                    next.next_down(),
                    next,
                    next.next_up(),
                    -0.0,
                    0.0,
                ]
            } else if i % 3 == 0 {
                let base = (rng.next_int_below(200) - 100) as f64;
                std::array::from_fn(|k| wrap(base + k as f64 * 0.05))
            } else {
                std::array::from_fn(|k| wrap(next_coord(&mut rng, i + k)))
            };
            let caps = std::array::from_fn(|_| (rng.next_double() - 0.5) * 400.0);
            let mut plain_8y = [0.0f32; 8];
            let mut smeared_8y = [0.0f32; 8];
            unsafe {
                use std::arch::x86_64::_mm256_storeu_ps;
                let pv = a.sample_wrapped_8y_avx2(xa, ys, za);
                let sv = a.sample_smeared_wrapped_8y_avx2(xa, ys, za, smear_a, caps);
                _mm256_storeu_ps(plain_8y.as_mut_ptr(), pv);
                _mm256_storeu_ps(smeared_8y.as_mut_ptr(), sv);
            }
            for k in 0..8 {
                assert_eq!(
                    plain_8y[k].to_bits(),
                    a.sample_wrapped(xa, ys[k], za).to_bits(),
                    "8y plain #{i} lane {k}"
                );
                assert_eq!(
                    smeared_8y[k].to_bits(),
                    a.sample_smeared_wrapped(xa, ys[k], za, smear_a, caps[k])
                        .to_bits(),
                    "8y smeared #{i} lane {k}"
                );
            }
        }

        // 8-wide 2D paths (xz and xy, both paired and stacked).
        let params_list = [
            NoiseParams {
                base_amplitude: 1.0,
                base_octave: -6,
                amplitude_modifiers: vec![1.0, 1.0, 1.0],
            },
            NoiseParams {
                base_amplitude: 1.0,
                base_octave: -10,
                amplitude_modifiers: vec![1.5, 0.0, 1.0, 0.0, 0.0, 0.0],
            },
        ];
        for (p_idx, p) in params_list.iter().enumerate() {
            let paired = PairedGradientNoise::new(&mut rng, p);
            let mut leg = Legacy::new(0x1234_5678 + p_idx as i64);
            let stacked = PairedGradientNoise::new_sequential(&mut leg, p);
            for noise in [&paired, &stacked] {
                for i in 0..500 {
                    let (xs, zs) = if i % 5 == 0 {
                        // Straddle both the batch cut-off and the half-period
                        // where wrapping changes the sampled cell.
                        let frequency = noise.octaves.last().unwrap().frequency;
                        let edge = [8_388_608.0, 16_777_216.0][i % 2] / frequency;
                        let a = edge / STRETCH;
                        let xs = [
                            a.next_down(),
                            a,
                            a.next_up(),
                            edge.next_down(),
                            edge,
                            edge.next_up(),
                            -edge,
                            -a,
                        ];
                        (xs, xs.map(|x| -x))
                    } else if i % 2 == 0 {
                        // Consecutive x (mostly uniform cell).
                        let bx = (rng.next_int_below(2_000_000) - 1_000_000) as f64;
                        let bz = (rng.next_int_below(2_000_000) - 1_000_000) as f64;
                        (std::array::from_fn(|k| bx + k as f64), [bz; 8])
                    } else {
                        (
                            std::array::from_fn(|k| next_coord(&mut rng, i + k) * 0.01),
                            std::array::from_fn(|k| next_coord(&mut rng, i + k + 8) * 0.01),
                        )
                    };
                    let got_xz = noise.sample_xz_8(xs, zs);
                    let got_xy = noise.sample_xy_8(xs, zs);
                    for k in 0..8 {
                        let want_xz = noise.sample_both_scalar(
                            [xs[k], 0.0, zs[k]],
                            [xs[k] * STRETCH, 0.0, zs[k] * STRETCH],
                        );
                        let want_xy = noise.sample_both_scalar(
                            [xs[k], zs[k], 0.0],
                            [xs[k] * STRETCH, zs[k] * STRETCH, 0.0],
                        );
                        assert_eq!(
                            got_xz[k].to_bits(),
                            want_xz.to_bits(),
                            "xz_8 p={p_idx} i={i} k={k}"
                        );
                        assert_eq!(
                            got_xy[k].to_bits(),
                            want_xy.to_bits(),
                            "xy_8 p={p_idx} i={i} k={k}"
                        );
                    }
                }
            }
        }
    }
}
