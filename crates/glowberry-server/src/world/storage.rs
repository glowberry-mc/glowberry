//! Conversion between Anvil's chunk model and Glowberry's chunks.
//!
//! Palettes are mapped to ids once per section and the packed longs are kept
//! as they are wherever Glowberry's in-memory width matches the disk's (see
//! `palette.rs`). Whatever Glowberry doesn't model yet is carried in
//! [`Retained`] and written back unchanged.

use glowberry_anvil::{BlockStateEntry, ChunkData, Paletted, SectionData, chunk::Retrogen};
use glowberry_data::{BlockId, BlockState, SyncedRegistry, VERSION_NAME, WORLD_VERSION};
use glowberry_light::{Channel, ChunkLight, Height, SectionLight};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::packets::block::BlockPos;

use crate::block_entity::{BlockEntityData, LocalPos};

use super::{
    chunk::{Chunk, ChunkPos, HEIGHTMAPS, Heightmap, Section, WORLDGEN_HEIGHTMAPS},
    palette::{self, Biomes, Blocks, DiskContainer},
    pipeline::Stage,
    scheduled::ChunkTicks,
};

const FULL: &str = "minecraft:full";
/// Settled light faces live in memory. Discard either saved key on load.
const SETTLED_LIGHT_FACES: &str = "glowberry:settled_light_faces";
const LEGACY_SETTLED_LIGHT_FACES: &str = "patinamc:settled_light_faces";
/// The y of light section 0, one below the world.
fn lowest_light_y(height: Height) -> i32 {
    (height.min_y >> 4) - 1
}

/// What a loaded chunk carries that Glowberry doesn't model yet.
#[derive(Clone)]
pub struct Retained {
    status: Box<str>,
    /// Heightmaps written back as they are: for a full chunk the ones Glowberry
    /// doesn't keep, for a chunk still generating all of them, since vanilla
    /// only expects the ones its status has produced.
    heightmaps: Vec<(Box<str>, Box<[i64]>)>,
    /// Section keys Glowberry doesn't read, by section y.
    section_extra: Vec<(i8, Compound)>,
    /// Sections outside the world's light range, which vanilla drops.
    outside: Vec<SectionData>,
    /// The noise biomes of a chunk vanilla saved part way through
    /// generation, until generation takes them up.
    noise_biomes: Option<Box<[[u16; 64]]>>,
    /// Unmodelled block entities, ticks, structures and anything else at the top level.
    pub(super) extra: Compound,
}

impl Retained {
    pub fn is_full(&self) -> bool {
        &*self.status == FULL
    }

    /// Only omit what save_bytes recreates verbatim. Compound equality ignores key order.
    fn is_default(&self, sections: usize) -> bool {
        let Self {
            status,
            heightmaps,
            section_extra,
            outside,
            noise_biomes: None,
            extra,
        } = self
        else {
            return false;
        };
        let [(post, Tag::List(lists)), (structures, Tag::Compound(parts))] = extra.entries() else {
            return false;
        };
        let [
            (starts_key, Tag::Compound(starts)),
            (refs_key, Tag::Compound(refs)),
        ] = parts.entries()
        else {
            return false;
        };
        &**status == FULL
            && heightmaps.is_empty()
            && section_extra.is_empty()
            && outside.is_empty()
            && &**post == "PostProcessing"
            && &**structures == "structures"
            && &**starts_key == "starts"
            && starts.is_empty()
            && &**refs_key == "References"
            && refs.is_empty()
            && lists.len() == sections
            && lists
                .iter()
                .all(|list| matches!(list, Tag::List(items) if items.is_empty()))
    }

    /// Drops saved heightmaps Glowberry keeps itself, and the worldgen-only
    /// ones vanilla stops keeping after terrain.
    fn drop_known_heightmaps(&mut self) {
        self.heightmaps.retain(|(name, _)| {
            !HEIGHTMAPS.iter().any(|(known, _)| *known == &**name)
                && !WORLDGEN_HEIGHTMAPS.contains(&&**name)
        });
    }
}

/// The status vanilla saves a chunk at once it reaches `stage`.
fn stage_status(stage: Stage) -> &'static str {
    match stage {
        Stage::Terrain => "minecraft:terrain",
        Stage::Decorated => "minecraft:features",
    }
}

pub enum Status {
    Full,
    Early,
    Generating(Stage),
}

impl Status {
    /// The status alone. A chunk with a `retrogen` must never get here:
    /// vanilla's upgrade saves finished chunks as `noise_biomes` too, and
    /// taking those as early would generate over them (see [`load`]).
    fn parse(status: &str) -> Result<Self, String> {
        match status {
            FULL => Ok(Self::Full),
            "minecraft:empty"
            | "minecraft:structure_starts"
            | "minecraft:structure_references"
            | "minecraft:noise_biomes"
            | "minecraft:biomes" => Ok(Self::Early),
            "minecraft:terrain" => Ok(Self::Generating(Stage::Terrain)),
            "minecraft:features"
            | "minecraft:initialize_light"
            | "minecraft:light"
            | "minecraft:spawn" => Ok(Self::Generating(Stage::Decorated)),
            _ => Err(format!("unsupported chunk status {status:?}")),
        }
    }
}

/// How far generation got with a chunk that passed validation on load.
pub fn status(chunk: &Chunk) -> Status {
    match &chunk.retained {
        Some(saved) => Status::parse(&saved.status).expect("validated on load"),
        None => Status::Full,
    }
}

/// What a chunk of Glowberry's own carries as if it had been saved and read
/// back, made on first use: most generated chunks never need it.
pub(super) fn retained_mut(chunk: &mut Chunk) -> &mut Retained {
    let sections = chunk.sections.len();
    chunk.retained.get_or_insert_with(|| {
        Box::new(Retained {
            status: FULL.into(),
            heightmaps: Vec::new(),
            section_extra: Vec::new(),
            outside: Vec::new(),
            noise_biomes: None,
            extra: new_chunk_extra(sections),
        })
    })
}

/// Marks a chunk of Glowberry's own as part way through generation, as if
/// it had been saved and read back.
pub fn mark_generating(chunk: &mut Chunk, stage: Stage) {
    retained_mut(chunk).status = stage_status(stage).into();
}

/// A part of the chunk's saved `structures`, `starts` or `References`,
/// made if missing.
fn structures_mut<'a>(chunk: &'a mut Chunk, part: &str) -> &'a mut Compound {
    let extra = &mut retained_mut(chunk).extra;
    if extra.compound("structures").is_none() {
        extra.insert("structures", Compound::new());
    }
    let structures = extra.compound_mut("structures").expect("made above");
    if structures.compound(part).is_none() {
        structures.insert(part, Compound::new());
    }
    structures.compound_mut(part).expect("made above")
}

impl Chunk {
    pub(crate) fn structure_starts(&self) -> Option<&Compound> {
        self.retained
            .as_ref()?
            .extra
            .compound("structures")?
            .compound("starts")
    }
}

/// The saved start of the structure `id` that begins in this chunk.
pub fn structure_start<'a>(chunk: &'a Chunk, id: &str) -> Option<&'a Compound> {
    chunk.structure_starts()?.compound(id)
}

/// Exploration maps spend the single reference on a saved start.
pub(super) fn reference_for_map(chunk: &mut Chunk, id: &str) {
    if let Some(start) = structures_mut(chunk, "starts").compound_mut(id)
        && start.int("references").unwrap_or(0) == 0
    {
        start.insert("references", 1);
        chunk.dirty = true;
    }
}

pub fn structure_references(chunk: &Chunk) -> Option<&Compound> {
    chunk
        .retained
        .as_ref()?
        .extra
        .compound("structures")?
        .compound("References")
}

/// Whether the chunk was saved with any structure starts or references of
/// its own, as a chunk vanilla began has.
pub fn has_structures(chunk: &Chunk) -> bool {
    chunk
        .retained
        .as_ref()
        .and_then(|retained| retained.extra.compound("structures"))
        .is_some_and(|structures| {
            ["starts", "References"].iter().any(|part| {
                structures
                    .compound(part)
                    .is_some_and(|part| !part.is_empty())
            })
        })
}

/// Keeps a structure's start with the chunk it begins in, as vanilla saves it.
pub fn set_structure_start(chunk: &mut Chunk, id: &str, mut start: Compound) {
    // Placing pieces may change their flags after a map spent the reference.
    if let Some(count) = structure_start(chunk, id).and_then(|saved| saved.int("references")) {
        start.insert("references", count);
    }
    structures_mut(chunk, "starts").insert(id, start);
}

/// Vanilla saves the starts of a newly located chunk before any terrain.
pub(super) fn map_chunk(candidate: &super::maps::Candidate) -> ChunkData {
    let mut extra = new_chunk_extra(super::chunk::SECTIONS);
    let starts = extra
        .compound_mut("structures")
        .unwrap()
        .compound_mut("starts")
        .unwrap();
    for start in &candidate.starts {
        starts.insert(start.id(), start.nbt());
    }
    ChunkData {
        data_version: WORLD_VERSION,
        x: candidate.pos.x,
        z: candidate.pos.z,
        y: super::chunk::MIN_Y >> 4,
        status: "minecraft:structure_starts".into(),
        retrogen: None,
        last_update: 0,
        inhabited_time: 0,
        light_on: false,
        heightmaps: Vec::new(),
        sections: Vec::new(),
        extra,
    }
}

// A distant ruin can be saved before its start even exists. Keep the
// heights in the chunk containing each template origin. Three cold layers
// at the same position can settle at different heights.
const RUIN_HEIGHTS: &str = "glowberry:ruin_heights";
const RUINS: [&str; 2] = ["minecraft:ocean_ruin_cold", "minecraft:ocean_ruin_warm"];

pub(super) fn record_ruin_heights(
    chunk: &mut Chunk,
    start: &glowberry_structures::Start,
    clip: &glowberry_structures::Bounds,
) -> bool {
    let mut heights = Vec::new();
    for (index, piece) in start.pieces.iter().enumerate() {
        if let glowberry_structures::PieceKind::OceanRuin { placed, .. } = &piece.kind
            && clip.contains(placed.origin)
        {
            heights.extend([start.chunk.0, start.chunk.1, index as i32, placed.origin[1]]);
        }
    }
    if heights.is_empty() {
        return false;
    }
    let extra = &mut retained_mut(chunk).extra;
    if let Some(others) = extra.int_array(RUIN_HEIGHTS) {
        heights.extend_from_slice(others);
    }
    extra.insert(RUIN_HEIGHTS, Tag::int_array(heights));
    true
}

pub(super) fn ruin_height(extra: &Compound, root: ChunkPos, index: usize) -> Option<i32> {
    let (rows, _) = extra.int_array(RUIN_HEIGHTS)?.as_chunks::<4>();
    rows.iter()
        .find(|row| row[..3] == [root.x, root.z, index as i32])
        .map(|row| row[3])
        .filter(|y| (-64..320).contains(y))
}

// The cluster offsets start at the rotated large ruin's lowest corner.
// Even on the far side of that template, keep lookups local to the start.
fn unsettled_ruin(root: ChunkPos, piece: &Compound) -> Option<ChunkPos> {
    let y = glowberry_structures::pieces::LAYOUT_Y;
    if piece.str("id") != Some("minecraft:orp") || piece.int("TPY") != Some(y) {
        return None;
    }
    let at = spawner_chunk([piece.int("TPX")?, y, piece.int("TPZ")?]);
    let distance = at.x.abs_diff(root.x).max(at.z.abs_diff(root.z));
    (1..=3).contains(&distance).then_some(at)
}

pub(super) fn finish_ruins(
    root: ChunkPos,
    extra: &mut Compound,
    mut height: impl FnMut(ChunkPos, usize) -> Option<i32>,
) -> bool {
    let Some(starts) = extra
        .compound_mut("structures")
        .and_then(|s| s.compound_mut("starts"))
    else {
        return false;
    };
    let mut changed = false;
    for id in RUINS {
        let Some(record) = starts.compound_mut(id) else {
            continue;
        };
        if record.int("ChunkX") != Some(root.x) || record.int("ChunkZ") != Some(root.z) {
            continue;
        }
        let Some(Tag::List(children)) = record.get_mut("Children") else {
            continue;
        };
        for (index, child) in children.iter_mut().enumerate() {
            let Some(tag) = child.as_compound_mut() else {
                continue;
            };
            let layout = glowberry_structures::pieces::LAYOUT_Y;
            if let Some(at) = unsettled_ruin(root, tag)
                && let Some(bounds) = glowberry_structures::Bounds::from_nbt(tag)
                && bounds.min[1] == layout
                && (layout..320).contains(&bounds.max[1])
                && let Some(y) = height(at, index)
                && y != layout
            {
                tag.insert("TPY", y);
                tag.insert("BB", bounds.raised(y - layout).nbt());
                changed = true;
            }
        }
    }
    changed
}

const STRONGHOLD: &str = "minecraft:stronghold";
const FORTRESS: &str = "minecraft:fortress";

fn pack_reference(x: i32, z: i32) -> i64 {
    i64::from(x as u32) | (i64::from(z as u32) << 32)
}

/// A saved room flag can be recovered from its completed chunk or spawner.
#[derive(Clone, Copy)]
pub enum Room {
    /// A stronghold's or a fortress's piece, whose chunk sets its flag.
    Flagged {
        chunk: ChunkPos,
        structure: &'static str,
    },
    Mineshaft {
        at: [i32; 3],
        structure: &'static str,
    },
}

impl Room {
    pub fn chunk(self) -> ChunkPos {
        match self {
            Self::Flagged { chunk, .. } => chunk,
            Self::Mineshaft { at, .. } => spawner_chunk(at),
        }
    }
}

pub fn spawner_chunk([x, _, z]: [i32; 3]) -> ChunkPos {
    ChunkPos {
        x: x >> 4,
        z: z >> 4,
    }
}

fn finish_rooms(extra: &mut Compound, mut completed: impl FnMut(Room, ChunkPos) -> bool) -> bool {
    let Some(starts) = extra
        .compound_mut("structures")
        .and_then(|structures| structures.compound_mut("starts"))
    else {
        return false;
    };
    let mut changed = false;
    for id in [
        STRONGHOLD,
        FORTRESS,
        "minecraft:mineshaft",
        "minecraft:mineshaft_mesa",
    ] {
        let Some(record) = starts.compound_mut(id) else {
            continue;
        };
        let Some(start) = glowberry_structures::Start::from_nbt(id, record) else {
            continue;
        };
        let Some(Tag::List(children)) = record.get_mut("Children") else {
            continue;
        };
        let root = ChunkPos {
            x: start.chunk.0,
            z: start.chunk.1,
        };
        let mut mark = |index: usize, key: &str, value: bool| {
            if let Some(piece) = children[index].as_compound_mut() {
                piece.insert(key, value);
                changed = true;
            }
        };
        for (index, flag, value, (x, z)) in start.pending_flags() {
            let room = Room::Flagged {
                chunk: ChunkPos { x, z },
                structure: id,
            };
            if completed(room, root) {
                mark(index, flag, value);
            }
        }
        for (index, spots) in start.pending_mineshaft_spawners() {
            if spots
                .positions()
                .any(|at| completed(Room::Mineshaft { at, structure: id }, root))
            {
                mark(index, "hps", true);
            }
        }
    }
    changed
}

pub fn has_room_start(root: ChunkPos, chunk: &Chunk) -> bool {
    let Some(starts) = chunk
        .retained
        .as_ref()
        .and_then(|retained| retained.extra.compound("structures"))
        .and_then(|structures| structures.compound("starts"))
    else {
        return false;
    };
    [
        STRONGHOLD,
        FORTRESS,
        "minecraft:mineshaft",
        "minecraft:mineshaft_mesa",
    ]
    .iter()
    .any(|id| starts.compound(id).is_some())
        || RUINS.iter().any(|id| {
            starts
                .compound(id)
                .and_then(|start| start.compound_list("Children"))
                .is_some_and(|mut pieces| pieces.any(|piece| unsettled_ruin(root, piece).is_some()))
        })
}

pub fn finish_saved_rooms(
    data: &mut ChunkData,
    completed: impl FnMut(Room, ChunkPos) -> bool,
) -> bool {
    finish_rooms(&mut data.extra, completed)
}

pub fn finish_generated_rooms(chunk: &mut Chunk, completed: impl FnMut(Room, ChunkPos) -> bool) {
    if let Some(saving) = &mut chunk.retained {
        chunk.dirty |= finish_rooms(&mut saving.extra, completed);
    }
}

pub fn cave_spider_spawner(chunk: &Chunk, [x, y, z]: [i32; 3]) -> bool {
    let Some(pos) = LocalPos::from_block(BlockPos::new(x, y, z)) else {
        return false;
    };
    matches!(chunk.block_entity(pos).map(|entity| &entity.data),
        Some(BlockEntityData::Unmodelled(nbt)) if spawns_cave_spiders(nbt))
}

pub fn spawns_cave_spiders(nbt: &Compound) -> bool {
    nbt.str("id") == Some("minecraft:mob_spawner")
        && nbt
            .compound("SpawnData")
            .and_then(|spawn| spawn.compound("entity"))
            .and_then(|entity| entity.str("id"))
            == Some("minecraft:cave_spider")
}

pub fn holds_finished_room(chunk: &ChunkData, room: Room, root: ChunkPos) -> bool {
    let (Room::Flagged { structure: id, .. } | Room::Mineshaft { structure: id, .. }) = room;
    let start = pack_reference(root.x, root.z);
    if !matches!(
        effective_status(chunk),
        Ok(Status::Full | Status::Generating(Stage::Decorated))
    ) || !chunk
        .extra
        .compound("structures")
        .and_then(|structures| structures.compound("References"))
        .and_then(|refs| refs.long_array(id))
        .is_some_and(|refs| refs.contains(&start))
    {
        return false;
    }
    match room {
        Room::Flagged { .. } => true,
        Room::Mineshaft { at, .. } => saved_cave_spider_spawner(chunk, at),
    }
}

pub fn saved_cave_spider_spawner(chunk: &ChunkData, [x, y, z]: [i32; 3]) -> bool {
    chunk
        .extra
        .compound_list("block_entities")
        .is_some_and(|entities| {
            entities.into_iter().any(|entity| {
                entity.int("x") == Some(x)
                    && entity.int("y") == Some(y)
                    && entity.int("z") == Some(z)
                    && spawns_cave_spiders(entity)
            })
        })
}

/// Records that the structure `id` starting in each of `starts` reaches
/// into this chunk, as vanilla saves it: chunk positions packed into longs.
pub fn set_structure_references(chunk: &mut Chunk, id: &str, starts: &[(i32, i32)]) {
    let packed: Vec<i64> = starts.iter().map(|&(x, z)| pack_reference(x, z)).collect();
    structures_mut(chunk, "References").insert(id, Tag::long_array(packed));
}

/// Adds an entity generation spawned to the chunk, as vanilla keeps them
/// in a chunk that isn't finished. [`proto_entities`] hands them on.
pub fn add_proto_entity(chunk: &mut Chunk, entity: Compound) {
    let extra = &mut retained_mut(chunk).extra;
    let mut entities = match extra.remove("entities") {
        Some(Tag::List(entities)) => entities.into_vec(),
        _ => Vec::new(),
    };
    entities.push(Tag::compound(entity));
    extra.insert("entities", Tag::list(entities));
}

/// Readies a partly generated chunk from disk for generation: its
/// heightmaps are worked out afresh rather than trusted, apart from the
/// frozen worldgen ones, which can't be.
pub fn take_up(chunk: &mut Chunk) {
    let mut frozen = [None, None];
    if let Some(retained) = &mut chunk.retained {
        for (name, longs) in &retained.heightmaps {
            if let Some(kind) = WORLDGEN_HEIGHTMAPS.iter().position(|n| *n == &**name) {
                frozen[kind] = Heightmap::unpack(chunk.sections.len(), longs);
            }
        }
        retained.drop_known_heightmaps();
    }
    chunk.prime_heightmaps([true; 4]);
    if chunk.generation.is_none() {
        chunk.freeze_worldgen_heightmaps();
        let proto = chunk.generation.as_mut().unwrap();
        proto.noise_biomes = chunk
            .retained
            .as_mut()
            .and_then(|retained| retained.noise_biomes.take());
        for (map, saved) in proto.heightmaps.iter_mut().zip(frozen) {
            if let Some(saved) = saved {
                *map = saved;
            }
        }
        proto.max_ocean_floor = proto.heightmaps[1].max_height();
        if let Some(sections) = chunk
            .retained
            .as_ref()
            .and_then(|r| r.extra.list("PostProcessing"))
        {
            let min_y = chunk.light.height().min_y;
            for (index, section) in sections.iter().take(chunk.sections.len()).enumerate() {
                for tag in section.as_list().unwrap_or_default() {
                    let Tag::Short(packed @ 0..=4095) = *tag else {
                        continue;
                    };
                    let [x, y, z] = [packed & 15, (packed >> 4) & 15, packed >> 8].map(i32::from);
                    let y = min_y + index as i32 * 16 + y;
                    proto
                        .post_processing
                        .push(LocalPos::from_block(BlockPos::new(x, y, z)).unwrap());
                }
            }
        }
    }
}

/// Vanilla protochunks from the spawn stage already contain their animals.
pub fn has_spawned(chunk: &Chunk) -> bool {
    chunk
        .retained
        .as_ref()
        .is_some_and(|retained| &*retained.status == "minecraft:spawn")
}

/// Transfers protochunk entities after a successful entity region read.
pub fn proto_entities(
    chunk: &mut Chunk,
    mobs: &crate::entity::mob::MobRegistry,
) -> (
    Vec<crate::entity::saved::StoredEntity>,
    glowberry_data::spawns::Counts,
) {
    let mut counts = glowberry_data::spawns::Counts::default();
    let Some(retained) = &mut chunk.retained else {
        return (Vec::new(), counts);
    };
    let Some(tags) = retained.extra.list("entities") else {
        return (Vec::new(), counts);
    };
    let decoded = tags
        .iter()
        .map(|tag| {
            crate::entity::saved::StoredEntity::read_counting(
                tag.as_compound()?.clone(),
                mobs,
                &mut counts,
            )
            .ok()
        })
        .collect::<Option<Vec<_>>>();
    if let Some(decoded) = decoded {
        retained.extra.remove("entities");
        (decoded, counts)
    } else {
        tracing::warn!(
            "could not transfer the protochunk's entities; leaving their NBT in the block region"
        );
        (Vec::new(), glowberry_data::spawns::Counts::default())
    }
}

/// Marks a chunk generation has finished, so it is saved as full.
pub fn finish_generating(chunk: &mut Chunk) {
    if let Some(retained) = &mut chunk.retained {
        retained.status = FULL.into();
        retained.noise_biomes = None;
        retained.drop_known_heightmaps();
    }
    chunk.generation = None;
    chunk.compact_sections();
    chunk.dirty = true;
}

/// As [`save`], for a chunk part way through generation.
pub fn save_generating(pos: ChunkPos, chunk: &Chunk, stage: Stage, time: i64) -> ChunkData {
    let mut data = save(pos, chunk, time);
    if !has_spawned(chunk) {
        data.status = stage_status(stage).into();
    }
    data.heightmaps
        .retain(|(name, _)| !HEIGHTMAPS.iter().any(|(known, _)| *known == &**name));
    for ((name, _), map) in HEIGHTMAPS.iter().zip(&chunk.heightmaps) {
        data.heightmaps.push((
            (*name).into(),
            map.packed(chunk.sections.len(), |words| {
                words.iter().map(|&w| w as i64).collect()
            }),
        ));
    }
    if let Some(proto) = &chunk.generation {
        data.heightmaps
            .retain(|(name, _)| !WORLDGEN_HEIGHTMAPS.contains(&&**name));
        for (name, map) in WORLDGEN_HEIGHTMAPS.iter().zip(&proto.heightmaps) {
            data.heightmaps.push((
                (*name).into(),
                map.packed(chunk.sections.len(), |words| {
                    words.iter().map(|&w| w as i64).collect()
                }),
            ));
        }
        if !proto.post_processing.is_empty() {
            let mut sections: Vec<Vec<Tag>> = vec![Vec::new(); chunk.sections.len()];
            for pos in &proto.post_processing {
                let y = pos.y() - chunk.min_y();
                let packed = (pos.z() << 8) | ((y as usize & 15) << 4) | pos.x();
                sections[y as usize >> 4].push(Tag::Short(packed as i16));
            }
            data.extra.insert(
                "PostProcessing",
                Tag::list(sections.into_iter().map(Tag::list).collect::<Vec<_>>()),
            );
        }
    }
    data
}

fn biomes() -> &'static SyncedRegistry {
    SyncedRegistry::get("minecraft:worldgen/biome").expect("vanilla has biomes")
}

fn with_namespace(name: &str) -> std::borrow::Cow<'_, str> {
    if name.contains(':') {
        name.into()
    } else {
        format!("minecraft:{name}").into()
    }
}

pub(crate) fn block_state(entry: &BlockStateEntry) -> Result<BlockState, String> {
    let block =
        BlockId::from_name(&entry.name).ok_or_else(|| format!("unknown block {:?}", entry.name))?;
    let mut state = block.default_state();
    for (key, value) in entry.properties.iter().flatten() {
        state = state
            .with_str(key, value)
            .ok_or_else(|| format!("{} has no {key}={value}", entry.name))?;
    }
    Ok(state)
}

pub(crate) fn block_entry(state: BlockState) -> BlockStateEntry {
    let block = state.block();
    let mut entry = BlockStateEntry::new(block.name());
    // Vanilla writes the default state as its bare id.
    if state != block.default_state() {
        entry.properties = Some(
            state
                .properties()
                .map(|(key, value)| (key.into(), value.into()))
                .collect(),
        );
    }
    entry
}

fn words(data: Option<Box<[i64]>>) -> Option<Box<[u64]>> {
    data.map(|longs| longs.iter().map(|&l| l as u64).collect())
}

fn longs(data: Option<Box<[u64]>>) -> Option<Box<[i64]>> {
    data.map(|words| words.iter().map(|&w| w as i64).collect())
}

/// Biome ids for a saved palette of names.
fn biome_ids(names: &[Box<str>]) -> Result<Vec<u16>, String> {
    let registry = biomes();
    names
        .iter()
        .map(|name| {
            registry
                .id_of(&with_namespace(name))
                .map(|id| id as u16)
                .ok_or_else(|| format!("unknown biome {name:?}"))
        })
        .collect()
}

/// Biome names for a palette of ids.
fn biome_names(ids: Vec<u16>) -> Vec<Box<str>> {
    let names = biomes().entries;
    ids.into_iter()
        .map(|id| names[usize::from(id)].into())
        .collect()
}

pub(super) fn load_blocks(blocks: Option<Paletted<BlockStateEntry>>) -> Result<Blocks, String> {
    Ok(match blocks {
        None => Blocks::Uniform(BlockState::AIR),
        Some(container) => {
            let palette = container
                .palette
                .iter()
                .map(block_state)
                .collect::<Result<_, _>>()?;
            let disk = DiskContainer {
                palette,
                data: words(container.data),
            };
            Blocks::from_disk(disk).map_err(|e| e.to_string())?
        }
    })
}

pub(super) fn replace_biomes(chunk: &mut Chunk, section: usize, biomes: Biomes) {
    let y = ((chunk.min_y() >> 4) + section as i32) as i8;
    let old = &chunk.sections[section].biomes;
    if let Some(saved) = chunk
        .retained
        .as_mut()
        .and_then(|r| r.section_extra.iter_mut().find(|(sy, _)| *sy == y))
        .and_then(|(_, extra)| extra.compound_mut("biomes"))
    {
        let names: Vec<_> = saved
            .list("palette")
            .unwrap()
            .iter()
            .map(|t| t.as_str().unwrap())
            .collect();
        let data = words(saved.long_array("data").map(Into::into)).unwrap_or_default();
        let registry = self::biomes();
        let disk = palette::edit_biome_names(&names, &data, |i| {
            let new = biomes.get(i);
            (new != old.get(i)).then(|| registry.entries[usize::from(new)])
        });
        let names = disk
            .palette
            .into_iter()
            .map(|name| Tag::String(name.into()))
            .collect::<Vec<_>>();
        let packed = longs(disk.data);
        saved.insert("palette", names);
        if let Some(data) = packed {
            saved.insert("data", Tag::long_array(data));
        } else {
            saved.remove("data");
        }
    }
    chunk.sections[section].biomes = biomes;
    chunk.dirty = true;
}

pub(super) fn load_section(
    blocks: Option<Paletted<BlockStateEntry>>,
    biome_names: Option<Paletted<Box<str>>>,
) -> Result<Section, String> {
    section_with_fallback(blocks, biome_names, None)
}

fn section_with_fallback(
    blocks: Option<Paletted<BlockStateEntry>>,
    biome_names: Option<Paletted<Box<str>>>,
    preserve: Option<&mut Compound>,
) -> Result<Section, String> {
    let blocks = load_blocks(blocks)?;
    let registry = biomes();
    let biomes = match biome_names {
        // Vanilla fills a missing container with plains too.
        None => Biomes::Uniform(registry.id_of("minecraft:plains").expect("plains") as u16),
        Some(container) => {
            let disk = DiskContainer {
                palette: match biome_ids(&container.palette) {
                    Ok(ids) => ids,
                    Err(e) => {
                        // Keep missing names distinct from real plains. A biome
                        // fill edits this container alongside the live section.
                        let Some(extra) = preserve else { return Err(e) };
                        let mut original = Compound::new().with(
                            "palette",
                            container
                                .palette
                                .iter()
                                .cloned()
                                .map(Tag::String)
                                .collect::<Vec<_>>(),
                        );
                        if let Some(data) = &container.data {
                            original.insert("data", Tag::long_array(data.clone()));
                        }
                        extra.insert("biomes", original);
                        let plains = registry.id_of("minecraft:plains").expect("plains");
                        container
                            .palette
                            .iter()
                            .map(|name| {
                                registry.id_of(&with_namespace(name)).unwrap_or(plains) as u16
                            })
                            .collect()
                    }
                },
                data: words(container.data),
            };
            Biomes::from_disk(disk).map_err(|e| e.to_string())?
        }
    };
    Ok(Section::new(blocks, biomes))
}

/// Refuses a chunk saved by another version. Vanilla upgrades a chunk only
/// when it loads it, so only `--forceUpgrade` upgrades a whole world.
fn check_version(data_version: Option<i32>) -> Result<(), String> {
    match data_version {
        Some(WORLD_VERSION) => Ok(()),
        version => Err(format!(
            "saved with data version {}, but Glowberry only reads {WORLD_VERSION} \
             ({VERSION_NAME}). Run vanilla {VERSION_NAME} once with --forceUpgrade to upgrade \
             the whole world",
            version.map_or_else(|| "none".to_owned(), |v| v.to_string())
        )),
    }
}

fn validate_retrogen_target<'a>(
    status: &str,
    target_status: &'a str,
    statuses_to_rerun: &[&str],
) -> Result<&'a str, String> {
    if status == "minecraft:noise_biomes"
        && statuses_to_rerun == ["minecraft:biomes"]
        && matches!(
            target_status,
            "minecraft:biomes"
                | "minecraft:terrain"
                | "minecraft:features"
                | "minecraft:initialize_light"
                | "minecraft:light"
                | "minecraft:spawn"
                | FULL
        )
    {
        Ok(target_status)
    } else {
        Err(format!(
            "vanilla's upgrade left it {status} -> {target_status} once it reruns \
             {statuses_to_rerun:?}, which Glowberry can't do"
        ))
    }
}

/// The target status of a retrogen chunk Glowberry can convert on load.
///
/// Vanilla 26.4's `--forceUpgrade` saves upgraded chunks at status
/// `minecraft:noise_biomes` with `retrogen: { target_status, statuses_to_rerun:
/// ["minecraft:biomes"] }`. Their blocks, block entities, ticks, light,
/// structures and heightmaps are already at `target_status`; only their
/// per-block `biomes` need to be zoomed from `noise_biomes`.
fn retrogen_target(data: &ChunkData) -> Result<Option<&str>, String> {
    if data.extra.contains("below_zero_retrogen") {
        return Err("it has a below_zero_retrogen Glowberry can't run".into());
    }
    let Some(retrogen) = &data.retrogen else {
        return Ok(None);
    };
    match retrogen {
        Retrogen::Rerun {
            target_status,
            statuses_to_rerun,
        } => {
            let rerun: smallvec::SmallVec<[&str; 4]> =
                statuses_to_rerun.iter().map(|s| &**s).collect();
            validate_retrogen_target(&data.status, target_status, &rerun).map(Some)
        }
        Retrogen::Unknown(_) => Err("it has a retrogen Glowberry can't read".into()),
    }
}

fn effective_status(data: &ChunkData) -> Result<Status, String> {
    let status = retrogen_target(data)?.unwrap_or(&data.status);
    Status::parse(status)
}

/// Reads a stored chunk's effective status from raw disk NBT without decoding
/// sections, structures, heightmaps or block entities. Checks data version,
/// `below_zero_retrogen` and retrogen support identically to [`read_data`].
pub fn read_status(bytes: &[u8]) -> Result<Status, String> {
    let Some(peek) = peek_chunk_header(bytes) else {
        return read_data(bytes).and_then(|data| effective_status(&data));
    };
    check_version(peek.data_version)?;
    if peek.has_below_zero {
        return Err("it has a below_zero_retrogen Glowberry can't run".into());
    }
    let Some(status_raw) = peek.status else {
        return read_data(bytes).and_then(|data| effective_status(&data));
    };
    let Some(status) = decode_nbt_str(status_raw) else {
        return read_data(bytes).and_then(|data| effective_status(&data));
    };
    let effective = match peek.retrogen {
        None => status,
        Some(RetrogenPeek::Unknown) => {
            return Err("it has a retrogen Glowberry can't read".into());
        }
        Some(RetrogenPeek::Rerun { target, rerun }) => {
            let Some(target) = decode_nbt_str(target) else {
                return read_data(bytes).and_then(|data| effective_status(&data));
            };
            let mut decoded: smallvec::SmallVec<[std::borrow::Cow<'_, str>; 4]> =
                smallvec::SmallVec::with_capacity(rerun.len());
            for item in rerun {
                let Some(s) = decode_nbt_str(item) else {
                    return read_data(bytes).and_then(|data| effective_status(&data));
                };
                decoded.push(s);
            }
            let refs: smallvec::SmallVec<[&str; 4]> = decoded.iter().map(|s| &**s).collect();
            validate_retrogen_target(&status, &target, &refs)?;
            target
        }
    };
    Status::parse(&effective)
}

/// Reads a stored chunk's NBT, checking its version before its keys, so a
/// chunk from another version is refused for its version. Also refuses
/// unsupported retrogen shapes so callers never touch a chunk Glowberry can't
/// convert.
pub fn read_data(bytes: &[u8]) -> Result<ChunkData, String> {
    let root = glowberry_nbt::read_disk_compound_slice(
        &mut &bytes[..],
        glowberry_nbt::Limits::unlimited(),
    )
    .map_err(|e| e.to_string())?;
    check_version(root.int("DataVersion"))?;
    let data = ChunkData::from_nbt(root).map_err(|e| e.to_string())?;
    retrogen_target(&data)?;
    Ok(data)
}

const MAX_NBT_DEPTH: usize = 512;
const TAG_END: u8 = 0;
const TAG_BYTE: u8 = 1;
const TAG_SHORT: u8 = 2;
const TAG_INT: u8 = 3;
const TAG_LONG: u8 = 4;
const TAG_FLOAT: u8 = 5;
const TAG_DOUBLE: u8 = 6;
const TAG_BYTE_ARRAY: u8 = 7;
const TAG_STRING: u8 = 8;
const TAG_LIST: u8 = 9;
const TAG_COMPOUND: u8 = 10;
const TAG_INT_ARRAY: u8 = 11;
const TAG_LONG_ARRAY: u8 = 12;

/// Zero-allocation cursor over uncompressed disk NBT bytes. Used by
/// [`read_status`] and [`NeighbourBorders::fill_from_bytes`] to skip sections,
/// block states, light, heightmaps and structures in O(1) per array.
struct NbtCursor<'a>(&'a [u8]);

enum SkipFrame {
    List { elem: u8, remaining: usize },
    Compound,
}

impl<'a> NbtCursor<'a> {
    fn open_root_compound(bytes: &'a [u8]) -> Option<Self> {
        let mut cursor = Self(bytes);
        if cursor.read_u8()? != TAG_COMPOUND {
            return None;
        }
        cursor.read_str_bytes()?;
        Some(cursor)
    }

    fn rest(&self) -> &'a [u8] {
        self.0
    }

    fn read_bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(len)?;
        self.0 = tail;
        Some(head)
    }

    fn read_u8(&mut self) -> Option<u8> {
        Some(self.read_bytes(1)?[0])
    }

    fn read_i8(&mut self) -> Option<i8> {
        Some(self.read_u8()? as i8)
    }

    fn read_u16(&mut self) -> Option<u16> {
        let bytes: [u8; 2] = self.read_bytes(2)?.try_into().ok()?;
        Some(u16::from_be_bytes(bytes))
    }

    fn read_i32(&mut self) -> Option<i32> {
        let bytes: [u8; 4] = self.read_bytes(4)?.try_into().ok()?;
        Some(i32::from_be_bytes(bytes))
    }

    fn read_i64(&mut self) -> Option<i64> {
        let bytes: [u8; 8] = self.read_bytes(8)?.try_into().ok()?;
        Some(i64::from_be_bytes(bytes))
    }

    fn read_str_bytes(&mut self) -> Option<&'a [u8]> {
        let len = usize::from(self.read_u16()?);
        self.read_bytes(len)
    }

    fn skip_primitive(&mut self, tag_type: u8) -> Option<bool> {
        match tag_type {
            TAG_BYTE => {
                self.read_bytes(1)?;
                Some(true)
            }
            TAG_SHORT => {
                self.read_bytes(2)?;
                Some(true)
            }
            TAG_INT | TAG_FLOAT => {
                self.read_bytes(4)?;
                Some(true)
            }
            TAG_LONG | TAG_DOUBLE => {
                self.read_bytes(8)?;
                Some(true)
            }
            TAG_BYTE_ARRAY => {
                let len = usize::try_from(self.read_i32()?).ok()?;
                self.read_bytes(len)?;
                Some(true)
            }
            TAG_STRING => {
                self.read_str_bytes()?;
                Some(true)
            }
            TAG_INT_ARRAY => {
                let len = usize::try_from(self.read_i32()?).ok()?.checked_mul(4)?;
                self.read_bytes(len)?;
                Some(true)
            }
            TAG_LONG_ARRAY => {
                let len = usize::try_from(self.read_i32()?).ok()?.checked_mul(8)?;
                self.read_bytes(len)?;
                Some(true)
            }
            TAG_LIST | TAG_COMPOUND => Some(false),
            _ => None,
        }
    }

    fn push_container(
        &mut self,
        tag_type: u8,
        stack: &mut smallvec::SmallVec<[SkipFrame; 16]>,
    ) -> Option<()> {
        if stack.len() >= MAX_NBT_DEPTH {
            return None;
        }
        match tag_type {
            TAG_LIST => {
                let elem = self.read_u8()?;
                let count = usize::try_from(self.read_i32()?).ok()?;
                if count == 0 {
                    return Some(());
                }
                if elem == TAG_END {
                    return None;
                }
                let fixed = match elem {
                    TAG_BYTE => Some(1usize),
                    TAG_SHORT => Some(2),
                    TAG_INT | TAG_FLOAT => Some(4),
                    TAG_LONG | TAG_DOUBLE => Some(8),
                    _ => None,
                };
                if let Some(stride) = fixed {
                    self.read_bytes(count.checked_mul(stride)?)?;
                } else {
                    stack.push(SkipFrame::List {
                        elem,
                        remaining: count,
                    });
                }
                Some(())
            }
            TAG_COMPOUND => {
                stack.push(SkipFrame::Compound);
                Some(())
            }
            _ => None,
        }
    }

    fn drain_skip(&mut self, stack: &mut smallvec::SmallVec<[SkipFrame; 16]>) -> Option<()> {
        while let Some(frame) = stack.last_mut() {
            let next_tag = match frame {
                SkipFrame::List { elem, remaining } => {
                    let tag = *elem;
                    *remaining -= 1;
                    if *remaining == 0 {
                        stack.pop();
                    }
                    tag
                }
                SkipFrame::Compound => {
                    let tag = self.read_u8()?;
                    if tag == TAG_END {
                        stack.pop();
                        continue;
                    }
                    self.read_str_bytes()?;
                    tag
                }
            };
            if !self.skip_primitive(next_tag)? {
                self.push_container(next_tag, stack)?;
            }
        }
        Some(())
    }

    fn skip_payload(&mut self, tag_type: u8) -> Option<()> {
        if self.skip_primitive(tag_type)? {
            return Some(());
        }
        let mut stack = smallvec::SmallVec::new();
        self.push_container(tag_type, &mut stack)?;
        self.drain_skip(&mut stack)
    }

    fn skip_compound_body(&mut self) -> Option<()> {
        let mut stack = smallvec::SmallVec::new();
        stack.push(SkipFrame::Compound);
        self.drain_skip(&mut stack)
    }

    fn skip_list_items(&mut self, elem: u8, count: usize) -> Option<()> {
        if count == 0 {
            return Some(());
        }
        if elem == TAG_END {
            return None;
        }
        let fixed = match elem {
            TAG_BYTE => Some(1usize),
            TAG_SHORT => Some(2),
            TAG_INT | TAG_FLOAT => Some(4),
            TAG_LONG | TAG_DOUBLE => Some(8),
            _ => None,
        };
        if let Some(stride) = fixed {
            self.read_bytes(count.checked_mul(stride)?)?;
            return Some(());
        }
        let mut stack = smallvec::SmallVec::new();
        stack.push(SkipFrame::List {
            elem,
            remaining: count,
        });
        self.drain_skip(&mut stack)
    }
}

fn decode_nbt_str(raw: &[u8]) -> Option<std::borrow::Cow<'_, str>> {
    if raw.is_ascii() {
        Some(std::borrow::Cow::Borrowed(std::str::from_utf8(raw).ok()?))
    } else {
        Some(std::borrow::Cow::Owned(
            glowberry_nbt::mutf8::decode(raw).ok()?.0,
        ))
    }
}

enum RetrogenPeek<'a> {
    Rerun {
        target: &'a [u8],
        rerun: smallvec::SmallVec<[&'a [u8]; 4]>,
    },
    Unknown,
}

struct HeaderPeek<'a> {
    data_version: Option<i32>,
    status: Option<&'a [u8]>,
    has_below_zero: bool,
    retrogen: Option<RetrogenPeek<'a>>,
}

fn peek_retrogen<'a>(cursor: &mut NbtCursor<'a>, tag_type: u8) -> Option<RetrogenPeek<'a>> {
    if tag_type != TAG_COMPOUND {
        cursor.skip_payload(tag_type)?;
        return Some(RetrogenPeek::Unknown);
    }
    let mut target: Option<&'a [u8]> = None;
    let mut rerun: Option<smallvec::SmallVec<[&'a [u8]; 4]>> = None;
    let mut unknown = false;
    loop {
        let t = cursor.read_u8()?;
        if t == TAG_END {
            break;
        }
        let key = cursor.read_str_bytes()?;
        match (t, key) {
            (TAG_STRING, b"target_status") => {
                target = Some(cursor.read_str_bytes()?);
            }
            (TAG_LIST, b"statuses_to_rerun") => {
                let elem = cursor.read_u8()?;
                let count = usize::try_from(cursor.read_i32()?).ok()?;
                if count == 0 {
                    rerun = Some(smallvec::SmallVec::new());
                } else if elem == TAG_STRING {
                    let mut items = smallvec::SmallVec::with_capacity(count.min(4));
                    for _ in 0..count {
                        items.push(cursor.read_str_bytes()?);
                    }
                    rerun = Some(items);
                } else {
                    cursor.skip_list_items(elem, count)?;
                    unknown = true;
                }
            }
            _ => {
                cursor.skip_payload(t)?;
                unknown = true;
            }
        }
    }
    if unknown {
        return Some(RetrogenPeek::Unknown);
    }
    match (target, rerun) {
        (Some(target), Some(rerun)) => Some(RetrogenPeek::Rerun { target, rerun }),
        _ => Some(RetrogenPeek::Unknown),
    }
}

fn peek_chunk_header(bytes: &[u8]) -> Option<HeaderPeek<'_>> {
    let mut cursor = NbtCursor::open_root_compound(bytes)?;
    let mut data_version = None;
    let mut status = None;
    let mut has_below_zero = false;
    let mut retrogen = None;
    loop {
        let t = cursor.read_u8()?;
        if t == TAG_END {
            break;
        }
        let key = cursor.read_str_bytes()?;
        match (t, key) {
            (TAG_INT, b"DataVersion") => {
                data_version = Some(cursor.read_i32()?);
            }
            (TAG_STRING, b"status") => {
                status = Some(cursor.read_str_bytes()?);
            }
            (_, b"below_zero_retrogen") => {
                has_below_zero = true;
                cursor.skip_payload(t)?;
            }
            (_, b"retrogen") => {
                retrogen = Some(peek_retrogen(&mut cursor, t)?);
            }
            _ => {
                cursor.skip_payload(t)?;
            }
        }
    }
    Some(HeaderPeek {
        data_version,
        status,
        has_below_zero,
        retrogen,
    })
}

/// Sentinel for an absent neighbour biome cell in [`NeighbourBorders`].
const MISSING_BIOME: u16 = u16::MAX;

/// Maps `(rx, rz)` in the 6x6 quart ring around a chunk to one of the 20
/// border columns, or `u8::MAX` for the chunk's own 4x4 interior.
const BORDER_SLOT: [u8; 36] = [
    0, 1, 2, 3, 4, 5, // rz = 0 (north)
    6, 255, 255, 255, 255, 7, // rz = 1
    8, 255, 255, 255, 255, 9, // rz = 2
    10, 255, 255, 255, 255, 11, // rz = 3
    12, 255, 255, 255, 255, 13, // rz = 4
    14, 15, 16, 17, 18, 19, // rz = 5 (south)
];

/// The single-cell ring of quart biomes from the eight neighbours of a
/// retrogen chunk. Holds only the 20 border columns (`20 * 4 * sections`
/// biome ids, ~3.8 KiB in the overworld) so neighbour chunks can be dropped
/// immediately after their border is read.
pub struct NeighbourBorders {
    height: Height,
    cells: Box<[u16]>,
}

impl NeighbourBorders {
    pub fn new(height: Height) -> Self {
        let quarts_y = height.sections * 4;
        Self {
            height,
            cells: vec![MISSING_BIOME; 20 * quarts_y].into_boxed_slice(),
        }
    }

    fn set(&mut self, rx: usize, rz: usize, qyi: usize, biome: u16) {
        let slot = usize::from(BORDER_SLOT[rz * 6 + rx]);
        debug_assert!(slot < 20);
        let quarts_y = self.height.sections * 4;
        self.cells[slot * quarts_y + qyi] = biome;
    }

    /// Reads a border cell at quart coordinates `(qx, qy, qz)` for a chunk at
    /// `(cx, cz)`. `qy` must already be clamped to the dimension's quart range.
    pub fn get(&self, cx: i32, cz: i32, qx: i32, qy: i32, qz: i32) -> Option<u16> {
        let rx = usize::try_from(qx - (cx * 4 - 1)).ok()?;
        let rz = usize::try_from(qz - (cz * 4 - 1)).ok()?;
        if rx >= 6 || rz >= 6 {
            return None;
        }
        let slot = usize::from(BORDER_SLOT[rz * 6 + rx]);
        if slot >= 20 {
            return None;
        }
        let qyi = usize::try_from(qy - (self.height.min_y >> 2)).ok()?;
        let quarts_y = self.height.sections * 4;
        if qyi >= quarts_y {
            return None;
        }
        let biome = self.cells[slot * quarts_y + qyi];
        (biome != MISSING_BIOME).then_some(biome)
    }

    fn strip(delta: i32) -> &'static [(usize, usize)] {
        match delta {
            -1 => &[(3, 0)],
            0 => &[(0, 1), (1, 2), (2, 3), (3, 4)],
            1 => &[(0, 5)],
            _ => &[],
        }
    }

    /// Extracts the bordering quart cells from an already loaded or queued
    /// neighbour chunk at `(cx + dx, cz + dz)`.
    pub fn fill_from_chunk(&mut self, dx: i32, dz: i32, chunk: &Chunk) {
        let noise = chunk
            .generation
            .as_ref()
            .and_then(|g| g.noise_biomes.as_deref())
            .or_else(|| {
                chunk
                    .retained
                    .as_deref()
                    .and_then(|r| r.noise_biomes.as_deref())
            });
        let xs = Self::strip(dx);
        let zs = Self::strip(dz);
        if let Some(cells) = noise {
            for (sy, section) in cells.iter().take(self.height.sections).enumerate() {
                for &(lz, rz) in zs {
                    for &(lx, rx) in xs {
                        for ly in 0..4 {
                            self.set(rx, rz, sy * 4 + ly, section[(ly << 4) | (lz << 2) | lx]);
                        }
                    }
                }
            }
            return;
        }
        if matches!(status(chunk), Status::Early) {
            return;
        }
        // Vanilla reads a converted full neighbour's per-block biomes at the
        // (0, 0, 0) block corner of each quart cell.
        for (sy, section) in chunk.sections.iter().take(self.height.sections).enumerate() {
            for &(lz, rz) in zs {
                for &(lx, rx) in xs {
                    for ly in 0..4 {
                        let biome =
                            section
                                .biomes
                                .get(palette::section_index(lx * 4, ly * 4, lz * 4));
                        self.set(rx, rz, sy * 4 + ly, biome);
                    }
                }
            }
        }
    }

    /// Scans a neighbour chunk's raw disk bytes for only its version, status
    /// and each section's `Y`, `noise_biomes` and `biomes`, skipping block
    /// states, light, heightmaps, entities and structures without allocating a
    /// `ChunkData`.
    pub fn fill_from_bytes(&mut self, dx: i32, dz: i32, bytes: &[u8]) {
        struct SectionBiomes<'a> {
            y: i8,
            noise_biomes: Option<&'a [u8]>,
            biomes: Option<&'a [u8]>,
        }

        let Some(mut cursor) = NbtCursor::open_root_compound(bytes) else {
            return;
        };
        let mut data_version = None;
        let mut status: Option<&[u8]> = None;
        let mut has_retrogen = false;
        let mut sections: smallvec::SmallVec<[SectionBiomes<'_>; 32]> = smallvec::SmallVec::new();

        loop {
            let Some(t) = cursor.read_u8() else {
                return;
            };
            if t == TAG_END {
                break;
            }
            let Some(key) = cursor.read_str_bytes() else {
                return;
            };
            match (t, key) {
                (TAG_INT, b"DataVersion") => {
                    let Some(v) = cursor.read_i32() else {
                        return;
                    };
                    data_version = Some(v);
                }
                (TAG_STRING, b"status") => {
                    let Some(s) = cursor.read_str_bytes() else {
                        return;
                    };
                    status = Some(s);
                }
                (_, b"retrogen") => {
                    has_retrogen = true;
                    if cursor.skip_payload(t).is_none() {
                        return;
                    }
                }
                (TAG_LIST, b"sections") => {
                    let Some(elem) = cursor.read_u8() else {
                        return;
                    };
                    let Some(count) = cursor.read_i32().and_then(|n| usize::try_from(n).ok())
                    else {
                        return;
                    };
                    sections.clear();
                    if count == 0 {
                        continue;
                    }
                    if elem != TAG_COMPOUND {
                        if cursor.skip_list_items(elem, count).is_none() {
                            return;
                        }
                        continue;
                    }
                    for _ in 0..count {
                        let mut y = None;
                        let mut noise_biomes = None;
                        let mut biomes_body = None;
                        loop {
                            let Some(st) = cursor.read_u8() else {
                                return;
                            };
                            if st == TAG_END {
                                break;
                            }
                            let Some(skey) = cursor.read_str_bytes() else {
                                return;
                            };
                            match (st, skey) {
                                (TAG_BYTE, b"Y") => {
                                    let Some(v) = cursor.read_i8() else {
                                        return;
                                    };
                                    y = Some(v);
                                }
                                (TAG_COMPOUND, b"noise_biomes") => {
                                    let start = cursor.rest();
                                    if cursor.skip_compound_body().is_none() {
                                        return;
                                    }
                                    noise_biomes = Some(start);
                                }
                                (TAG_COMPOUND, b"biomes") => {
                                    let start = cursor.rest();
                                    if cursor.skip_compound_body().is_none() {
                                        return;
                                    }
                                    biomes_body = Some(start);
                                }
                                _ => {
                                    if cursor.skip_payload(st).is_none() {
                                        return;
                                    }
                                }
                            }
                        }
                        if let Some(y) = y
                            && (noise_biomes.is_some() || biomes_body.is_some())
                        {
                            sections.push(SectionBiomes {
                                y,
                                noise_biomes,
                                biomes: biomes_body,
                            });
                        }
                    }
                }
                _ => {
                    if cursor.skip_payload(t).is_none() {
                        return;
                    }
                }
            }
        }

        if data_version != Some(WORLD_VERSION) {
            return;
        }
        let Some(status) = status else {
            return;
        };
        if !has_retrogen
            && matches!(
                status,
                b"minecraft:empty"
                    | b"minecraft:structure_starts"
                    | b"minecraft:structure_references"
            )
        {
            return;
        }

        let min_sy = self.height.min_y >> 4;
        let xs = Self::strip(dx);
        let zs = Self::strip(dz);
        for SectionBiomes {
            y,
            noise_biomes,
            biomes: biomes_body,
        } in sections
        {
            let index = i32::from(y) - min_sy;
            if !(0..self.height.sections as i32).contains(&index) {
                continue;
            }
            let sy = index as usize;
            if let Some(body) = noise_biomes {
                match parse_biome_container(body, 64) {
                    Ok((palette, bits, data_be)) => {
                        for &(lz, rz) in zs {
                            for &(lx, rx) in xs {
                                for ly in 0..4 {
                                    let cell = (ly << 4) | (lz << 2) | lx;
                                    if let Some(id) =
                                        sample_paletted_be(&palette, data_be, bits, cell)
                                    {
                                        self.set(rx, rz, sy * 4 + ly, id);
                                    }
                                }
                            }
                        }
                    }
                    Err(e) => {
                        tracing::debug!(section = y, "ignoring neighbour noise_biomes: {e}");
                    }
                }
            } else if let Some(body) = biomes_body {
                match parse_biome_container(body, 4096) {
                    Ok((palette, bits, data_be)) => {
                        for &(lz, rz) in zs {
                            for &(lx, rx) in xs {
                                for ly in 0..4 {
                                    let block = palette::section_index(lx * 4, ly * 4, lz * 4);
                                    if let Some(id) =
                                        sample_paletted_be(&palette, data_be, bits, block)
                                    {
                                        self.set(rx, rz, sy * 4 + ly, id);
                                    }
                                }
                            }
                        }
                    }
                    Err(e) => {
                        tracing::debug!(section = y, "ignoring neighbour biomes: {e}");
                    }
                }
            }
        }
    }
}

type BiomeContainer<'a> = (smallvec::SmallVec<[u16; 16]>, u8, Option<&'a [u8]>);

fn parse_biome_container(body: &[u8], entries: usize) -> Result<BiomeContainer<'_>, String> {
    let mut cursor = NbtCursor(body);
    let registry = biomes();
    let mut palette: smallvec::SmallVec<[u16; 16]> = smallvec::SmallVec::new();
    let mut data: Option<(usize, &[u8])> = None;
    loop {
        let t = cursor.read_u8().ok_or("truncated biome container")?;
        if t == TAG_END {
            break;
        }
        let key = cursor
            .read_str_bytes()
            .ok_or("truncated biome container key")?;
        match (t, key) {
            (TAG_LIST, b"palette") => {
                let elem = cursor.read_u8().ok_or("truncated biome palette")?;
                let count = cursor
                    .read_i32()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or("invalid biome palette length")?;
                palette.clear();
                if count == 0 {
                    continue;
                }
                if elem != TAG_STRING {
                    return Err("biome palette is not a list of strings".into());
                }
                palette.reserve(count.min(64));
                for _ in 0..count {
                    let raw = cursor
                        .read_str_bytes()
                        .ok_or("truncated biome palette entry")?;
                    let name = decode_nbt_str(raw).ok_or("invalid biome name")?;
                    let id = registry
                        .id_of(&name)
                        .ok_or_else(|| format!("unknown biome `{name}`"))?;
                    palette.push(u16::try_from(id).expect("biome id fits u16"));
                }
            }
            (TAG_LONG_ARRAY, b"data") => {
                let count = cursor
                    .read_i32()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or("invalid biome data length")?;
                let byte_len = count.checked_mul(8).ok_or("biome data length overflow")?;
                let raw = cursor.read_bytes(byte_len).ok_or("truncated biome data")?;
                data = Some((count, raw));
            }
            _ => {
                cursor
                    .skip_payload(t)
                    .ok_or("truncated biome container field")?;
            }
        }
    }
    if palette.is_empty() {
        return Err("empty biome palette".into());
    }
    let bits = match palette.len() {
        0 | 1 => 0,
        len => (usize::BITS - (len - 1).leading_zeros()).max(1) as u8,
    };
    let data_be = if bits == 0 {
        None
    } else {
        let (longs, raw) = data.ok_or("missing biome data")?;
        let expected = glowberry_anvil::chunk::packed_len(entries, bits);
        if longs != expected {
            return Err(format!("biome data has {longs} longs, expected {expected}"));
        }
        Some(raw)
    };
    Ok((palette, bits, data_be))
}

fn sample_paletted_be(
    palette: &[u16],
    data_be: Option<&[u8]>,
    bits: u8,
    index: usize,
) -> Option<u16> {
    if bits == 0 {
        return palette.first().copied();
    }
    let raw = data_be?;
    let per_word = 64 / usize::from(bits);
    let off = (index / per_word).checked_mul(8)?;
    let bytes: [u8; 8] = raw.get(off..off + 8)?.try_into().ok()?;
    let word = u64::from_be_bytes(bytes);
    let shift = (index % per_word) as u32 * u32::from(bits);
    let mask = if bits >= 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    };
    let entry = ((word >> shift) & mask) as usize;
    palette.get(entry).copied()
}

/// Drops redundant `id` keys inside `structures.starts[sid]` (preserving
/// `INVALID` sentinels) and recomputes each `minecraft:jigsaw` piece's `BB`
/// from its origin, rotation and `pool_element`, matching vanilla 26.4 on
/// load. Returns whether any start changed, without allocating when every
/// box already matches.
pub(super) fn normalise_starts(extra: &mut Compound) -> bool {
    let Some(starts) = extra
        .compound_mut("structures")
        .and_then(|s| s.compound_mut("starts"))
    else {
        return false;
    };
    let mut changed = false;
    for (sid, tag) in starts.iter_mut() {
        let Tag::Compound(start) = tag else {
            continue;
        };
        if start.str("id") == Some(sid) {
            start.remove("id");
            changed = true;
        }
        if let Some(Tag::List(children)) = start.get_mut("Children") {
            for child in children.iter_mut() {
                let Tag::Compound(piece) = child else {
                    continue;
                };
                let Some(bounds) = glowberry_structures::pieces::jigsaw::piece_bounds(piece) else {
                    continue;
                };
                let want = [
                    bounds.min[0],
                    bounds.min[1],
                    bounds.min[2],
                    bounds.max[0],
                    bounds.max[1],
                    bounds.max[2],
                ];
                match piece.get_mut("BB") {
                    Some(Tag::IntArray(bb)) if **bb == want => {}
                    Some(Tag::IntArray(bb)) if bb.len() == 6 => {
                        bb.copy_from_slice(&want);
                        changed = true;
                    }
                    _ => {
                        piece.insert("BB", bounds.nbt());
                        changed = true;
                    }
                }
            }
        }
    }
    changed
}

/// Fast streaming loader for ordinary `minecraft:full` chunks directly from
/// uncompressed disk NBT bytes, avoiding intermediate `Compound` / `ChunkData`
/// allocations that would otherwise interleave with permanent chunk data and
/// pin allocator pages.
///
/// Returns `None` on any non-default shape, retrogen, unknown extra keys,
/// missing biomes or malformed input so the caller falls back seamlessly to
/// [`read_data`] + [`load`] / [`load_converting`] with identical diagnostics
/// and retention guarantees.
pub fn try_load_bytes(bytes: &[u8], height: Height) -> Option<Chunk> {
    let light_sections = height.light_sections();
    if light_sections > 64 {
        return None;
    }
    let mut cursor = NbtCursor::open_root_compound(bytes)?;

    let mut light_on = false;
    let mut inhabited_time = 0i64;
    let mut heightmap_raws: [Option<&[u8]>; 4] = [None; 4];
    let mut sections_slice: Option<&[u8]> = None;
    let mut be_slice: Option<&[u8]> = None;
    let mut block_ticks_slice: Option<&[u8]> = None;
    let mut fluid_ticks_slice: Option<&[u8]> = None;

    let mut has_version = false;
    let mut x_pos: Option<i32> = None;
    let mut y_pos: Option<i32> = None;
    let mut z_pos: Option<i32> = None;
    let mut has_status = false;
    let mut seen_post = false;
    let mut seen_structures = false;
    let mut seen_last_update = false;
    let mut seen_inhabited = false;
    let mut seen_light_on = false;
    let mut seen_heightmaps = false;

    // Pass 1: validate all top-level tags without allocating so chunks that
    // need the `read_data` fallback (non-full status, structures, extra keys)
    // bail out before parsing any sections or allocating a `Chunk`.
    loop {
        let t = cursor.read_u8()?;
        if t == TAG_END {
            break;
        }
        let key = cursor.read_str_bytes()?;
        match (t, key) {
            (TAG_INT, b"DataVersion") => {
                if has_version || cursor.read_i32()? != WORLD_VERSION {
                    return None;
                }
                has_version = true;
            }
            (TAG_INT, b"xPos") => {
                if x_pos.is_some() {
                    return None;
                }
                x_pos = Some(cursor.read_i32()?);
            }
            (TAG_INT, b"yPos") => {
                if y_pos.is_some() {
                    return None;
                }
                y_pos = Some(cursor.read_i32()?);
            }
            (TAG_INT, b"zPos") => {
                if z_pos.is_some() {
                    return None;
                }
                z_pos = Some(cursor.read_i32()?);
            }
            (TAG_STRING, b"status") => {
                if has_status || cursor.read_str_bytes()? != FULL.as_bytes() {
                    return None;
                }
                has_status = true;
            }
            (TAG_LONG, b"LastUpdate") => {
                if seen_last_update {
                    return None;
                }
                let _ = cursor.read_i64()?;
                seen_last_update = true;
            }
            (TAG_LONG, b"InhabitedTime") => {
                if seen_inhabited {
                    return None;
                }
                inhabited_time = cursor.read_i64()?;
                seen_inhabited = true;
            }
            (TAG_BYTE, b"isLightOn") => {
                if seen_light_on {
                    return None;
                }
                light_on = cursor.read_u8()? != 0;
                seen_light_on = true;
            }
            (TAG_COMPOUND, b"Heightmaps") => {
                if seen_heightmaps {
                    return None;
                }
                seen_heightmaps = true;
                loop {
                    let ht = cursor.read_u8()?;
                    if ht == TAG_END {
                        break;
                    }
                    if ht != TAG_LONG_ARRAY {
                        return None;
                    }
                    let hname = cursor.read_str_bytes()?;
                    let count = usize::try_from(cursor.read_i32()?).ok()?;
                    let raw = cursor.read_bytes(count.checked_mul(8)?)?;
                    let kind = HEIGHTMAPS.iter().position(|(n, _)| n.as_bytes() == hname)?;
                    heightmap_raws[kind] = Some(raw);
                }
            }
            (TAG_LIST, b"sections") => {
                if sections_slice.is_some() {
                    return None;
                }
                let start = cursor.rest();
                cursor.skip_payload(TAG_LIST)?;
                sections_slice = Some(start);
            }
            (TAG_LIST, b"PostProcessing") => {
                // `Retained::is_default` requires PostProcessing before structures,
                // with `height.sections` empty lists.
                if seen_post || seen_structures {
                    return None;
                }
                if !skip_default_post_processing(&mut cursor, height.sections)? {
                    return None;
                }
                seen_post = true;
            }
            (TAG_COMPOUND, b"structures") => {
                if seen_structures || !seen_post {
                    return None;
                }
                if !skip_default_structures(&mut cursor)? {
                    return None;
                }
                seen_structures = true;
            }
            (TAG_LIST, b"block_entities") => {
                if be_slice.is_some() {
                    return None;
                }
                let start = cursor.rest();
                cursor.skip_payload(TAG_LIST)?;
                be_slice = Some(start);
            }
            (TAG_LIST, b"block_ticks") => {
                if block_ticks_slice.is_some() {
                    return None;
                }
                let start = cursor.rest();
                cursor.skip_payload(TAG_LIST)?;
                block_ticks_slice = Some(start);
            }
            (TAG_LIST, b"fluid_ticks") => {
                if fluid_ticks_slice.is_some() {
                    return None;
                }
                let start = cursor.rest();
                cursor.skip_payload(TAG_LIST)?;
                fluid_ticks_slice = Some(start);
            }
            (_, k)
                if k == SETTLED_LIGHT_FACES.as_bytes()
                    || k == LEGACY_SETTLED_LIGHT_FACES.as_bytes() =>
            {
                cursor.skip_payload(t)?;
            }
            _ => return None,
        }
    }

    let (x, z) = (x_pos?, z_pos?);
    if !(has_version && has_status && seen_post && seen_structures && y_pos.is_some()) {
        return None;
    }

    // Pass 2: parse optional extra lists before sections so unrecognised tick
    // entries bail out before section work too.
    let mut extra_lists = Compound::new();
    for (slice, key) in [
        (be_slice, "block_entities"),
        (block_ticks_slice, "block_ticks"),
        (fluid_ticks_slice, "fluid_ticks"),
    ] {
        if let Some(raw) = slice {
            let mut lc = NbtCursor(raw);
            read_optional_list_into(&mut lc, key, &mut extra_lists)?;
        }
    }

    let mut block_entities = Vec::new();
    let mut ticks = None;
    if !extra_lists.is_empty() {
        crate::block_entity::load_from_extra(&mut extra_lists, &mut block_entities);
        ticks = ChunkTicks::load(ChunkPos { x, z }, &mut extra_lists);
        // Unrecognised tick entries must be kept in `retained.extra`.
        if !extra_lists.is_empty() {
            return None;
        }
    }

    let mut chunk = Chunk::empty_in(height);
    let plains = biomes().id_of("minecraft:plains").expect("plains") as u16;
    chunk.fill_biome(plains);
    chunk.inhabited_time = inhabited_time;
    chunk.block_entities = block_entities;
    chunk.ticks = ticks;

    let mut missing_heightmaps = [true; 4];
    for (kind, raw) in heightmap_raws.into_iter().enumerate() {
        if let Some(raw) = raw
            && let Some(map) = Heightmap::unpack_be(height.sections, raw)
        {
            chunk.heightmaps[kind] = map;
            missing_heightmaps[kind] = false;
        }
    }

    let mut sky_light: [Option<&[u8; 2048]>; 64] = [None; 64];
    let mut block_light: [Option<&[u8; 2048]>; 64] = [None; 64];

    if let Some(raw_sections) = sections_slice {
        let mut sc = NbtCursor(raw_sections);
        let elem = sc.read_u8()?;
        let count = usize::try_from(sc.read_i32()?).ok()?;
        if count > 0 {
            if elem != TAG_COMPOUND {
                return None;
            }
            let mut seen_y_mask = 0u64;
            for _ in 0..count {
                let mut sec_y: Option<i8> = None;
                let mut blocks_body: Option<&[u8]> = None;
                let mut biomes_body: Option<&[u8]> = None;
                let mut sec_sky: Option<&[u8; 2048]> = None;
                let mut sec_block: Option<&[u8; 2048]> = None;
                loop {
                    let st = sc.read_u8()?;
                    if st == TAG_END {
                        break;
                    }
                    let skey = sc.read_str_bytes()?;
                    match (st, skey) {
                        (TAG_BYTE, b"Y") => {
                            if sec_y.is_some() {
                                return None;
                            }
                            sec_y = Some(sc.read_i8()?);
                        }
                        (TAG_COMPOUND, b"block_states") => {
                            if blocks_body.is_some() {
                                return None;
                            }
                            let start = sc.rest();
                            sc.skip_compound_body()?;
                            blocks_body = Some(start);
                        }
                        (TAG_COMPOUND, b"biomes") => {
                            if biomes_body.is_some() {
                                return None;
                            }
                            let start = sc.rest();
                            sc.skip_compound_body()?;
                            biomes_body = Some(start);
                        }
                        (TAG_BYTE_ARRAY, b"SkyLight") => {
                            if sec_sky.is_some() {
                                return None;
                            }
                            if sc.read_i32()? != 2048 {
                                return None;
                            }
                            sec_sky = Some(sc.read_bytes(2048)?.try_into().ok()?);
                        }
                        (TAG_BYTE_ARRAY, b"BlockLight") => {
                            if sec_block.is_some() {
                                return None;
                            }
                            if sc.read_i32()? != 2048 {
                                return None;
                            }
                            sec_block = Some(sc.read_bytes(2048)?.try_into().ok()?);
                        }
                        _ => return None,
                    }
                }
                let y = sec_y?;
                let light_index = i32::from(y) - lowest_light_y(height);
                let index = light_index - 1;
                let in_world = (0..height.sections as i32).contains(&index);
                let has_blocks = blocks_body.is_some() || biomes_body.is_some();
                if !(0..light_sections as i32).contains(&light_index) || (has_blocks && !in_world) {
                    return None;
                }
                let li = light_index as usize;
                if seen_y_mask & (1u64 << li) != 0 {
                    return None;
                }
                seen_y_mask |= 1u64 << li;
                sky_light[li] = sec_sky;
                block_light[li] = sec_block;
                if !in_world {
                    continue;
                }
                let blocks = match blocks_body {
                    None => Blocks::Uniform(BlockState::AIR),
                    Some(body) => parse_block_states_be(body)?,
                };
                let sec_biomes = match biomes_body {
                    None => Biomes::Uniform(plains),
                    Some(body) => parse_biomes_be(body)?,
                };
                let mut section = Section::new(blocks, sec_biomes);
                section.blocks.compact();
                section.biomes.compact();
                chunk.sections[index as usize] = section;
            }
        }
    }

    if missing_heightmaps.contains(&true) {
        chunk.prime_heightmaps(missing_heightmaps);
    }
    chunk.light = ChunkLight::from_saved_slices(
        height,
        light_on,
        &sky_light[..light_sections],
        &block_light[..light_sections],
    );
    chunk.dirty = false;
    Some(chunk)
}

fn skip_default_post_processing(cursor: &mut NbtCursor<'_>, sections: usize) -> Option<bool> {
    let elem = cursor.read_u8()?;
    let count = usize::try_from(cursor.read_i32()?).ok()?;
    if count != sections {
        return Some(false);
    }
    if count == 0 {
        return Some(true);
    }
    if elem != TAG_LIST {
        return Some(false);
    }
    for _ in 0..count {
        let _sub_elem = cursor.read_u8()?;
        let sub_count = cursor.read_i32()?;
        if sub_count != 0 {
            return Some(false);
        }
    }
    Some(true)
}

fn skip_default_structures(cursor: &mut NbtCursor<'_>) -> Option<bool> {
    let t1 = cursor.read_u8()?;
    if t1 != TAG_COMPOUND || cursor.read_str_bytes()? != b"starts" {
        return Some(false);
    }
    if cursor.read_u8()? != TAG_END {
        return Some(false);
    }
    let t2 = cursor.read_u8()?;
    if t2 != TAG_COMPOUND || cursor.read_str_bytes()? != b"References" {
        return Some(false);
    }
    if cursor.read_u8()? != TAG_END {
        return Some(false);
    }
    if cursor.read_u8()? != TAG_END {
        return Some(false);
    }
    Some(true)
}

fn read_optional_list_into(
    cursor: &mut NbtCursor<'_>,
    key: &'static str,
    extra: &mut Compound,
) -> Option<()> {
    let list_start = cursor.rest();
    let _elem = cursor.read_u8()?;
    let count = usize::try_from(cursor.read_i32()?).ok()?;
    if count == 0 {
        return Some(());
    }
    let mut slice = list_start;
    let tag = glowberry_nbt::read_payload_slice(
        &mut slice,
        glowberry_nbt::TagKind::List,
        glowberry_nbt::Limits::unlimited(),
    )
    .ok()?;
    cursor.0 = slice;
    extra.insert(key, tag);
    Some(())
}

fn parse_block_states_be(body: &[u8]) -> Option<Blocks> {
    let mut cursor = NbtCursor(body);
    let mut palette: Option<Vec<BlockState>> = None;
    let mut data_be: Option<&[u8]> = None;
    loop {
        let t = cursor.read_u8()?;
        if t == TAG_END {
            break;
        }
        let key = cursor.read_str_bytes()?;
        match (t, key) {
            (TAG_LIST, b"palette") => {
                if palette.is_some() {
                    return None;
                }
                let elem = cursor.read_u8()?;
                let count = usize::try_from(cursor.read_i32()?).ok()?;
                if count == 0 || count > 4096 {
                    return None;
                }
                let mut entries = Vec::with_capacity(count);
                match elem {
                    TAG_STRING => {
                        for _ in 0..count {
                            let raw = cursor.read_str_bytes()?;
                            let name = decode_nbt_str(raw)?;
                            let block = BlockId::from_name(&name)?;
                            entries.push(block.default_state());
                        }
                    }
                    TAG_COMPOUND => {
                        for _ in 0..count {
                            entries.push(parse_block_state_compound(&mut cursor)?);
                        }
                    }
                    _ => return None,
                }
                palette = Some(entries);
            }
            (TAG_LONG_ARRAY, b"data") => {
                if data_be.is_some() {
                    return None;
                }
                let count = usize::try_from(cursor.read_i32()?).ok()?;
                data_be = Some(cursor.read_bytes(count.checked_mul(8)?)?);
            }
            _ => return None,
        }
    }
    let palette = palette?;
    Blocks::from_be_disk(palette, data_be).ok()
}

fn parse_block_state_compound(cursor: &mut NbtCursor<'_>) -> Option<BlockState> {
    let mut bare: Option<&[u8]> = None;
    let mut id: Option<&[u8]> = None;
    let mut props_body: Option<&[u8]> = None;
    let mut entries = 0usize;
    loop {
        let t = cursor.read_u8()?;
        if t == TAG_END {
            break;
        }
        entries += 1;
        let key = cursor.read_str_bytes()?;
        match (t, key) {
            // Heterogeneous string wrapped inside a compound list as `{"": name}`.
            (TAG_STRING, b"") if entries == 1 => {
                bare = Some(cursor.read_str_bytes()?);
            }
            (TAG_STRING, b"id") => {
                if id.is_some() {
                    return None;
                }
                id = Some(cursor.read_str_bytes()?);
            }
            (TAG_COMPOUND, b"properties") => {
                if props_body.is_some() {
                    return None;
                }
                let start = cursor.rest();
                cursor.skip_compound_body()?;
                props_body = Some(start);
            }
            _ => return None,
        }
    }
    if let Some(raw) = bare {
        if entries != 1 {
            return None;
        }
        let name = decode_nbt_str(raw)?;
        return Some(BlockId::from_name(&name)?.default_state());
    }
    let name = decode_nbt_str(id?)?;
    let mut state = BlockId::from_name(&name)?.default_state();
    if let Some(body) = props_body {
        let mut pc = NbtCursor(body);
        loop {
            let pt = pc.read_u8()?;
            if pt == TAG_END {
                break;
            }
            if pt != TAG_STRING {
                return None;
            }
            let pk = decode_nbt_str(pc.read_str_bytes()?)?;
            let pv = decode_nbt_str(pc.read_str_bytes()?)?;
            state = state.with_str(&pk, &pv)?;
        }
    }
    Some(state)
}

fn parse_biomes_be(body: &[u8]) -> Option<Biomes> {
    let mut cursor = NbtCursor(body);
    let registry = biomes();
    let mut palette: Option<Vec<u16>> = None;
    let mut data_be: Option<&[u8]> = None;
    loop {
        let t = cursor.read_u8()?;
        if t == TAG_END {
            break;
        }
        let key = cursor.read_str_bytes()?;
        match (t, key) {
            (TAG_LIST, b"palette") => {
                if palette.is_some() {
                    return None;
                }
                let elem = cursor.read_u8()?;
                let count = usize::try_from(cursor.read_i32()?).ok()?;
                if count == 0 || count > 4096 || elem != TAG_STRING {
                    return None;
                }
                let mut ids = Vec::with_capacity(count);
                for _ in 0..count {
                    let raw = cursor.read_str_bytes()?;
                    let name = decode_nbt_str(raw)?;
                    let id = registry.id_of(&with_namespace(&name))?;
                    ids.push(u16::try_from(id).ok()?);
                }
                palette = Some(ids);
            }
            (TAG_LONG_ARRAY, b"data") => {
                if data_be.is_some() {
                    return None;
                }
                let count = usize::try_from(cursor.read_i32()?).ok()?;
                data_be = Some(cursor.read_bytes(count.checked_mul(8)?)?);
            }
            _ => return None,
        }
    }
    let palette = palette?;
    Biomes::from_be_disk(palette, data_be).ok()
}

/// Builds a chunk from its stored form. Anything Glowberry can't represent
/// exactly is an error, so the chunk is never saved in a damaged form.
/// Refuses retrogen chunks without a zoom seed and neighbour lookup; use
/// [`load_converting`] on the IO thread for upgraded worlds.
pub fn load(data: ChunkData, height: Height) -> Result<Chunk, String> {
    if data.retrogen.is_some() {
        retrogen_target(&data)?;
        return Err(
            "retrogen chunk requires load_converting with world seed and neighbours".into(),
        );
    }
    load_inner(data, height, None)
}

/// Builds a chunk from its stored form, converting `--forceUpgrade` retrogen
/// chunks on load by zooming their `noise_biomes` (with the bordering quart
/// cells in `borders`, self-clamping where a neighbour is absent) into
/// per-block `biomes`.
pub fn load_converting(
    data: ChunkData,
    height: Height,
    zoom_seed: i64,
    borders: &NeighbourBorders,
) -> Result<Chunk, String> {
    load_inner(data, height, Some((zoom_seed, borders)))
}

fn load_inner(
    data: ChunkData,
    height: Height,
    zoom: Option<(i64, &NeighbourBorders)>,
) -> Result<Chunk, String> {
    check_version(Some(data.data_version))?;
    let retrogen = retrogen_target(&data)?.map(Box::<str>::from);
    let is_retrogen = retrogen.is_some();
    let status = retrogen.unwrap_or(data.status);
    let full = matches!(Status::parse(&status)?, Status::Full);
    // Keep noise_biomes on partial chunks until finish_generating promotes them to full.
    let keep_noise_biomes = !full;
    let mut chunk = Chunk::empty_in(height);
    let light_sections = height.light_sections();
    let mut sky_light = vec![None; light_sections];
    let mut block_light = vec![None; light_sections];
    // Vanilla fills sections missing from disk with air in plains.
    let plains = biomes().id_of("minecraft:plains").expect("plains") as u16;
    chunk.fill_biome(plains);
    let mut retained = Retained {
        status,
        heightmaps: Vec::new(),
        section_extra: Vec::new(),
        outside: Vec::new(),
        noise_biomes: None,
        extra: data.extra,
    };
    let mut retrogen_cells =
        is_retrogen.then(|| vec![[plains; 64]; height.sections].into_boxed_slice());

    for section in data.sections {
        let light_index = i32::from(section.y) - lowest_light_y(height);
        let index = light_index - 1;
        let in_world = (0..height.sections as i32).contains(&index);
        let has_blocks = section.block_states.is_some()
            || section.biomes.is_some()
            || section.noise_biomes.is_some();
        if !(0..light_sections as i32).contains(&light_index) || (has_blocks && !in_world) {
            retained.outside.push(section);
            continue;
        }
        let light_index = light_index as usize;
        sky_light[light_index] = section.sky_light;
        block_light[light_index] = section.block_light;
        let mut extra = section.extra;
        if !in_world {
            if !extra.is_empty() {
                retained.section_extra.push((section.y, extra));
            }
            continue;
        }
        if let Some(cells) = section
            .noise_biomes
            .filter(|_| is_retrogen || keep_noise_biomes)
        {
            let disk = DiskContainer {
                palette: biome_ids(&cells.palette)?,
                data: words(cells.data),
            };
            let cells = palette::cells_from_disk(disk)
                .map_err(|e| format!("section {}: {e}", section.y))?;
            if let Some(self_cells) = retrogen_cells.as_mut() {
                self_cells[index as usize] = cells;
            } else {
                retained.noise_biomes.get_or_insert_with(|| {
                    vec![[plains; 64]; height.sections].into_boxed_slice()
                })[index as usize] = cells;
            }
        }
        let section_biomes = (!is_retrogen).then_some(section.biomes).flatten();
        chunk.sections[index as usize] = section_with_fallback(
            section.block_states,
            section_biomes,
            (full && !is_retrogen).then_some(&mut extra),
        )
        .map_err(|e| format!("section {}: {e}", section.y))?;
        if !extra.is_empty() {
            retained.section_extra.push((section.y, extra));
        }
    }

    if let Some(self_cells) = retrogen_cells {
        let (zoom_seed, borders) = zoom.ok_or_else(|| {
            "retrogen chunk requires load_converting with world seed and neighbours".to_owned()
        })?;
        let min_sy = height.min_y >> 4;
        let min_qy = height.min_y >> 2;
        let max_qy = ((height.min_y + (height.sections as i32) * 16) >> 2) - 1;
        let cx = data.x;
        let cz = data.z;
        for index in 0..height.sections {
            let sy = min_sy + index as i32;
            let origin = [cx * 16, sy * 16, cz * 16];
            let zoomed = glowberry_terrain::zoom_section(zoom_seed, origin, |[qx, qy, qz]| {
                let qy = qy.clamp(min_qy, max_qy);
                let ncx = qx >> 2;
                let ncz = qz >> 2;
                if ncx == cx && ncz == cz {
                    let nsy = ((qy >> 2) - min_sy) as usize;
                    let cell = (((qy & 3) << 4) | ((qz & 3) << 2) | (qx & 3)) as usize;
                    self_cells[nsy][cell]
                } else {
                    borders.get(cx, cz, qx, qy, qz).unwrap_or_else(|| {
                        let clx = (qx - cx * 4).clamp(0, 3);
                        let clz = (qz - cz * 4).clamp(0, 3);
                        let nsy = ((qy >> 2) - min_sy) as usize;
                        let cell = (((qy & 3) << 4) | (clz << 2) | clx) as usize;
                        self_cells[nsy][cell]
                    })
                }
            });
            chunk.sections[index].biomes = match zoomed {
                glowberry_terrain::BlockBiomes::Uniform(biome) => Biomes::Uniform(biome),
                glowberry_terrain::BlockBiomes::Mixed(blocks) => {
                    Biomes::from_entries_compact(&blocks)
                }
            };
        }
        if keep_noise_biomes {
            retained.noise_biomes = Some(self_cells);
        }
    }

    let starts_changed = normalise_starts(&mut retained.extra);

    let mut missing = [true; 4];
    for (name, longs) in data.heightmaps {
        let known = HEIGHTMAPS.iter().position(|(n, _)| *n == &*name);
        if let Some(kind) = known
            && let Some(map) = Heightmap::unpack(height.sections, &longs)
        {
            chunk.heightmaps[kind] = map;
            missing[kind] = false;
        }
        // A known heightmap of the wrong size is rebuilt, as vanilla does.
        if !full || known.is_none() {
            retained.heightmaps.push((name, longs));
        }
    }
    if missing.contains(&true) {
        chunk.prime_heightmaps(missing);
    }

    retained.extra.remove(SETTLED_LIGHT_FACES);
    retained.extra.remove(LEGACY_SETTLED_LIGHT_FACES);
    chunk.light = ChunkLight::from_saved(height, data.light_on, sky_light, block_light);
    chunk.inhabited_time = data.inhabited_time;
    crate::block_entity::load_from_extra(&mut retained.extra, &mut chunk.block_entities);
    chunk.ticks = ChunkTicks::load(
        ChunkPos {
            x: data.x,
            z: data.z,
        },
        &mut retained.extra,
    );
    if retained.is_default(height.sections) {
        // Compound's general destructor allocates a traversal stack. Here the
        // only nested compound is structures, and both its children are empty.
        for (_, tag) in retained.extra {
            if let Tag::Compound(parts) = tag {
                drop((*parts).into_iter());
            }
        }
    } else {
        chunk.retained = Some(Box::new(retained));
    }
    // A normal chunk read from disk starts clean unless loading rewrote a
    // start's boxes or dropped a redundant id; a converted retrogen chunk is
    // always dirty so autosave, unload and shutdown write its 26.4 form back.
    chunk.dirty = is_retrogen || starts_changed;
    if full {
        chunk.compact_sections();
    }
    Ok(chunk)
}

/// The NBT vanilla writes for a chunk it generated with nothing in it yet.
fn new_chunk_extra(sections: usize) -> Compound {
    let empty = || Tag::list(Vec::new());
    let extra = Compound::new()
        .with("block_entities", empty())
        .with("block_ticks", empty())
        .with("fluid_ticks", empty());
    with_chunk_defaults(extra, sections)
}

fn with_chunk_defaults(extra: Compound, sections: usize) -> Compound {
    let empty = || Tag::list(Vec::new());
    let post_processing: Vec<Tag> = (0..sections).map(|_| empty()).collect();
    let structures = Compound::new()
        .with("starts", Compound::new())
        .with("References", Compound::new());
    extra
        .with("PostProcessing", post_processing)
        .with("structures", structures)
}

/// The stored form of a chunk, as of game time `time`.
pub fn save(pos: ChunkPos, chunk: &Chunk, time: i64) -> ChunkData {
    let retained = chunk.retained.as_deref();
    // Only a chunk still generating has cells: a neighbour vanilla makes
    // later zooms its edge from them.
    let cells = chunk
        .generation
        .as_ref()
        .and_then(|proto| proto.noise_biomes.as_deref())
        .or_else(|| retained.and_then(|r| r.noise_biomes.as_deref()));
    let height = chunk.light.height();
    let mut sections = Vec::with_capacity(height.light_sections());
    for light_index in 0..height.light_sections() {
        let y = (light_index as i32 + lowest_light_y(height)) as i8;
        let section = light_index
            .checked_sub(1)
            .and_then(|index| chunk.sections.get(index));
        let sky_light = chunk
            .light
            .saved_layer(Channel::Sky, light_index)
            .map(SectionLight::to_nibbles);
        let block_light = chunk
            .light
            .saved_layer(Channel::Block, light_index)
            .map(SectionLight::to_nibbles);
        if section.is_none() && sky_light.is_none() && block_light.is_none() {
            continue;
        }
        let extra = retained
            .and_then(|r| r.section_extra.iter().find(|(sy, _)| *sy == y))
            .map(|(_, extra)| extra.clone())
            .unwrap_or_default();
        let block_states = section.map(|s| {
            let disk = s.blocks.to_disk();
            Paletted {
                palette: disk.palette.into_iter().map(block_entry).collect(),
                data: longs(disk.data),
            }
        });
        let biomes = section.filter(|_| extra.get("biomes").is_none()).map(|s| {
            let disk = s.biomes.to_disk();
            Paletted {
                palette: biome_names(disk.palette),
                data: longs(disk.data),
            }
        });
        let noise_biomes = section.and(cells).map(|cells| {
            let disk = palette::cells_to_disk(&cells[light_index - 1]);
            Paletted {
                palette: biome_names(disk.palette),
                data: longs(disk.data),
            }
        });
        sections.push(SectionData {
            y,
            block_states,
            noise_biomes,
            biomes,
            block_light,
            sky_light,
            extra,
        });
    }

    let full = retained.is_none_or(Retained::is_full);
    let mut heightmaps = Vec::with_capacity(HEIGHTMAPS.len());
    if full {
        for ((name, _), map) in HEIGHTMAPS.iter().zip(&chunk.heightmaps) {
            heightmaps.push((
                (*name).into(),
                map.packed(chunk.sections.len(), |words| {
                    words.iter().map(|&w| w as i64).collect()
                }),
            ));
        }
    }
    let (status, mut extra) = match retained {
        Some(r) => {
            heightmaps.extend(r.heightmaps.iter().cloned());
            sections.extend(r.outside.iter().cloned());
            (r.status.clone(), r.extra.clone())
        }
        // Append block entities and ticks in the same order as for a loaded chunk.
        None => (
            FULL.into(),
            with_chunk_defaults(Compound::new(), chunk.sections.len()),
        ),
    };
    crate::block_entity::save_into_extra(pos, &chunk.block_entities, time, &mut extra);
    ChunkTicks::save(chunk.ticks.as_deref(), pos, time, &mut extra);

    ChunkData {
        data_version: WORLD_VERSION,
        x: pos.x,
        z: pos.z,
        y: height.min_y >> 4,
        status,
        retrogen: None,
        last_update: time,
        inhabited_time: chunk.inhabited_time,
        light_on: chunk.light.is_lit(),
        heightmaps,
        sections,
        extra,
    }
}

/// Encodes a chunk directly into uncompressed disk NBT bytes in `out`,
/// bypassing intermediate [`ChunkData`] and [`Compound`] allocations while
/// producing the same NBT as [`save`] / [`save_generating`].
pub fn save_bytes(
    pos: ChunkPos,
    chunk: &Chunk,
    stage: Option<Stage>,
    time: i64,
    out: &mut Vec<u8>,
) -> glowberry_anvil::Result<()> {
    out.clear();
    let retained = chunk.retained.as_deref();
    if retained.is_some_and(|r| !r.outside.is_empty()) {
        let data = match stage {
            None => save(pos, chunk, time),
            Some(stage) => save_generating(pos, chunk, stage, time),
        };
        out.extend_from_slice(&data.to_bytes()?);
        return Ok(());
    }

    let cells = chunk
        .generation
        .as_ref()
        .and_then(|proto| proto.noise_biomes.as_deref())
        .or_else(|| retained.and_then(|r| r.noise_biomes.as_deref()));
    let height = chunk.light.height();
    let biome_names = biomes().entries;

    // Root compound with empty name: TAG_Compound(10), name_len(0).
    out.extend_from_slice(&[10, 0, 0]);
    nbt_int(out, "DataVersion", WORLD_VERSION);
    nbt_int(out, "xPos", pos.x);
    nbt_int(out, "yPos", height.min_y >> 4);
    nbt_int(out, "zPos", pos.z);
    nbt_long(out, "LastUpdate", time);
    nbt_long(out, "InhabitedTime", chunk.inhabited_time);
    let status = match stage {
        Some(stage) if !has_spawned(chunk) => stage_status(stage),
        _ => retained.map_or(FULL, |r| &*r.status),
    };
    nbt_str(out, "status", status);

    // Count non-empty sections first so we can write the list header in place.
    let mut section_count = 0i32;
    for light_index in 0..height.light_sections() {
        let has_section = light_index
            .checked_sub(1)
            .is_some_and(|i| i < chunk.sections.len());
        let has_sky = chunk.light.saved_layer(Channel::Sky, light_index).is_some();
        let has_block = chunk
            .light
            .saved_layer(Channel::Block, light_index)
            .is_some();
        if has_section || has_sky || has_block {
            section_count += 1;
        }
    }
    nbt_header(out, 9, "sections");
    out.push(if section_count == 0 { 0 } else { 10 });
    out.extend_from_slice(&section_count.to_be_bytes());

    let mut light_buf = [0u8; 2048];
    for light_index in 0..height.light_sections() {
        let y = (light_index as i32 + lowest_light_y(height)) as i8;
        let section = light_index
            .checked_sub(1)
            .and_then(|index| chunk.sections.get(index));
        let sky_light = chunk.light.saved_layer(Channel::Sky, light_index);
        let block_light = chunk.light.saved_layer(Channel::Block, light_index);
        if section.is_none() && sky_light.is_none() && block_light.is_none() {
            continue;
        }
        let extra = retained.and_then(|r| r.section_extra.iter().find(|(sy, _)| *sy == y));
        if let Some(s) = section {
            // block_states
            nbt_header(out, 10, "block_states");
            s.blocks.for_disk(|palette, data| {
                nbt_header(out, 9, "palette");
                let all_default = palette.iter().all(|&st| st == st.block().default_state());
                if all_default {
                    out.push(8);
                    out.extend_from_slice(&(palette.len() as i32).to_be_bytes());
                    for &st in palette {
                        nbt_str_payload(out, st.block().name());
                    }
                } else {
                    out.push(10);
                    out.extend_from_slice(&(palette.len() as i32).to_be_bytes());
                    for &st in palette {
                        let block = st.block();
                        if st == block.default_state() {
                            // Heterogeneous string inside a compound list: wrapped under "".
                            out.extend_from_slice(&[8, 0, 0]);
                            nbt_str_payload(out, block.name());
                            out.push(0);
                        } else {
                            nbt_str(out, "id", block.name());
                            let mut props = st.properties().peekable();
                            if props.peek().is_some() {
                                nbt_header(out, 10, "properties");
                                for (k, v) in props {
                                    nbt_str(out, k, v);
                                }
                                out.push(0);
                            }
                            out.push(0);
                        }
                    }
                }
                if let Some(words) = data {
                    nbt_u64_long_array(out, "data", words);
                }
            });
            out.push(0);

            // noise_biomes (only while generating)
            if let Some(cells) = cells {
                let disk = palette::cells_to_disk(&cells[light_index - 1]);
                write_biome_container(
                    out,
                    "noise_biomes",
                    &disk.palette,
                    disk.data.as_deref(),
                    biome_names,
                );
            }

            // biomes
            if !extra.is_some_and(|(_, fields)| fields.get("biomes").is_some()) {
                s.biomes.for_disk(|palette, data| {
                    write_biome_container(out, "biomes", palette, data, biome_names);
                });
            }
        }
        if let Some(light) = block_light {
            light.write_nibbles(&mut light_buf);
            nbt_byte_array(out, "BlockLight", &light_buf);
        }
        if let Some(light) = sky_light {
            light.write_nibbles(&mut light_buf);
            nbt_byte_array(out, "SkyLight", &light_buf);
        }
        nbt_byte(out, "Y", y);
        if let Some((_, extra)) = extra {
            for (k, v) in extra.entries() {
                glowberry_nbt::write_disk_buf(out, k, v)?;
            }
        }
        out.push(0);
    }

    if chunk.light.is_lit() {
        nbt_byte(out, "isLightOn", 1);
    }

    // Heightmaps
    nbt_header(out, 10, "Heightmaps");
    let full = retained.is_none_or(Retained::is_full);
    if stage.is_some() {
        let has_proto = chunk.generation.is_some();
        if let Some(r) = retained {
            for (name, longs) in &r.heightmaps {
                let skip_known = HEIGHTMAPS.iter().any(|(known, _)| *known == &**name);
                let skip_wg = has_proto && WORLDGEN_HEIGHTMAPS.contains(&&**name);
                if !skip_known && !skip_wg {
                    nbt_i64_long_array(out, name, longs);
                }
            }
        }
        for ((name, _), map) in HEIGHTMAPS.iter().zip(&chunk.heightmaps) {
            map.packed(chunk.sections.len(), |words| {
                nbt_u64_long_array(out, name, words)
            });
        }
        if let Some(proto) = &chunk.generation {
            for (name, map) in WORLDGEN_HEIGHTMAPS.iter().zip(&proto.heightmaps) {
                map.packed(chunk.sections.len(), |words| {
                    nbt_u64_long_array(out, name, words)
                });
            }
        }
    } else {
        if full {
            for ((name, _), map) in HEIGHTMAPS.iter().zip(&chunk.heightmaps) {
                map.packed(chunk.sections.len(), |words| {
                    nbt_u64_long_array(out, name, words)
                });
            }
        }
        if let Some(r) = retained {
            for (name, longs) in &r.heightmaps {
                nbt_i64_long_array(out, name, longs);
            }
        }
    }
    out.push(0);

    let override_post_processing = stage.is_some()
        && chunk
            .generation
            .as_ref()
            .is_some_and(|p| !p.post_processing.is_empty());

    // Extra keys from retained, or defaults for a fresh chunk.
    if let Some(r) = retained {
        for (k, v) in r.extra.entries() {
            if matches!(&**k, "block_entities" | "block_ticks" | "fluid_ticks") {
                continue;
            }
            if override_post_processing && &**k == "PostProcessing" {
                continue;
            }
            glowberry_nbt::write_disk_buf(out, k, v)?;
        }
    } else {
        if !override_post_processing {
            nbt_header(out, 9, "PostProcessing");
            out.push(9);
            out.extend_from_slice(&(chunk.sections.len() as i32).to_be_bytes());
            for _ in 0..chunk.sections.len() {
                out.extend_from_slice(&[0, 0, 0, 0, 0]);
            }
        }
        nbt_header(out, 10, "structures");
        nbt_header(out, 10, "starts");
        out.push(0);
        nbt_header(out, 10, "References");
        out.push(0);
        out.push(0);
    }

    if override_post_processing && let Some(proto) = &chunk.generation {
        let mut sections: smallvec::SmallVec<[smallvec::SmallVec<[i16; 8]>; 24]> =
            smallvec::smallvec![smallvec::SmallVec::new(); chunk.sections.len()];
        for local in &proto.post_processing {
            let y = local.y() - chunk.min_y();
            let packed = (local.z() << 8) | ((y as usize & 15) << 4) | local.x();
            sections[y as usize >> 4].push(packed as i16);
        }
        nbt_header(out, 9, "PostProcessing");
        out.push(9);
        out.extend_from_slice(&(sections.len() as i32).to_be_bytes());
        for list in &sections {
            if list.is_empty() {
                out.extend_from_slice(&[0, 0, 0, 0, 0]);
            } else {
                out.push(2);
                out.extend_from_slice(&(list.len() as i32).to_be_bytes());
                for &packed in list {
                    out.extend_from_slice(&packed.to_be_bytes());
                }
            }
        }
    }

    // block_entities
    nbt_header(out, 9, "block_entities");
    if chunk.block_entities.is_empty() {
        out.extend_from_slice(&[0, 0, 0, 0, 0]);
    } else {
        out.push(10);
        out.extend_from_slice(&(chunk.block_entities.len() as i32).to_be_bytes());
        for be in &chunk.block_entities {
            let compound = be.data.save_nbt(be.pos.world_pos(pos), time);
            for (k, v) in compound.entries() {
                glowberry_nbt::write_disk_buf(out, k, v)?;
            }
            out.push(0);
        }
    }

    // block_ticks and fluid_ticks
    for kind in super::scheduled::Kind::ALL {
        let key = kind.key();
        let extra_ticks = retained
            .and_then(|r| r.extra.list(key))
            .filter(|list| !list.is_empty());
        if let Some(extra_list) = extra_ticks {
            let mut entries: Vec<Tag> = extra_list.to_vec();
            if let Some(ticks) = chunk.ticks.as_deref() {
                ticks.for_each_saved(kind, pos, time, |name, at, delay, priority| {
                    entries.push(Tag::from(
                        Compound::new()
                            .with("i", name)
                            .with("x", at.x)
                            .with("y", at.y)
                            .with("z", at.z)
                            .with("t", delay)
                            .with("p", priority),
                    ));
                });
            }
            glowberry_nbt::write_disk_buf(out, key, &Tag::list(entries))?;
        } else {
            let count = chunk.ticks.as_deref().map_or(0, |t| t.saved_len(kind));
            nbt_header(out, 9, key);
            if count == 0 {
                out.extend_from_slice(&[0, 0, 0, 0, 0]);
            } else {
                out.push(10);
                out.extend_from_slice(&(count as i32).to_be_bytes());
                chunk.ticks.as_deref().unwrap().for_each_saved(
                    kind,
                    pos,
                    time,
                    |name, at, delay, priority| {
                        nbt_str(out, "i", name);
                        nbt_int(out, "x", at.x);
                        nbt_int(out, "y", at.y);
                        nbt_int(out, "z", at.z);
                        nbt_int(out, "t", delay);
                        nbt_int(out, "p", priority);
                        out.push(0);
                    },
                );
            }
        }
    }

    // Root TAG_End.
    out.push(0);
    Ok(())
}

fn write_biome_container(
    out: &mut Vec<u8>,
    name: &str,
    palette: &[u16],
    data: Option<&[u64]>,
    biome_names: &[&str],
) {
    nbt_header(out, 10, name);
    nbt_header(out, 9, "palette");
    out.push(8);
    out.extend_from_slice(&(palette.len() as i32).to_be_bytes());
    for &id in palette {
        nbt_str_payload(out, biome_names[usize::from(id)]);
    }
    if let Some(words) = data {
        nbt_u64_long_array(out, "data", words);
    }
    out.push(0);
}

#[inline]
fn nbt_header(out: &mut Vec<u8>, tag_type: u8, name: &str) {
    out.push(tag_type);
    nbt_str_payload(out, name);
}

#[inline]
fn nbt_str_payload(out: &mut Vec<u8>, text: &str) {
    if text.bytes().all(|b| b != 0 && b < 0x80) {
        if let Ok(len) = u16::try_from(text.len()) {
            out.extend_from_slice(&len.to_be_bytes());
            out.extend_from_slice(text.as_bytes());
        } else {
            out.extend_from_slice(&0u16.to_be_bytes());
        }
        return;
    }
    let mut encoded = Vec::new();
    match glowberry_nbt::mutf8::encode_into(text, &mut encoded) {
        Ok(len) => {
            out.extend_from_slice(&len.to_be_bytes());
            out.extend_from_slice(&encoded);
        }
        Err(_) => out.extend_from_slice(&0u16.to_be_bytes()),
    }
}

#[inline]
fn nbt_byte(out: &mut Vec<u8>, name: &str, value: i8) {
    nbt_header(out, 1, name);
    out.push(value as u8);
}

#[inline]
fn nbt_int(out: &mut Vec<u8>, name: &str, value: i32) {
    nbt_header(out, 3, name);
    out.extend_from_slice(&value.to_be_bytes());
}

#[inline]
fn nbt_long(out: &mut Vec<u8>, name: &str, value: i64) {
    nbt_header(out, 4, name);
    out.extend_from_slice(&value.to_be_bytes());
}

#[inline]
fn nbt_str(out: &mut Vec<u8>, name: &str, value: &str) {
    nbt_header(out, 8, name);
    nbt_str_payload(out, value);
}

#[inline]
fn nbt_byte_array(out: &mut Vec<u8>, name: &str, bytes: &[u8]) {
    nbt_header(out, 7, name);
    out.extend_from_slice(&(bytes.len() as i32).to_be_bytes());
    out.extend_from_slice(bytes);
}

#[inline]
fn nbt_u64_long_array(out: &mut Vec<u8>, name: &str, words: &[u64]) {
    nbt_header(out, 12, name);
    out.extend_from_slice(&(words.len() as i32).to_be_bytes());
    out.reserve(words.len() * 8);
    for &w in words {
        out.extend_from_slice(&w.to_be_bytes());
    }
}

#[inline]
fn nbt_i64_long_array(out: &mut Vec<u8>, name: &str, words: &[i64]) {
    nbt_header(out, 12, name);
    out.extend_from_slice(&(words.len() as i32).to_be_bytes());
    out.reserve(words.len() * 8);
    for &w in words {
        out.extend_from_slice(&w.to_be_bytes());
    }
}

#[cfg(test)]
mod tests {
    use glowberry_data::block;

    use super::*;
    use crate::world::{
        chunk::{MIN_Y, SECTIONS},
        flat::FlatGenerator,
    };

    #[test]
    fn corrupt_ruin_coordinates_cannot_request_distant_chunks() {
        let root = ChunkPos { x: 31, z: -79 };
        let mut piece = Compound::new()
            .with("id", "minecraft:orp")
            .with("TPX", 30 * 16)
            .with("TPY", glowberry_structures::pieces::LAYOUT_Y)
            .with("TPZ", -79 * 16);
        assert_eq!(
            unsettled_ruin(root, &piece),
            Some(ChunkPos { x: 30, z: -79 })
        );
        piece.insert("TPX", i32::MIN);
        assert_eq!(unsettled_ruin(root, &piece), None);
    }

    #[test]
    fn block_entries_use_vanilla_forms() {
        assert_eq!(
            block_entry(block::STONE),
            BlockStateEntry::new("minecraft:stone")
        );
        let stairs: BlockState = "minecraft:oak_stairs[facing=east,half=top]"
            .parse()
            .unwrap();
        let entry = block_entry(stairs);
        assert_eq!(&*entry.name, "minecraft:oak_stairs");
        let properties = entry.properties.clone().unwrap();
        // Every property is written, not only the ones off their default.
        assert_eq!(properties.len(), 4);
        assert!(properties.contains(&("facing".into(), "east".into())));
        assert_eq!(block_state(&entry), Ok(stairs));

        let unknown = BlockStateEntry::new("somemod:widget");
        assert!(block_state(&unknown).is_err());
        let bad = BlockStateEntry {
            name: "minecraft:oak_stairs".into(),
            properties: Some(vec![("facing".into(), "up".into())]),
        };
        assert!(block_state(&bad).is_err());
    }

    #[test]
    fn short_dimension_heightmaps() {
        let height = Height::new(-32, 8);
        let mut chunk =
            FlatGenerator::plain("minecraft:plains", &[(block::STONE, 2)], height).generate();
        chunk.set_block(15, 95, 15, block::STONE);
        let pos = ChunkPos { x: 0, z: 0 };
        let mut bytes = Vec::new();
        save_bytes(pos, &chunk, None, 1, &mut bytes).unwrap();
        let data = ChunkData::from_bytes(&bytes).unwrap();
        assert_eq!(data, save(pos, &chunk, 1));
        for (_, words) in &data.heightmaps {
            assert_eq!(words.len(), 32);
            assert_eq!(words[0], 0x0202_0202_0202_0202);
            assert_eq!(words[31] as u64 >> 56, 128);
        }
        assert_eq!(load(data, height).unwrap().heightmaps, chunk.heightmaps);
    }

    #[test]
    fn generated_chunks_round_trip() {
        let mut chunk = FlatGenerator::classic().generate();
        chunk.set_block(
            3,
            10,
            4,
            "minecraft:oak_stairs[facing=east]".parse().unwrap(),
        );
        let pos = ChunkPos { x: -3, z: 7 };
        let data = save(pos, &chunk, 99);
        assert_eq!((data.x, data.z, data.y, data.last_update), (-3, 7, -4, 99));
        assert_eq!(&*data.status, "minecraft:full");
        // Vanilla's empty lists and structures are there for a new chunk.
        assert!(data.extra.contains("block_ticks"));
        assert_eq!(data.extra.list("PostProcessing").unwrap().len(), SECTIONS);

        let bytes = data.clone().to_bytes().unwrap();
        let loaded = load(ChunkData::from_bytes(&bytes).unwrap(), Height::OVERWORLD).unwrap();
        for (x, y, z) in [
            (0, MIN_Y, 0),
            (3, 10, 4),
            (5, MIN_Y + 3, 9),
            (5, MIN_Y + 4, 9),
        ] {
            assert_eq!(loaded.block(x, y, z), chunk.block(x, y, z));
        }
        assert!(
            !loaded.is_unsaved(99),
            "a chunk loaded from disk starts clean"
        );
        assert_eq!(loaded.heightmaps, chunk.heightmaps);
        // Saving the loaded chunk gives the same NBT, apart from what Glowberry
        // only fills in for new chunks.
        let again = save(pos, &loaded, 99);
        assert!(again.into_nbt() == data.into_nbt());
    }

    #[test]
    fn loaded_defaults_need_no_retained_data() {
        let pos = ChunkPos { x: 1, z: -2 };
        for height in [Height::OVERWORLD, Height::new(0, 16)] {
            let mut bytes = Vec::new();
            save_bytes(pos, &Chunk::empty_in(height), None, 99, &mut bytes).unwrap();
            let loaded = load(read_data(&bytes).unwrap(), height).unwrap();
            assert!(loaded.retained.is_none());
            let mut saved = Vec::new();
            save_bytes(pos, &loaded, None, 99, &mut saved).unwrap();
            assert_eq!(saved, bytes);
            assert_eq!(
                save(pos, &loaded, 99).extra.entries(),
                read_data(&bytes).unwrap().extra.entries()
            );
        }
    }

    #[test]
    fn near_defaults_keep_their_saved_data() {
        let pos = ChunkPos { x: 0, z: 0 };
        let mut original = save(pos, &Chunk::empty(), 99);
        original.extra = with_chunk_defaults(Compound::new(), SECTIONS);
        let check = |edit: fn(&mut ChunkData)| {
            let mut data = original.clone();
            edit(&mut data);
            let loaded = load(data.clone(), Height::OVERWORLD).unwrap();
            assert!(loaded.retained.is_some());
            crate::block_entity::save_into_extra(pos, &[], 99, &mut data.extra);
            ChunkTicks::save(None, pos, 99, &mut data.extra);
            assert_eq!(
                save(pos, &loaded, 99).to_bytes().unwrap(),
                data.to_bytes().unwrap()
            );
        };
        check(|d| {
            d.status = "minecraft:features".into();
            d.heightmaps.clear();
        });
        check(|d| d.heightmaps.push(("mod:map".into(), vec![7].into())));
        check(|d| {
            d.sections[0].extra.insert("mod:section", 1);
        });
        check(|d| {
            let mut outside = d.sections[0].clone();
            outside.y = 30;
            d.sections.push(outside);
        });
        check(|d| {
            d.extra.insert("mod:chunk", 1);
        });
        check(|d| {
            let post = d.extra.remove("PostProcessing").unwrap();
            d.extra.insert("PostProcessing", post);
        });
        check(|d| {
            let parts = d.extra.compound_mut("structures").unwrap();
            let starts = parts.remove("starts").unwrap();
            parts.insert("starts", starts);
        });
        check(|d| {
            d.extra
                .compound_mut("structures")
                .unwrap()
                .insert("References", Tag::list([]));
        });
        check(|d| {
            d.extra.insert("PostProcessing", Tag::list([]));
        });
        check(|d| {
            d.extra
                .insert("PostProcessing", vec![Tag::list([Tag::Short(1)]); SECTIONS]);
        });
        check(|d| {
            d.extra.insert(
                "PostProcessing",
                vec![Tag::IntArray(Box::default()); SECTIONS],
            );
        });
    }

    #[test]
    fn biome_fill_survives_missing_pack_and_restoration() {
        use crate::packs::tests::{Server, child};
        const RESTORE: &str = "GLOWBERRY_TEST_RESTORE_BIOME";
        let pos = ChunkPos { x: 0, z: 0 };
        let id = |name| biomes().id_of(name).unwrap() as u16;
        if let Some(file) = std::env::var_os(RESTORE) {
            glowberry_data::registries::extend([("worldgen/biome", "test:gone")]).unwrap();
            let bytes = std::fs::read(file).unwrap();
            let restored = load(read_data(&bytes).unwrap(), Height::OVERWORLD).unwrap();
            assert_eq!(restored.biome(0, 0, 0), id("minecraft:desert"));
            assert_eq!(restored.biome(1, 0, 0), id("test:gone"));
            return;
        }
        let server = Server::new("fill-missing");
        let mut world = super::super::World::open(&server.config()).unwrap();
        for name in ["minecraft:plains", "test:gone"] {
            let mut data = save(pos, &Chunk::empty(), 0);
            let section = data.sections.iter_mut().find(|s| s.y == 0).unwrap();
            section.biomes = Some(Paletted {
                palette: vec![name.into()],
                data: None,
            });
            let chunk = load(data, Height::OVERWORLD).unwrap();
            assert!(!chunk.dirty);
            world.chunks.insert(pos, Box::new(chunk));
            let at = BlockPos::new(0, 0, 0);
            assert_eq!(
                world.fill_biomes(pos, at, at, id("minecraft:desert"), |_| true),
                1
            );
            let chunk = world.loaded(pos).unwrap();
            assert!(chunk.dirty);
            let mut direct = Vec::new();
            save_bytes(pos, chunk, None, 1, &mut direct).unwrap();
            for bytes in [direct, save(pos, chunk, 1).to_bytes().unwrap()] {
                let again = load(read_data(&bytes).unwrap(), Height::OVERWORLD).unwrap();
                assert_eq!(again.biome(0, 0, 0), id("minecraft:desert"));
                assert_eq!(again.biome(1, 0, 0), id("minecraft:plains"));
                if name == "test:gone" {
                    let file = server.0.join("edited.nbt");
                    std::fs::write(&file, save(pos, &again, 2).to_bytes().unwrap()).unwrap();
                    child(RESTORE, file.to_str().unwrap());
                }
            }
        }
        world.shutdown();
    }

    #[test]
    fn missing_biome_preserves_mixed_palette_through_block_edits() {
        let pos = ChunkPos { x: 0, z: 0 };
        let mut data = save(pos, &Chunk::empty(), 0);
        let original = Paletted {
            palette: vec![
                "test:gone".into(),
                "minecraft:plains".into(),
                "minecraft:desert".into(),
            ],
            data: Some(vec![0x2424242424242424; 128].into_boxed_slice()),
        };
        data.sections
            .iter_mut()
            .find(|section| section.y == 0)
            .unwrap()
            .biomes = Some(original.clone());
        let mut chunk = load(data, Height::OVERWORLD).unwrap();
        let plains = biomes().id_of("minecraft:plains").unwrap() as u16;
        assert_eq!(chunk.biome(0, 0, 0), plains);
        assert_eq!(chunk.biome(1, 0, 0), plains);
        assert_eq!(
            chunk.biome(2, 0, 0),
            biomes().id_of("minecraft:desert").unwrap() as u16
        );
        chunk.set_block(1, 0, 0, block::GOLD_BLOCK);
        let mut direct = vec![];
        save_bytes(pos, &chunk, None, 2, &mut direct).unwrap();
        for bytes in [direct, save(pos, &chunk, 2).to_bytes().unwrap()] {
            let saved = read_data(&bytes).unwrap();
            assert_eq!(
                saved
                    .sections
                    .iter()
                    .find(|s| s.y == 0)
                    .unwrap()
                    .biomes
                    .as_ref(),
                Some(&original)
            );
        }
    }

    #[test]
    fn direct_save_bytes_matches_model_save() {
        let mut chunk = FlatGenerator::classic().generate();
        chunk.set_block(
            3,
            10,
            4,
            "minecraft:oak_stairs[facing=east,half=top]"
                .parse()
                .unwrap(),
        );
        chunk.set_block(1, 10, 2, block::CHEST);
        chunk.set_block_entity(
            LocalPos::from_block(BlockPos::new(1, 10, 2)).unwrap(),
            BlockEntityData::Storage(crate::block_entity::StorageBlockEntity::new(
                crate::block_entity::StorageKind::Chest,
            )),
        );
        ChunkTicks::generated(
            &mut chunk.ticks,
            super::super::scheduled::Kind::Fluid,
            LocalPos::from_block(BlockPos::new(2, 10, 2)).unwrap(),
            glowberry_data::FluidId::from_name("minecraft:water")
                .unwrap()
                .0,
        );
        set_structure_references(&mut chunk, "minecraft:village_plains", &[(1, -2), (3, 4)]);
        let pos = ChunkPos { x: -3, z: 7 };

        let mut direct = Vec::new();
        save_bytes(pos, &chunk, None, 99, &mut direct).unwrap();
        let expected = save(pos, &chunk, 99).to_bytes().unwrap();
        assert_eq!(
            ChunkData::from_bytes(&direct).unwrap(),
            ChunkData::from_bytes(&expected).unwrap()
        );

        // Partial generating chunk with worldgen heightmaps, noise biomes and post-processing.
        chunk.freeze_worldgen_heightmaps();
        let plains = biomes().id_of("minecraft:plains").unwrap() as u16;
        chunk.generation.as_mut().unwrap().noise_biomes = Some(vec![[plains; 64]; SECTIONS].into());
        chunk
            .generation
            .as_mut()
            .unwrap()
            .post_processing
            .push(LocalPos::from_block(BlockPos::new(5, 12, 6)).unwrap());
        for stage in [Stage::Terrain, Stage::Decorated] {
            save_bytes(pos, &chunk, Some(stage), 42, &mut direct).unwrap();
            let expected = save_generating(pos, &chunk, stage, 42).to_bytes().unwrap();
            assert_eq!(
                ChunkData::from_bytes(&direct).unwrap(),
                ChunkData::from_bytes(&expected).unwrap()
            );
        }
    }

    #[test]
    fn direct_load_bytes_matches_model_load() {
        let mut chunk = FlatGenerator::classic().generate();
        chunk.set_block(
            3,
            10,
            4,
            "minecraft:oak_stairs[facing=east,half=top]"
                .parse()
                .unwrap(),
        );
        chunk.set_block(1, 10, 2, block::CHEST);
        chunk.set_block_entity(
            LocalPos::from_block(BlockPos::new(1, 10, 2)).unwrap(),
            BlockEntityData::Storage(crate::block_entity::StorageBlockEntity::new(
                crate::block_entity::StorageKind::Chest,
            )),
        );
        ChunkTicks::generated(
            &mut chunk.ticks,
            super::super::scheduled::Kind::Fluid,
            LocalPos::from_block(BlockPos::new(2, 10, 2)).unwrap(),
            glowberry_data::FluidId::from_name("minecraft:water")
                .unwrap()
                .0,
        );
        let pos = ChunkPos { x: -3, z: 7 };

        let mut direct = Vec::new();
        save_bytes(pos, &chunk, None, 99, &mut direct).unwrap();
        let fast = try_load_bytes(&direct, Height::OVERWORLD)
            .expect("ordinary full chunk takes streaming load path");
        let slow = load(read_data(&direct).unwrap(), Height::OVERWORLD).unwrap();
        assert_eq!(
            save(pos, &fast, 99).to_bytes().unwrap(),
            save(pos, &slow, 99).to_bytes().unwrap()
        );
        assert!(fast.retained.is_none());
        assert_eq!(fast.block_entities.len(), slow.block_entities.len());
        assert_eq!(fast.ticks.is_some(), slow.ticks.is_some());

        // Near-default chunks with non-default order or extra keys must fall back cleanly.
        let mut extra = save(pos, &Chunk::empty(), 99);
        extra.extra = with_chunk_defaults(Compound::new(), SECTIONS);
        extra.extra.insert("mod:chunk", 1);
        assert!(try_load_bytes(&extra.to_bytes().unwrap(), Height::OVERWORLD).is_none());

        let mut reordered = save(pos, &Chunk::empty(), 99);
        reordered.extra = with_chunk_defaults(Compound::new(), SECTIONS);
        let post = reordered.extra.remove("PostProcessing").unwrap();
        reordered.extra.insert("PostProcessing", post);
        assert!(try_load_bytes(&reordered.to_bytes().unwrap(), Height::OVERWORLD).is_none());

        let mut with_refs = save(pos, &chunk, 99);
        with_refs.extra = with_chunk_defaults(Compound::new(), SECTIONS);
        if let Some(glowberry_nbt::Tag::Compound(structures)) = with_refs.extra.get_mut("structures")
            && let Some(glowberry_nbt::Tag::Compound(refs)) = structures.get_mut("References")
        {
            refs.insert("minecraft:village", glowberry_nbt::Tag::LongArray(vec![1].into()));
        }
        assert!(try_load_bytes(&with_refs.to_bytes().unwrap(), Height::OVERWORLD).is_none());
    }

    #[test]
    fn rejects_other_data_versions() {
        let mut data = save(ChunkPos { x: 0, z: 0 }, &Chunk::empty(), 0);
        data.data_version -= 1;
        let Err(message) = load(data, Height::OVERWORLD) else {
            panic!("loaded a chunk from another version")
        };
        assert!(message.contains("upgrade"));
    }

    /// What vanilla 26.4's `--forceUpgrade` makes of a finished chunk: its
    /// status says `noise_biomes`, sections carry `noise_biomes` instead of
    /// `biomes`, and `retrogen` asks to rerun `minecraft:biomes` to reach
    /// `target_status`.
    fn upgraded_with(
        pos: ChunkPos,
        chunk: &Chunk,
        target_status: &str,
        cells: &[[u16; 64]],
    ) -> ChunkData {
        let mut data = save(pos, chunk, 0);
        data.status = "minecraft:noise_biomes".into();
        data.retrogen = Some(Retrogen::Rerun {
            target_status: target_status.into(),
            statuses_to_rerun: vec!["minecraft:biomes".into()],
        });
        data.extra.insert(
            "blending_data",
            Compound::new()
                .with("min_section", -4i32)
                .with("max_section", 20i32),
        );
        for section in &mut data.sections {
            let index = i32::from(section.y) - (chunk.min_y() >> 4);
            if (0..cells.len() as i32).contains(&index) {
                let disk = palette::cells_to_disk(&cells[index as usize]);
                section.noise_biomes = Some(Paletted {
                    palette: biome_names(disk.palette),
                    data: longs(disk.data),
                });
                section.biomes = None;
            }
        }
        data
    }

    fn upgraded() -> ChunkData {
        let plains = biomes().id_of("minecraft:plains").unwrap() as u16;
        upgraded_with(
            ChunkPos { x: 0, z: 0 },
            &Chunk::empty(),
            FULL,
            &vec![[plains; 64]; SECTIONS],
        )
    }

    #[test]
    fn converts_hand_built_retrogen_chunk_and_samples_neighbours() {
        let registry = biomes();
        let plains = registry.id_of("minecraft:plains").unwrap() as u16;
        let desert = registry.id_of("minecraft:desert").unwrap() as u16;
        let savanna = registry.id_of("minecraft:savanna").unwrap() as u16;
        let taiga = registry.id_of("minecraft:taiga").unwrap() as u16;
        let jungle = registry.id_of("minecraft:jungle").unwrap() as u16;

        let pos = ChunkPos { x: 0, z: 0 };
        let mut original_chunk = FlatGenerator::classic().generate();
        original_chunk.set_block(
            3,
            10,
            4,
            "minecraft:oak_stairs[facing=east,half=top]"
                .parse()
                .unwrap(),
        );
        original_chunk.set_block(1, 10, 2, block::CHEST);
        original_chunk.set_block_entity(
            LocalPos::from_block(BlockPos::new(1, 10, 2)).unwrap(),
            BlockEntityData::Storage(crate::block_entity::StorageBlockEntity::new(
                crate::block_entity::StorageKind::Chest,
            )),
        );
        ChunkTicks::generated(
            &mut original_chunk.ticks,
            super::super::scheduled::Kind::Fluid,
            LocalPos::from_block(BlockPos::new(2, 10, 2)).unwrap(),
            glowberry_data::FluidId::from_name("minecraft:water")
                .unwrap()
                .0,
        );
        set_structure_references(
            &mut original_chunk,
            "minecraft:village_plains",
            &[(1, -2), (3, 4)],
        );
        original_chunk.inhabited_time = 1234;

        let mut self_cells = vec![[plains; 64]; SECTIONS];
        self_cells[4][0] = taiga; // section Y = 0, cell (0,0,0)
        let upgraded = upgraded_with(pos, &original_chunk, FULL, &self_cells);

        // East neighbour (1, 0): still retrogen with noise_biomes = desert.
        let east_data = upgraded_with(
            ChunkPos { x: 1, z: 0 },
            &Chunk::empty(),
            FULL,
            &vec![[desert; 64]; SECTIONS],
        );

        // West neighbour (-1, 0): already converted full chunk (no noise_biomes),
        // with savanna at the (0,0,0) corner of each 4x4x4 cell and jungle elsewhere.
        // Vanilla samples (0,0,0) of each quart cell from a converted neighbour.
        let mut west_chunk = Chunk::empty();
        for section in &mut west_chunk.sections {
            let mut entries = Box::new([jungle; 4096]);
            for ly in (0..16).step_by(4) {
                for lz in (0..16).step_by(4) {
                    for lx in (0..16).step_by(4) {
                        entries[palette::section_index(lx, ly, lz)] = savanna;
                    }
                }
            }
            section.biomes = Biomes::from_entries(&entries);
        }
        let west_bytes = save(ChunkPos { x: -1, z: 0 }, &west_chunk, 0)
            .to_bytes()
            .unwrap();

        let mut borders = NeighbourBorders::new(Height::OVERWORLD);
        borders.fill_from_bytes(1, 0, &east_data.to_bytes().unwrap());
        borders.fill_from_bytes(-1, 0, &west_bytes);

        let zoom_seed = glowberry_terrain::zoom_seed(42);
        let converted =
            load_converting(upgraded.clone(), Height::OVERWORLD, zoom_seed, &borders).unwrap();

        assert!(matches!(status(&converted), Status::Full));
        assert!(converted.is_unsaved(99), "converted retrogen starts dirty");
        assert_eq!(converted.inhabited_time, 1234);
        assert_eq!(
            converted.block(3, 10, 4),
            "minecraft:oak_stairs[facing=east,half=top]"
                .parse()
                .unwrap()
        );
        assert_eq!(converted.block_entities.len(), 1);
        assert!(converted.ticks.is_some());
        assert_eq!(converted.heightmaps, original_chunk.heightmaps);

        // Check every block biome in section Y = 0 against zoom_section directly.
        // Missing north/south neighbours self-clamp to the chunk's own cells.
        let expected_y0 = glowberry_terrain::zoom_section(zoom_seed, [0, 0, 0], |[qx, qy, qz]| {
            let qy = qy.clamp(-16, 79);
            match (qx >> 2, qz >> 2) {
                (1, 0) => desert,
                (-1, 0) => savanna,
                _ => {
                    let clx = qx.clamp(0, 3);
                    let clz = qz.clamp(0, 3);
                    self_cells[((qy >> 2) + 4) as usize]
                        [(((qy & 3) << 4) | (clz << 2) | clx) as usize]
                }
            }
        });
        let expected_y0 = match expected_y0 {
            glowberry_terrain::BlockBiomes::Uniform(b) => Biomes::Uniform(b),
            glowberry_terrain::BlockBiomes::Mixed(b) => Biomes::from_entries(&b),
        };
        for i in 0..4096 {
            assert_eq!(
                converted.sections[4].biomes.get(i),
                expected_y0.get(i),
                "section Y=0 block {i}"
            );
        }

        // Saving writes vanilla 26.4's finished form: full, no retrogen,
        // no noise_biomes, biomes present, blending_data and extras preserved.
        let saved = save(pos, &converted, 99);
        assert_eq!(&*saved.status, FULL);
        assert!(saved.retrogen.is_none());
        assert!(saved.extra.compound("blending_data").is_some());
        assert_eq!(
            saved.extra.compound("structures"),
            upgraded.extra.compound("structures")
        );
        assert!(saved.sections.iter().all(|s| s.noise_biomes.is_none()));
        assert!(
            saved
                .sections
                .iter()
                .filter(|s| (-4..20).contains(&s.y))
                .all(|s| s.biomes.is_some())
        );

        // Reloads cleanly through normal load() and save_bytes() matches save().
        let reloaded = load(saved.clone(), Height::OVERWORLD).unwrap();
        assert!(!reloaded.is_unsaved(99));
        let mut direct = Vec::new();
        save_bytes(pos, &converted, None, 99, &mut direct).unwrap();
        assert_eq!(
            ChunkData::from_bytes(&direct).unwrap(),
            ChunkData::from_bytes(&saved.to_bytes().unwrap()).unwrap()
        );
    }

    #[test]
    fn converts_partial_retrogen_statuses() {
        let plains = biomes().id_of("minecraft:plains").unwrap() as u16;
        let cells = vec![[plains; 64]; SECTIONS];
        let zoom_seed = glowberry_terrain::zoom_seed(42);
        let empty = NeighbourBorders::new(Height::OVERWORLD);

        let terrain_data = upgraded_with(
            ChunkPos { x: 0, z: 0 },
            &Chunk::empty(),
            "minecraft:terrain",
            &cells,
        );
        let terrain_chunk =
            load_converting(terrain_data, Height::OVERWORLD, zoom_seed, &empty).unwrap();
        assert!(matches!(
            status(&terrain_chunk),
            Status::Generating(Stage::Terrain)
        ));
        let saved_terrain = save(ChunkPos { x: 0, z: 0 }, &terrain_chunk, 0);
        assert_eq!(&*saved_terrain.status, "minecraft:terrain");
        assert!(saved_terrain.retrogen.is_none());
        assert!(
            saved_terrain
                .sections
                .iter()
                .filter(|s| (-4..20).contains(&s.y))
                .all(|s| s.noise_biomes.is_some() && s.biomes.is_some())
        );

        let light_data = upgraded_with(
            ChunkPos { x: 0, z: 0 },
            &Chunk::empty(),
            "minecraft:initialize_light",
            &cells,
        );
        let light_chunk =
            load_converting(light_data, Height::OVERWORLD, zoom_seed, &empty).unwrap();
        assert!(matches!(
            status(&light_chunk),
            Status::Generating(Stage::Decorated)
        ));
        let saved_light = save(ChunkPos { x: 0, z: 0 }, &light_chunk, 0);
        assert_eq!(&*saved_light.status, "minecraft:initialize_light");
        assert!(saved_light.retrogen.is_none());
        assert!(
            saved_light
                .sections
                .iter()
                .filter(|s| (-4..20).contains(&s.y))
                .all(|s| s.biomes.is_some())
        );
    }

    #[test]
    fn converts_jigsaw_piece_bounds_and_strips_redundant_start_id() {
        let plains = biomes().id_of("minecraft:plains").unwrap() as u16;
        let cells = vec![[plains; 64]; SECTIONS];
        let mut data = upgraded_with(ChunkPos { x: 5, z: 12 }, &Chunk::empty(), FULL, &cells);

        let single = |loc: &str, proj: &str, etype: &str| {
            Compound::new()
                .with("element_type", etype)
                .with("location", loc)
                .with("projection", proj)
                .with("processors", "minecraft:empty")
        };
        let jigsaw = |origin: [i32; 3], rot: &str, bb: [i32; 6], element: Compound| {
            Tag::compound(
                Compound::new()
                    .with("id", "minecraft:jigsaw")
                    .with("PosX", origin[0])
                    .with("PosY", origin[1])
                    .with("PosZ", origin[2])
                    .with("rotation", rot)
                    .with("BB", Tag::int_array(bb.to_vec()))
                    .with("pool_element", element),
            )
        };

        // 0: village street (size [13, 2, 11]) with inflated 26.3 maxY=83 -> 71.
        let street = jigsaw(
            [64, 70, 167],
            "NONE",
            [64, 70, 167, 76, 83, 177],
            single(
                "minecraft:village/plains/streets/straight_03",
                "terrain_matching",
                "minecraft:legacy_single_pool_element",
            ),
        );
        // 1: pillager outpost plate (size [16, 4, 32], terrain_matching) -> maxY=73, not 71.
        let plate = jigsaw(
            [100, 70, 200],
            "NONE",
            [100, 70, 200, 115, 99, 231],
            single(
                "minecraft:pillager_outpost/feature_plate",
                "terrain_matching",
                "minecraft:legacy_single_pool_element",
            ),
        );
        // 2: rigid piece (plains_meeting_point_2, size [8, 5, 15]) stays at template bounds.
        let rigid = jigsaw(
            [73, 69, 178],
            "NONE",
            [73, 69, 178, 80, 73, 192],
            single(
                "minecraft:village/plains/town_centers/plains_meeting_point_2",
                "rigid",
                "minecraft:legacy_single_pool_element",
            ),
        );
        // 3: feature_pool_element collapses to [origin, origin].
        let feature = jigsaw(
            [83, 71, 185],
            "CLOCKWISE_90",
            [83, 71, 185, 83, 78, 185],
            Compound::new()
                .with("element_type", "minecraft:feature_pool_element")
                .with("feature", "minecraft:pile_hay")
                .with("projection", "rigid"),
        );
        // 4: list_pool_element joins its children's bounds.
        let watchtower = jigsaw(
            [10, 64, 20],
            "NONE",
            [10, 64, 20, 20, 99, 30],
            Compound::new()
                .with("element_type", "minecraft:list_pool_element")
                .with("projection", "rigid")
                .with(
                    "elements",
                    Tag::list(vec![
                        Tag::compound(single(
                            "minecraft:pillager_outpost/watchtower",
                            "rigid",
                            "minecraft:legacy_single_pool_element",
                        )),
                        Tag::compound(single(
                            "minecraft:pillager_outpost/watchtower_overgrown",
                            "rigid",
                            "minecraft:legacy_single_pool_element",
                        )),
                    ]),
                ),
        );
        // 5: non-jigsaw piece keeps its BB untouched.
        let portal = Tag::compound(
            Compound::new()
                .with("id", "minecraft:rupo")
                .with("BB", Tag::int_array(vec![1, 2, 3, 4, 50, 6])),
        );
        // 6: unknown custom template keeps its BB untouched.
        let custom = jigsaw(
            [0, 64, 0],
            "NONE",
            [0, 64, 0, 5, 90, 5],
            single(
                "custom:unknown_template",
                "terrain_matching",
                "minecraft:single_pool_element",
            ),
        );

        let starts = Compound::new()
            .with(
                "minecraft:village_plains",
                Compound::new()
                    .with("id", "minecraft:village_plains")
                    .with("ChunkX", 5i32)
                    .with("ChunkZ", 12i32)
                    .with(
                        "Children",
                        Tag::list(vec![
                            street, plate, rigid, feature, watchtower, portal, custom,
                        ]),
                    ),
            )
            .with(
                "minecraft:ruined_portal",
                Compound::new().with("id", "INVALID"),
            );
        data.extra.insert(
            "structures",
            Compound::new()
                .with("starts", starts)
                .with("References", Compound::new()),
        );

        let empty = NeighbourBorders::new(Height::OVERWORLD);
        let converted = load_converting(data, Height::OVERWORLD, 0, &empty).unwrap();
        let saved = save(ChunkPos { x: 5, z: 12 }, &converted, 0);
        let starts = saved
            .extra
            .compound("structures")
            .unwrap()
            .compound("starts")
            .unwrap();
        let village = starts.compound("minecraft:village_plains").unwrap();
        assert!(village.get("id").is_none(), "redundant start id dropped");
        assert_eq!(
            starts
                .compound("minecraft:ruined_portal")
                .unwrap()
                .str("id"),
            Some("INVALID")
        );

        let bbs: Vec<&[i32]> = village
            .compound_list("Children")
            .unwrap()
            .map(|c| c.int_array("BB").unwrap())
            .collect();
        assert_eq!(bbs[0], &[64, 70, 167, 76, 71, 177]);
        assert_eq!(bbs[1], &[100, 70, 200, 115, 73, 231]);
        assert_eq!(bbs[2], &[73, 69, 178, 80, 73, 192]);
        assert_eq!(bbs[3], &[83, 71, 185, 83, 71, 185]);
        let tower_bounds =
            glowberry_structures::template::find("minecraft:pillager_outpost/watchtower")
                .unwrap()
                .get()
                .bounds(
                    [10, 64, 20],
                    glowberry_structures::transform::Rotation::None,
                    [0; 2],
                )
                .joined(
                    glowberry_structures::template::find(
                        "minecraft:pillager_outpost/watchtower_overgrown",
                    )
                    .unwrap()
                    .get()
                    .bounds(
                        [10, 64, 20],
                        glowberry_structures::transform::Rotation::None,
                        [0; 2],
                    ),
                );
        assert_eq!(
            bbs[4],
            &[
                tower_bounds.min[0],
                tower_bounds.min[1],
                tower_bounds.min[2],
                tower_bounds.max[0],
                tower_bounds.max[1],
                tower_bounds.max[2],
            ]
        );
        assert_eq!(bbs[5], &[1, 2, 3, 4, 50, 6]);
        assert_eq!(bbs[6], &[0, 64, 0, 5, 90, 5]);
    }

    #[test]
    fn recomputes_jigsaw_bounds_on_plain_load_and_stays_clean_when_matching() {
        let street = |bb: [i32; 6]| {
            Tag::compound(
                Compound::new()
                    .with("id", "minecraft:jigsaw")
                    .with("PosX", 64i32)
                    .with("PosY", 70i32)
                    .with("PosZ", 167i32)
                    .with("rotation", "NONE")
                    .with("BB", Tag::int_array(bb.to_vec()))
                    .with(
                        "pool_element",
                        Compound::new()
                            .with("element_type", "minecraft:legacy_single_pool_element")
                            .with("location", "minecraft:village/plains/streets/straight_03")
                            .with("projection", "terrain_matching")
                            .with("processors", "minecraft:empty"),
                    ),
            )
        };
        let make_starts = |bb: [i32; 6], with_id: bool| {
            let mut village = Compound::new()
                .with("ChunkX", 5i32)
                .with("ChunkZ", 12i32)
                .with("Children", Tag::list(vec![street(bb)]));
            if with_id {
                village.insert("id", "minecraft:village_plains");
            }
            Compound::new()
                .with(
                    "starts",
                    Compound::new()
                        .with("minecraft:village_plains", village)
                        .with(
                            "minecraft:ruined_portal",
                            Compound::new().with("id", "INVALID"),
                        ),
                )
                .with("References", Compound::new())
        };

        // Non-retrogen full chunk with stale box and redundant id: rewritten and dirty.
        let mut full_data = save(ChunkPos { x: 5, z: 12 }, &Chunk::empty(), 0);
        full_data
            .extra
            .insert("structures", make_starts([64, 70, 167, 76, 83, 177], true));
        let loaded = load(full_data, Height::OVERWORLD).unwrap();
        assert!(
            loaded.dirty,
            "rewriting stale jigsaw bounds marks chunk dirty"
        );
        let saved = save(ChunkPos { x: 5, z: 12 }, &loaded, 0);
        let starts = saved
            .extra
            .compound("structures")
            .unwrap()
            .compound("starts")
            .unwrap();
        let village = starts.compound("minecraft:village_plains").unwrap();
        assert!(village.get("id").is_none());
        assert_eq!(
            starts
                .compound("minecraft:ruined_portal")
                .unwrap()
                .str("id"),
            Some("INVALID")
        );
        let bb = village
            .compound_list("Children")
            .unwrap()
            .next()
            .unwrap()
            .int_array("BB")
            .unwrap();
        assert_eq!(bb, &[64, 70, 167, 76, 71, 177]);

        // Reloading the already-rewritten full chunk must stay clean.
        let reloaded = load(saved, Height::OVERWORLD).unwrap();
        assert!(
            !reloaded.dirty,
            "matching jigsaw bounds must not mark chunk dirty"
        );

        // Non-retrogen structure_starts chunk with stale box: rewritten and early.
        let mut early_data = ChunkData {
            data_version: WORLD_VERSION,
            x: 5,
            z: 12,
            y: MIN_Y >> 4,
            status: "minecraft:structure_starts".into(),
            retrogen: None,
            last_update: 0,
            inhabited_time: 0,
            light_on: false,
            heightmaps: Vec::new(),
            sections: Vec::new(),
            extra: new_chunk_extra(SECTIONS),
        };
        early_data
            .extra
            .insert("structures", make_starts([64, 70, 167, 76, 83, 177], false));
        let early = load(early_data, Height::OVERWORLD).unwrap();
        assert!(matches!(status(&early), Status::Early));
        assert!(early.dirty);
        let early_bb = structure_start(&early, "minecraft:village_plains")
            .unwrap()
            .compound_list("Children")
            .unwrap()
            .next()
            .unwrap()
            .int_array("BB")
            .unwrap();
        assert_eq!(early_bb, &[64, 70, 167, 76, 71, 177]);
    }

    #[test]
    fn refuses_unsupported_retrogen_and_keeps_early_chunks() {
        let empty = NeighbourBorders::new(Height::OVERWORLD);
        // Calling plain load() without zoom context refuses retrogen.
        assert!(load(upgraded(), Height::OVERWORLD).is_err());

        // Unsupported statuses_to_rerun is refused by both read_data and load_converting.
        let mut wrong_rerun = upgraded();
        wrong_rerun.retrogen = Some(Retrogen::Rerun {
            target_status: FULL.into(),
            statuses_to_rerun: vec!["minecraft:terrain".into()],
        });
        assert!(read_data(&wrong_rerun.clone().to_bytes().unwrap()).is_err());
        assert!(load_converting(wrong_rerun, Height::OVERWORLD, 0, &empty).is_err());

        // Unknown retrogen tag is refused.
        let mut unknown = upgraded();
        unknown.retrogen = Some(Retrogen::Unknown(Tag::Int(1)));
        assert!(read_data(&unknown.clone().to_bytes().unwrap()).is_err());
        assert!(load_converting(unknown, Height::OVERWORLD, 0, &empty).is_err());

        // Wrong source status with retrogen is refused.
        let mut wrong_status = upgraded();
        wrong_status.status = FULL.into();
        assert!(load_converting(wrong_status, Height::OVERWORLD, 0, &empty).is_err());

        // below_zero_retrogen is refused.
        let mut below_zero = upgraded();
        below_zero
            .extra
            .insert("below_zero_retrogen", Compound::new());
        assert!(read_data(&below_zero.clone().to_bytes().unwrap()).is_err());
        assert!(load_converting(below_zero, Height::OVERWORLD, 0, &empty).is_err());

        // Corrupt biome name in noise_biomes fails conversion cleanly.
        let mut bad_biome = upgraded();
        bad_biome.sections[0].noise_biomes = Some(Paletted {
            palette: vec!["minecraft:not_a_real_biome".into()],
            data: None,
        });
        assert!(load_converting(bad_biome, Height::OVERWORLD, 0, &empty).is_err());

        // Without retrogen, status `noise_biomes` means an ordinary early chunk.
        let mut early = upgraded();
        early.retrogen = None;
        let chunk = load(early, Height::OVERWORLD).unwrap();
        assert!(matches!(status(&chunk), Status::Early));
    }

    #[test]
    fn fast_status_peek_matches_read_data() {
        let plains = biomes().id_of("minecraft:plains").unwrap() as u16;
        let cells = vec![[plains; 64]; SECTIONS];

        let full = save(ChunkPos { x: 0, z: 0 }, &Chunk::empty(), 0)
            .to_bytes()
            .unwrap();
        assert!(matches!(read_status(&full), Ok(Status::Full)));

        let rg_full = upgraded_with(ChunkPos { x: 0, z: 0 }, &Chunk::empty(), FULL, &cells)
            .to_bytes()
            .unwrap();
        assert!(matches!(read_status(&rg_full), Ok(Status::Full)));

        let rg_terrain = upgraded_with(
            ChunkPos { x: 0, z: 0 },
            &Chunk::empty(),
            "minecraft:terrain",
            &cells,
        )
        .to_bytes()
        .unwrap();
        assert!(matches!(
            read_status(&rg_terrain),
            Ok(Status::Generating(Stage::Terrain))
        ));

        let mut early = upgraded();
        early.retrogen = None;
        assert!(matches!(
            read_status(&early.to_bytes().unwrap()),
            Ok(Status::Early)
        ));

        let mut below_zero = upgraded();
        below_zero
            .extra
            .insert("below_zero_retrogen", Compound::new());
        assert!(read_status(&below_zero.to_bytes().unwrap()).is_err());

        let mut wrong_rerun = upgraded();
        wrong_rerun.retrogen = Some(Retrogen::Rerun {
            target_status: FULL.into(),
            statuses_to_rerun: vec!["minecraft:terrain".into()],
        });
        assert!(read_status(&wrong_rerun.to_bytes().unwrap()).is_err());

        let mut odd_retrogen = upgraded().into_nbt();
        if let Some(Tag::Compound(rg)) = odd_retrogen.get_mut("retrogen") {
            rg.insert("extra_key", 1i32);
        }
        let odd_bytes = glowberry_nbt::to_disk_bytes("", &Tag::compound(odd_retrogen)).unwrap();
        assert!(read_status(&odd_bytes).is_err());

        let mut wrong_ver = save(ChunkPos { x: 0, z: 0 }, &Chunk::empty(), 0).into_nbt();
        wrong_ver.insert("DataVersion", WORLD_VERSION - 1);
        let wrong_ver_bytes = glowberry_nbt::to_disk_bytes("", &Tag::compound(wrong_ver)).unwrap();
        let Err(err) = read_status(&wrong_ver_bytes) else {
            panic!("expected wrong version error");
        };
        assert!(err.contains("--forceUpgrade"), "{err}");
    }

    /// Converts every retrogen chunk of an upgraded vanilla 26.4 world
    /// (`<dir>/upgraded`, or `GLOWBERRY_UPGRADE_INPUT`) and compares blocks,
    /// block entities, heightmaps, light, structures, ticks, extras and biomes
    /// against vanilla 26.4's own resaved copy (`<dir>/resaved`, or
    /// `GLOWBERRY_UPGRADE_REF`). Needs `GLOWBERRY_UPGRADE_WORLD` produced by
    /// `tools/chunk-probe/upgrade.sh`.
    #[test]
    fn upgraded_vanilla_world_matches_resaved() {
        let Some(root) = std::env::var_os("GLOWBERRY_UPGRADE_WORLD") else {
            eprintln!("GLOWBERRY_UPGRADE_WORLD is not set, skipping");
            return;
        };
        let root = std::path::PathBuf::from(root);
        let input_name =
            std::env::var("GLOWBERRY_UPGRADE_INPUT").unwrap_or_else(|_| "upgraded".into());
        let ref_name = std::env::var("GLOWBERRY_UPGRADE_REF").unwrap_or_else(|_| "resaved".into());
        let upgraded_dir = root.join(&input_name);
        let resaved_dir = root.join(&ref_name);
        let settings = glowberry_anvil::WorldGenSettings::read(&upgraded_dir)
            .unwrap()
            .expect("upgraded world has world_gen_settings.dat");
        let seed = settings.seed().expect("world seed");
        let zoom_seed = glowberry_terrain::zoom_seed(seed);

        // Vanilla can reorder `structures.References` long arrays on resave;
        // their element order carries no meaning.
        let normalise_structures = |tag: Option<&Tag>| -> Option<Tag> {
            let mut tag = tag?.clone();
            if let Tag::Compound(structures) = &mut tag
                && let Some(refs) = structures.compound_mut("References")
            {
                for (_, entry) in refs.iter_mut() {
                    if let Tag::LongArray(longs) = entry {
                        longs.sort_unstable();
                    }
                }
            }
            Some(tag)
        };

        let dimensions = [
            ("overworld", super::super::Dimension::Overworld.height()),
            ("the_nether", super::super::Dimension::Nether.height()),
            ("the_end", super::super::Dimension::End.height()),
        ];
        let mut total_chunks = 0usize;
        let mut total_blocks = 0usize;
        let mut total_full_neighbour_edge = 0usize;
        // Converted full overworld chunks with their block-entity counts, used
        // to pick an end-to-end chunk from the snapshot without hardcoding one.
        let mut full_overworld: Vec<(ChunkPos, usize)> = Vec::new();
        // An upgraded overworld chunk whose saved jigsaw starts differ from
        // vanilla 26.4's resaved copy (e.g. stale 26.3 terrain_matching boxes).
        let mut stale_jigsaw: Option<(ChunkPos, Compound, Compound)> = None;

        for (dim, height) in dimensions {
            let up_regions = upgraded_dir.join(format!("dimensions/minecraft/{dim}/region"));
            let re_regions = resaved_dir.join(format!("dimensions/minecraft/{dim}/region"));
            if !up_regions.exists() || !re_regions.exists() {
                continue;
            }
            let mut up_chunks = std::collections::HashMap::new();
            let mut re_chunks = std::collections::HashMap::new();
            for (dir, map) in [(&up_regions, &mut up_chunks), (&re_regions, &mut re_chunks)] {
                for entry in std::fs::read_dir(dir).unwrap() {
                    let path = entry.unwrap().path();
                    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                        continue;
                    };
                    let mut parts = name.split('.');
                    if parts.next() != Some("r") {
                        continue;
                    }
                    let (Some(rx), Some(rz)) = (
                        parts.next().and_then(|s| s.parse::<i32>().ok()),
                        parts.next().and_then(|s| s.parse::<i32>().ok()),
                    ) else {
                        continue;
                    };
                    let Some(file) = glowberry_anvil::RegionFile::open(&path, false).unwrap()
                    else {
                        continue;
                    };
                    for i in 0..1024 {
                        let (x, z) = (rx * 32 + i % 32, rz * 32 + i / 32);
                        if let Some(bytes) = file.read(x, z).unwrap() {
                            map.insert((x, z), bytes);
                        }
                    }
                }
            }

            let mut dim_chunks = 0usize;
            let mut sorted: Vec<(i32, i32)> = up_chunks.keys().copied().collect();
            sorted.sort_unstable();
            for (x, z) in sorted {
                let Ok(up_data) = read_data(&up_chunks[&(x, z)]) else {
                    // Vanilla's --forceUpgrade can leave an untouched outer
                    // `structure_starts` chunk at the old DataVersion.
                    continue;
                };
                let Some(target) = retrogen_target(&up_data).unwrap().map(str::to_owned) else {
                    continue;
                };
                let Some(re_bytes) = re_chunks.get(&(x, z)) else {
                    continue;
                };
                let re_data = read_data(re_bytes).unwrap();
                // Skip chunks vanilla advanced to a later generation stage while resaving.
                if re_data.retrogen.is_some() || *re_data.status != target {
                    continue;
                }

                if dim == "overworld"
                    && stale_jigsaw.is_none()
                    && let Some(up_starts) = up_data
                        .extra
                        .compound("structures")
                        .and_then(|s| s.compound("starts"))
                    && let Some(re_starts) = re_data
                        .extra
                        .compound("structures")
                        .and_then(|s| s.compound("starts"))
                    && up_starts != re_starts
                {
                    stale_jigsaw = Some((ChunkPos { x, z }, up_starts.clone(), re_starts.clone()));
                }

                // Convert using upgraded neighbours (the exact production path).
                let mut borders = NeighbourBorders::new(height);
                for dz in -1..=1 {
                    for dx in -1..=1 {
                        if (dx, dz) == (0, 0) {
                            continue;
                        }
                        if let Some(bytes) = up_chunks.get(&(x + dx, z + dz)) {
                            borders.fill_from_bytes(dx, dz, bytes);
                        }
                    }
                }
                let converted = load_converting(up_data, height, zoom_seed, &borders).unwrap();
                let saved = save(ChunkPos { x, z }, &converted, re_data.last_update);
                let vanilla = load(re_data.clone(), height).unwrap();
                let vanilla_saved = save(ChunkPos { x, z }, &vanilla, re_data.last_update);

                assert_eq!(saved.status, re_data.status, "{dim} ({x}, {z}) status");
                assert!(saved.retrogen.is_none(), "{dim} ({x}, {z}) retrogen");
                assert_eq!(saved.y, re_data.y, "{dim} ({x}, {z}) y");
                assert_eq!(
                    saved.light_on, re_data.light_on,
                    "{dim} ({x}, {z}) light_on"
                );
                assert_eq!(
                    saved.inhabited_time, re_data.inhabited_time,
                    "{dim} ({x}, {z}) inhabited_time"
                );
                let neighbour_decorated = (-1..=1).any(|dz| {
                    (-1..=1).any(|dx| {
                        (dx, dz) != (0, 0)
                            && !up_chunks.contains_key(&(x + dx, z + dz))
                            && re_chunks.get(&(x + dx, z + dz)).is_some_and(|b| {
                                matches!(
                                    read_status(b),
                                    Ok(Status::Full | Status::Generating(Stage::Decorated))
                                )
                            })
                    })
                });
                if target == FULL && !neighbour_decorated {
                    assert_eq!(
                        saved.extra.get("blending_data"),
                        re_data.extra.get("blending_data"),
                        "{dim} ({x}, {z}) blending_data"
                    );
                }
                assert_eq!(
                    saved.extra.get("block_entities"),
                    vanilla_saved.extra.get("block_entities"),
                    "{dim} ({x}, {z}) block_entities"
                );
                assert_eq!(
                    saved.extra.get("block_ticks"),
                    vanilla_saved.extra.get("block_ticks"),
                    "{dim} ({x}, {z}) block_ticks"
                );
                assert_eq!(
                    saved.extra.get("fluid_ticks"),
                    vanilla_saved.extra.get("fluid_ticks"),
                    "{dim} ({x}, {z}) fluid_ticks"
                );
                assert_eq!(
                    normalise_structures(saved.extra.get("structures")),
                    normalise_structures(vanilla_saved.extra.get("structures")),
                    "{dim} ({x}, {z}) structures"
                );
                if !neighbour_decorated {
                    assert_eq!(
                        converted.heightmaps, vanilla.heightmaps,
                        "{dim} ({x}, {z}) heightmaps"
                    );
                }

                // Blocks, light, and noise_biomes presence match vanilla section for section.
                for (sy_idx, (ours, theirs)) in
                    converted.sections.iter().zip(&vanilla.sections).enumerate()
                {
                    let sy = (height.min_y >> 4) + sy_idx as i32;
                    if !neighbour_decorated {
                        for i in 0..4096 {
                            assert_eq!(
                                ours.blocks.get(i),
                                theirs.blocks.get(i),
                                "{dim} ({x}, {z}) section {sy} block {i}"
                            );
                        }
                    }
                    // Finished LevelChunks drop noise_biomes and terrain chunks keep them.
                    // Vanilla's outer-ring ProtoChunks (which keep *_WG heightmaps) and
                    // intermediate light statuses vary with the ticket level reached.
                    let saved_sec = saved.sections.iter().find(|s| i32::from(s.y) == sy);
                    let re_sec = re_data.sections.iter().find(|s| i32::from(s.y) == sy);
                    let is_outer_proto = re_data.heightmaps.iter().any(|(k, _)| k.ends_with("_WG"));
                    if (target == FULL && !is_outer_proto) || target == "minecraft:terrain" {
                        assert_eq!(
                            saved_sec.and_then(|s| s.noise_biomes.as_ref()).is_some(),
                            re_sec.and_then(|s| s.noise_biomes.as_ref()).is_some(),
                            "{dim} ({x}, {z}) section {sy} noise_biomes presence"
                        );
                    }
                }
                if target == FULL {
                    assert!(
                        re_data.light_on,
                        "{dim} ({x}, {z}) full chunk should be lit"
                    );
                }
                if re_data.light_on && !neighbour_decorated {
                    for li in 0..height.light_sections() {
                        let sy = lowest_light_y(height) + li as i32;
                        let saved_sec = saved.sections.iter().find(|s| i32::from(s.y) == sy);
                        let re_sec = re_data.sections.iter().find(|s| i32::from(s.y) == sy);
                        assert_eq!(
                            saved_sec.and_then(|s| s.block_light.as_ref()),
                            re_sec.and_then(|s| s.block_light.as_ref()),
                            "{dim} ({x}, {z}) section {sy} BlockLight"
                        );
                    }
                    if height.sky {
                        for y in height.min_y..height.min_y + height.sections as i32 * 16 {
                            for lz in 0..16 {
                                for lx in 0..16 {
                                    assert_eq!(
                                        converted.light.level(Channel::Sky, lx, y, lz),
                                        vanilla.light.level(Channel::Sky, lx, y, lz),
                                        "{dim} ({x}, {z}) SkyLight at ({lx}, {y}, {lz})"
                                    );
                                }
                            }
                        }
                    }
                }

                // Compare every block biome. On chunk borders where vanilla
                // converted a neighbour to full before this chunk ran `biomes`,
                // vanilla sampled that neighbour's (0,0,0) block corner instead
                // of its pre-conversion `noise_biomes`; verify that converting
                // against `resaved` neighbours matches those blocks too.
                let mut re_existing: Option<Chunk> = None;
                let mut re_all: Option<Chunk> = None;
                for (sy_idx, (ours, theirs)) in
                    converted.sections.iter().zip(&vanilla.sections).enumerate()
                {
                    let sy = (height.min_y >> 4) + sy_idx as i32;
                    for i in 0..4096 {
                        total_blocks += 1;
                        if ours.biomes.get(i) == theirs.biomes.get(i) {
                            continue;
                        }
                        let (lx, lz, ly) = (i & 15, (i >> 4) & 15, i >> 8);
                        let is_border = !(2..=13).contains(&lx) || !(2..=13).contains(&lz);
                        assert!(
                            is_border,
                            "{dim} ({x}, {z}) section {sy} interior biome mismatch at ({lx},{ly},{lz}): got {} want {}",
                            ours.biomes.get(i),
                            theirs.biomes.get(i)
                        );
                        let want = theirs.biomes.get(i);
                        let touches_generated = (-1..=1).any(|dz| {
                            (-1..=1).any(|dx| {
                                (dx, dz) != (0, 0)
                                    && (dx == 0 || (dx < 0 && lx < 2) || (dx > 0 && lx > 13))
                                    && (dz == 0 || (dz < 0 && lz < 2) || (dz > 0 && lz > 13))
                                    && !up_chunks.contains_key(&(x + dx, z + dz))
                                    && re_chunks
                                        .get(&(x + dx, z + dz))
                                        .is_some_and(|b| matches!(read_status(b), Ok(Status::Full)))
                            })
                        });
                        if touches_generated {
                            total_full_neighbour_edge += 1;
                            continue;
                        }
                        let with_existing = re_existing.get_or_insert_with(|| {
                            let mut re_borders = NeighbourBorders::new(height);
                            for dz in -1..=1 {
                                for dx in -1..=1 {
                                    if (dx, dz) == (0, 0) {
                                        continue;
                                    }
                                    if up_chunks.contains_key(&(x + dx, z + dz))
                                        && let Some(bytes) = re_chunks.get(&(x + dx, z + dz))
                                    {
                                        re_borders.fill_from_bytes(dx, dz, bytes);
                                    }
                                }
                            }
                            let up_again = read_data(&up_chunks[&(x, z)]).unwrap();
                            load_converting(up_again, height, zoom_seed, &re_borders).unwrap()
                        });
                        if with_existing.sections[sy_idx].biomes.get(i) != want {
                            let with_all = re_all.get_or_insert_with(|| {
                                let mut re_borders = NeighbourBorders::new(height);
                                for dz in -1..=1 {
                                    for dx in -1..=1 {
                                        if (dx, dz) == (0, 0) {
                                            continue;
                                        }
                                        if let Some(bytes) = re_chunks.get(&(x + dx, z + dz)) {
                                            re_borders.fill_from_bytes(dx, dz, bytes);
                                        }
                                    }
                                }
                                let up_again = read_data(&up_chunks[&(x, z)]).unwrap();
                                load_converting(up_again, height, zoom_seed, &re_borders).unwrap()
                            });
                            assert_eq!(
                                with_all.sections[sy_idx].biomes.get(i),
                                want,
                                "{dim} ({x}, {z}) section {sy} border biome mismatch at ({lx},{ly},{lz}) even against resaved neighbours"
                            );
                        }
                        total_full_neighbour_edge += 1;
                    }
                }

                if dim == "overworld" && target == FULL && !neighbour_decorated {
                    full_overworld.push((ChunkPos { x, z }, vanilla.block_entities.len()));
                }
                dim_chunks += 1;
                total_chunks += 1;
            }
            eprintln!("{dim}: verified {dim_chunks} upgraded chunks");
        }
        assert!(total_chunks > 0, "no upgraded chunks found");
        assert!(
            !full_overworld.is_empty(),
            "no converted full overworld chunks found"
        );
        eprintln!(
            "verified {total_chunks} upgraded chunks ({total_blocks} block biomes, {total_full_neighbour_edge} full-neighbour border fallbacks)"
        );

        // End-to-end check: open a copy of the upgraded world through World::open,
        // load a converted full overworld chunk derived from the snapshot, verify
        // blocks, block entities and entities survive, save, and confirm the saved
        // copy is vanilla 26.4 `minecraft:full` with no retrogen or noise_biomes.
        fn copy_dir(src: &std::path::Path, dst: &std::path::Path) {
            std::fs::create_dir_all(dst).unwrap();
            for entry in std::fs::read_dir(src).unwrap() {
                let entry = entry.unwrap();
                let name = entry.file_name();
                if name == "session.lock" {
                    continue;
                }
                let to = dst.join(&name);
                if entry.file_type().unwrap().is_dir() {
                    copy_dir(&entry.path(), &to);
                } else {
                    std::fs::copy(entry.path(), to).unwrap();
                }
            }
        }
        let mut re_entities = glowberry_anvil::RegionStorage::new(
            resaved_dir.join("dimensions/minecraft/overworld/entities"),
            glowberry_anvil::Compression::default(),
            4,
        );
        let has_entities = |rs: &mut glowberry_anvil::RegionStorage, pos: ChunkPos| -> bool {
            let Ok(Some(bytes)) = rs.read(pos.x, pos.z) else {
                return false;
            };
            let Ok(root) = glowberry_nbt::read_disk_compound_slice(
                &mut &bytes[..],
                glowberry_nbt::Limits::unlimited(),
            ) else {
                return false;
            };
            root.list("Entities").is_some_and(|list| !list.is_empty())
        };
        let (sample, expected_has_entities) = full_overworld
            .iter()
            .map(|&(pos, bes)| (pos, bes, has_entities(&mut re_entities, pos)))
            .max_by_key(|&(pos, bes, ents)| (ents, bes > 0, bes, std::cmp::Reverse((pos.x, pos.z))))
            .map(|(pos, _, ents)| (pos, ents))
            .unwrap();

        let copy = super::super::tests::temp_world("upgrade-open");
        copy_dir(&upgraded_dir, &copy);
        let config = crate::config::Config {
            world: copy.clone(),
            ..crate::config::Config::default()
        };
        let mut world = super::super::World::open(&config).unwrap();
        super::super::tests::load_all(&mut world, &[sample]);
        assert!(world.chunks.contains_key(&sample));
        assert!(world.chunks[&sample].is_unsaved(world.game_time()));
        let expected_sample = {
            let mut s = glowberry_anvil::RegionStorage::new(
                resaved_dir.join("dimensions/minecraft/overworld/region"),
                glowberry_anvil::Compression::default(),
                4,
            );
            let bytes = s.read(sample.x, sample.z).unwrap().unwrap();
            load(read_data(&bytes).unwrap(), Height::OVERWORLD).unwrap()
        };
        for (sy, (ours, theirs)) in world.chunks[&sample]
            .sections
            .iter()
            .zip(&expected_sample.sections)
            .enumerate()
        {
            for i in 0..4096 {
                assert_eq!(
                    ours.blocks.get(i),
                    theirs.blocks.get(i),
                    "e2e {sample:?} section {sy} block {i}"
                );
            }
        }
        assert_eq!(
            world.chunks[&sample].block_entities.len(),
            expected_sample.block_entities.len()
        );
        // Entities saved in the upgraded world's entity region load alongside the chunk.
        let entity_reads = world.entity_reads();
        if expected_has_entities {
            let read = entity_reads
                .into_iter()
                .find(|(pos, _)| *pos == sample)
                .unwrap_or_else(|| panic!("expected entity read for {sample:?}"))
                .1
                .unwrap_or_else(|()| panic!("entity chunk {sample:?} should decode cleanly"));
            assert!(
                !read.entries.is_empty(),
                "expected entities from upgraded world's {sample:?} entity chunk to load"
            );
        }
        world.shutdown();

        let mut saved_storage = glowberry_anvil::RegionStorage::new(
            copy.join("dimensions/minecraft/overworld/region"),
            glowberry_anvil::Compression::default(),
            4,
        );
        let saved_sample =
            ChunkData::from_bytes(&saved_storage.read(sample.x, sample.z).unwrap().unwrap())
                .unwrap();
        assert_eq!(&*saved_sample.status, FULL);
        assert!(saved_sample.retrogen.is_none());
        assert!(
            saved_sample
                .sections
                .iter()
                .all(|s| s.noise_biomes.is_none())
        );
        let _ = std::fs::remove_dir_all(&copy);

        // End-to-end check for issue #234: a start left at `structure_starts`
        // (no retrogen) and later generated by Glowberry must rewrite stale
        // jigsaw bounding boxes to match vanilla 26.4's resaved starts.
        let (start_pos, up_starts, re_starts) = stale_jigsaw
            .expect("upgraded snapshot should contain a jigsaw start with stale 26.3 bounds");
        let early_copy = super::super::tests::temp_world("upgrade-early-starts");
        copy_dir(&upgraded_dir, &early_copy);
        let early_overworld = early_copy.join("dimensions/minecraft/overworld");
        let _ = std::fs::remove_dir_all(early_overworld.join("region"));
        let _ = std::fs::remove_dir_all(early_overworld.join("entities"));
        {
            let mut extra = new_chunk_extra(SECTIONS);
            extra
                .compound_mut("structures")
                .unwrap()
                .insert("starts", up_starts);
            let early_chunk = ChunkData {
                data_version: WORLD_VERSION,
                x: start_pos.x,
                z: start_pos.z,
                y: MIN_Y >> 4,
                status: "minecraft:structure_starts".into(),
                retrogen: None,
                last_update: 0,
                inhabited_time: 0,
                light_on: false,
                heightmaps: Vec::new(),
                sections: Vec::new(),
                extra,
            };
            let mut early_storage = glowberry_anvil::RegionStorage::new(
                early_overworld.join("region"),
                glowberry_anvil::Compression::default(),
                4,
            );
            let bytes = early_chunk.to_bytes().unwrap();
            early_storage
                .write(start_pos.x, start_pos.z, &bytes)
                .unwrap();
        }
        let early_config = crate::config::Config {
            world: early_copy.clone(),
            ..crate::config::Config::default()
        };
        let mut early_world = super::super::World::open(&early_config).unwrap();
        super::super::tests::load_all(&mut early_world, &[start_pos]);
        early_world.shutdown();

        let mut early_saved = glowberry_anvil::RegionStorage::new(
            early_overworld.join("region"),
            glowberry_anvil::Compression::default(),
            4,
        );
        let generated =
            ChunkData::from_bytes(&early_saved.read(start_pos.x, start_pos.z).unwrap().unwrap())
                .unwrap();
        assert_eq!(&*generated.status, FULL);
        let got_starts = generated
            .extra
            .compound("structures")
            .and_then(|s| s.compound("starts"))
            .expect("generated chunk should retain its starts");
        assert_eq!(
            got_starts, &re_starts,
            "structure_starts chunk at {start_pos:?} generated by Glowberry must match vanilla's rewritten starts"
        );
        let _ = std::fs::remove_dir_all(&early_copy);
    }

    #[test]
    fn other_versions_are_refused_before_their_keys_are_read() {
        // 26.3 named the status `Status`.
        let mut root = save(ChunkPos { x: 0, z: 0 }, &Chunk::empty(), 0).into_nbt();
        root.insert("DataVersion", WORLD_VERSION - 1);
        let status = root.remove("status").unwrap();
        root.insert("Status", status);
        let bytes = glowberry_nbt::to_disk_bytes("", &Tag::compound(root)).unwrap();
        let Err(message) = read_data(&bytes) else {
            panic!("read a chunk from another version")
        };
        assert!(message.contains("--forceUpgrade"), "{message}");
    }

    #[test]
    fn cells_are_saved_until_the_chunk_is_finished() {
        let plains = biomes().id_of("minecraft:plains").unwrap() as u16;
        let river = biomes().id_of("minecraft:river").unwrap() as u16;
        let mut chunk = Chunk::empty();
        chunk.freeze_worldgen_heightmaps();
        let mut cells = vec![[plains; 64]; SECTIONS];
        cells[5][63] = river;
        chunk.generation.as_mut().unwrap().noise_biomes = Some(cells.into_boxed_slice());
        let pos = ChunkPos { x: 0, z: 0 };
        let data = save_generating(pos, &chunk, Stage::Terrain, 0);
        let saved = |data: &ChunkData| {
            data.sections
                .iter()
                .filter_map(|s| s.noise_biomes.as_ref())
                .map(|cells| cells.palette.len())
                .collect::<Vec<_>>()
        };
        // One river cell takes the sixth section to two biomes at one bit.
        let mut expected = vec![1; SECTIONS];
        expected[5] = 2;
        assert_eq!(saved(&data), expected);
        let river_section = data.sections.iter().find(|s| s.y == 1).unwrap();
        let cells = river_section.noise_biomes.as_ref().unwrap();
        assert_eq!(cells.data.as_ref().map(|longs| longs.len()), Some(1));

        let mut loaded = load(data, Height::OVERWORLD).unwrap();
        take_up(&mut loaded);
        let again = save_generating(pos, &loaded, Stage::Decorated, 0);
        assert_eq!(saved(&again), expected);
        finish_generating(&mut loaded);
        assert!(saved(&save(pos, &loaded, 0)).is_empty());
    }

    /// Every finished chunk of a vanilla 26.4 world saves its block biomes
    /// back exactly as vanilla wrote them: palette order, width and longs.
    /// Needs `GLOWBERRY_VANILLA_WORLD`.
    #[test]
    fn saved_block_biomes_match_vanilla() {
        let Some(world) = std::env::var_os("GLOWBERRY_VANILLA_WORLD") else {
            eprintln!("GLOWBERRY_VANILLA_WORLD is not set, skipping");
            return;
        };
        let regions = std::path::Path::new(&world).join("dimensions/minecraft/overworld/region");
        let (mut chunks, mut mixed) = (0, 0);
        for entry in std::fs::read_dir(&regions).unwrap() {
            let path = entry.unwrap().path();
            let Some(file) = glowberry_anvil::RegionFile::open(&path, false).unwrap() else {
                continue;
            };
            for i in 0..1024 {
                let Some((x, z)) =
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .and_then(|name| {
                            let mut parts = name.split('.').skip(1);
                            let rx: i32 = parts.next()?.parse().ok()?;
                            let rz: i32 = parts.next()?.parse().ok()?;
                            Some((rx * 32 + i % 32, rz * 32 + i / 32))
                        })
                else {
                    continue;
                };
                let Some(bytes) = file.read(x, z).unwrap() else {
                    continue;
                };
                let original = read_data(&bytes).unwrap();
                if &*original.status != FULL {
                    continue;
                }
                let chunk = load(original.clone(), Height::OVERWORLD).unwrap();
                let again = save(ChunkPos { x, z }, &chunk, 0);
                for (theirs, ours) in original.sections.iter().zip(&again.sections) {
                    assert_eq!(theirs.y, ours.y);
                    assert_eq!(
                        theirs.biomes, ours.biomes,
                        "chunk {x} {z} section {}",
                        ours.y
                    );
                    mixed += usize::from(ours.biomes.as_ref().is_some_and(|b| b.data.is_some()));
                }
                chunks += 1;
            }
        }
        assert!(chunks > 0);
        eprintln!("{chunks} chunks, {mixed} mixed sections saved as vanilla saved them");
    }

    /// Blocks Glowberry loads from a world saved by vanilla 26.4 match what
    /// vanilla's own codec decodes at the same positions.
    ///
    /// Vanilla worlds can't be committed, so this needs `GLOWBERRY_VANILLA_WORLD`
    /// and `GLOWBERRY_VANILLA_SAMPLES`, lines of `x y z state` written by a
    /// probe that reads the saved palette with vanilla and prints each state as a block id and properties.
    #[test]
    fn blocks_match_vanilla_samples() {
        let (Some(world), Some(samples)) = (
            std::env::var_os("GLOWBERRY_VANILLA_WORLD"),
            std::env::var_os("GLOWBERRY_VANILLA_SAMPLES"),
        ) else {
            eprintln!("GLOWBERRY_VANILLA_WORLD or GLOWBERRY_VANILLA_SAMPLES is not set, skipping");
            return;
        };
        let regions = std::path::Path::new(&world).join("dimensions/minecraft/overworld/region");
        let mut storage = glowberry_anvil::RegionStorage::new(
            regions,
            glowberry_anvil::Compression::default(),
            4,
        );
        let mut chunks = std::collections::HashMap::new();
        let samples = std::fs::read_to_string(samples).unwrap();
        for line in samples.lines() {
            let mut parts = line.split(' ');
            let mut coord = || parts.next().unwrap().parse::<i32>().unwrap();
            let (x, y, z) = (coord(), coord(), coord());
            let expected: BlockState = parts.next().unwrap().parse().unwrap();
            let chunk = chunks.entry((x >> 4, z >> 4)).or_insert_with(|| {
                let bytes = storage.read(x >> 4, z >> 4).unwrap().unwrap();
                load(ChunkData::from_bytes(&bytes).unwrap(), Height::OVERWORLD).unwrap()
            });
            let found = chunk.block((x & 15) as usize, y, (z & 15) as usize);
            assert_eq!(found, expected, "at {x} {y} {z}");
        }
        eprintln!(
            "{} samples in {} chunks match",
            samples.lines().count(),
            chunks.len()
        );
    }
}
