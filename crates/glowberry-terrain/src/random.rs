//! The random sources worldgen draws from.
//!
//! Two generators exist: Xoroshiro128++ for everything modern and Java's
//! 48-bit linear congruential generator where legacy behaviour is kept. Both
//! also come in a positional form, which hands out a fresh generator for a
//! block position or a name without disturbing the parent.

use crate::{
    blended::{Blended, BlendedParams},
    noise::{NoiseParams, PairedGradientNoise},
};

/// Hashes worldgen uses to turn names and seeds into generator state.
pub mod hash {
    /// MD5 (RFC 1321) of `bytes`, split into two big-endian halves.
    pub fn md5(bytes: &[u8]) -> [u64; 2] {
        const SHIFTS: [u32; 64] = [
            7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20,
            5, 9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
            6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
        ];
        // floor(|sin(i + 1)| * 2^32), as the RFC defines them.
        let sines: [u32; 64] =
            std::array::from_fn(|i| ((i as f64 + 1.0).sin().abs() * 4_294_967_296.0) as u32);
        let mut state: [u32; 4] = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
        let mut message = bytes.to_vec();
        message.push(0x80);
        while message.len() % 64 != 56 {
            message.push(0);
        }
        message.extend_from_slice(&((bytes.len() as u64) * 8).to_le_bytes());
        for block in message.as_chunks::<64>().0 {
            let words: [u32; 16] = std::array::from_fn(|i| {
                u32::from_le_bytes(block[i * 4..i * 4 + 4].try_into().unwrap())
            });
            let [mut a, mut b, mut c, mut d] = state;
            for i in 0..64 {
                let (f, g) = match i / 16 {
                    0 => ((b & c) | (!b & d), i),
                    1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                    2 => (b ^ c ^ d, (3 * i + 5) % 16),
                    _ => (c ^ (b | !d), (7 * i) % 16),
                };
                let rotated = a
                    .wrapping_add(f)
                    .wrapping_add(sines[i])
                    .wrapping_add(words[g])
                    .rotate_left(SHIFTS[i]);
                (a, b, c, d) = (d, b.wrapping_add(rotated), b, c);
            }
            for (s, v) in state.iter_mut().zip([a, b, c, d]) {
                *s = s.wrapping_add(v);
            }
        }
        let mut digest = [0u8; 16];
        for (i, s) in state.iter().enumerate() {
            digest[i * 4..i * 4 + 4].copy_from_slice(&s.to_le_bytes());
        }
        [
            u64::from_be_bytes(digest[..8].try_into().unwrap()),
            u64::from_be_bytes(digest[8..].try_into().unwrap()),
        ]
    }

    /// SHA-256 (FIPS 180-4) of `bytes`.
    pub fn sha256(bytes: &[u8]) -> [u8; 32] {
        const K: [u32; 64] = [
            0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
            0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
            0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
            0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
            0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
            0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
            0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
            0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
            0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
            0xc67178f2,
        ];
        let mut h: [u32; 8] = [
            0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
            0x5be0cd19,
        ];
        let mut message = bytes.to_vec();
        message.push(0x80);
        while message.len() % 64 != 56 {
            message.push(0);
        }
        message.extend_from_slice(&((bytes.len() as u64) * 8).to_be_bytes());
        for block in message.as_chunks::<64>().0 {
            let mut w = [0u32; 64];
            for i in 0..16 {
                w[i] = u32::from_be_bytes(block[i * 4..i * 4 + 4].try_into().unwrap());
            }
            for i in 16..64 {
                let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
                let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
                w[i] = w[i - 16]
                    .wrapping_add(s0)
                    .wrapping_add(w[i - 7])
                    .wrapping_add(s1);
            }
            let mut v = h;
            for i in 0..64 {
                let [a, b, c, d, e, f, g, hh] = v;
                let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
                let ch = (e & f) ^ (!e & g);
                let t1 = hh
                    .wrapping_add(s1)
                    .wrapping_add(ch)
                    .wrapping_add(K[i])
                    .wrapping_add(w[i]);
                let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
                let maj = (a & b) ^ (a & c) ^ (b & c);
                let t2 = s0.wrapping_add(maj);
                v = [t1.wrapping_add(t2), a, b, c, d.wrapping_add(t1), e, f, g];
            }
            for (s, x) in h.iter_mut().zip(v) {
                *s = s.wrapping_add(x);
            }
        }
        let mut digest = [0u8; 32];
        for (i, s) in h.iter().enumerate() {
            digest[i * 4..i * 4 + 4].copy_from_slice(&s.to_be_bytes());
        }
        digest
    }

    /// The seed the biome zoom uses for a world seed.
    pub fn zoom_seed(seed: i64) -> i64 {
        let digest = sha256(&seed.to_le_bytes());
        i64::from_le_bytes(digest[..8].try_into().unwrap())
    }

    /// The per-block seed positional legacy randoms and some features use.
    pub fn block_seed(x: i32, y: i32, z: i32) -> i64 {
        // The x term multiplies in 32 bits before widening.
        let mixed = i64::from(x.wrapping_mul(3_129_871))
            ^ i64::from(z).wrapping_mul(116_129_781)
            ^ i64::from(y);
        mixed
            .wrapping_mul(mixed)
            .wrapping_mul(42_317_861)
            .wrapping_add(mixed.wrapping_mul(11))
            >> 16
    }

    /// Java's `String.hashCode`, over UTF-16 code units.
    pub fn java_string_hash(text: &str) -> i32 {
        text.encode_utf16().fold(0i32, |h, unit| {
            h.wrapping_mul(31).wrapping_add(i32::from(unit))
        })
    }
}

/// The operations worldgen needs from a generator.
pub trait Rng {
    fn next_long(&mut self) -> i64;
    fn next_int(&mut self) -> i32;
    /// Uniform in `0..bound`; `bound` must be positive.
    fn next_int_below(&mut self, bound: i32) -> i32;
    fn next_float(&mut self) -> f32;
    fn next_double(&mut self) -> f64;
    fn next_bool(&mut self) -> bool;

    /// Draws and discards `count` ints.
    fn skip(&mut self, count: usize) {
        for _ in 0..count {
            self.next_int();
        }
    }
}

/// Mixes a 64-bit value (Stafford's variant 13 of the SplitMix finaliser).
fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// Xoroshiro128++.
#[derive(Clone, Copy, Debug)]
pub struct Xoroshiro {
    lo: u64,
    hi: u64,
}

impl Xoroshiro {
    /// Spreads a 64-bit seed over the 128-bit state.
    pub fn from_seed(seed: i64) -> Self {
        Self::named(seed, None)
    }

    /// A named sequence folds the id into both halves before mixing them.
    pub fn named(seed: i64, name: Option<&str>) -> Self {
        let lo = seed as u64 ^ 0x6a09_e667_f3bc_c909;
        let hi = lo.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let [a, b] = name.map_or([0; 2], |name| hash::md5(name.as_bytes()));
        Self::from_state(mix(lo ^ a) as i64, mix(hi ^ b) as i64)
    }

    pub fn state(self) -> [i64; 2] {
        [self.lo as i64, self.hi as i64]
    }

    pub fn from_state(lo: i64, hi: i64) -> Self {
        let (lo, hi) = (lo as u64, hi as u64);
        // An all-zero state never leaves zero.
        if lo == 0 && hi == 0 {
            return Self {
                lo: 0x9e37_79b9_7f4a_7c15,
                hi: 0x6a09_e667_f3bc_c909,
            };
        }
        Self { lo, hi }
    }

    #[inline]
    fn next(&mut self) -> u64 {
        let (lo, mut hi) = (self.lo, self.hi);
        let out = lo.wrapping_add(hi).rotate_left(17).wrapping_add(lo);
        hi ^= lo;
        self.lo = lo.rotate_left(49) ^ hi ^ (hi << 21);
        self.hi = hi.rotate_left(28);
        out
    }

    fn bits(&mut self, bits: u32) -> u64 {
        self.next() >> (64 - bits)
    }

    /// A new generator seeded from two draws.
    pub fn draw_child(&mut self) -> Self {
        let lo = self.next_long();
        let hi = self.next_long();
        Self::from_state(lo, hi)
    }

    pub fn draw_position_seeder(&mut self) -> XoroshiroSeeder {
        XoroshiroSeeder {
            lo: self.next_long(),
            hi: self.next_long(),
        }
    }
}

impl Rng for Xoroshiro {
    fn next_long(&mut self) -> i64 {
        self.next() as i64
    }

    fn next_int(&mut self) -> i32 {
        self.next() as i32
    }

    fn next_int_below(&mut self, bound: i32) -> i32 {
        // Lemire's multiply and reject, on the low 32 bits of each draw.
        let bound = bound as u32 as u64;
        let mut product = (self.next() & 0xffff_ffff) * bound;
        let mut low = product & 0xffff_ffff;
        if low < bound {
            let threshold = (bound.wrapping_neg() & 0xffff_ffff) % bound;
            while low < threshold {
                product = (self.next() & 0xffff_ffff) * bound;
                low = product & 0xffff_ffff;
            }
        }
        (product >> 32) as i32
    }

    fn next_float(&mut self) -> f32 {
        self.bits(24) as f32 * (1.0 / (1u32 << 24) as f32)
    }

    fn next_double(&mut self) -> f64 {
        self.bits(53) as f64 * (1.0 / (1u64 << 53) as f64)
    }

    fn next_bool(&mut self) -> bool {
        self.next() & 1 != 0
    }
}

/// Hands out Xoroshiro generators by position or name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct XoroshiroSeeder {
    lo: i64,
    hi: i64,
}

impl XoroshiroSeeder {
    pub fn at(&self, x: i32, y: i32, z: i32) -> Xoroshiro {
        Xoroshiro::from_state(hash::block_seed(x, y, z) ^ self.lo, self.hi)
    }

    pub fn from_name(&self, name: &str) -> Xoroshiro {
        let [lo, hi] = hash::md5(name.as_bytes());
        Xoroshiro::from_state(lo as i64 ^ self.lo, hi as i64 ^ self.hi)
    }

    pub fn from_seed(&self, seed: i64) -> Xoroshiro {
        Xoroshiro::from_state(seed ^ self.lo, seed ^ self.hi)
    }
}

/// Java's `java.util.Random`, a 48-bit linear congruential generator.
#[derive(Clone, Copy, Debug)]
pub struct Legacy {
    state: i64,
}

impl Legacy {
    const MULTIPLIER: i64 = 0x5_deec_e66d;
    const MASK: i64 = (1 << 48) - 1;

    pub fn new(seed: i64) -> Self {
        Self {
            state: (seed ^ Self::MULTIPLIER) & Self::MASK,
        }
    }

    #[inline]
    fn next(&mut self, bits: u32) -> i32 {
        self.state = self.state.wrapping_mul(Self::MULTIPLIER).wrapping_add(11) & Self::MASK;
        (self.state >> (48 - bits)) as i32
    }

    pub fn draw_child(&mut self) -> Self {
        Self::new(self.next_long())
    }

    pub fn draw_position_seeder(&mut self) -> LegacySeeder {
        LegacySeeder {
            seed: self.next_long(),
        }
    }
}

impl Rng for Legacy {
    fn next_long(&mut self) -> i64 {
        let high = i64::from(self.next(32));
        let low = i64::from(self.next(32));
        (high << 32).wrapping_add(low)
    }

    fn next_int(&mut self) -> i32 {
        self.next(32)
    }

    fn next_int_below(&mut self, bound: i32) -> i32 {
        if bound & (bound - 1) == 0 {
            return ((i64::from(bound) * i64::from(self.next(31))) >> 31) as i32;
        }
        loop {
            let bits = self.next(31);
            let value = bits % bound;
            if bits.wrapping_sub(value).wrapping_add(bound - 1) >= 0 {
                return value;
            }
        }
    }

    fn next_float(&mut self) -> f32 {
        self.next(24) as f32 * (1.0 / (1u32 << 24) as f32)
    }

    fn next_double(&mut self) -> f64 {
        let high = i64::from(self.next(26));
        let low = i64::from(self.next(27));
        ((high << 27) + low) as f64 * (1.0 / (1u64 << 53) as f64)
    }

    fn next_bool(&mut self) -> bool {
        self.next(1) != 0
    }
}

/// Hands out legacy generators by position or name.
#[derive(Clone, Copy, Debug)]
pub struct LegacySeeder {
    seed: i64,
}

impl LegacySeeder {
    pub fn at(&self, x: i32, y: i32, z: i32) -> Legacy {
        Legacy::new(hash::block_seed(x, y, z) ^ self.seed)
    }

    pub fn from_name(&self, name: &str) -> Legacy {
        Legacy::new(i64::from(hash::java_string_hash(name)) ^ self.seed)
    }

    pub fn from_seed(&self, seed: i64) -> Legacy {
        Legacy::new(seed)
    }
}

/// How a world seeds what it generates with: the overworld's random source,
/// or the legacy one the Nether keeps.
#[derive(Clone, Copy, Debug)]
pub enum WorldRandom {
    Xoroshiro(XoroshiroSeeder),
    Legacy { seed: i64, positional: LegacySeeder },
}

impl WorldRandom {
    pub fn xoroshiro(seed: i64) -> Self {
        Self::Xoroshiro(Xoroshiro::from_seed(seed).draw_position_seeder())
    }

    pub fn legacy(seed: i64) -> Self {
        Self::Legacy {
            seed,
            positional: Legacy::new(seed).draw_position_seeder(),
        }
    }

    /// The world's positional random.
    pub fn position_seeder(&self) -> PositionSeeder {
        match *self {
            Self::Xoroshiro(positional) => PositionSeeder::Xoroshiro(positional),
            Self::Legacy { positional, .. } => PositionSeeder::Legacy(positional),
        }
    }

    /// The noise registered as `name`, for this world.
    pub fn noise(&self, name: &str, params: &NoiseParams) -> PairedGradientNoise {
        match *self {
            Self::Xoroshiro(positional) => {
                PairedGradientNoise::new(&mut positional.from_name(name), params)
            }
            // The Nether's router takes its climate straight off the seed.
            Self::Legacy { seed, .. } if name == "minecraft:nether/temperature" => {
                PairedGradientNoise::new_sequential(&mut Legacy::new(seed), params)
            }
            Self::Legacy { seed, .. } if name == "minecraft:nether/vegetation" => {
                PairedGradientNoise::new_sequential(&mut Legacy::new(seed.wrapping_add(1)), params)
            }
            Self::Legacy { positional, .. } => {
                PairedGradientNoise::from_legacy(&mut positional.from_name(name), params)
            }
        }
    }

    /// The blended noise the base terrain is built on.
    pub fn blended(&self, params: BlendedParams) -> Blended {
        match *self {
            Self::Xoroshiro(positional) => {
                Blended::new(&mut positional.from_name("minecraft:terrain"), params)
            }
            Self::Legacy { seed, .. } => Blended::new(&mut Legacy::new(seed), params),
        }
    }
}

/// Either kind of positional random.
#[derive(Clone, Copy, Debug)]
pub enum PositionSeeder {
    Xoroshiro(XoroshiroSeeder),
    Legacy(LegacySeeder),
}

impl PositionSeeder {
    /// Derives another position seeder from a name.
    pub fn named_seeder(&self, name: &str) -> Self {
        match self {
            Self::Xoroshiro(p) => Self::Xoroshiro(p.from_name(name).draw_position_seeder()),
            Self::Legacy(p) => Self::Legacy(p.from_name(name).draw_position_seeder()),
        }
    }

    /// The first float of the generator at a block.
    pub fn float_at(&self, x: i32, y: i32, z: i32) -> f32 {
        match self {
            Self::Xoroshiro(p) => p.at(x, y, z).next_float(),
            Self::Legacy(p) => p.at(x, y, z).next_float(),
        }
    }

    /// The first double of the generator at a block.
    pub fn double_at(&self, x: i32, y: i32, z: i32) -> f64 {
        match self {
            Self::Xoroshiro(p) => p.at(x, y, z).next_double(),
            Self::Legacy(p) => p.at(x, y, z).next_double(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::reference;

    fn floats<R: Rng>(r: &mut R, n: usize) -> Vec<String> {
        (0..n)
            .map(|_| format!("{:x}", r.next_float().to_bits()))
            .collect()
    }

    fn draws<R: Rng + Clone>(fresh: impl Fn() -> R, kind: &str, bound: Option<i32>) -> String {
        let mut r = fresh();
        let values: Vec<String> = match kind {
            "long" => (0..8).map(|_| r.next_long().to_string()).collect(),
            "int" => (0..8)
                .map(|_| r.next_int_below(bound.unwrap()).to_string())
                .collect(),
            "float" => floats(&mut r, 8),
            "double" => (0..8)
                .map(|_| format!("{:x}", r.next_double().to_bits()))
                .collect(),
            "bool" => (0..16)
                .map(|_| u8::from(r.next_bool()).to_string())
                .collect(),
            _ => unreachable!(),
        };
        values.join(" ")
    }

    /// Every draw, hash and positional generator `random.txt` recorded from vanilla.
    #[test]
    fn random_matches_vanilla() {
        let Some(text) = reference("random.txt") else {
            return;
        };
        let mut checked = 0;
        for line in text.lines() {
            let (head, expected) = line.split_once(" : ").unwrap();
            let words: Vec<&str> = head.split(' ').collect();
            let ours = match words[..] {
                ["xoroshiro", seed, "gaussian"] => {
                    let _ = seed;
                    continue;
                }
                [kind @ ("xoroshiro" | "legacy"), seed, "mixed"] => {
                    let seed: i64 = seed.parse().unwrap();
                    if kind == "xoroshiro" {
                        mixed(Xoroshiro::from_seed(seed), Xoroshiro::draw_child)
                    } else {
                        mixed(Legacy::new(seed), Legacy::draw_child)
                    }
                }
                [kind @ ("xoroshiro" | "legacy"), seed, what, ref rest @ ..] => {
                    let seed: i64 = seed.parse().unwrap();
                    let bound = rest.first().map(|b| b.parse().unwrap());
                    if kind == "xoroshiro" {
                        draws(|| Xoroshiro::from_seed(seed), what, bound)
                    } else {
                        draws(|| Legacy::new(seed), what, bound)
                    }
                }
                [
                    kind @ ("xoroshiro_positional" | "legacy_positional"),
                    seed,
                    how,
                    ref rest @ ..,
                ] => {
                    let seed: i64 = seed.parse().unwrap();
                    let pair = |mut r: Box<dyn Rng>| format!("{} {}", r.next_long(), r.next_long());
                    let xoro = kind == "xoroshiro_positional";
                    let (xp, lp) = (
                        Xoroshiro::from_seed(seed).draw_position_seeder(),
                        Legacy::new(seed).draw_position_seeder(),
                    );
                    match how {
                        "hash" => {
                            let name = if rest[0] == "-" { "" } else { rest[0] };
                            if xoro {
                                pair(Box::new(xp.from_name(name)))
                            } else {
                                pair(Box::new(lp.from_name(name)))
                            }
                        }
                        "at" => {
                            let p: Vec<i32> = rest.iter().map(|v| v.parse().unwrap()).collect();
                            if xoro {
                                pair(Box::new(xp.at(p[0], p[1], p[2])))
                            } else {
                                pair(Box::new(lp.at(p[0], p[1], p[2])))
                            }
                        }
                        _ => {
                            let s = rest[0].parse().unwrap();
                            if xoro {
                                pair(Box::new(xp.from_seed(s)))
                            } else {
                                pair(Box::new(lp.from_seed(s)))
                            }
                        }
                    }
                }
                ["obfuscate", seed] => hash::zoom_seed(seed.parse().unwrap()).to_string(),
                ["md5", name] => {
                    // The harness writes spaces in its long sample as underscores.
                    let name = match name {
                        "-" => String::new(),
                        long if long.starts_with("The_") => long.replace('_', " "),
                        name => name.to_owned(),
                    };
                    let [lo, hi] = hash::md5(name.as_bytes());
                    format!("{} {}", lo as i64, hi as i64)
                }
                ["getseed", x, y, z] => {
                    hash::block_seed(x.parse().unwrap(), y.parse().unwrap(), z.parse().unwrap())
                        .to_string()
                }
                _ => panic!("unknown line {line}"),
            };
            assert_eq!(ours, expected, "{line}");
            checked += 1;
        }
        assert!(checked > 300);
    }

    fn mixed<R: Rng>(mut r: R, fork: fn(&mut R) -> R) -> String {
        let mut out = vec![
            r.next_int().to_string(),
            r.next_long().to_string(),
            r.next_int_below(77).to_string(),
        ];
        r.skip(5);
        out.push(r.next_long().to_string());
        let mut forked = fork(&mut r);
        out.push(forked.next_long().to_string());
        out.push(r.next_long().to_string());
        out.join(" ")
    }
}
