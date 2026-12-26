//! End islands. The router supplies the central island, vertical profile,
//! blended noise and interpolation. Only the outer island field and the
//! choice of biome are specific to this dimension.

use crate::{
    BlockBiomes, Chunk, Section, Worldgen,
    density::{Binary, Builder, Graph, Memo, Mode, Node, NodeId, Unary, weighted},
    material::RuleBuilder,
    noise::Simplex,
    random::{Legacy, Rng, WorldRandom},
    zoom_section, zoom_seed,
};

pub const BIOMES: &[&str; 5] = &[
    "minecraft:the_end",
    "minecraft:end_highlands",
    "minecraft:end_midlands",
    "minecraft:small_end_islands",
    "minecraft:end_barrens",
];

/// The legacy stream at the start of the island sampler, after 66
/// permutations with three double offsets apiece.
pub(crate) fn island_noise(seed: i64) -> Simplex {
    let mut rng = Legacy::new(seed);
    for _ in 0..66 * (256 + 6) {
        rng.next_int();
    }
    Simplex::new(&mut rng)
}

fn central(x: i32, z: i32) -> bool {
    i64::from(x) * i64::from(x) + i64::from(z) * i64::from(z) <= 64 * 64
}

/// A field of cones centred on the chunk grid. The probe shows steps at
/// multiples of eight towards zero, even at negative block coordinates.
pub(crate) fn outer(noise: &Simplex, x: i32, z: i32) -> f32 {
    let (u, v) = (x / 8, z / 8);
    let (cx, cz) = (u / 2, v / 2);
    if central(cx.abs() + 12, cz.abs() + 12) {
        return -108.0 / 128.0;
    }
    let mut best = 200.0_f32;
    for i in cx - 12..=cx + 12 {
        for j in cz - 12..=cz + 12 {
            let r2 = ((u - 2 * i).pow(2) + (v - 2 * j).pow(2)) as f32;
            if r2 * 81.0 >= best * best || central(i, j) || noise.sample(i.into(), j.into()) >= -0.9
            {
                continue;
            }
            let slope = (i.abs() as f32 * 3439.0 + j.abs() as f32 * 147.0) % 13.0 + 9.0;
            best = best.min(r2.sqrt() * slope);
        }
    }
    (100.0 - best.max(20.0) - 8.0) / 128.0
}

/// Immutable once built. Each worker samples the same graph with its own lattice.
pub struct End {
    graph: Graph,
    islands: NodeId,
    density: NodeId,
    zoom: i64,
    biomes: [u16; 5],
    stone: u16,
}

impl End {
    pub fn new(seed: i64) -> Self {
        Self::with_worldgen(seed, &Worldgen::load())
    }

    pub fn with_worldgen(seed: i64, worldgen: &Worldgen) -> Self {
        let data = &worldgen.0;
        let settings = &data["end_noise_settings"];
        let height = settings["noise"]["height"].as_i64().unwrap() as i32;
        let random = WorldRandom::legacy(seed);
        let mut builder = Builder::new(
            data["density_function"].as_object().unwrap(),
            data["noise"].as_object().unwrap(),
            random,
        );
        let router = &settings["noise_router"];
        let islands = builder.build(&router["erosion"]).unwrap();
        let density = builder.build(&router["final_density"]).unwrap();
        // The End's squeeze preserves the sign, and no structures add
        // density. Compile just the input to the 8 by 4 by 8 interpolator.
        let nodes = &builder.graph().nodes;
        let Node::Binary(Binary::Add, left, right) = nodes[density as usize] else {
            panic!("unexpected End density")
        };
        assert!(matches!(nodes[right as usize], Node::Constant(0.0)));
        let Node::Unary(Unary::Squeeze, field) = nodes[left as usize] else {
            panic!("expected End squeeze")
        };
        let Node::Upscale {
            input: density,
            cells: [8, 4, 8],
        } = nodes[field as usize]
        else {
            panic!("unexpected End lattice")
        };
        assert_eq!(height, 128);
        let stone = RuleBuilder {
            rules: data["material_rule"].as_object().unwrap(),
            conditions: data["material_condition"].as_object().unwrap(),
            density: &mut builder,
            random: random.position_seeder(),
            min_y: 0,
            height,
        }
        .rule(&settings["material_rule"])
        .unwrap()
        .fallback();
        let registry = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
        Self {
            graph: builder.finish(),
            islands,
            density,
            zoom: zoom_seed(seed),
            stone,
            biomes: BIOMES.map(|name| registry.id_of(name).unwrap() as u16),
        }
    }

    /// Every biome this can place, by registry id.
    pub fn possible_biomes(&self) -> &[u16] {
        &self.biomes
    }

    /// The biome of the column of quart cells at `qx`, `qz`.
    pub fn biome_at_quart(&self, qx: i32, qz: i32) -> u16 {
        self.biome(qx >> 2, qz >> 2)
    }

    /// All quart cells of a chunk share the centre's classification.
    fn biome(&self, x: i32, z: i32) -> u16 {
        if central(x, z) {
            return self.biomes[0];
        }
        let value = self
            .graph
            .sample(self.islands, [16 * x + 8, 0, 16 * z + 8], Mode::Point);
        self.biomes[if value > 0.25 {
            1
        } else if value >= -0.0625 {
            2
        } else if value < -0.21875 {
            3
        } else {
            4
        }]
    }

    /// The four lattice columns around one block give the same ground as
    /// generating its chunk, without the other blocks or the biome zoom.
    pub fn base_column(&self, x: i32, z: i32) -> [crate::Estimate; 128] {
        let corners = self.lattice::<4>(x & !7, z & !7, 2);
        let mut column = [crate::Estimate::Air; 128];
        Self::solids(&corners, 2, (x & 7) as usize, (z & 7) as usize, |y| {
            column[y] = crate::Estimate::Solid;
        });
        column
    }

    fn lattice<const N: usize>(&self, x0: i32, z0: i32, width: usize) -> [[f32; 33]; N] {
        let memo = Memo::new(&self.graph);
        let mut corners = [[0.0; 33]; N];
        for (i, values) in corners.iter_mut().enumerate() {
            let x = x0 + (i % width) as i32 * 8;
            let z = z0 + (i / width) as i32 * 8;
            for (batch, out) in values[..32].as_chunks_mut::<8>().0.iter_mut().enumerate() {
                let ys = std::array::from_fn(|j| (batch * 8 + j) as i32 * 4);
                *out = self.graph.sample_volume_8y(self.density, x, z, ys, &memo);
            }
            values[32] = self.graph.sample_volume(self.density, [x, 128, z], &memo);
        }
        corners
    }

    fn solids(
        corners: &[[f32; 33]],
        width: usize,
        x: usize,
        z: usize,
        mut solid: impl FnMut(usize),
    ) {
        let (tx, tz) = ((x % 8) as f32 / 8.0, (z % 8) as f32 / 8.0);
        let base = x / 8 + width * (z / 8);
        let layer = |i: usize| {
            let row = |c: usize| weighted(tx, corners[c][i], corners[c + 1][i]);
            weighted(tz, row(base), row(base + width))
        };
        let mut bottom = layer(0);
        for i in 0..32 {
            let top = layer(i + 1);
            if bottom > 0.0 || top > 0.0 {
                for dy in 0..4 {
                    if bottom + dy as f32 * 0.25 * (top - bottom) > 0.0 {
                        let y = i * 4 + dy;
                        solid(y);
                    }
                }
            }
            bottom = top;
        }
    }

    pub fn generate(&self, cx: i32, cz: i32) -> Chunk {
        let nearby: [u16; 9] =
            std::array::from_fn(|i| self.biome(cx + i as i32 % 3 - 1, cz + i as i32 / 3 - 1));
        let biome = nearby[4];
        let mut sections = vec![
            Section {
                blocks: [0; 4096],
                biomes: [biome; 64],
                block_biomes: BlockBiomes::Uniform(biome),
            };
            16
        ];
        if nearby.iter().any(|&b| b != biome) {
            for (i, section) in sections.iter_mut().enumerate() {
                section.block_biomes =
                    zoom_section(self.zoom, [cx * 16, i as i32 * 16, cz * 16], |[x, _, z]| {
                        nearby[(((z >> 2) - cz + 1) * 3 + (x >> 2) - cx + 1) as usize]
                    });
            }
        }
        // Nine columns of 33 corners, including the far edge. Keep this
        // smaller lattice local to the job. The other dimensions use 4x8x4.
        let corners = self.lattice::<9>(cx * 16, cz * 16, 3);
        for index in 0..256 {
            Self::solids(&corners, 3, index % 16, index / 16, |y| {
                sections[y >> 4].blocks[(y & 15) * 256 + index] = self.stone;
            });
        }
        Chunk::from_bottom(0, sections, Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{self, ReferenceChunk};

    #[test]
    fn density_matches_vanilla() {
        let Some(text) = test_util::reference("end/density.txt") else {
            return;
        };
        let data = Worldgen::load().0;
        let mut builders = std::collections::HashMap::new();
        let mut wrong = 0;
        for line in text.lines() {
            let fields: Vec<_> = line.split_whitespace().collect();
            let seed = fields[1].parse().unwrap();
            let builder = builders.entry(seed).or_insert_with(|| {
                Builder::new(
                    data["density_function"].as_object().unwrap(),
                    data["noise"].as_object().unwrap(),
                    WorldRandom::legacy(seed),
                )
            });
            let id = if fields[2] == "router:final_density" {
                builder.build(&data["end_noise_settings"]["noise_router"]["final_density"])
            } else {
                builder.named(fields[2])
            }
            .unwrap();
            let pos = [3, 4, 5].map(|i| fields[i].parse().unwrap());
            let ours = builder.graph().sample(id, pos, Mode::Point);
            let expected = u32::from_str_radix(fields[7], 16).unwrap();
            if ours.to_bits() != expected {
                if wrong < 20 {
                    eprintln!("{line}: {} vs {ours}", f32::from_bits(expected));
                }
                wrong += 1;
            }
        }
        assert!(!builders.is_empty());
        assert_eq!(wrong, 0);
    }

    #[test]
    fn chunks_match_vanilla() {
        let mut ends = std::collections::HashMap::new();
        let registry = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
        for r in ReferenceChunk::end() {
            let generator = ends.entry(r.seed).or_insert_with(|| End::new(r.seed));
            let chunk = generator.generate(r.x, r.z);
            let location = format!("seed {} chunk {},{}", r.seed, r.x, r.z);
            for (s, section) in chunk.sections.iter().enumerate() {
                for (i, &id) in section.biomes.iter().enumerate() {
                    assert_eq!(
                        registry.entries[id as usize],
                        r.biome(i % 4, s * 4 + i / 16, i / 4 % 4),
                        "{location} quart {i}"
                    );
                }
                for (i, &block) in section.blocks.iter().enumerate() {
                    let y = (s * 16 + i / 256) as i32;
                    assert_eq!(
                        block,
                        r.surface(i % 16, y, i / 16 % 16),
                        "{location} y={y} block {i}"
                    );
                    let id = match &section.block_biomes {
                        BlockBiomes::Uniform(id) => *id,
                        BlockBiomes::Mixed(ids) => ids[i],
                    };
                    assert_eq!(
                        registry.entries[id as usize],
                        r.block_biome(s, i),
                        "{location} y={y} biome {i}"
                    );
                }
            }
        }
    }
}
