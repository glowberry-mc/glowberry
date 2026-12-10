//! Vanilla 26.4 saves `terrain` chunks with both their noise biomes and
//! their block biomes, so the zoom can be checked against its own output
//! without anything else from Glowberry: zooming the saved cells must give
//! the saved blocks.
//!
//! Reads the world folder named by `GLOWBERRY_VANILLA_WORLD` and is skipped
//! without it. A block whose zoom picks a cell in a neighbour that has no
//! cells on disk is left out, not counted as a match.

use std::{collections::HashMap, fs, path::Path};

use glowberry_anvil::{ChunkData, Paletted, RegionFile, WorldGenSettings};

/// Each chunk's noise biomes by section y, as indices into `names`.
type Cells = HashMap<i8, Vec<u16>>;

const UNKNOWN: u16 = u16::MAX;
const TOP_CLAMPED: u16 = 1 << 15;

fn expand(container: &Paletted<Box<str>>, entries: usize, names: &mut Vec<Box<str>>) -> Vec<u16> {
    let palette: Vec<u16> = container
        .palette
        .iter()
        .map(|name| match names.iter().position(|known| known == name) {
            Some(i) => i as u16,
            None => {
                names.push(name.clone());
                names.len() as u16 - 1
            }
        })
        .collect();
    let bits = container.bits(1);
    if bits == 0 {
        return vec![palette[0]; entries];
    }
    let per_word = 64 / usize::from(bits);
    let data = container.data.as_ref().expect("checked on parse");
    (0..entries)
        .map(|i| {
            let word = data[i / per_word] as u64;
            let index = (word >> ((i % per_word) * usize::from(bits))) & ((1 << bits) - 1);
            palette[index as usize]
        })
        .collect()
}

fn chunks(region: &Path) -> Vec<ChunkData> {
    let mut chunks = Vec::new();
    for entry in fs::read_dir(region).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "mca") {
            continue;
        }
        let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
        let mut parts = name.split('.').skip(1).map(|n| n.parse::<i32>().unwrap());
        let (rx, rz) = (parts.next().unwrap(), parts.next().unwrap());
        let file = RegionFile::open(&path, false).unwrap().unwrap();
        for i in 0..1024 {
            let (x, z) = (rx * 32 + i % 32, rz * 32 + i / 32);
            if let Some(bytes) = file.read(x, z).unwrap() {
                chunks.push(ChunkData::from_bytes(&bytes).unwrap());
            }
        }
    }
    chunks
}

/// Checks the dimension's `terrain` chunks and counts compared blocks,
/// including those whose winning quart cell was clamped at the top.
fn check(region: &Path, seed: i64, min_y: i32, max_y: i32) -> (usize, usize) {
    let (low, high) = (min_y.div_euclid(4), max_y.div_euclid(4));
    let chunks = chunks(region);
    let mut names = Vec::new();
    let mut cells: HashMap<(i32, i32), Cells> = HashMap::new();
    for chunk in &chunks {
        let saved: Cells = chunk
            .sections
            .iter()
            .filter_map(|s| Some((s.y, expand(s.noise_biomes.as_ref()?, 64, &mut names))))
            .collect();
        if !saved.is_empty() {
            cells.insert((chunk.x, chunk.z), saved);
        }
    }
    let zoom_seed = glowberry_terrain::zoom_seed(seed);
    let (mut decided, mut top_clamped, mut wrong) = (0, 0, Vec::new());
    for chunk in chunks.iter().filter(|c| &*c.status == "minecraft:terrain") {
        for section in &chunk.sections {
            let Some(saved) = &section.biomes else {
                continue;
            };
            let saved = expand(saved, 4096, &mut names);
            let origin = [chunk.x * 16, i32::from(section.y) * 16, chunk.z * 16];
            let zoomed = glowberry_terrain::zoom_section(zoom_seed, origin, |[qx, qy, qz]| {
                let clamped_y = qy.clamp(low, high);
                let biome = cells
                    .get(&(qx >> 2, qz >> 2))
                    .and_then(|chunk| chunk.get(&((clamped_y >> 2) as i8)))
                    .map_or(UNKNOWN, |section| {
                        section[(((clamped_y & 3) * 4 + (qz & 3)) * 4 + (qx & 3)) as usize]
                    });
                // Mark the lookup so only blocks that pick this cell count.
                if qy > high && biome != UNKNOWN {
                    biome | TOP_CLAMPED
                } else {
                    biome
                }
            });
            for (i, &theirs) in saved.iter().enumerate() {
                let ours = match &zoomed {
                    glowberry_terrain::BlockBiomes::Uniform(biome) => *biome,
                    glowberry_terrain::BlockBiomes::Mixed(blocks) => blocks[i],
                };
                if ours == UNKNOWN {
                    continue;
                }
                decided += 1;
                top_clamped += usize::from(ours & TOP_CLAMPED != 0);
                let ours = ours & !TOP_CLAMPED;
                if ours != theirs {
                    wrong.push(format!(
                        "chunk {} {} section {} block {i}: {} where vanilla has {}",
                        chunk.x, chunk.z, section.y, names[ours as usize], names[theirs as usize]
                    ));
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {decided} wrong:\n{}",
        wrong.len(),
        wrong[..wrong.len().min(20)].join("\n")
    );
    (decided, top_clamped)
}

#[test]
fn zoom_matches_vanilla_terrain_chunks() {
    let Some(world) = std::env::var_os("GLOWBERRY_VANILLA_WORLD") else {
        eprintln!("GLOWBERRY_VANILLA_WORLD is not set, skipping");
        return;
    };
    let world = Path::new(&world);
    let seed = WorldGenSettings::read(world)
        .unwrap()
        .and_then(|settings| settings.seed())
        .expect("a seed");
    let dimensions = world.join("dimensions/minecraft");
    let (mut decided, mut top_clamped) = (0, 0);
    for (name, min_y, max_y) in [("overworld", -64, 319), ("the_nether", 0, 255)] {
        let region = dimensions.join(name).join("region");
        if region.exists() {
            let (blocks, clamped) = check(&region, seed, min_y, max_y);
            eprintln!("{name}: {blocks} blocks decided by the zoom, {clamped} clamped at the top");
            decided += blocks;
            top_clamped += clamped;
        }
    }
    assert!(decided > 0, "no terrain chunks in {}", world.display());
    assert!(top_clamped > 0, "no top-clamped blocks checked");
}
