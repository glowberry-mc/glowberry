//! Structure definitions and the template index with its deferred sections.

mod definitions;
mod pools;
mod processors;

use std::{io::Read, sync::OnceLock};

use glowberry_bake::{
    Content, Error, Pod, Section, Source, Span, Spec, Str, View, Writer, Zeroable,
};
use glowberry_data::{BlockState, TagKey, block};
use glowberry_features::{block::Direction, template_source};
use glowberry_nbt::{Compound, Limits, Tag, to_disk_bytes};

use serde_json::Value;

use crate::{
    definition::{Definition, Set},
    pieces::jigsaw::{Connector, Element, Pool, Processor},
};

pub(crate) use definitions::DefinitionRecord;
pub(crate) use definitions::PortalRecord;
pub(crate) use pools::{
    Aliases, EMPTY, FEATURE, LEGACY, LIST, MATCH_TERRAIN, MISSING_STAIR, RIGID, SINGLE,
};

pub const IMAGE: Spec = Spec {
    name: "structures",
    fingerprint: glowberry_bake::fold(
        glowberry_bake::fingerprint(env!("GLOWBERRY_BAKE_FINGERPRINT")),
        glowberry_features::IMAGE.fingerprint,
    ),
    bake,
};

/// Every template folder, and whether structures leave its air out. Nothing
/// generates from the last four here: `/place template` names them.
const FOLDERS: [(&str, bool); 17] = [
    ("abandoned_camp", true),
    ("ancient_city", false),
    ("bastion", false),
    ("igloo", false),
    ("nether_fossils", true),
    ("pillager_outpost", true),
    ("ruined_portal", false),
    ("shipwreck", false),
    ("trail_ruins", false),
    ("trial_chambers", false),
    ("underwater_ruin", true),
    ("village", true),
    ("woodland_mansion", false),
    ("desert_well", false),
    ("end_city", false),
    ("fossil", false),
    ("spring", false),
];

static CONTENT: Content<Root> = Content::new(IMAGE);

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Root {
    definitions: Span<DefinitionRecord>,
    sets: Span<definitions::SetRecord>,
    templates: Section<Span<Entry>>,
    jigsaw: Section<pools::Baked>,
    tags: Section<Span<TagRecord>>,
}

/// A structure tag and the definitions in it. Only `/locate` reads them.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct TagRecord {
    id: Str,
    members: Span<u16>,
}

/// Every structure id in registry order, then each tag's name (without its
/// `#`) and members. Kept from the first lookup by name.
struct Names {
    ids: Ids,
    tags: Box<[(&'static str, Ids)]>,
}

type Ids = Box<[&'static str]>;

fn names() -> &'static Names {
    static NAMES: OnceLock<Names> = OnceLock::new();
    NAMES.get_or_init(|| {
        let ids: Ids = structures().map(|structure| structure.id()).collect();
        let view = CONTENT.get().image().section(CONTENT.get().tags);
        let tags = view.slice(*view).iter().map(|tag| {
            let members = view.slice(tag.members);
            let members = members.iter().map(|&i| ids[usize::from(i)]).collect();
            (view.str(tag.id), members)
        });
        Names {
            tags: tags.collect(),
            ids,
        }
    })
}

/// The structures a command names: one by its id, or a tag's by its name
/// after a `#`.
pub fn named(name: &str) -> Option<&'static [&'static str]> {
    let names = names();
    if let Some(tag) = name.strip_prefix('#') {
        let index = names.tags.binary_search_by(|(id, _)| (*id).cmp(tag)).ok()?;
        return Some(&names.tags[index].1);
    }
    let index = names.ids.binary_search(&name).ok()?;
    Some(&names.ids[index..=index])
}

/// The block of its chunk, by x and z, that a structure is said to be at.
pub fn locate_offset(id: &str) -> [i32; 2] {
    let index = structures().position(|structure| structure.id() == id);
    sets()
        .find(|set| {
            let mut members = set.structures.iter();
            members.any(|member| Some(usize::from(member.structure)) == index)
        })
        .map_or([0; 2], |set| set.offset)
}

/// Every structure id and every structure tag, each in order.
pub fn all_names() -> (
    impl Iterator<Item = &'static str>,
    impl Iterator<Item = &'static str>,
) {
    let names = names();
    (
        names.ids.iter().copied(),
        names.tags.iter().map(|&(tag, _)| tag),
    )
}

pub(crate) fn structure(index: usize) -> Definition {
    let root = CONTENT.get();
    Definition(root.image().view(&root.slice(root.definitions)[index]))
}

pub(crate) fn structures() -> impl ExactSizeIterator<Item = Definition> {
    let root = CONTENT.get();
    root.slice(root.definitions)
        .iter()
        .map(move |entry| Definition(root.image().view(entry)))
}

pub(crate) fn find_structure(name: &str) -> Option<usize> {
    let root = CONTENT.get();
    root.slice(root.definitions)
        .binary_search_by(|entry| root.str(entry.id).cmp(name))
        .ok()
}

pub(crate) fn set(index: usize) -> Set {
    let root = CONTENT.get();
    definitions::decode_set(root.image().view(&root.slice(root.sets)[index]))
}

/// Whether vanilla has a structure set by this id.
pub fn is_set(id: &str) -> bool {
    sets().any(|set| set.id == id)
}

pub(crate) fn sets() -> impl ExactSizeIterator<Item = Set> {
    let root = CONTENT.get();
    root.slice(root.sets)
        .iter()
        .map(move |entry| definitions::decode_set(root.image().view(entry)))
}

fn jigsaw() -> View<pools::Baked> {
    static JIGSAW: OnceLock<View<pools::Baked>> = OnceLock::new();
    *JIGSAW.get_or_init(|| {
        let root = CONTENT.get();
        root.image().section(root.jigsaw)
    })
}

pub(crate) fn pool(name: &str) -> Option<Pool> {
    let root = jigsaw();
    let pools = root.slice(root.pools);
    let index = pools
        .binary_search_by(|entry| root.str(entry.id).cmp(name))
        .ok()?;
    Some(pools::decode_pool(root.image().view(&pools[index])))
}

pub(crate) fn pool_names() -> impl Iterator<Item = &'static str> {
    let root = jigsaw();
    root.slice(root.pools)
        .iter()
        .map(move |entry| root.str(entry.id))
}

pub(crate) fn element(index: u16) -> Element {
    let root = jigsaw();
    pools::decode_element(root, &root.slice(root.elements)[usize::from(index)])
}

pub(crate) fn elements() -> impl ExactSizeIterator<Item = Element> {
    let root = jigsaw();
    root.slice(root.elements)
        .iter()
        .map(move |entry| pools::decode_element(root, entry))
}

pub(crate) fn find_element(key: (&str, &str, &str, &str)) -> Option<usize> {
    let root = jigsaw();
    root.slice(root.elements)
        .binary_search_by(|entry| pools::decode_element(root, entry).key().cmp(&key))
        .ok()
}

pub(crate) fn processor_name(index: Option<u16>) -> &'static str {
    index.map_or("", |index| {
        let root = jigsaw();
        root.str(root.slice(root.processors)[usize::from(index)].id)
    })
}

pub(crate) fn processors(index: Option<u16>) -> Vec<Processor> {
    let Some(index) = index else {
        return Vec::new();
    };
    let root = jigsaw();
    processors::decode(
        root.image()
            .view(&root.slice(root.processors)[usize::from(index)]),
    )
}

#[derive(Default)]
struct Loaded {
    blocks: OnceLock<View<Payload>>,
    connectors: OnceLock<Box<[Connector]>>,
}

static LOADED: OnceLock<Box<[Loaded]>> = OnceLock::new();

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Entry {
    blocks: Section<Payload>,
    connectors: Section<Span<Socket>>,
    name: Str,
    size: [u8; 3],
    padding: [u8; 5],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Payload {
    pub palettes: Span<Span<BlockState>>,
    pub blocks: Span<TemplateBlock>,
    pub data: Span<BlockEntity>,
    pub entities: Span<Entity>,
    /// The air that structures leave out, read only by `/place template`.
    pub air: Section<Span<Air>>,
}

/// A block of air, and how many of the template's blocks come before it.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Air {
    pub before: u32,
    pub position: [u8; 3],
    padding: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct TemplateBlock {
    pub position: [u8; 3],
    padding: u8,
    pub state: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct BlockEntity {
    pub index: u32,
    pub nbt: Span<u8>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Entity {
    pub point: [f64; 3],
    pub block: [i32; 3],
    pub nbt: Span<u8>,
    padding: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Socket {
    name: Str,
    target: Str,
    pool: Str,
    selection: i32,
    placement: i32,
    position: [u8; 3],
    front: u8,
    up: u8,
    rollable: u8,
    padding: [u8; 2],
}

fn templates() -> View<Span<Entry>> {
    static TEMPLATES: OnceLock<View<Span<Entry>>> = OnceLock::new();
    *TEMPLATES.get_or_init(|| {
        let root = CONTENT.get();
        root.image().section(root.templates)
    })
}

fn entry(index: usize) -> View<Entry> {
    let templates = templates();
    templates.image().view(&templates.slice(*templates)[index])
}

fn loaded(index: usize) -> &'static Loaded {
    &LOADED.get_or_init(|| {
        let count = templates().len();
        (0..count).map(|_| Loaded::default()).collect()
    })[index]
}

pub(crate) fn find(id: &str) -> Option<usize> {
    let templates = templates();
    templates
        .slice(*templates)
        .binary_search_by(|entry| templates.str(entry.name).cmp(id))
        .ok()
}

pub(crate) fn templates_len() -> usize {
    templates().len()
}

pub(crate) fn name(index: usize) -> &'static str {
    let entry = entry(index);
    entry.str(entry.name)
}

pub(crate) fn size(index: usize) -> [u8; 3] {
    entry(index).size
}

pub(crate) fn payload(index: usize) -> View<Payload> {
    *loaded(index)
        .blocks
        .get_or_init(|| CONTENT.get().image().section(entry(index).blocks))
}

/// The air structures leave out of a template, in the file's order.
pub(crate) fn air(index: usize) -> Vec<Air> {
    let payload = payload(index);
    if payload.air.is_empty() {
        return Vec::new();
    }
    let data = CONTENT.get().image().section_data(payload.air);
    data.slice(*data.root()).to_vec()
}

pub(crate) fn connectors(index: usize) -> &'static [Connector] {
    let entry = entry(index);
    if entry.connectors.is_empty() {
        return &[];
    }
    loaded(index).connectors.get_or_init(|| {
        let view = CONTENT.get().image().section(entry.connectors);
        view.slice(*view)
            .iter()
            .map(|socket| Connector {
                position: socket.position.map(i32::from),
                front: DIRECTIONS[usize::from(socket.front)],
                up: DIRECTIONS[usize::from(socket.up)],
                name: view.str(socket.name),
                target: view.str(socket.target),
                pool: view.str(socket.pool),
                rollable: socket.rollable != 0,
                selection: socket.selection,
                placement: socket.placement,
            })
            .collect()
    })
}

// The on-disk order is part of this image's layout.
const DIRECTIONS: [Direction; 6] = [
    Direction::Down,
    Direction::Up,
    Direction::North,
    Direction::South,
    Direction::West,
    Direction::East,
];

#[cold]
fn bake(source: &dyn Source, out: &mut Writer) -> Result<(), Error> {
    let mut entries = Vec::new();
    let mut resources = template_source::resources(source, FOLDERS)?;
    let loose = source.resources_with_suffix("structure", ".nbt")?;
    resources.extend(
        loose
            .into_iter()
            .filter(|resource| !resource.id.contains('/'))
            .map(|resource| (resource, false)),
    );
    resources.sort_unstable_by(|(a, _), (b, _)| a.id.cmp(&b.id));
    let mut scratch = Vec::new();
    for (resource, omit_air) in resources {
        let path = &resource.path;
        let failed =
            |e: &dyn std::fmt::Display| Error::new(format!("{path} in {}: {e}", source.describe()));
        let bytes = source.read(path).map_err(|e| failed(&e))?;
        let (root, mut blocks) = read_template(&bytes, &mut scratch).map_err(|e| failed(&e))?;
        // A handful of large templates would otherwise keep megabytes
        // of scratch alive while the image grows.
        if scratch.capacity() > 64 * 1024 {
            scratch = Vec::new();
        }
        let palettes = palettes(&root);
        let connectors = palettes.first().map_or_else(Section::zeroed, |palette| {
            // A jigsaw requires NBT and cannot be a plain record.
            assert!(
                blocks
                    .iter()
                    .all(|b| palette[usize::from(b.state)].block() != block::JIGSAW.block()),
                "a jigsaw's data"
            );
            socket_section(out, &root, palette)
        });
        let air = if omit_air {
            left_out(&root, &palettes, &mut blocks)
        } else {
            Vec::new()
        };
        let air = if air.is_empty() {
            Section::zeroed()
        } else {
            out.section(|out| out.slice(&air))
        };
        let blocks = out.section(|out| bake_payload(out, &root, &palettes, omit_air, air, blocks));
        entries.push((
            resource.id,
            template_source::position(&root, "size"),
            blocks,
            connectors,
        ));
    }
    drop(scratch);
    let jigsaw = pools::bake(source, out, |id| {
        entries
            .binary_search_by(|(name, _, _, _)| name.as_str().cmp(id))
            .ok()
    })?;
    let templates = out.section(|out| {
        let entries: Vec<_> = entries
            .into_iter()
            .map(|(name, size, blocks, connectors)| Entry {
                name: out.str(&name),
                size,
                padding: [0; 5],
                blocks,
                connectors,
            })
            .collect();
        out.slice(&entries)
    });
    let tags = definitions::bake_tags(source, out)?;
    out.begin_index();
    let (definitions, sets) = definitions::bake(source, out)?;
    out.root(&Root {
        templates,
        definitions,
        sets,
        jigsaw,
        tags,
    });
    Ok(())
}

// The largest vanilla template expands to just over 1 MiB. Larger custom
// templates still work through the streaming reader.
fn read_template(
    bytes: &[u8],
    scratch: &mut Vec<u8>,
) -> Result<(Compound, Vec<TemplateBlock>), Error> {
    const LIMIT: u64 = 2 * 1024 * 1024;
    scratch.clear();
    flate2::read::GzDecoder::new(bytes)
        .take(LIMIT)
        .read_to_end(scratch)
        .map_err(|e| Error::new(e.to_string()))?;
    let mut blocks = Vec::new();
    let decoded = if scratch.len() as u64 == LIMIT {
        glowberry_nbt::read_disk_gzip(bytes, Limits::unlimited())
    } else {
        let tail = take_plain_blocks(scratch, &mut blocks);
        glowberry_nbt::read_disk_slice(&mut &scratch[tail..], Limits::unlimited())
    };
    let (_, tag) = decoded.map_err(|e| Error::new(e.to_string()))?;
    let root = tag
        .into_compound()
        .ok_or_else(|| Error::new("a template must be a compound"))?;
    Ok((root, blocks))
}

// Keep the NBT reader responsible for everything except the leading run
// of plain blocks. Slide the header over that run and shorten the list.
fn take_plain_blocks(bytes: &mut [u8], blocks: &mut Vec<TemplateBlock>) -> usize {
    const HEADER: usize = 57;
    const RECORD: usize = 36;
    if bytes.len() < HEADER
        || &bytes[..15] != b"\x0a\0\0\x09\0\x04size\x03\0\0\0\x03"
        || &bytes[27..53] != b"\x09\0\x08entities\0\0\0\0\0\x09\0\x06blocks\x0a"
    {
        return 0;
    }
    let count = i32::from_be_bytes(bytes[53..HEADER].try_into().unwrap());
    if count <= 0 || count as usize > (bytes.len() - HEADER) / RECORD {
        return 0;
    }
    for record in bytes[HEADER..]
        .as_chunks::<RECORD>()
        .0
        .iter()
        .take(count as usize)
    {
        let [0, 0, 0, x, 0, 0, 0, y, 0, 0, 0, z] = record[11..23] else {
            break;
        };
        let [0, 0, hi, lo, 0] = record[31..] else {
            break;
        };
        if &record[..11] != b"\x09\0\x03pos\x03\0\0\0\x03" || &record[23..31] != b"\x03\0\x05state"
        {
            break;
        }
        blocks.push(TemplateBlock {
            position: [x, y, z],
            padding: 0,
            state: u16::from_be_bytes([hi, lo]),
        });
    }
    let skip = blocks.len() * RECORD;
    let rest = &bytes[HEADER + skip..];
    // A later blocks key replaces this list. Also defer to the reader for
    // possible overlong modified UTF-8 encodings of its lowercase letters.
    if rest.windows(6).any(|w| w == b"blocks") || rest.contains(&0xc1) || rest.contains(&0xe0) {
        blocks.clear();
        return 0;
    }
    bytes[53..HEADER].copy_from_slice(&(count - blocks.len() as i32).to_be_bytes());
    bytes.copy_within(..HEADER, skip);
    skip
}

fn palettes(root: &Compound) -> Vec<Vec<BlockState>> {
    match root.list("palettes") {
        Some(lists) => lists
            .iter()
            .map(|list| {
                list.as_list()
                    .expect("a palette list")
                    .iter()
                    .map(|entry| template_source::state(entry.as_compound().expect("a state")))
                    .collect()
            })
            .collect(),
        None => vec![
            root.compound_list("palette")
                .expect("a template palette")
                .map(template_source::state)
                .collect(),
        ],
    }
}

fn is_air(palettes: &[Vec<BlockState>], state: usize) -> bool {
    palettes.iter().all(|palette| palette[state] == block::AIR)
}

fn state_index(record: &Compound) -> u16 {
    u16::try_from(record.int("state").expect("a palette index")).unwrap()
}

fn left_out(
    root: &Compound,
    palettes: &[Vec<BlockState>],
    blocks: &mut Vec<TemplateBlock>,
) -> Vec<Air> {
    let mut air = Vec::new();
    let mut before = 0;
    let mut keep = |state: u16, position: [u8; 3]| {
        if is_air(palettes, usize::from(state)) {
            air.push(Air {
                before,
                position,
                padding: 0,
            });
            false
        } else {
            before += 1;
            true
        }
    };
    blocks.retain(|b| keep(b.state, b.position));
    for record in root.compound_list("blocks").expect("a block list") {
        keep(
            state_index(record),
            template_source::position(record, "pos"),
        );
    }
    air
}

fn bake_payload(
    out: &mut Writer,
    root: &Compound,
    palettes: &[Vec<BlockState>],
    omit_air: bool,
    air: Section<Span<Air>>,
    mut blocks: Vec<TemplateBlock>,
) -> Payload {
    let mut data = Vec::new();
    for record in root.compound_list("blocks").expect("a block list") {
        let state = state_index(record);
        if omit_air && is_air(palettes, usize::from(state)) {
            continue;
        }
        if let Some(nbt) = record.compound("nbt") {
            data.push(BlockEntity {
                index: blocks.len() as u32,
                nbt: write_nbt(out, nbt),
            });
        }
        blocks.push(TemplateBlock {
            position: template_source::position(record, "pos"),
            state,
            padding: 0,
        });
    }
    let entities: Vec<_> = root
        .compound_list("entities")
        .into_iter()
        .flatten()
        .map(|entity| {
            let mut point = entity.double_list("pos").expect("an entity position");
            let mut block = entity.int_list("blockPos").expect("an entity block");
            Entity {
                point: std::array::from_fn(|_| point.next().expect("three coordinates")),
                block: std::array::from_fn(|_| block.next().expect("three coordinates")),
                nbt: write_nbt(out, entity.compound("nbt").expect("an entity's data")),
                padding: 0,
            }
        })
        .collect();
    let palettes: Vec<_> = palettes.iter().map(|states| out.slice(states)).collect();
    Payload {
        palettes: out.slice(&palettes),
        blocks: out.slice(&blocks),
        data: out.slice(&data),
        entities: out.slice(&entities),
        air,
    }
}

fn write_nbt(out: &mut Writer, nbt: &Compound) -> Span<u8> {
    out.slice(&to_disk_bytes("", &Tag::compound(nbt.clone())).expect("writable template NBT"))
}

fn socket_section(
    out: &mut Writer,
    root: &Compound,
    palette: &[BlockState],
) -> Section<Span<Socket>> {
    let sockets: Vec<_> = root
        .compound_list("blocks")
        .expect("a block list")
        .filter_map(|record| {
            let state = palette[record.int("state").expect("a palette index") as usize];
            (state.block() == block::JIGSAW.block()).then_some((state, record))
        })
        .collect();
    if sockets.is_empty() {
        return Section::zeroed();
    }
    out.section(|out| {
        let sockets: Vec<_> = sockets
            .into_iter()
            .map(|(state, record)| {
                let orientation = state.get_str("orientation").expect("a jigsaw orientation");
                let (front, up) = orientation.split_once('_').unwrap();
                let direction = |name| {
                    DIRECTIONS
                        .iter()
                        .position(|&dir| dir == Direction::parse(name))
                        .unwrap() as u8
                };
                let nbt = record.compound("nbt").expect("a jigsaw's data");
                let rollable = nbt
                    .str("joint")
                    .map_or(matches!(front, "up" | "down"), |joint| joint == "rollable");
                Socket {
                    name: out.str(nbt.str("name").expect("a jigsaw name")),
                    target: out.str(nbt.str("target").expect("a jigsaw target")),
                    pool: out.str(nbt.str("pool").expect("a jigsaw pool")),
                    selection: nbt.int("selection_priority").unwrap_or_default(),
                    placement: nbt.int("placement_priority").unwrap_or_default(),
                    position: template_source::position(record, "pos"),
                    front: direction(front),
                    up: direction(up),
                    rollable: u8::from(rollable),
                    padding: [0; 2],
                }
            })
            .collect();
        out.slice(&sockets)
    })
}

fn text<'a>(json: &'a Value, key: &str) -> &'a str {
    json[key]
        .as_str()
        .unwrap_or_else(|| panic!("missing string {key} in {json}"))
}

fn int(json: &Value, key: &str) -> i32 {
    json[key]
        .as_i64()
        .and_then(|value| i32::try_from(value).ok())
        .unwrap_or_else(|| panic!("missing integer {key} in {json}"))
}

fn number(json: &Value, key: &str) -> f32 {
    json[key]
        .as_f64()
        .unwrap_or_else(|| panic!("missing number {key} in {json}")) as f32
}

fn flag(json: &Value, key: &str, mask: u8) -> u8 {
    if json[key]
        .as_bool()
        .unwrap_or_else(|| panic!("missing boolean {key} in {json}"))
    {
        mask
    } else {
        0
    }
}

fn tag(registry: &str, name: &str) -> TagKey {
    TagKey::lookup(registry, name).unwrap_or_else(|| panic!("unknown {registry} tag {name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_run_stops_at_extra_data_and_respects_replaced_lists() {
        let point = Tag::list([Tag::Int(2), Tag::Int(3), Tag::Int(4)]);
        let mut plain = Compound::new();
        plain.insert("pos", point.clone());
        plain.insert("state", 257);
        let mut extra = plain.clone();
        extra.insert("nbt", Compound::new());
        let mut template = Compound::new();
        template.insert("size", point);
        template.insert("entities", Tag::list([]));
        template.insert("blocks", Tag::list([plain.into(), extra.clone().into()]));
        let original = to_disk_bytes("", &template.into()).unwrap();

        let mut bytes = original.clone();
        let mut blocks = Vec::new();
        let offset = take_plain_blocks(&mut bytes, &mut blocks);
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].position, [2, 3, 4]);
        assert_eq!(blocks[0].state, 257);
        let root =
            glowberry_nbt::read_disk_compound_slice(&mut &bytes[offset..], Limits::unlimited())
                .unwrap();
        assert_eq!(root.list("blocks").unwrap(), &[Tag::compound(extra)]);

        // A duplicate key wins even when encoded with overlong modified UTF-8.
        for name in ["blocks".as_bytes(), b"\xc1\xa2locks"] {
            let mut bytes = original.clone();
            bytes.pop();
            bytes.push(9); // TAG_List
            bytes.extend_from_slice(&(name.len() as u16).to_be_bytes());
            bytes.extend_from_slice(name);
            bytes.extend_from_slice(&[0; 6]);
            blocks.clear();
            assert_eq!(take_plain_blocks(&mut bytes, &mut blocks), 0);
            assert!(blocks.is_empty());
            let root =
                glowberry_nbt::read_disk_compound_slice(&mut &bytes[..], Limits::unlimited())
                    .unwrap();
            assert!(root.list("blocks").unwrap().is_empty());
        }
    }

    #[test]
    fn looks_up_and_reads_baked_templates() {
        let fountain = find("minecraft:village/plains/town_centers/plains_fountain_01").unwrap();
        assert_eq!(size(fountain), [9, 4, 9]);
        assert_eq!(connectors(fountain).len(), 10);

        let content = templates();
        for (index, entry) in content.slice(*content).iter().enumerate() {
            let id = content.str(entry.name);
            assert_eq!(find(id), Some(index), "{id}");

            let payload = payload(index);
            let palettes = payload.slice(payload.palettes);
            let first_palette = payload.slice(palettes[0]);
            let blocks = payload.slice(payload.blocks);
            for &palette in palettes {
                let states = payload.slice(palette);
                assert_eq!(states.len(), first_palette.len(), "{id}");
            }
            for data in payload.slice(payload.data) {
                assert!((data.index as usize) < blocks.len(), "{id}");
                assert!(!payload.slice(data.nbt).is_empty(), "{id}");
            }
            for entity in payload.slice(payload.entities) {
                assert!(!payload.slice(entity.nbt).is_empty(), "{id}");
            }
            let positions = blocks
                .iter()
                .filter(|record| {
                    first_palette[usize::from(record.state)].block() == block::JIGSAW.block()
                })
                .map(|record| record.position.map(i32::from));
            assert!(
                connectors(index)
                    .iter()
                    .map(|socket| socket.position)
                    .eq(positions),
                "{id}"
            );
        }
    }
}
