use std::{fs::File, io::Write, num::NonZeroUsize, path::Path};

use super::{Square, compare::Report};
use crate::{MC_VERSION, Result};

pub struct Samples {
    count: NonZeroUsize,
    seed: u64,
}

impl Samples {
    pub fn new(count: NonZeroUsize, seed: Option<u64>) -> Self {
        let seed = seed.unwrap_or_else(|| uuid::Uuid::new_v4().as_u128() as u64);
        Self { count, seed }
    }

    pub fn len(&self) -> usize {
        self.count.get()
    }

    pub fn at_radius(&self, radius: i32) -> impl Iterator<Item = (i64, Square)> {
        let mut state = self.seed;
        // SplitMix64 keeps the sample sequence stable without a dependency on a library RNG.
        let mut draw = move || {
            state = state.wrapping_add(0x9e3779b97f4a7c15);
            let bits = (state ^ (state >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
            let bits = (bits ^ (bits >> 27)).wrapping_mul(0x94d049bb133111eb);
            bits ^ (bits >> 31)
        };
        (0..self.len()).map(move |_| {
            let seed = draw() as i64;
            let centre = draw();
            let x = (centre & 511) as i32 - 256;
            let z = ((centre >> 9) & 511) as i32 - 256;
            (
                seed,
                Square {
                    x,
                    z,
                    radius,
                    dimension: super::Dimension::Overworld,
                },
            )
        })
    }

    pub fn summary(&self, out: &Path, radius: i32) -> Result<File> {
        println!(
            "Sweep seed {}, {} samples, radius {radius}",
            self.seed,
            self.len()
        );
        let mut file = File::create(out.join("summary.md"))?;
        writeln!(
            file,
            "# Exact-order sweep\n\n\
             Minecraft {MC_VERSION}, sweep seed `{}`, {} samples, radius {radius}. \
             Tick counts are chunks with differing queues. Light counts are positions. \
             Substitutions list vanilla → Glowberry.\n\n\
             | Sample | Seed | Centre | Block states different | Top block ID substitutions | Block ticks | Fluid ticks | Sky light | Block light |\n\
             | --- | ---: | --- | ---: | --- | ---: | ---: | ---: | ---: |",
            self.seed,
            self.len(),
        )?;
        Ok(file)
    }
}

pub fn record(
    summary: &mut File,
    name: &str,
    index: usize,
    seed: i64,
    square: Square,
    report: &Report,
) -> Result<()> {
    let top = report
        .confusions
        .iter()
        .take(3)
        .map(|row| {
            format!(
                "{} → {} ({})",
                super::report::short(&row.left),
                super::report::short(&row.right),
                row.count,
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    let saved = &report.saved_data;
    writeln!(
        summary,
        "| [{index}]({name}/summary.md) | {seed} | {},{} | {} | {top} | {} | {} | {} | {} |",
        square.x,
        square.z,
        report.blocks.mismatches,
        saved.block_ticks.mismatches,
        saved.fluid_ticks.mismatches,
        saved.sky_light.mismatches,
        saved.block_light.mismatches
    )?;
    Ok(())
}
