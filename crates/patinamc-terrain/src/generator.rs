//! Putting the pieces together into chunks.

use serde_json::Value;

use crate::{
    density::{Builder, Graph, Mode, NodeId},
    random::Xoroshiro,
};

/// The overworld's height: 384 blocks from y -64.
pub const MIN_Y: i32 = -64;
pub const HEIGHT: i32 = 384;
pub const SECTIONS: usize = (HEIGHT / 16) as usize;

/// One 16 by 16 by 16 section of a generated chunk.
#[derive(Clone)]
pub struct Section {
    /// Block state ids, indexed `(y * 16 + z) * 16 + x`.
    pub blocks: [u16; 4096],
    /// Biome registry ids per 4 by 4 by 4 cell, indexed `(y * 4 + z) * 4 + x`.
    pub biomes: [u16; 64],
}

/// A generated chunk, sections from the bottom.
#[derive(Clone)]
pub struct Chunk {
    pub sections: Vec<Section>,
}

impl Chunk {
    /// The block state at chunk-local `x` and `z` and absolute `y`.
    pub fn block(&self, x: i32, y: i32, z: i32) -> u16 {
        let y = y - MIN_Y;
        self.sections[(y >> 4) as usize].blocks[(((y & 15) * 16 + z) * 16 + x) as usize]
    }
}

/// The router functions the climate comes from, in climate order.
struct Router {
    climate: [NodeId; 6],
}

/// Generates vanilla overworld terrain for one seed. Immutable once built,
/// so threads can share it.
pub struct Generator {
    graph: Graph,
    router: Router,
    biomes: &'static BiomeSearch,
    /// Biome registry ids by index into [`climate::NAMES`].
    biome_ids: Box<[u16]>,
}

/// Per-thread working memory for generating chunks.
#[derive(Default)]
pub struct Scratch {}

impl Generator {
    pub fn new(seed: i64) -> Self {
        let blob: Value =
            serde_json::from_str(crate::data::WORLDGEN_JSON).expect("embedded worldgen data");
        let settings = &blob["noise_settings"];
        let mut builder = Builder::new(
            blob["density_function"].as_object().unwrap(),
            blob["noise"].as_object().unwrap(),
        );
        let router = &settings["noise_router"];
        let mut function = |name: &str| {
            builder
                .build(&router[name])
                .unwrap_or_else(|e| panic!("noise router {name}: {e}"))
        };
        let climate = [
            "temperature",
            "vegetation",
            "continents",
            "erosion",
            "depth",
            "ridges",
        ]
        .map(&mut function);
        let registry = patinamc_data::SyncedRegistry::get("minecraft:worldgen/biome")
            .expect("the biome registry");
        let biome_ids = climate::NAMES
            .iter()
            .map(|name| registry.id_of(name).expect("a known biome") as u16)
            .collect();
        Self {
            graph: builder.finish(),
            router: Router { climate },
            biomes: BiomeSearch::get(),
            biome_ids,
        }
    }

    /// The quantised climate at a block: temperature, humidity,
    /// continentalness, erosion, depth and weirdness.
    pub fn climate(&self, x: i32, y: i32, z: i32) -> [i64; 6] {
        self.router
            .climate
            .map(|f| climate::quantise(self.graph.sample(f, [x, y, z], Mode::Point)))
    }

    /// The biome registry id for the quart cell at quart coordinates.
    /// `last` carries the previous answer between lookups.
    fn biome_at(&self, qx: i32, qy: i32, qz: i32, last: &mut Option<u16>) -> u16 {
        self.biome_ids[self.biomes.biome_index(&climate, last)]
    }

    pub fn generate(&self, chunk_x: i32, chunk_z: i32) -> Chunk {
        self.generate_with(&mut Scratch::default(), chunk_x, chunk_z)
    }

    pub fn generate_with(&self, _scratch: &mut Scratch, chunk_x: i32, chunk_z: i32) -> Chunk {
        let mut sections = vec![
            Section {
                blocks: [0; 4096],
                biomes: [0; 64],
            };
            SECTIONS
        ];
        // Vanilla visits the cells x, then y, then z within each section, and
        // that order matters: each lookup starts from the previous answer.
        let mut last = None;
        for (index, section) in sections.iter_mut().enumerate() {
            for x in 0..4 {
                for y in 0..4 {
                    for z in 0..4 {
                        section.biomes[(y * 4 + z) * 4 + x] = self.biome_at(
                            chunk_x * 4 + x as i32,
                            MIN_Y / 4 + (index * 4 + y) as i32,
                            chunk_z * 4 + z as i32,
                            &mut last,
                        );
                    }
                }
            }
        }
        Chunk { sections }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::test_util::ReferenceChunk;

    #[test]
    fn biomes_match_vanilla() {
        let registry = patinamc_data::SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
        let mut generators: HashMap<i64, Generator> = HashMap::new();
        let mut wrong = Vec::new();
        for reference in ReferenceChunk::all() {
            let generator = generators
                .entry(reference.seed)
                .or_insert_with(|| Generator::new(reference.seed));
            let chunk = generator.generate(reference.x, reference.z);
            for qy in 0..96 {
                for qz in 0..4 {
                    for qx in 0..4 {
                        let ours = chunk.sections[qy / 4].biomes[((qy % 4) * 4 + qz) * 4 + qx];
                        let theirs = registry.id_of(reference.biome(qx, qy, qz)).unwrap() as u16;
                        if ours != theirs {
                            wrong.push(format!(
                                "{} {} {} cell {qx} {qy} {qz}: ours {ours} theirs {}",
                                reference.seed,
                                reference.x,
                                reference.z,
                                reference.biome(qx, qy, qz)
                            ));
                        }
                    }
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "{} wrong:\n{}",
            wrong.len(),
            wrong[..wrong.len().min(20)].join("\n")
        );
    }
}
