//! The two shapes the material stage builds out of thin air: the eroded
//! badlands' stone pillars, which go up before the material rules run (so
//! they get banded like the hills around them), and frozen oceans' icebergs
//! of packed ice capped with snow, which go up afterwards.
//!
//! Worked out from vanilla as a black box: `tools/worldgen-harness/Probe.java`
//! runs each of vanilla's column steps on columns we choose, and the rules
//! here were fitted until they matched it on every column tried.

use crate::{
    density::Builder,
    material::State,
    noise::PairedGradientNoise,
    random::{Rng, XoroshiroSeeder},
};

/// A column of blocks being generated.
pub trait ColumnBlocks {
    fn get(&self, y: i32) -> State;
    fn set(&mut self, y: i32, state: State);
}

/// The ids of the noises the shapes come from.
pub struct PillarNoises {
    badlands: Relief,
    iceberg: Relief,
}

struct Relief {
    surface: u32,
    ridge: u32,
    roof: u32,
}

/// Block states the shapes check for or place.
pub struct PillarBlocks {
    pub stone: State,
    pub water: State,
    pub packed_ice: State,
    pub snow: State,
}

impl Relief {
    fn load(builder: &mut Builder, name: &str) -> Self {
        let mut noise = |suffix: &str| {
            builder
                .noise(&format!("minecraft:{name}_{suffix}"))
                .expect("surface extension noise")
        };
        Self {
            surface: noise("surface"),
            ridge: noise("pillar"),
            roof: noise("pillar_roof"),
        }
    }

    fn strength(&self, noises: &[PairedGradientNoise], x: i32, z: i32, ridge_scale: f64) -> f64 {
        let surface = f64::from(Self::sample(noises, self.surface, x, z, 1.0)).abs() * 8.25;
        // The ridge gain rounds to a float before it competes with the surface noise.
        let ridge = f64::from(Self::sample(noises, self.ridge, x, z, ridge_scale) * 15.0);
        surface.min(ridge)
    }

    fn sample(noises: &[PairedGradientNoise], id: u32, x: i32, z: i32, scale: f64) -> f32 {
        noises[id as usize].sample(f64::from(x) * scale, 0.0, f64::from(z) * scale)
    }
}

impl PillarNoises {
    pub fn new(builder: &mut Builder) -> Self {
        Self {
            badlands: Relief::load(builder, "badlands"),
            iceberg: Relief::load(builder, "iceberg"),
        }
    }

    pub fn badlands(
        &self,
        noises: &[PairedGradientNoise],
        blocks: &PillarBlocks,
        column: &mut impl ColumnBlocks,
        x: i32,
        z: i32,
        height: i32,
    ) -> i32 {
        let ridge = self.badlands.strength(noises, x, z, 0.2);
        if ridge <= 0.0 || column.get(height - 1) == blocks.water {
            return height;
        }
        let roof = f64::from(Relief::sample(noises, self.badlands.roof, x, z, 0.75));
        let rise = (2.5 * ridge * ridge).min(24.0 + (75.0 * roof.abs()).ceil());
        let top = (64.0 + rise) as i32 + 1;
        for y in height..top {
            column.set(y, blocks.stone);
        }
        height.max(top)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn iceberg(
        &self,
        noises: &[PairedGradientNoise],
        blocks: &PillarBlocks,
        random: XoroshiroSeeder,
        column: &mut impl ColumnBlocks,
        [x, z]: [i32; 2],
        lowest: i32,
        sea_level: i32,
        melts: bool,
    ) {
        let ridge = self.iceberg.strength(noises, x, z, 1.28);
        if ridge <= 1.8 {
            return;
        }
        let roof = f64::from(Relief::sample(noises, self.iceberg.roof, x, z, 1.17));
        let rise = (1.2 * ridge * ridge).min(14.0 + (60.0 * roof.abs()).ceil());
        let rise = rise - if melts { 2.0 } else { 0.0 };
        if rise <= 2.0 {
            return;
        }
        let crest = (f64::from(sea_level) + rise) as i32;
        // Truncate towards zero before testing water below sea level.
        let keel = (f64::from(sea_level) - rise - 7.0) as i32;
        let mut random = random.at(x, 0, z);
        let mut snow = 3 + random.next_int_below(4);
        let snow_line = sea_level + 18 + random.next_int_below(10);
        // Draw gaps and spend the snow budget from the crest down.
        for y in (lowest..crest).rev() {
            let gap_chance = match column.get(y) {
                0 => 0.01,
                block if block == blocks.water && y < sea_level && y > keel => 0.15,
                _ => continue,
            };
            if random.next_double() > gap_chance {
                let block = if y > snow_line && snow > 0 {
                    snow -= 1;
                    blocks.snow
                } else {
                    blocks.packed_ice
                };
                column.set(y, block);
            }
        }
    }
}
