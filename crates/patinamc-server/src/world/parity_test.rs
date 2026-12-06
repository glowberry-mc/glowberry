//! Parity with worlds vanilla generated, as `tools/feature-probe/vanilla-world.sh`
//! makes them. Each test skips unless its environment variable points at
//! such a world.

use std::{collections::HashMap, fs, path::Path};

use patinamc_anvil::{ChunkData, Compression, RegionStorage, WorldGenSettings};
use patinamc_data::BlockState;

use super::{
    chunk::{Chunk, ChunkPos, HEIGHT, MIN_Y},
    generation::Overworld,
    storage,
};

/// A vanilla world's seed and its finished overworld chunks.
struct Vanilla {
    seed: i64,
    chunks: Vec<(ChunkPos, Chunk)>,
}

impl Vanilla {
    fn open(var: &str) -> Option<Self> {
        let Some(dir) = std::env::var_os(var) else {
            eprintln!("{var} unset: skipped");
            return None;
        };
        let dir = Path::new(&dir);
        let seed = WorldGenSettings::read(dir)
            .unwrap()
            .unwrap()
            .seed()
            .unwrap();
        let regions = dir.join("dimensions/minecraft/overworld/region");
        let mut storage = RegionStorage::new(&regions, Compression::default(), 4);
        let mut chunks = Vec::new();
        for entry in fs::read_dir(&regions).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            let [_, rx, rz, _] = name.split('.').collect::<Vec<_>>()[..] else {
                continue;
            };
            let (rx, rz): (i32, i32) = (rx.parse().unwrap(), rz.parse().unwrap());
            for i in 0..1024 {
                let pos = ChunkPos {
                    x: rx * 32 + (i & 31),
                    z: rz * 32 + (i >> 5),
                };
                let Some(bytes) = storage.read(pos.x, pos.z).unwrap() else {
                    continue;
                };
                let chunk = storage::load(ChunkData::from_bytes(&bytes).unwrap()).unwrap();
                if storage::generating_stage(&chunk) == Ok(None) {
                    chunks.push((pos, chunk));
                }
            }
        }
        chunks.sort_by_key(|(pos, _)| (pos.x, pos.z));
        Some(Self { seed, chunks })
    }
}

/// Blocks that differ, counted by what we have and what vanilla has.
#[derive(Default)]
struct Differences {
    pairs: HashMap<(&'static str, &'static str), u32>,
    /// Cells left out because vanilla's water or lava flowed there. The
    /// reference world's fluids tick even with the game frozen.
    flowed: u32,
}

impl Differences {
    fn compare(&mut self, ours: &Chunk, theirs: &Chunk) {
        for y in MIN_Y..MIN_Y + HEIGHT {
            for z in 0..16 {
                for x in 0..16 {
                    let (a, b) = (ours.block(x, y, z), theirs.block(x, y, z));
                    if a == b {
                        continue;
                    }
                    if flowed(a, b) {
                        self.flowed += 1;
                    } else {
                        *self
                            .pairs
                            .entry((a.block().name(), b.block().name()))
                            .or_default() += 1;
                    }
                }
            }
        }
    }

    fn total(&self) -> u32 {
        self.pairs.values().sum()
    }

    fn report(&self) {
        let mut pairs: Vec<_> = self.pairs.iter().collect();
        pairs.sort_by_key(|(_, n)| std::cmp::Reverse(**n));
        for ((ours, theirs), n) in pairs.iter().take(20) {
            eprintln!("{n:8} ours {ours}, vanilla {theirs}");
        }
        eprintln!(
            "{} blocks differ, {} left out as fluid flow",
            self.total(),
            self.flowed
        );
    }
}

/// Whether vanilla's block is fluid that flowed in after generation: a
/// flowing fluid, or a new source where we have air.
fn flowed(ours: BlockState, theirs: BlockState) -> bool {
    let name = theirs.block().name();
    if name != "minecraft:water" && name != "minecraft:lava" {
        return false;
    }
    let flowing = theirs
        .properties()
        .any(|(key, value)| key == "level" && value != "0");
    flowing || ours.block().name() == "minecraft:air"
}

/// Terrain and carvers match a vanilla world made without features (the
/// `nofeatures` data pack), block for block.
#[test]
fn carved_terrain_matches_vanilla() {
    let Some(vanilla) = Vanilla::open("PATINAMC_CARVED_WORLD") else {
        return;
    };
    let overworld = Overworld::new(vanilla.seed);
    let mut scratch = Scratch::default();
    let mut differences = Differences::default();
    for (pos, theirs) in &vanilla.chunks {
        differences.compare(&overworld.terrain(&mut scratch, *pos), theirs);
    }
    eprintln!("{} chunks", vanilla.chunks.len());
    differences.report();
    assert!(!vanilla.chunks.is_empty());
    assert_eq!(differences.total(), 0);
}
