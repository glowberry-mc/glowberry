//! The structure template index and the deferred records it names.

use std::sync::OnceLock;

use glowberry_bake::{
    Content, Error, Pod, Section, Source, Span, Spec, Str, View, Writer, Zeroable,
};
use glowberry_data::{BlockState, block};
use glowberry_features::{block::Direction, template_source};
use glowberry_nbt::{Compound, Tag, to_disk_bytes};

use crate::pieces::jigsaw::Connector;

pub const IMAGE: Spec = Spec {
    name: "structures",
    fingerprint: glowberry_bake::fold(
        glowberry_bake::fingerprint(env!("GLOWBERRY_BAKE_FINGERPRINT")),
        glowberry_features::IMAGE.fingerprint,
    ),
    bake,
};

const FOLDERS: [(&str, bool); 13] = [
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
];

static CONTENT: Content<Span<Entry>> = Content::new(IMAGE);

#[derive(Default)]
struct Loaded {
    blocks: OnceLock<View<Payload>>,
    connectors: OnceLock<View<Span<Socket>>>,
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

fn entry(index: usize) -> View<Entry> {
    let content = CONTENT.get();
    content.image().view(&content.slice(*content)[index])
}

fn loaded(index: usize) -> &'static Loaded {
    &LOADED.get_or_init(|| {
        let count = CONTENT.get().len();
        (0..count).map(|_| Loaded::default()).collect()
    })[index]
}

pub(crate) fn find(id: &str) -> Option<usize> {
    let content = CONTENT.get();
    content
        .slice(*content)
        .binary_search_by(|entry| content.str(entry.name).cmp(id))
        .ok()
}

pub(crate) fn name(index: usize) -> &'static str {
    let entry = entry(index);
    entry.str(entry.name)
}

pub(crate) fn size(index: usize) -> [u8; 3] {
    entry(index).size
}

pub(crate) fn payload(index: usize) -> View<Payload> {
    *loaded(index).blocks.get_or_init(|| {
        let entry = entry(index);
        entry.image().section(entry.blocks)
    })
}

pub(crate) fn connectors(index: usize) -> impl Iterator<Item = Connector> {
    let entry = entry(index);
    let sockets = (!entry.connectors.is_empty()).then(|| {
        *loaded(index)
            .connectors
            .get_or_init(|| entry.image().section(entry.connectors))
    });
    sockets.into_iter().flat_map(|view| {
        view.slice(*view).iter().map(move |socket| Connector {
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

fn bake(source: &dyn Source, out: &mut Writer) -> Result<(), Error> {
    let mut entries = Vec::new();
    for (resource, omit_air) in template_source::resources(source, FOLDERS)? {
        let root = template_source::read(source, &resource)?;
        let palettes = palettes(&root);
        let connectors = socket_section(out, &root, &palettes[0]);
        let blocks = out.section(|out| bake_payload(out, &root, &palettes, omit_air));
        entries.push((
            resource.id,
            template_source::position(&root, "size"),
            blocks,
            connectors,
        ));
    }
    out.begin_index();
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
    let entries = out.slice(&entries);
    out.root(&entries);
    Ok(())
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

fn bake_payload(
    out: &mut Writer,
    root: &Compound,
    palettes: &[Vec<BlockState>],
    omit_air: bool,
) -> Payload {
    let mut blocks = Vec::new();
    let mut data = Vec::new();
    for record in root.compound_list("blocks").expect("a block list") {
        let state = u16::try_from(record.int("state").expect("a palette index")).unwrap();
        if omit_air
            && palettes
                .iter()
                .all(|palette| palette[usize::from(state)] == block::AIR)
        {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_up_and_reads_baked_templates() {
        let fountain = find("minecraft:village/plains/town_centers/plains_fountain_01").unwrap();
        assert_eq!(size(fountain), [9, 4, 9]);
        assert_eq!(connectors(fountain).count(), 10);

        let content = CONTENT.get();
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
                    .map(|socket| socket.position)
                    .eq(positions),
                "{id}"
            );
        }
    }
}
