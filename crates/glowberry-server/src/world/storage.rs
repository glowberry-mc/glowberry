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
    chunk::{
        Chunk, ChunkPos, HEIGHTMAP_WORDS, HEIGHTMAPS, Heightmap, Section, WORLDGEN_HEIGHTMAPS,
    },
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

/// The saved start of the structure `id` that begins in this chunk.
pub fn structure_start<'a>(chunk: &'a Chunk, id: &str) -> Option<&'a Compound> {
    chunk
        .retained
        .as_ref()?
        .extra
        .compound("structures")?
        .compound("starts")?
        .compound(id)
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

pub fn has_room_start(chunk: &Chunk) -> bool {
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
            if let Some(kind) = WORLDGEN_HEIGHTMAPS.iter().position(|n| *n == &**name)
                && longs.len() == HEIGHTMAP_WORDS
            {
                frozen[kind] = Some(Heightmap(std::array::from_fn(|i| longs[i] as u64)));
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
        data.heightmaps
            .push(((*name).into(), map.0.iter().map(|&w| w as i64).collect()));
    }
    if let Some(proto) = &chunk.generation {
        data.heightmaps
            .retain(|(name, _)| !WORLDGEN_HEIGHTMAPS.contains(&&**name));
        for (name, map) in WORLDGEN_HEIGHTMAPS.iter().zip(&proto.heightmaps) {
            data.heightmaps
                .push(((*name).into(), map.0.iter().map(|&w| w as i64).collect()));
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

pub(super) fn load_section(
    blocks: Option<Paletted<BlockStateEntry>>,
    biome_names: Option<Paletted<Box<str>>>,
) -> Result<Section, String> {
    let blocks = match blocks {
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
    };
    let registry = biomes();
    let biomes = match biome_names {
        // Vanilla fills a missing container with plains too.
        None => Biomes::Uniform(registry.id_of("minecraft:plains").expect("plains") as u16),
        Some(container) => {
            let disk = DiskContainer {
                palette: biome_ids(&container.palette)?,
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
        } if &*data.status == "minecraft:noise_biomes"
            && matches!(statuses_to_rerun.as_slice(), [s] if &**s == "minecraft:biomes")
            && matches!(
                &**target_status,
                "minecraft:biomes"
                    | "minecraft:terrain"
                    | "minecraft:features"
                    | "minecraft:initialize_light"
                    | "minecraft:light"
                    | "minecraft:spawn"
                    | FULL
            ) =>
        {
            Ok(Some(target_status))
        }
        Retrogen::Rerun {
            target_status,
            statuses_to_rerun,
        } => Err(format!(
            "vanilla's upgrade left it {} -> {target_status} once it reruns \
             {statuses_to_rerun:?}, which Glowberry can't do",
            data.status
        )),
        Retrogen::Unknown(_) => Err("it has a retrogen Glowberry can't read".into()),
    }
}

fn effective_status(data: &ChunkData) -> Result<Status, String> {
    let status = retrogen_target(data)?.unwrap_or(&data.status);
    Status::parse(status)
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

    /// Extracts the bordering quart cells from a saved neighbour's `ChunkData`,
    /// preferring `noise_biomes` and falling back to the `(0, 0, 0)` corner of
    /// each quart cell in `biomes` once the neighbour has been converted.
    pub fn fill_from_data(&mut self, dx: i32, dz: i32, data: &ChunkData) {
        if data.retrogen.is_none()
            && matches!(
                &*data.status,
                "minecraft:empty" | "minecraft:structure_starts" | "minecraft:structure_references"
            )
        {
            return;
        }
        let min_sy = self.height.min_y >> 4;
        let xs = Self::strip(dx);
        let zs = Self::strip(dz);
        for section in &data.sections {
            let index = i32::from(section.y) - min_sy;
            if !(0..self.height.sections as i32).contains(&index) {
                continue;
            }
            let sy = index as usize;
            if let Some(nb) = &section.noise_biomes {
                let Ok(palette) = biome_ids(&nb.palette) else {
                    continue;
                };
                let bits = nb.bits(1);
                for &(lz, rz) in zs {
                    for &(lx, rx) in xs {
                        for ly in 0..4 {
                            let cell = (ly << 4) | (lz << 2) | lx;
                            if let Some(id) =
                                sample_paletted(&palette, nb.data.as_deref(), bits, cell)
                            {
                                self.set(rx, rz, sy * 4 + ly, id);
                            }
                        }
                    }
                }
            } else if let Some(b) = &section.biomes {
                let Ok(palette) = biome_ids(&b.palette) else {
                    continue;
                };
                let bits = b.bits(1);
                for &(lz, rz) in zs {
                    for &(lx, rx) in xs {
                        for ly in 0..4 {
                            let block = palette::section_index(lx * 4, ly * 4, lz * 4);
                            if let Some(id) =
                                sample_paletted(&palette, b.data.as_deref(), bits, block)
                            {
                                self.set(rx, rz, sy * 4 + ly, id);
                            }
                        }
                    }
                }
            }
        }
    }

    /// Parses a neighbour chunk's raw disk bytes, copies only its bordering
    /// quart cells, and drops the parsed chunk immediately.
    pub fn fill_from_bytes(&mut self, dx: i32, dz: i32, bytes: &[u8]) {
        let Ok(root) = glowberry_nbt::read_disk_compound_slice(
            &mut &bytes[..],
            glowberry_nbt::Limits::unlimited(),
        ) else {
            return;
        };
        if root.int("DataVersion") != Some(WORLD_VERSION) {
            return;
        }
        let Ok(data) = ChunkData::from_nbt(root) else {
            return;
        };
        self.fill_from_data(dx, dz, &data);
    }
}

fn sample_paletted(palette: &[u16], data: Option<&[i64]>, bits: u8, index: usize) -> Option<u16> {
    if bits == 0 {
        return palette.first().copied();
    }
    let words = data?;
    let per_word = 64 / usize::from(bits);
    let word = *words.get(index / per_word)? as u64;
    let shift = (index % per_word) as u32 * u32::from(bits);
    let mask = if bits >= 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    };
    let entry = ((word >> shift) & mask) as usize;
    palette.get(entry).copied()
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
/// chunks on load by zooming their `noise_biomes` (and the neighbouring border
/// cells supplied by `neighbour`) into per-block `biomes`.
pub fn load_converting(
    data: ChunkData,
    height: Height,
    zoom_seed: i64,
    mut neighbour: impl FnMut([i32; 3]) -> Option<u16>,
) -> Result<Chunk, String> {
    load_inner(data, height, Some((zoom_seed, &mut neighbour)))
}

type ZoomContext<'a> = (i64, &'a mut dyn FnMut([i32; 3]) -> Option<u16>);

fn load_inner(
    data: ChunkData,
    height: Height,
    zoom: Option<ZoomContext<'_>>,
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
        if !section.extra.is_empty() {
            retained.section_extra.push((section.y, section.extra));
        }
        if !in_world {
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
        chunk.sections[index as usize] = load_section(section.block_states, section_biomes)
            .map_err(|e| format!("section {}: {e}", section.y))?;
    }

    if let Some(self_cells) = retrogen_cells {
        let (zoom_seed, neighbour) = zoom.ok_or_else(|| {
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
                    neighbour([qx, qy, qz]).unwrap_or_else(|| {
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
                glowberry_terrain::BlockBiomes::Mixed(blocks) => Biomes::from_entries(&blocks),
            };
        }
        if keep_noise_biomes {
            retained.noise_biomes = Some(self_cells);
        }
        // Vanilla 26.4 drops the redundant `id` key inside `structures.starts[sid]`
        // when resaving an upgraded chunk (preserving `INVALID` sentinels).
        if let Some(starts) = retained
            .extra
            .compound_mut("structures")
            .and_then(|s| s.compound_mut("starts"))
        {
            for (sid, tag) in starts.iter_mut() {
                if let Tag::Compound(start) = tag
                    && start.str("id") == Some(sid)
                {
                    start.remove("id");
                }
            }
        }
    }

    let mut missing = [true; 4];
    for (name, longs) in data.heightmaps {
        let known = HEIGHTMAPS.iter().position(|(n, _)| *n == &*name);
        if let Some(kind) = known
            && longs.len() == HEIGHTMAP_WORDS
        {
            let words = std::array::from_fn(|i| longs[i] as u64);
            chunk.heightmaps[kind] = Heightmap(words);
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
    chunk.retained = Some(Box::new(retained));
    // A normal chunk read from disk starts clean; a converted retrogen chunk
    // is dirty so autosave, unload and shutdown write its 26.4 form back.
    chunk.dirty = is_retrogen;
    Ok(chunk)
}

/// The NBT vanilla writes for a chunk it generated with nothing in it yet.
fn new_chunk_extra(sections: usize) -> Compound {
    let empty = || Tag::list(Vec::new());
    let post_processing: Vec<Tag> = (0..sections).map(|_| empty()).collect();
    let structures = Compound::new()
        .with("starts", Compound::new())
        .with("References", Compound::new());
    Compound::new()
        .with("block_entities", empty())
        .with("block_ticks", empty())
        .with("fluid_ticks", empty())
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
        let biomes = section.map(|s| {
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
            heightmaps.push(((*name).into(), map.0.iter().map(|&w| w as i64).collect()));
        }
    }
    let (status, mut extra) = match retained {
        Some(r) => {
            heightmaps.extend(r.heightmaps.iter().cloned());
            sections.extend(r.outside.iter().cloned());
            (r.status.clone(), r.extra.clone())
        }
        None => (FULL.into(), new_chunk_extra(chunk.sections.len())),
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
            s.biomes.for_disk(|palette, data| {
                write_biome_container(out, "biomes", palette, data, biome_names);
            });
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
        if let Some((_, extra)) =
            retained.and_then(|r| r.section_extra.iter().find(|(sy, _)| *sy == y))
        {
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
            nbt_u64_long_array(out, name, &map.0);
        }
        if let Some(proto) = &chunk.generation {
            for (name, map) in WORLDGEN_HEIGHTMAPS.iter().zip(&proto.heightmaps) {
                nbt_u64_long_array(out, name, &map.0);
            }
        }
    } else {
        if full {
            for ((name, _), map) in HEIGHTMAPS.iter().zip(&chunk.heightmaps) {
                nbt_u64_long_array(out, name, &map.0);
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
        borders.fill_from_data(1, 0, &east_data);
        borders.fill_from_bytes(-1, 0, &west_bytes);

        let zoom_seed = glowberry_terrain::zoom_seed(42);
        let converted = load_converting(upgraded.clone(), Height::OVERWORLD, zoom_seed, |q| {
            borders.get(pos.x, pos.z, q[0], q[1], q[2]).or(Some(plains))
        })
        .unwrap();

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
        let expected_y0 = glowberry_terrain::zoom_section(zoom_seed, [0, 0, 0], |[qx, qy, qz]| {
            let qy = qy.clamp(-16, 79);
            match (qx >> 2, qz >> 2) {
                (0, 0) => {
                    self_cells[((qy >> 2) + 4) as usize]
                        [(((qy & 3) << 4) | ((qz & 3) << 2) | (qx & 3)) as usize]
                }
                (1, 0) => desert,
                (-1, 0) => savanna,
                _ => plains,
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

        let terrain_data = upgraded_with(
            ChunkPos { x: 0, z: 0 },
            &Chunk::empty(),
            "minecraft:terrain",
            &cells,
        );
        let terrain_chunk =
            load_converting(terrain_data, Height::OVERWORLD, zoom_seed, |_| Some(plains)).unwrap();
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
            load_converting(light_data, Height::OVERWORLD, zoom_seed, |_| Some(plains)).unwrap();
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
    fn refuses_unsupported_retrogen_and_keeps_early_chunks() {
        // Calling plain load() without zoom context refuses retrogen.
        assert!(load(upgraded(), Height::OVERWORLD).is_err());

        // Unsupported statuses_to_rerun is refused by both read_data and load_converting.
        let mut wrong_rerun = upgraded();
        wrong_rerun.retrogen = Some(Retrogen::Rerun {
            target_status: FULL.into(),
            statuses_to_rerun: vec!["minecraft:terrain".into()],
        });
        assert!(read_data(&wrong_rerun.clone().to_bytes().unwrap()).is_err());
        assert!(load_converting(wrong_rerun, Height::OVERWORLD, 0, |_| None).is_err());

        // Unknown retrogen tag is refused.
        let mut unknown = upgraded();
        unknown.retrogen = Some(Retrogen::Unknown(Tag::Int(1)));
        assert!(read_data(&unknown.clone().to_bytes().unwrap()).is_err());
        assert!(load_converting(unknown, Height::OVERWORLD, 0, |_| None).is_err());

        // Wrong source status with retrogen is refused.
        let mut wrong_status = upgraded();
        wrong_status.status = FULL.into();
        assert!(load_converting(wrong_status, Height::OVERWORLD, 0, |_| None).is_err());

        // below_zero_retrogen is refused.
        let mut below_zero = upgraded();
        below_zero
            .extra
            .insert("below_zero_retrogen", Compound::new());
        assert!(read_data(&below_zero.clone().to_bytes().unwrap()).is_err());
        assert!(load_converting(below_zero, Height::OVERWORLD, 0, |_| None).is_err());

        // Corrupt biome name in noise_biomes fails conversion cleanly.
        let mut bad_biome = upgraded();
        bad_biome.sections[0].noise_biomes = Some(Paletted {
            palette: vec!["minecraft:not_a_real_biome".into()],
            data: None,
        });
        assert!(load_converting(bad_biome, Height::OVERWORLD, 0, |_| None).is_err());

        // Without retrogen, status `noise_biomes` means an ordinary early chunk.
        let mut early = upgraded();
        early.retrogen = None;
        let chunk = load(early, Height::OVERWORLD).unwrap();
        assert!(matches!(status(&chunk), Status::Early));
    }

    /// Converts every retrogen chunk of an upgraded vanilla 26.4 world
    /// (`<dir>/upgraded`) and compares blocks, block entities, heightmaps,
    /// light, structures, ticks, extras and biomes against vanilla 26.4's own
    /// resaved copy (`<dir>/resaved`). Needs `GLOWBERRY_UPGRADE_WORLD`
    /// produced by `tools/chunk-probe/upgrade.sh`.
    #[test]
    fn upgraded_vanilla_world_matches_resaved() {
        let Some(root) = std::env::var_os("GLOWBERRY_UPGRADE_WORLD") else {
            eprintln!("GLOWBERRY_UPGRADE_WORLD is not set, skipping");
            return;
        };
        let root = std::path::PathBuf::from(root);
        let upgraded_dir = root.join("upgraded");
        let resaved_dir = root.join("resaved");
        let settings = glowberry_anvil::WorldGenSettings::read(&upgraded_dir)
            .unwrap()
            .expect("upgraded world has world_gen_settings.dat");
        let seed = settings.seed().expect("world seed");
        let zoom_seed = glowberry_terrain::zoom_seed(seed);

        let dimensions = [
            ("overworld", super::super::Dimension::Overworld.height()),
            ("the_nether", super::super::Dimension::Nether.height()),
            ("the_end", super::super::Dimension::End.height()),
        ];
        let mut total_chunks = 0usize;
        let mut total_blocks = 0usize;
        let mut total_full_neighbour_edge = 0usize;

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

                // Convert using upgraded neighbours (as on first load of an upgraded world).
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
                let converted = load_converting(up_data, height, zoom_seed, |q| {
                    borders.get(x, z, q[0], q[1], q[2])
                })
                .unwrap();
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
                if target == FULL {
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
                    saved.extra.get("structures"),
                    vanilla_saved.extra.get("structures"),
                    "{dim} ({x}, {z}) structures"
                );
                assert_eq!(
                    converted.heightmaps, vanilla.heightmaps,
                    "{dim} ({x}, {z}) heightmaps"
                );

                // Blocks, light, and noise_biomes presence match vanilla section for section.
                for (sy_idx, (ours, theirs)) in
                    converted.sections.iter().zip(&vanilla.sections).enumerate()
                {
                    let sy = (height.min_y >> 4) + sy_idx as i32;
                    for i in 0..4096 {
                        assert_eq!(
                            ours.blocks.get(i),
                            theirs.blocks.get(i),
                            "{dim} ({x}, {z}) section {sy} block {i}"
                        );
                    }
                    // Full chunks drop noise_biomes and terrain chunks keep them.
                    let saved_sec = saved.sections.iter().find(|s| i32::from(s.y) == sy);
                    let re_sec = re_data.sections.iter().find(|s| i32::from(s.y) == sy);
                    if target == FULL || target == "minecraft:terrain" {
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
                if re_data.light_on {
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
                let mut re_converted: Option<Chunk> = None;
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
                        let with_re = re_converted.get_or_insert_with(|| {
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
                            load_converting(up_again, height, zoom_seed, |q| {
                                re_borders.get(x, z, q[0], q[1], q[2])
                            })
                            .unwrap()
                        });
                        assert_eq!(
                            with_re.sections[sy_idx].biomes.get(i),
                            theirs.biomes.get(i),
                            "{dim} ({x}, {z}) section {sy} border biome mismatch at ({lx},{ly},{lz}) even against resaved neighbours"
                        );
                        total_full_neighbour_edge += 1;
                    }
                }

                dim_chunks += 1;
                total_chunks += 1;
            }
            eprintln!("{dim}: verified {dim_chunks} upgraded chunks");
        }
        assert!(total_chunks > 0, "no upgraded chunks found");
        eprintln!(
            "verified {total_chunks} upgraded chunks ({total_blocks} block biomes, {total_full_neighbour_edge} full-neighbour border fallbacks)"
        );

        // End-to-end check: open a copy of the upgraded world through World::open,
        // load chunks, verify entities/blocks survive without failed chunks, save,
        // and confirm the saved copy is vanilla 26.4 `minecraft:full` with no retrogen.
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
        let copy = super::super::tests::temp_world("upgrade-open");
        copy_dir(&upgraded_dir, &copy);
        let config = crate::config::Config {
            world: copy.clone(),
            ..crate::config::Config::default()
        };
        let mut world = super::super::World::open(&config).unwrap();
        let origin = ChunkPos { x: 0, z: 0 };
        super::super::tests::load_all(&mut world, &[origin]);
        assert!(world.chunks.contains_key(&origin));
        assert!(world.chunks[&origin].is_unsaved(world.game_time()));
        let expected_origin = {
            let mut s = glowberry_anvil::RegionStorage::new(
                resaved_dir.join("dimensions/minecraft/overworld/region"),
                glowberry_anvil::Compression::default(),
                4,
            );
            let bytes = s.read(0, 0).unwrap().unwrap();
            load(read_data(&bytes).unwrap(), Height::OVERWORLD).unwrap()
        };
        assert_eq!(
            world.chunks[&origin].block(2, 100, 2),
            expected_origin.block(2, 100, 2)
        );
        assert_eq!(
            world.chunks[&origin].block_entities.len(),
            expected_origin.block_entities.len()
        );
        // Entities saved in the upgraded world's entity region load alongside the chunk.
        let entity_reads = world.entity_reads();
        let mut re_entities = glowberry_anvil::RegionStorage::new(
            resaved_dir.join("dimensions/minecraft/overworld/entities"),
            glowberry_anvil::Compression::default(),
            4,
        );
        if re_entities.read(0, 0).unwrap().is_some() {
            let read = entity_reads
                .into_iter()
                .find(|(pos, _)| *pos == origin)
                .expect("expected entity read for (0, 0)")
                .1
                .expect("entity chunk (0, 0) should decode cleanly");
            assert!(
                !read.entries.is_empty(),
                "expected entities from upgraded world's (0, 0) entity chunk to load"
            );
        }
        world.shutdown();

        let mut saved_storage = glowberry_anvil::RegionStorage::new(
            copy.join("dimensions/minecraft/overworld/region"),
            glowberry_anvil::Compression::default(),
            4,
        );
        let saved_origin =
            ChunkData::from_bytes(&saved_storage.read(0, 0).unwrap().unwrap()).unwrap();
        assert_eq!(&*saved_origin.status, FULL);
        assert!(saved_origin.retrogen.is_none());
        assert!(
            saved_origin
                .sections
                .iter()
                .all(|s| s.noise_biomes.is_none())
        );
        let _ = std::fs::remove_dir_all(&copy);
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
