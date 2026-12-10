//! Parity with worlds vanilla generated, as `tools/feature-probe/vanilla-world.sh`
//! makes them. Each test skips unless its environment variable points at
//! such a world.

use std::{collections::HashMap, fs, path::Path};

use glowberry_anvil::{ChunkData, Compression, RegionStorage, WorldGenSettings};
use glowberry_data::BlockState;
use glowberry_terrain::Scratch;

use super::{
    chunk::{Chunk, ChunkPos, HEIGHT, MIN_Y},
    generation::Overworld,
    storage,
};

/// Vanilla's TERRAIN chunks for seed 42, with structures disabled.
#[test]
fn carved_floors_keep_the_original_water_level_and_aquifer_walls() {
    use glowberry_data::block::{DIRT, GRASS_BLOCK, GRAVEL};
    let world = Overworld::new(42).with_structures(false);
    let mut scratch = Scratch::default();
    for ([x, y, z], expected) in [
        ([-15, 52, -104], GRAVEL),
        ([-37, 63, -64], GRASS_BLOCK),
        ([-34, 62, -34], DIRT),
    ] {
        let chunk = world.terrain(
            &mut scratch,
            ChunkPos {
                x: x >> 4,
                z: z >> 4,
            },
        );
        assert_eq!(
            chunk.block((x & 15) as usize, y, (z & 15) as usize),
            expected
        );
    }
    let coast = Overworld::new(-7698004251479945323).with_structures(false);
    let chunk = coast.terrain(&mut scratch, ChunkPos { x: 7, z: 0 });
    assert_eq!(chunk.block(0, 59, 0), GRASS_BLOCK);
}

/// A vanilla world's seed, whether it has structures, and its finished
/// overworld chunks.
struct Vanilla {
    seed: i64,
    structures: bool,
    chunks: Vec<(ChunkPos, Chunk)>,
}

impl Vanilla {
    fn open(var: &str) -> Option<Self> {
        let Some(dir) = std::env::var_os(var) else {
            eprintln!("{var} unset: skipped");
            return None;
        };
        let dir = Path::new(&dir);
        let settings = WorldGenSettings::read(dir).unwrap().unwrap();
        let seed = settings.seed().unwrap();
        let structures = settings.generates_structures();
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
                let chunk = storage::load(
                    ChunkData::from_bytes(&bytes).unwrap(),
                    glowberry_light::Height::OVERWORLD,
                )
                .unwrap();
                if matches!(storage::status(&chunk), storage::Status::Full) {
                    chunks.push((pos, chunk));
                }
            }
        }
        chunks.sort_by_key(|(pos, _)| (pos.x, pos.z));
        Some(Self {
            seed,
            structures,
            chunks,
        })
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
    let Some(vanilla) = Vanilla::open("GLOWBERRY_CARVED_WORLD") else {
        return;
    };
    let overworld = Overworld::new(vanilla.seed).with_structures(vanilla.structures);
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

/// Decorated chunks match a vanilla world made with features. Only chunks
/// whose eight neighbours vanilla also finished are compared, since only
/// they have had every decoration that reaches them. Vanilla decorates
/// neighbours in whatever order its threads finish, so features that
/// cross chunk borders can differ there.
#[test]
fn decorated_terrain_matches_vanilla() {
    let Some(vanilla) = Vanilla::open("GLOWBERRY_DECORATED_WORLD") else {
        return;
    };
    let overworld = Overworld::new(vanilla.seed).with_structures(vanilla.structures);
    let mut scratch = Scratch::default();
    let full: HashMap<ChunkPos, &Chunk> = vanilla
        .chunks
        .iter()
        .map(|(pos, chunk)| (*pos, chunk))
        .collect();
    let around = |pos: ChunkPos| {
        (-1..=1).flat_map(move |dz| {
            (-1..=1).map(move |dx| ChunkPos {
                x: pos.x + dx,
                z: pos.z + dz,
            })
        })
    };
    // Terrain for every chunk vanilla finished and their neighbours.
    let mut ours: HashMap<ChunkPos, Option<Box<Chunk>>> = HashMap::new();
    for (pos, _) in &vanilla.chunks {
        for near in around(*pos) {
            ours.entry(near)
                .or_insert_with(|| Some(Box::new(overworld.terrain(&mut scratch, near))));
        }
    }
    let terrain: HashMap<ChunkPos, Chunk> = vanilla
        .chunks
        .iter()
        .map(|(pos, _)| (*pos, (**ours[pos].as_ref().unwrap()).clone()))
        .collect();
    for (pos, _) in &vanilla.chunks {
        let mut region: [Option<Box<Chunk>>; 9] = std::array::from_fn(|_| None);
        for (slot, near) in around(*pos).enumerate() {
            region[slot] = ours.get_mut(&near).unwrap().take();
        }
        overworld.decorate(*pos, &mut region, &|_, _| false);
        for (slot, near) in around(*pos).enumerate() {
            *ours.get_mut(&near).unwrap() = region[slot].take();
        }
    }
    let mut differences = Differences::default();
    let mut decorated = Decorated::default();
    let mut compared = 0;
    let mut worst = Vec::new();
    for (pos, theirs) in &vanilla.chunks {
        if around(*pos).all(|near| full.contains_key(&near)) {
            let before = differences.total();
            decorated.compare(&terrain[pos], ours[pos].as_ref().unwrap(), theirs);
            differences.compare(ours[pos].as_ref().unwrap(), theirs);
            worst.push((differences.total() - before, *pos));
            compared += 1;
        }
    }
    worst.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
    eprintln!("most different chunks: {:?}", &worst[..worst.len().min(8)]);
    // GLOWBERRY_PARITY_CHUNK=x,z lists one chunk's differences, top down.
    if let Ok(at) = std::env::var("GLOWBERRY_PARITY_CHUNK") {
        let (x, z) = at.split_once(',').unwrap();
        let pos = ChunkPos {
            x: x.parse().unwrap(),
            z: z.parse().unwrap(),
        };
        let (ours, theirs) = (ours[&pos].as_ref().unwrap(), full[&pos]);
        for y in (MIN_Y..MIN_Y + HEIGHT).rev() {
            for z in 0..16 {
                for x in 0..16 {
                    let (a, b) = (ours.block(x, y, z), theirs.block(x, y, z));
                    if a != b && !flowed(a, b) {
                        eprintln!(
                            "{} {y} {} ours {} vanilla {}",
                            pos.x * 16 + x as i32,
                            pos.z * 16 + z as i32,
                            a.block().name(),
                            b.block().name()
                        );
                    }
                }
            }
        }
    }
    eprintln!("{compared} chunks");
    differences.report();
    decorated.report();
    // A second vanilla run of the same seed shows how far vanilla agrees
    // with itself where decoration order matters.
    if let Some(again) = Vanilla::open("GLOWBERRY_DECORATED_WORLD_AGAIN") {
        let again: HashMap<ChunkPos, &Chunk> = again.chunks.iter().map(|(p, c)| (*p, c)).collect();
        let mut agreed = Decorated::default();
        for (pos, theirs) in &vanilla.chunks {
            if let Some(other) = again.get(pos)
                && around(*pos).all(|near| full.contains_key(&near))
            {
                agreed.compare(&terrain[pos], other, theirs);
            }
        }
        eprintln!("vanilla against itself:");
        agreed.report();
    }
    assert!(compared > 0);
}

/// Per block, how many of the blocks vanilla's decoration placed we placed
/// too, and how many we placed that vanilla didn't.
#[derive(Default)]
struct Decorated {
    blocks: HashMap<&'static str, [u32; 3]>,
}

impl Decorated {
    fn compare(&mut self, terrain: &Chunk, ours: &Chunk, theirs: &Chunk) {
        for y in MIN_Y..MIN_Y + HEIGHT {
            for z in 0..16 {
                for x in 0..16 {
                    let (before, a, b) = (
                        terrain.block(x, y, z),
                        ours.block(x, y, z),
                        theirs.block(x, y, z),
                    );
                    if flowed(before, b) {
                        continue;
                    }
                    if b != before {
                        let counts = self.blocks.entry(b.block().name()).or_default();
                        counts[0] += 1;
                        counts[1] += u32::from(a.block() == b.block());
                    }
                    if a != before && a.block() != b.block() {
                        self.blocks.entry(a.block().name()).or_default()[2] += 1;
                    }
                }
            }
        }
    }

    fn report(&self) {
        let mut blocks: Vec<_> = self.blocks.iter().collect();
        blocks.sort_by_key(|(_, [placed, _, extra])| std::cmp::Reverse(placed + extra));
        eprintln!("decorated blocks: vanilla placed, we matched, we placed elsewhere");
        for (name, [placed, matched, extra]) in blocks.iter().take(40) {
            eprintln!("{placed:8} {matched:8} {extra:8}  {name}");
        }
        let [placed, matched, extra] = self
            .blocks
            .values()
            .fold([0; 3], |t, c| [t[0] + c[0], t[1] + c[1], t[2] + c[2]]);
        eprintln!("{placed:8} {matched:8} {extra:8}  in all");
    }
}
