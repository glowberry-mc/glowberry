//! The random numbers decoration draws, and how a chunk seeds them.
//!
//! Carvers and features both draw with `java.util.Random`'s algorithms
//! (bounded integers by rejection, longs from two 32-bit halves, and so on),
//! as its documentation specifies them. What differs is the source of raw
//! bits underneath: Java's own 48-bit generator for carvers, the top bits of
//! Xoroshiro128++ for features. That split, and the seeding on top, were
//! read off `tools/feature-probe seeds`.

/// A source of raw random bits.
pub trait Bits {
    /// Restarts the sequence from a 64-bit seed.
    fn reseed(&mut self, seed: i64);
    /// The next `bits` bits, `1..=32`, as a non-negative integer (or any
    /// integer for 32).
    fn bits(&mut self, bits: u32) -> i32;
}

const MULTIPLIER: i64 = 0x5_DEEC_E66D;
const MASK_48: i64 = (1 << 48) - 1;

/// Java's 48-bit linear congruential generator.
#[derive(Clone, Debug, Default)]
pub struct Lcg {
    state: i64,
}

impl Bits for Lcg {
    fn reseed(&mut self, seed: i64) {
        self.state = (seed ^ MULTIPLIER) & MASK_48;
    }

    fn bits(&mut self, bits: u32) -> i32 {
        self.state = (self.state.wrapping_mul(MULTIPLIER).wrapping_add(11)) & MASK_48;
        (self.state >> (48 - bits)) as i32
    }
}

/// Xoroshiro128++, seeded from 64 bits the way Minecraft widens a seed.
#[derive(Clone, Debug, Default)]
pub struct Xoroshiro {
    lo: u64,
    hi: u64,
}

/// Stafford's 13th 64-bit mixer.
fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

const GOLDEN: u64 = 0x9E37_79B9_7F4A_7C15;
const SILVER: u64 = 0x6A09_E667_F3BC_C909;

impl Xoroshiro {
    fn step(&mut self) -> u64 {
        let (lo, hi) = (self.lo, self.hi);
        let out = lo.wrapping_add(hi).rotate_left(17).wrapping_add(lo);
        let hi = hi ^ lo;
        self.lo = lo.rotate_left(49) ^ hi ^ (hi << 21);
        self.hi = hi.rotate_left(28);
        out
    }
}

impl Bits for Xoroshiro {
    fn reseed(&mut self, seed: i64) {
        let lo = seed as u64 ^ SILVER;
        let (lo, hi) = (mix(lo), mix(lo.wrapping_add(GOLDEN)));
        // An all-zero state never leaves zero.
        (self.lo, self.hi) = if lo == 0 && hi == 0 {
            (GOLDEN, SILVER)
        } else {
            (lo, hi)
        };
    }

    fn bits(&mut self, bits: u32) -> i32 {
        (self.step() >> (64 - bits)) as i32
    }
}

/// `java.util.Random`'s draws over a source of bits.
#[derive(Clone, Debug, Default)]
pub struct Random<B> {
    source: B,
    /// The second value of the last pair of normal draws.
    gaussian: Option<f64>,
}

/// What features draw from.
pub type FeatureRandom = Random<Xoroshiro>;
/// What carvers draw from.
pub type CarverRandom = Random<Lcg>;

impl<B: Bits> Random<B> {
    pub fn new(seed: i64) -> Self
    where
        B: Default,
    {
        let mut random = Self::default();
        random.reseed(seed);
        random
    }

    pub fn reseed(&mut self, seed: i64) {
        self.source.reseed(seed);
        self.gaussian = None;
    }

    pub fn next_i32(&mut self) -> i32 {
        self.source.bits(32)
    }

    pub fn next_i64(&mut self) -> i64 {
        let high = i64::from(self.source.bits(32)) << 32;
        high.wrapping_add(i64::from(self.source.bits(32)))
    }

    /// Uniform in `0..bound`. `bound` must be positive.
    pub fn below(&mut self, bound: i32) -> i32 {
        debug_assert!(bound > 0, "bound {bound} is not positive");
        if (bound as u32).is_power_of_two() {
            return ((i64::from(bound) * i64::from(self.source.bits(31))) >> 31) as i32;
        }
        loop {
            let bits = self.source.bits(31);
            let value = bits % bound;
            if bits.wrapping_sub(value).wrapping_add(bound - 1) >= 0 {
                return value;
            }
        }
    }

    /// Uniform in `min..=max`.
    pub fn between(&mut self, min: i32, max: i32) -> i32 {
        self.below(max - min + 1) + min
    }

    /// Uniform in `[0, 1)` with 24 bits.
    pub fn next_f32(&mut self) -> f32 {
        self.source.bits(24) as f32 / (1 << 24) as f32
    }

    /// Uniform in `[0, 1)` with 53 bits.
    pub fn next_f64(&mut self) -> f64 {
        let high = i64::from(self.source.bits(26)) << 27;
        (high + i64::from(self.source.bits(27))) as f64 / (1_i64 << 53) as f64
    }

    pub fn next_bool(&mut self) -> bool {
        self.source.bits(1) != 0
    }

    /// Standard normal, by Marsaglia's polar method in pairs.
    pub fn next_gaussian(&mut self) -> f64 {
        if let Some(value) = self.gaussian.take() {
            return value;
        }
        loop {
            let a = 2.0 * self.next_f64() - 1.0;
            let b = 2.0 * self.next_f64() - 1.0;
            let s = a * a + b * b;
            if s < 1.0 && s != 0.0 {
                let scale = (-2.0 * s.ln() / s).sqrt();
                self.gaussian = Some(b * scale);
                return a * scale;
            }
        }
    }

    /// The seed a chunk's decoration starts from, from the world seed and the
    /// chunk's lowest block x and z. Leaves the source seeded with it.
    pub fn decoration_seed(&mut self, world_seed: i64, block_x: i32, block_z: i32) -> i64 {
        self.reseed(world_seed);
        let a = self.next_i64() | 1;
        let b = self.next_i64() | 1;
        let seed = i64::from(block_x)
            .wrapping_mul(a)
            .wrapping_add(i64::from(block_z).wrapping_mul(b))
            ^ world_seed;
        self.reseed(seed);
        seed
    }

    /// Seeds the source for a feature, keeping any unused normal draw from
    /// the previous feature in this chunk.
    pub fn feature_seed(&mut self, decoration: i64, index: usize, step: usize) {
        self.source.reseed(
            decoration
                .wrapping_add(index as i64)
                .wrapping_add(10_000 * step as i64),
        );
    }

    /// Seeds the source for something that starts in a chunk and reaches
    /// others, such as a carver.
    pub fn chunk_seed(&mut self, world_seed: i64, chunk_x: i32, chunk_z: i32) {
        let mults = self.chunk_seed_multipliers(world_seed);
        self.chunk_seed_with(world_seed, mults, chunk_x, chunk_z);
    }

    /// Precomputes the `(a, b)` multipliers used by [`Self::chunk_seed`] for a
    /// fixed `world_seed` so a neighbourhood scan doesn't reseed for every chunk.
    pub fn chunk_seed_multipliers(&mut self, world_seed: i64) -> (i64, i64) {
        self.reseed(world_seed);
        (self.next_i64(), self.next_i64())
    }

    /// Seeds the source using multipliers from [`Self::chunk_seed_multipliers`].
    #[inline]
    pub fn chunk_seed_with(
        &mut self,
        world_seed: i64,
        (a, b): (i64, i64),
        chunk_x: i32,
        chunk_z: i32,
    ) {
        self.reseed(
            i64::from(chunk_x).wrapping_mul(a) ^ i64::from(chunk_z).wrapping_mul(b) ^ world_seed,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feature_seeding_keeps_the_unused_normal_draw() {
        let mut random = FeatureRandom::new(42);
        random.next_gaussian();
        random.feature_seed(75, 0, 0);

        // Vanilla returns the second draw from seed 42 without advancing seed 75.
        assert!((random.next_gaussian() - 0.5598682783023714).abs() < 1e-15);
        assert_eq!(random.next_i64(), FeatureRandom::new(75).next_i64());
    }

    /// Values from `tools/feature-probe seeds`.
    #[test]
    fn seeding_matches_vanilla() {
        let mut x = FeatureRandom::default();
        assert_eq!(x.decoration_seed(0, 16, -16), -7069528835409849632);
        assert_eq!(x.next_i64(), -7907494633077319577);
        x.feature_seed(-7069528835409849632, 3, 2);
        assert_eq!(x.next_i64(), 7353198307531419142);
        assert_eq!(x.below(16), 1);
        assert_eq!(x.next_f32(), 0.8949638);
        assert_eq!(x.next_f64(), 0.9524687060119664);
        x.chunk_seed(0, 1, -1);
        assert_eq!(x.next_i64(), -6228982223885608250);
        assert_eq!(x.below(16), 13);

        let mut l = CarverRandom::default();
        assert_eq!(l.decoration_seed(0, 16, -16), -2824163357878253664);
        assert_eq!(l.next_i64(), -3197510774415996770);
        l.feature_seed(0, 3, 2);
        assert_eq!(l.next_i64(), 5651267533353006865);
        assert_eq!(l.below(16), 8);
        assert_eq!(l.next_f32(), 0.4134714);
        assert_eq!(l.next_f64(), 0.07731122865025208);
    }

    /// Every line of a `seeds` dump, when one is given.
    #[test]
    fn seeds_dump_matches() {
        let Ok(path) = std::env::var("GLOWBERRY_FEATURE_PROBE") else {
            return;
        };
        let text = std::fs::read_to_string(format!("{path}/seeds.txt")).unwrap();
        for line in text.lines() {
            let (input, output) = line.split_once(" : ").unwrap();
            let input: Vec<&str> = input.split(' ').collect();
            let mut xoroshiro = FeatureRandom::default();
            let mut lcg = CarverRandom::default();
            let got = match input[0] {
                "xoroshiro" => draw(&mut xoroshiro, &input[1..]),
                _ => draw(&mut lcg, &input[1..]),
            };
            // Java prints small doubles in E notation.
            let normalise =
                |s: &str| -> Vec<f64> { s.split(' ').map(|v| v.parse().unwrap()).collect() };
            assert_eq!(normalise(&got), normalise(output), "{line}");
        }
    }

    fn draw<B: Bits>(r: &mut Random<B>, input: &[&str]) -> String {
        let n: Vec<i64> = input[1..].iter().map(|s| s.parse().unwrap()).collect();
        match input[0] {
            "decoration" => {
                let seed = r.decoration_seed(n[0], n[1] as i32, n[2] as i32);
                format!("{seed} {}", r.next_i64())
            }
            kind => {
                if kind == "feature" {
                    r.feature_seed(n[0], n[1] as usize, n[2] as usize);
                } else {
                    r.chunk_seed(n[0], n[1] as i32, n[2] as i32);
                }
                let (a, b, c, d) = (r.next_i64(), r.below(16), r.next_f32(), r.next_f64());
                format!("{a} {b} {c:?} {d:?}")
            }
        }
    }
}
