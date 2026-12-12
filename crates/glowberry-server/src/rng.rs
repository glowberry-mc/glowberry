//! A small, fast random source for gameplay: drops, item motion and the
//! like. Vanilla's exact sequences can't be matched (its random sources are
//! per level and per loot table), so only the distributions follow vanilla.

/// xoshiro256++, seeded by the operating system or the embedded host.
#[derive(Clone, Debug)]
pub struct Rng([u64; 4]);

impl Rng {
    pub fn new() -> Self {
        Self::seeded(crate::host::entropy().unwrap_or(0x9E37_79B9_7F4A_7C15))
    }

    /// The same seed gives the same sequence, for tests.
    pub fn seeded(seed: u64) -> Self {
        // SplitMix64 spreads the seed over the state, which mustn't be all zero.
        let mut z = seed;
        let mut next = || {
            z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut x = z;
            x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            x ^ (x >> 31)
        };
        Self([next(), next(), next(), next()])
    }

    pub fn next_u64(&mut self) -> u64 {
        let s = &mut self.0;
        let result = s[0].wrapping_add(s[3]).rotate_left(23).wrapping_add(s[0]);
        let t = s[1] << 17;
        s[2] ^= s[0];
        s[3] ^= s[1];
        s[1] ^= s[2];
        s[0] ^= s[3];
        s[2] ^= t;
        s[3] = s[3].rotate_left(45);
        result
    }

    /// Uniform in [0, 1), with a float's 24 bits of precision.
    pub fn next_f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// Uniform in [0, 1).
    pub fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Uniform in [0, bound). `bound` must be positive.
    pub fn below(&mut self, bound: u32) -> u32 {
        debug_assert!(bound > 0);
        // Lemire's multiply and shift; the bias is negligible for game use.
        (((self.next_u64() >> 32) * u64::from(bound)) >> 32) as u32
    }

    /// Uniform in [min, max], or `min` if the range is empty.
    pub fn between(&mut self, min: i64, max: i64) -> i64 {
        if max <= min {
            return min;
        }
        let span = (max - min + 1).min(i64::from(u32::MAX)) as u32;
        min + i64::from(self.below(span))
    }

    /// Uniform in [min, max).
    pub fn between_f64(&mut self, min: f64, max: f64) -> f64 {
        min + self.next_f64() * (max - min)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_stay_in_bounds() {
        let mut rng = Rng::seeded(7);
        for _ in 0..10_000 {
            assert!(rng.next_f32() < 1.0);
            assert!(rng.next_f64() < 1.0);
            assert!(rng.below(3) < 3);
            assert!((-6..=2).contains(&rng.between(-6, 2)));
        }
    }
}
