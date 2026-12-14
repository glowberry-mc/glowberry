use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
};

use glowberry_anvil::{
    ChunkData, Compression, EntityChunk, Paletted, RegionStorage,
    chunk::{Kind, packed_len},
};
use glowberry_nbt::Tag;
use serde::Serialize;

use super::{
    Dimension, MAX_Y, MIN_Y, Square,
    generate::{check_interrupt, is_full, read_chunk, regions},
    map::{Maps, colour},
};
use crate::Result;

const HEIGHT: usize = (MAX_Y - MIN_Y + 1) as usize;
const SECTIONS: usize = HEIGHT / 16;
const COLUMNS: usize = 256;
const SEA_LEVEL: i32 = 63;
const HEIGHTMAPS: [&str; 4] = [
    "WORLD_SURFACE",
    "OCEAN_FLOOR",
    "MOTION_BLOCKING",
    "MOTION_BLOCKING_NO_LEAVES",
];

#[derive(Default, Serialize)]
pub struct Match {
    pub total: u64,
    pub mismatches: u64,
}

impl Match {
    pub fn percent(&self) -> f64 {
        if self.total == 0 {
            return 0.0;
        }
        100.0 * (self.total - self.mismatches) as f64 / self.total as f64
    }

    pub fn record(&mut self, differs: bool) {
        self.total += 1;
        self.mismatches += u64::from(differs);
    }
}

#[derive(Default, Serialize)]
pub struct Heightmap {
    pub columns: Match,
    pub missing_left: u64,
    pub missing_right: u64,
    pub max_delta: u16,
}

#[derive(Serialize)]
pub struct Confusion {
    pub left: String,
    pub right: String,
    pub count: u64,
}

#[derive(Serialize)]
pub struct BlockCounts {
    pub block: String,
    pub left: u64,
    pub right: u64,
    pub feature: bool,
}

#[derive(Serialize)]
pub struct ChunkDiff {
    pub x: i32,
    pub z: i32,
    pub blocks: u64,
}

#[derive(Serialize)]
pub struct SkippedChunk {
    pub x: i32,
    pub z: i32,
    pub left: String,
    pub right: String,
}

#[derive(Default, Serialize)]
pub struct Report {
    pub blocks: Match,
    pub block_ids: Match,
    pub surface: Match,
    pub biomes: Match,
    pub by_y: BTreeMap<i32, Match>,
    pub by_sea_level: BTreeMap<&'static str, Match>,
    pub by_left_class: BTreeMap<&'static str, Match>,
    pub heightmaps: BTreeMap<&'static str, Heightmap>,
    pub saved_data: SavedData,
    pub confusions: Vec<Confusion>,
    pub same_id_state_mismatches: BTreeMap<String, u64>,
    pub block_counts: Vec<BlockCounts>,
    pub worst_chunks: Vec<ChunkDiff>,
    pub compared_chunks: usize,
    pub skipped_chunks: Vec<SkippedChunk>,
}

#[derive(Default, Serialize)]
pub struct SavedData {
    pub sky_light: Match,
    pub block_light: Match,
    pub chunks_with_light_on: [u64; 2],
    pub block_entities: Match,
    pub end_crystals: Match,
    pub block_ticks: Match,
    pub fluid_ticks: Match,
}

impl SavedData {
    fn compare(&mut self, chunks: [&ChunkData; 2]) {
        for (count, chunk) in self.chunks_with_light_on.iter_mut().zip(chunks) {
            *count += u64::from(chunk.light_on);
        }
        if chunks.iter().all(|chunk| chunk.light_on) {
            compare_lighting(chunks, &mut self.sky_light, &mut self.block_light);
        }

        let [left, right] = chunks.map(|chunk| {
            let mut entities: Vec<_> = chunk
                .extra
                .list("block_entities")
                .unwrap_or_default()
                .iter()
                .collect();
            entities.sort_by_key(|entity| {
                let tag = entity.as_compound();
                ["x", "y", "z"].map(|axis| tag.and_then(|tag| tag.int(axis)))
            });
            entities
        });
        self.block_entities.record(left != right);
        for (name, stats) in [
            ("block_ticks", &mut self.block_ticks),
            ("fluid_ticks", &mut self.fluid_ticks),
        ] {
            // The saved tick order breaks ties once the chunk starts ticking.
            let [left, right] = chunks.map(|chunk| chunk.extra.list(name).unwrap_or_default());
            stats.record(left != right);
        }
    }
}

fn compare_lighting(chunks: [&ChunkData; 2], sky: &mut Match, block: &mut Match) {
    let mut sky_rows = [[0xff; 128]; 2];
    let mut layers = [[None; SECTIONS + 1]; 2];
    for (chunk, out) in chunks.into_iter().zip(&mut layers) {
        for section in &chunk.sections {
            let y = i32::from(section.y) - MIN_Y.div_euclid(16);
            if let Some(entry) = usize::try_from(y).ok().and_then(|y| out.get_mut(y)) {
                *entry = Some(section);
            }
        }
    }
    // An absent sky layer repeats the lowest row of the nearest layer above.
    // An absent block layer is dark. Decode the extra sky section above first.
    for y in (0..=SECTIONS).rev() {
        let sections = layers.map(|layers| layers[y]);
        let sky_layers = sections.map(|s| s.and_then(|s| s.sky_light.as_deref()));
        let block_layers = sections.map(|s| s.and_then(|s| s.block_light.as_deref()));
        for (layer, row) in sky_layers.iter().zip(&mut sky_rows) {
            if let Some(layer) = layer {
                row.copy_from_slice(&layer[..128]);
            }
        }
        if y == SECTIONS {
            continue;
        }
        compare_light_layer(sky, sky_layers, &sky_rows);
        compare_light_layer(block, block_layers, &[[0; 128]; 2]);
    }
}

fn compare_light_layer(
    stats: &mut Match,
    layers: [Option<&[u8; 2048]>; 2],
    implied: &[[u8; 128]; 2],
) {
    stats.total += 4096;
    if layers[0] == layers[1] && (layers[0].is_some() || implied[0] == implied[1]) {
        return;
    }
    for i in 0..2048 {
        let value = |side: usize| layers[side].map_or(implied[side][i % 128], |layer| layer[i]);
        let different = value(0) ^ value(1);
        stats.mismatches += u64::from(different & 0xf != 0) + u64::from(different >> 4 != 0);
    }
}
impl Report {
    pub fn complete(&self) -> bool {
        self.skipped_chunks.is_empty()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Air = 0,
    Fluid = 1,
    Solid = 2,
}

impl Class {
    fn of(name: &str) -> Self {
        match name {
            "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air" => Self::Air,
            "minecraft:water" | "minecraft:lava" => Self::Fluid,
            _ => Self::Solid,
        }
    }
}

struct Block {
    name: String,
    class: Class,
    count: [u64; 2],
    colour: [u8; 3],
}

type Properties = Vec<(Box<str>, Box<str>)>;

#[derive(Default)]
struct Registry {
    blocks: Vec<Block>,
    block_ids: HashMap<String, usize>,
    state_ids: HashMap<(usize, Properties), usize>,
    state_blocks: Vec<usize>,
}

impl Registry {
    fn state(&mut self, name: &str, properties: Option<&Properties>) -> usize {
        let block_id = match self.block_ids.get(name) {
            Some(&id) => id,
            None => {
                let id = self.blocks.len();
                self.blocks.push(Block {
                    name: name.to_owned(),
                    class: Class::of(name),
                    count: [0, 0],
                    colour: colour(name),
                });
                self.block_ids.insert(name.to_owned(), id);
                id
            }
        };
        let mut properties = properties.cloned().unwrap_or_default();
        properties.sort_unstable();
        *self
            .state_ids
            .entry((block_id, properties))
            .or_insert_with(|| {
                self.state_blocks.push(block_id);
                self.state_blocks.len() - 1
            })
    }
}

struct Chunk<'a> {
    blocks: Vec<usize>,
    biomes: Vec<&'a str>,
}

impl<'a> Chunk<'a> {
    fn decode(
        chunk: &'a ChunkData,
        registry: &mut Registry,
        heights: &std::ops::RangeInclusive<i32>,
    ) -> Result<Self> {
        let air = registry.state("minecraft:air", None);
        let mut decoded = Self {
            blocks: vec![air; COLUMNS * HEIGHT],
            biomes: vec![""; COLUMNS * HEIGHT],
        };
        for section in &chunk.sections {
            let y = i32::from(section.y) * 16;
            if !(MIN_Y..=MAX_Y).contains(&y) {
                continue;
            }
            let index = (y - MIN_Y) as usize / 16;
            if let Some(blocks) = &section.block_states {
                let ids: Vec<_> = blocks
                    .palette
                    .iter()
                    .map(|state| registry.state(&state.name, state.properties.as_ref()))
                    .collect();
                unpack(
                    blocks,
                    Kind::BlockStates,
                    &ids,
                    &mut decoded.blocks[index * 4096..][..4096],
                )?;
            }
            if let Some(biomes) = &section.biomes {
                let ids: Vec<_> = biomes.palette.iter().map(Box::as_ref).collect();
                unpack(
                    biomes,
                    Kind::Biomes,
                    &ids,
                    &mut decoded.biomes[index * 4096..][..4096],
                )?;
            }
        }
        let blocks = decoded.biomes.iter().enumerate();
        let missing = |(index, biome): (usize, &&str)| {
            biome.is_empty() && heights.contains(&(MIN_Y + (index / COLUMNS) as i32))
        };
        if blocks.into_iter().any(missing) {
            return Err(format!("chunk {},{} is missing a biome section", chunk.x, chunk.z).into());
        }
        Ok(decoded)
    }
}

fn unpack<T, V: Copy>(palette: &Paletted<T>, kind: Kind, ids: &[V], out: &mut [V]) -> Result<()> {
    if let [id] = ids {
        out.fill(*id);
        return Ok(());
    }
    let bits = palette.bits(kind.min_bits());
    let data = palette.data.as_deref().ok_or("missing palette data")?;
    if bits == 0 || data.len() != packed_len(out.len(), bits) {
        return Err("invalid palette data length".into());
    }
    for (index, slot) in out.iter_mut().enumerate() {
        *slot = *ids
            .get(unpack_value(data, bits as usize, index) as usize)
            .ok_or("palette index out of bounds")?;
    }
    Ok(())
}

pub fn unpack_value(words: &[i64], bits: usize, index: usize) -> u16 {
    let per_word = 64 / bits;
    let word = words[index / per_word] as u64;
    ((word >> ((index % per_word) * bits)) & ((1 << bits) - 1)) as u16
}

#[derive(Default)]
struct Comparison {
    dimension: Dimension,
    report: Report,
    registry: Registry,
    confusion: HashMap<(usize, usize), u64>,
    same_id_diff: HashMap<usize, u64>,
}

impl Comparison {
    fn chunk(&mut self, sides: [&ChunkData; 2], maps: Option<&mut Maps>) -> Result<()> {
        let heights = self.dimension.heights();
        let left = Chunk::decode(sides[0], &mut self.registry, &heights)?;
        let right = Chunk::decode(sides[1], &mut self.registry, &heights)?;
        let (x, z) = (sides[0].x, sides[0].z);

        // Only the heights the dimension has are counted.
        let blocks = left.biomes.iter().zip(&right.biomes).enumerate();
        for (index, (&a, &b)) in blocks {
            if heights.contains(&(MIN_Y + (index / COLUMNS) as i32)) {
                self.report.biomes.record(a != b);
            }
        }
        for name in HEIGHTMAPS {
            compare_heights(sides, name, self.report.heightmaps.entry(name).or_default())?;
        }
        self.report.saved_data.compare(sides);

        let mut column_diffs = [0u16; COLUMNS];
        let mut surface_y = [[None; COLUMNS]; 2];
        let air = self.registry.block_ids["minecraft:air"];
        let mut surface = [[air; COLUMNS]; 2];
        let mut by_class: [Match; 3] = std::array::from_fn(|_| Match::default());
        let mut by_sea: [Match; 2] = std::array::from_fn(|_| Match::default());
        let mut chunk_diff = 0;
        let ids = &self.registry.state_blocks;
        let blocks = &mut self.registry.blocks;
        for (iy, (a, b)) in left
            .blocks
            .as_chunks::<COLUMNS>()
            .0
            .iter()
            .zip(right.blocks.as_chunks::<COLUMNS>().0)
            .enumerate()
        {
            let y = MIN_Y + iy as i32;
            if !heights.contains(&y) {
                continue;
            }
            let band = self.report.by_y.entry(y.div_euclid(16) * 16).or_default();
            let sea = &mut by_sea[usize::from(y >= SEA_LEVEL)];
            for (col, (&a, &b)) in a.iter().zip(b).enumerate() {
                let a_id = ids[a];
                let b_id = ids[b];
                let left_class = blocks[a_id].class;
                let differs = a != b;
                band.record(differs);
                sea.record(differs);
                by_class[left_class as usize].record(differs);
                blocks[a_id].count[0] += 1;
                blocks[b_id].count[1] += 1;
                if differs {
                    column_diffs[col] += 1;
                    chunk_diff += 1;
                    if a_id == b_id {
                        *self.same_id_diff.entry(a_id).or_default() += 1;
                    } else {
                        *self.confusion.entry((a_id, b_id)).or_default() += 1;
                    }
                }
                if left_class != Class::Air {
                    surface_y[0][col] = Some(y);
                    surface[0][col] = a_id;
                }
                if blocks[b_id].class != Class::Air {
                    surface_y[1][col] = Some(y);
                    surface[1][col] = b_id;
                }
            }
        }
        for col in 0..COLUMNS {
            self.report.surface.record(
                surface[0][col] != surface[1][col] || surface_y[0][col] != surface_y[1][col],
            );
        }
        for (name, tally) in ["air", "fluid", "solid"].into_iter().zip(by_class) {
            merge(self.report.by_left_class.entry(name).or_default(), tally);
        }
        for (name, tally) in ["below_63", "at_or_above_63"].into_iter().zip(by_sea) {
            merge(self.report.by_sea_level.entry(name).or_default(), tally);
        }
        self.report.blocks.total += (heights.count() * COLUMNS) as u64;
        self.report.blocks.mismatches += chunk_diff;
        self.report.compared_chunks += 1;
        self.report.worst_chunks.push(ChunkDiff {
            x,
            z,
            blocks: chunk_diff,
        });

        if let Some(maps) = maps {
            maps.paint_chunk(x, z, |y, col| match y {
                None => (
                    blocks[surface[0][col]].colour,
                    blocks[surface[1][col]].colour,
                    column_diffs[col],
                ),
                Some(y) => {
                    let index = (y - MIN_Y) as usize * COLUMNS + col;
                    let a = left.blocks[index];
                    let b = right.blocks[index];
                    (
                        blocks[ids[a]].colour,
                        blocks[ids[b]].colour,
                        u16::from(a != b),
                    )
                }
            });
        }
        Ok(())
    }

    fn finish(mut self) -> Report {
        let blocks = self.registry.blocks;
        self.report.confusions = self
            .confusion
            .into_iter()
            .map(|((a, b), count)| Confusion {
                left: blocks[a].name.clone(),
                right: blocks[b].name.clone(),
                count,
            })
            .collect();
        self.report.confusions.sort_unstable_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then_with(|| (&a.left, &a.right).cmp(&(&b.left, &b.right)))
        });
        self.report.block_ids = Match {
            total: self.report.blocks.total,
            mismatches: self.report.confusions.iter().map(|row| row.count).sum(),
        };
        self.report.same_id_state_mismatches = self
            .same_id_diff
            .into_iter()
            .map(|(id, count)| (blocks[id].name.clone(), count))
            .collect();
        self.report.block_counts = blocks
            .into_iter()
            .filter(|block| block.count != [0, 0])
            .map(|block| BlockCounts {
                feature: feature(&block.name),
                block: block.name,
                left: block.count[0],
                right: block.count[1],
            })
            .collect();
        self.report
            .block_counts
            .sort_unstable_by(|a, b| a.block.cmp(&b.block));
        self.report
            .worst_chunks
            .sort_unstable_by_key(|chunk| (std::cmp::Reverse(chunk.blocks), chunk.x, chunk.z));
        self.report
    }
}

fn merge(target: &mut Match, tally: Match) {
    target.total += tally.total;
    target.mismatches += tally.mismatches;
}

fn compare_heights(sides: [&ChunkData; 2], name: &str, result: &mut Heightmap) -> Result<()> {
    let maps = sides.map(|chunk| {
        chunk
            .heightmaps
            .iter()
            .find(|(key, _)| &**key == name)
            .map(|(_, words)| &**words)
    });
    result.missing_left += u64::from(maps[0].is_none());
    result.missing_right += u64::from(maps[1].is_none());
    let [Some(a), Some(b)] = maps else {
        return Ok(());
    };
    let bits = HEIGHT.ilog2() as usize + 1;
    if [a, b]
        .iter()
        .any(|words| words.len() != packed_len(COLUMNS, bits as u8))
    {
        return Err(format!("invalid {name} length at {},{}", sides[0].x, sides[0].z).into());
    }
    for col in 0..COLUMNS {
        let delta = unpack_value(a, bits, col).abs_diff(unpack_value(b, bits, col));
        result.columns.record(delta != 0);
        result.max_delta = result.max_delta.max(delta);
    }
    Ok(())
}

fn status(chunk: Option<&ChunkData>) -> String {
    chunk.map_or_else(|| "absent".to_owned(), |chunk| chunk.status.to_string())
}

/// Crystals are decoration entities, so a structure comparison misses them.
/// Compare positions exactly and ignore the freshly assigned UUIDs.
fn crystals(region: &mut RegionStorage, x: i32, z: i32) -> Result<Vec<[u64; 3]>> {
    let Some(bytes) = region.read(x, z)? else {
        return Ok(Vec::new());
    };
    let mut positions = Vec::new();
    for entity in EntityChunk::from_bytes(&bytes)?.entities {
        if entity.str("id") == Some("minecraft:end_crystal") {
            let Some([Tag::Double(x), Tag::Double(y), Tag::Double(z)]) = entity.list("Pos") else {
                return Err("missing End crystal position".into());
            };
            positions.push([*x, *y, *z].map(f64::to_bits));
        }
    }
    positions.sort_unstable();
    Ok(positions)
}

pub fn worlds(
    left: &Path,
    right: &Path,
    square: Square,
    pictures: Option<(&Path, &[i32])>,
) -> Result<Report> {
    let mut entities = (square.dimension == Dimension::End).then(|| {
        [left, right].map(|run| {
            RegionStorage::new(
                square.dimension.folder(run).join("entities"),
                Compression::default(),
                4,
            )
        })
    });
    let [mut left, mut right] = [left, right].map(|run| regions(run, square.dimension));
    let mut compared = Comparison {
        dimension: square.dimension,
        ..Comparison::default()
    };
    let mut maps = pictures.map(|(_, slices)| Maps::new(square, slices));
    for (x, z) in square.positions() {
        check_interrupt()?;
        let [a, b] = [read_chunk(&mut left, x, z)?, read_chunk(&mut right, x, z)?];
        if let (Some(a), Some(b)) = (&a, &b)
            && is_full(a)
            && is_full(b)
        {
            compared.chunk([a, b], maps.as_mut())?;
            if let Some([left, right]) = &mut entities {
                let a = crystals(left, x, z)?;
                let b = crystals(right, x, z)?;
                if !a.is_empty() || !b.is_empty() {
                    compared.report.saved_data.end_crystals.record(a != b);
                }
            }
        } else {
            compared.report.skipped_chunks.push(SkippedChunk {
                x,
                z,
                left: status(a.as_ref()),
                right: status(b.as_ref()),
            });
        }
    }
    if let Some((out, _)) = pictures {
        maps.expect("allocated for pictures").write(out)?;
    }
    Ok(compared.finish())
}

fn feature(name: &str) -> bool {
    let name = name.strip_prefix("minecraft:").unwrap_or(name);
    [
        "_ore",
        "_log",
        "_wood",
        "_leaves",
        "_stem",
        "_hyphae",
        "_sapling",
        "_tulip",
        "_mushroom",
        "_mushroom_block",
        "_roots",
        "_fungus",
        "_eyeblossom",
        "_amethyst_bud",
        "_coral",
        "_coral_fan",
        "_coral_block",
    ]
    .iter()
    .any(|suffix| name.ends_with(suffix))
        || matches!(
            name,
            "chorus_plant"
                | "chorus_flower"
                | "end_gateway"
                | "obsidian"
                | "iron_bars"
                | "ancient_debris"
                | "raw_iron_block"
                | "raw_copper_block"
                | "dandelion"
                | "poppy"
                | "blue_orchid"
                | "allium"
                | "azure_bluet"
                | "oxeye_daisy"
                | "cornflower"
                | "lily_of_the_valley"
                | "wither_rose"
                | "sunflower"
                | "lilac"
                | "rose_bush"
                | "peony"
                | "pink_petals"
                | "wildflowers"
                | "short_grass"
                | "tall_grass"
                | "short_dry_grass"
                | "tall_dry_grass"
                | "bush"
                | "firefly_bush"
                | "leaf_litter"
                | "fern"
                | "large_fern"
                | "dead_bush"
                | "cactus"
                | "cactus_flower"
                | "sugar_cane"
                | "vine"
                | "glow_lichen"
                | "lily_pad"
                | "kelp"
                | "kelp_plant"
                | "seagrass"
                | "tall_seagrass"
                | "sea_pickle"
                | "bamboo"
                | "bamboo_sapling"
                | "azalea"
                | "flowering_azalea"
                | "moss_block"
                | "moss_carpet"
                | "pale_moss_block"
                | "pale_moss_carpet"
                | "pale_hanging_moss"
                | "rooted_dirt"
                | "small_dripleaf"
                | "big_dripleaf"
                | "big_dripleaf_stem"
                | "cave_vines"
                | "cave_vines_plant"
                | "spore_blossom"
                | "pointed_dripstone"
                | "dripstone_block"
                | "pumpkin"
                | "melon"
                | "cocoa"
                | "sweet_berry_bush"
                | "torchflower"
                | "pitcher_plant"
                | "amethyst_cluster"
                | "amethyst_block"
                | "budding_amethyst"
                | "resin_clump"
                | "creaking_heart"
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpack_respects_padding_and_palette_order() {
        let palette = Paletted {
            palette: vec!["plains", "desert", "river", "ocean", "forest"],
            data: Some(vec![i64::MIN | (4_i64 << 60) | 1, 2].into_boxed_slice()),
        };
        let mut result = [0; 22];
        unpack(
            &palette,
            Kind::Biomes,
            &[100, 101, 102, 103, 104],
            &mut result,
        )
        .unwrap();
        assert_eq!(result[0], 101);
        assert_eq!(result[1..20], [100; 19]);
        assert_eq!(result[20..], [104, 102]);
    }

    #[test]
    fn state_comparison_ignores_property_order() {
        let mut registry = Registry::default();
        let properties = vec![("axis".into(), "y".into()), ("other".into(), "true".into())];
        let reversed = properties.iter().rev().cloned().collect();
        assert_eq!(
            registry.state("minecraft:oak_log", Some(&properties)),
            registry.state("minecraft:oak_log", Some(&reversed))
        );
        assert_ne!(
            registry.state("minecraft:oak_log", Some(&properties)),
            registry.state("minecraft:oak_log", None)
        );
    }
}
