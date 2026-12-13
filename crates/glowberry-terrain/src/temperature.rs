//! Altitude cooling and the warm patches of frozen oceans.

use crate::{noise::Simplex, random::Legacy};

pub struct Temperature {
    altitude: Simplex,
    ocean: [Simplex; 3],
    patches: Simplex,
}

impl Default for Temperature {
    fn default() -> Self {
        Self::new()
    }
}

impl Temperature {
    pub fn new() -> Self {
        let mut ocean = Legacy::new(3456);
        Self {
            altitude: Simplex::new(&mut Legacy::new(1234)),
            ocean: std::array::from_fn(|_| Simplex::new(&mut ocean)),
            patches: Simplex::new(&mut Legacy::new(2345)),
        }
    }

    pub fn at(&self, base: f32, frozen: bool, [x, y, z]: [i32; 3], sea_level: i32) -> f32 {
        let base = if frozen && self.in_warm_patch(f64::from(x), f64::from(z)) {
            0.2
        } else {
            base
        };
        let cooling_starts = sea_level + 17;
        if y <= cooling_starts {
            return base;
        }

        // The altitude sampler rounds block coordinates to single precision first.
        let variation = self
            .altitude
            .sample(f64::from(x as f32 / 8.0), f64::from(z as f32 / 8.0))
            * 8.0;
        let adjusted_height = variation + y as f32 - cooling_starts as f32;
        base - adjusted_height * 0.05 / 40.0
    }

    fn in_warm_patch(&self, x: f64, z: f64) -> bool {
        let (x0, z0) = (x * 0.05, z * 0.05);
        let ocean = self.ocean[0].sample(x0, z0) * (1.0 / 7.0)
            + self.ocean[1].sample(x0 * 0.5, z0 * 0.5) * (2.0 / 7.0)
            + self.ocean[2].sample(x0 * 0.25, z0 * 0.25) * (4.0 / 7.0);
        7.0 * ocean + self.patches.sample(x * 0.2, z * 0.2) < 0.3
            && self.patches.sample(x * 0.09, z * 0.09) < 0.8
    }

    pub fn cold(temperature: f32) -> bool {
        temperature < 0.15
    }

    /// Returns whether `at(...) < 0.15`, skipping the 2D altitude simplex sample
    /// whenever the biome's base temperature and height place the result outside
    /// the simplex variation band.
    #[inline]
    pub fn is_cold(&self, base: f32, frozen: bool, [x, y, z]: [i32; 3], sea_level: i32) -> bool {
        let cooling_starts = sea_level + 17;
        if !frozen {
            if y <= cooling_starts {
                return base < 0.15;
            }
            // Conservative bound on `altitude.sample(...) * 8.0` (2D simplex is
            // strictly bounded within +/-2.75, so 22.0 leaves wide headroom).
            const MAX_VARIATION: f32 = 22.0;
            let dy = (y - cooling_starts) as f32;
            if base - (dy + MAX_VARIATION) * 0.05 / 40.0 >= 0.15 {
                return false;
            }
            if base - (dy - MAX_VARIATION) * 0.05 / 40.0 < 0.15 {
                return true;
            }
        }
        Self::cold(self.at(base, frozen, [x, y, z], sea_level))
    }

    pub fn melts(temperature: f32) -> bool {
        temperature > 0.1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::reference;

    #[test]
    fn temperature_matches_vanilla() {
        let Some(text) = reference("temperature.txt") else {
            return;
        };
        let blob: serde_json::Value = serde_json::from_str(crate::bake::worldgen_json()).unwrap();
        let temperature = Temperature::new();
        let mut checked = 0;
        for line in text.lines() {
            let (head, expected) = line.split_once(" : ").unwrap();
            let w: Vec<&str> = head.split(' ').collect();
            let biome = &blob["biome"][w[0]];
            let base = biome["temperature"].as_f64().unwrap() as f32;
            let frozen = biome["temperature_modifier"] == "frozen";
            let p = [1, 2, 3].map(|i| w[i].parse().unwrap());
            let t = temperature.at(base, frozen, p, w[4].parse().unwrap());
            let ours = format!(
                "{:x} {} {}",
                t.to_bits(),
                Temperature::cold(t),
                Temperature::melts(t)
            );
            assert_eq!(ours, expected, "{line} ({t})");
            checked += 1;
        }
        assert!(checked > 5000);
    }
}
