//! Placement against vanilla: each `tools/structure-probe place` dump under
//! `$PATINAMC_STRUCTURE_PROBE/place/` is replayed on the same layered
//! terrain with the same seeds, and must leave the blocks vanilla left.
//!
//! Chests must match in loot table and seed. Other block entities are
//! checked for where they are and what they are: vanilla rewrites their
//! data as it loads it, PatinaMC keeps the template's. Entities are checked
//! for kind, position and rotation; their identities are random. Ticks
//! are checked for where they are and what they are for. A swamp hut's
//! fences are checked for where they are: vanilla joins them to their
//! neighbours once the chunk is finished, after the probe has stopped, so
//! only a real world (`cargo xtask worlddiff --structures`) shows their
//! sides.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use patinamc_data::{BlockId, BlockState, FluidId, SyncedRegistry, block};
use patinamc_features::{
    block_entity::with_metadata,
    random::FeatureRandom,
};
use patinamc_nbt::{Compound, Limits, read_disk_compound_slice};
use patinamc_structures::{Bounds, LevelRandoms, Start, World, definition::STRUCTURES};
use patinamc_terrain::random::Xoroshiro;

/// The probe's fake level: layers of blocks from the bottom of the world,
/// the same in every column but for boxes of columns with layers of their
/// own, `layers / x1..x2 z1..z2 : layers`.
struct Layered {
    layers: Vec<BlockState>,
    boxes: Vec<([i32; 4], Vec<BlockState>)>,
    changed: HashMap<[i32; 3], BlockState>,
    block_entities: BTreeMap<[i32; 3], Compound>,
    entities: Vec<Compound>,
    /// Every tick asked for, as the probe prints them.
    ticks: BTreeSet<String>,
    biome: u16,
    seed: i64,
    /// The level's own random for the chunk being placed.
    random: Xoroshiro,
}

impl Layered {
    fn new(spec: &str, biome: &str, seed: i64) -> Self {
        let layers = |spec: &str| {
            let mut layers = Vec::new();
            for layer in spec.trim().split(',') {
                let (name, count) = layer.split_once('*').unwrap_or((layer, "1"));
                let state: BlockState = name
                    .trim()
                    .parse()
                    .unwrap_or_else(|_| panic!("block {name}"));
                layers.extend(std::iter::repeat_n(state, count.parse().unwrap()));
            }
            layers
        };
        let mut columns = spec.split('/');
        let base = layers(columns.next().unwrap());
        let boxes = columns
            .map(|column| {
                let (spans, spec) = column.split_once(':').expect("a box and its layers");
                let mut ends = spans
                    .split_whitespace()
                    .flat_map(|span| span.split(".."))
                    .map(|end| end.parse().unwrap());
                (std::array::from_fn(|_| ends.next().unwrap()), layers(spec))
            })
            .collect();
        let biomes = SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
        Self {
            layers: base,
            boxes,
            changed: HashMap::new(),
            block_entities: BTreeMap::new(),
            entities: Vec::new(),
            ticks: BTreeSet::new(),
            biome: biomes.id_of(biome).unwrap() as u16,
            seed,
            random: Xoroshiro::from_seed(0),
        }
    }

    /// The block the terrain has at a position before anything is placed.
    fn layer(&self, [x, y, z]: [i32; 3]) -> BlockState {
        let column = self
            .boxes
            .iter()
            .rfind(|([x1, x2, z1, z2], _)| (*x1..=*x2).contains(&x) && (*z1..=*z2).contains(&z))
            .map_or(&self.layers, |(_, layers)| layers);
        usize::try_from(y + 64)
            .ok()
            .and_then(|i| column.get(i).copied())
            .unwrap_or(block::AIR)
    }
}

    fn block(&self, x: i32, y: i32, z: i32) -> BlockState {
        self.changed
            .get(&[x, y, z])
            .copied()
            .unwrap_or_else(|| self.layer([x, y, z]))
    }

    fn set_block(&mut self, x: i32, y: i32, z: i32, state: BlockState) {
        if (-64..320).contains(&y) {
            if self.block(x, y, z).block() != state.block() {
                self.block_entities.remove(&[x, y, z]);
            }
            self.changed.insert([x, y, z], state);
        }
    }

    fn set_block_entity(&mut self, pos: [i32; 3], id: &str, data: Compound) {
        self.block_entities
            .insert(pos, with_metadata(pos, id, data));
    }

    fn schedule_block_tick(&mut self, x: i32, y: i32, z: i32, id: BlockId) {
        self.ticks
            .insert(format!("{x} {y} {z} block {}", id.name()));
    }

    fn schedule_fluid_tick(&mut self, x: i32, y: i32, z: i32, id: FluidId) {
        self.ticks
            .insert(format!("{x} {y} {z} fluid {}", id.name()));
    }

    fn mark_post_processing(&mut self, _: i32, _: i32, _: i32) {}

    fn height(&self, heightmap: Heightmap, x: i32, z: i32) -> i32 {
        let counts = |state: BlockState| {
            let data = state.data();
            match heightmap.kept() {
                Heightmap::OceanFloor => data.is_ocean_floor(),
                Heightmap::MotionBlocking => data.is_motion_blocking(),
                Heightmap::MotionBlockingNoLeaves => data.is_motion_blocking_no_leaves(),
                _ => !data.is_air(),
            }
        };
        // The worldgen heightmaps stay as terrain left them.
        let frozen = matches!(
            heightmap,
            Heightmap::WorldSurfaceWg | Heightmap::OceanFloorWg
        );
        (-64..320)
            .rev()
            .find(|&y| {
                counts(if frozen {
                    self.layer([x, y, z])
                } else {
                    self.block(x, y, z)
                })
            })
            .map_or(-64, |y| y + 1)
    }

    fn light_level(&self, _: [i32; 3]) -> u8 {
        15
    }

    fn biome(&self, _: i32, _: i32, _: i32) -> u16 {
        self.biome
    }

    fn is_cold(&self, _: u16, _: [i32; 3]) -> bool {
        false
    }

    fn sea_level(&self) -> i32 {
        63
    }

    fn biomes_near(&self, _: (i32, i32)) -> Vec<u16> {
        vec![self.biome]
    }

    fn seed(&self) -> i64 {
        self.seed
    }
}

impl World for Layered {
    fn add_entity(&mut self, data: Compound) {
        self.entities.push(data);
    }

    fn random(&mut self) -> &mut Xoroshiro {
        &mut self.random
    }
}

fn unhex(text: &str) -> Compound {
    let bytes: Vec<u8> = (0..text.len() / 2)
        .map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap())
        .collect();
    read_disk_compound_slice(&mut &bytes[..], Limits::unlimited()).unwrap()
}

fn describe(state: BlockState) -> String {
    let mut out = state.block().name().to_owned();
    let properties: Vec<String> = state
        .properties()
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    if !properties.is_empty() {
        out += &format!("[{}]", properties.join(","));
    }
    out
}

/// A block as the probe can be held to: a built piece's fence without
/// its sides.
fn comparable<'a>(dump: &str, state: &'a str) -> &'a str {
    match state.split_once('[') {
        Some((block, _)) if dump.starts_with("hut_") && block.ends_with("_fence") => block,
        _ => state,
    }
}

/// What of an entity must match: its kind, where it is and how it faces.
fn entity_summary(nbt: &Compound) -> String {
    format!(
        "{} {:?} {:?}",
        nbt.str("id").unwrap_or("?"),
        nbt.list("Pos"),
        nbt.list("Rotation")
    )
}

/// What of a block entity must match.
fn block_entity_summary(nbt: &Compound) -> String {
    format!(
        "{} {:?} {:?}",
        nbt.str("id").unwrap_or("?"),
        nbt.str("LootTable"),
        nbt.long("LootTableSeed")
    )
}

/// Replays one dump, returning what differs.
fn replay(name: &str, text: &str) -> Vec<String> {
    let mut lines = text.lines();
    // run <structure> <seed> <cx> <cz> | <terrain> | <biome>
    let header = lines
        .next()
        .unwrap()
        .strip_prefix("run ")
        .expect("a run line");
    let mut parts = header.split(" | ");
    let fields: Vec<&str> = parts.next().unwrap().split(' ').collect();
    let (terrain, biome) = (parts.next().unwrap(), parts.next().unwrap());
    let seed: i64 = fields[1].parse().unwrap();
    let structure = STRUCTURES
        .iter()
        .position(|entry| entry.id == fields[0])
        .unwrap();
    let step = STRUCTURES[structure].step;
    let index = STRUCTURES[..structure]
        .iter()
        .filter(|entry| entry.step == step)
        .count();

    let mut world = Layered::new(terrain, biome, seed);
    let level_randoms = LevelRandoms::new(seed);
    let mut start: Option<Start> = None;
    let mut last_tag = None;
    let mut blocks: BTreeMap<[i32; 3], String> = BTreeMap::new();
    let mut block_entities: BTreeMap<[i32; 3], String> = BTreeMap::new();
    let mut entities = Vec::new();
    let mut ticks = BTreeSet::new();
    for line in lines {
        let fields: Vec<&str> = line.split(' ').collect();
        let pos =
            |at: usize| -> [i32; 3] { std::array::from_fn(|i| fields[at + i].parse().unwrap()) };
        match fields[0] {
            "nbt" if start.is_none() && fields.len() == 2 => {
                let tag = unhex(fields[1]);
                start = Some(Start::from_nbt(&tag).expect("a start this crate builds"));
            }
            "chunk" => {
                let chunk: (i32, i32) = (fields[1].parse().unwrap(), fields[2].parse().unwrap());
                let mut random = FeatureRandom::default();
                let decoration = random.decoration_seed(seed, chunk.0 * 16, chunk.1 * 16);
                random.feature_seed(decoration, index, step);
                world.random = level_randoms.of_chunk(chunk);
                start.as_mut().expect("a start before its chunks").place(
                    &mut world,
                    &mut random,
                    &Bounds::of_chunk(chunk),
                );
            }
            "nbt" if fields[1] == "after" => last_tag = Some(unhex(fields[2])),
            "final" if fields[1] == "entity" => entities.push(entity_summary(&unhex(fields[2]))),
            "final" if fields[1] == "tick" => {
                ticks.insert(fields[2..].join(" "));
            }
            "final" => {
                blocks.insert(pos(1), fields[4].to_owned());
            }
            "block" if fields[1] == "entity" => {
                block_entities.insert(pos(2), block_entity_summary(&unhex(fields[5])));
            }
            _ => {}
        }
    }

    let mut wrong = Vec::new();
    let ours: BTreeMap<[i32; 3], String> = world
        .changed
        .iter()
        .filter(|&(&pos, &state)| state != world.layer(pos))
        .map(|(&pos, &state)| (pos, describe(state)))
        .collect();
    for (pos, theirs) in &blocks {
        match ours.get(pos) {
            Some(ours) if comparable(name, ours) == comparable(name, theirs) => {}
            ours => wrong.push(format!("{pos:?}: ours {ours:?}, theirs {theirs}")),
        }
    }
    for (pos, ours) in &ours {
        if !blocks.contains_key(pos) {
            wrong.push(format!("{pos:?}: ours {ours}, theirs untouched"));
        }
    }
    let ours: BTreeMap<[i32; 3], String> = world
        .block_entities
        .iter()
        .map(|(&pos, nbt)| (pos, block_entity_summary(nbt)))
        .collect();
    if ours != block_entities {
        wrong.push(format!(
            "block entities: ours {ours:?}, theirs {block_entities:?}"
        ));
    }
    let mut ours: Vec<String> = world.entities.iter().map(entity_summary).collect();
    ours.sort();
    entities.sort();
    if ours != entities {
        wrong.push(format!("entities: ours {ours:?}, theirs {entities:?}"));
    }
    for tick in world.ticks.symmetric_difference(&ticks) {
        let side = if ticks.contains(tick) {
            "theirs"
        } else {
            "ours"
        };
        wrong.push(format!("tick only in {side}: {tick}"));
    }
    let start = start.expect("a start");
    if Some(start.nbt()) != last_tag {
        wrong.push(format!(
            "start: ours {:?}, theirs {last_tag:?}",
            start.nbt()
        ));
    }
    let total = wrong.len();
    wrong.truncate(12);
    wrong
        .into_iter()
        .map(|line| format!("{name} ({total} wrong): {line}"))
        .collect()
}

#[test]
fn places_match_vanilla() {
    let Some(dir) = std::env::var_os("PATINAMC_STRUCTURE_PROBE") else {
        eprintln!("PATINAMC_STRUCTURE_PROBE unset: structure placement not checked");
        return;
    };
    let only = std::env::var("PATINAMC_STRUCTURE_ONLY").ok();
    let mut files: Vec<_> = std::fs::read_dir(std::path::Path::new(&dir).join("place"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    files.sort();
    let mut wrong = Vec::new();
    let mut replayed = 0;
    for path in files {
        let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
        if only.as_deref().is_some_and(|only| !name.contains(only)) {
            continue;
        }
        wrong.extend(replay(&name, &std::fs::read_to_string(&path).unwrap()));
        replayed += 1;
    }
    eprintln!("{replayed} placements replayed");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(replayed > 0, "no placement dumps");
}
