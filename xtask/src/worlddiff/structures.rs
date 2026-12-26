//! Structure records compared between two worlds, and the blocks, block
//! entities and entities inside the boxes of the structures both have.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use glowberry_anvil::{ChunkData, Compression, EntityChunk, RegionStorage, chunk::Kind};
use glowberry_nbt::{Compound, Tag};
use serde::Serialize;

use super::{
    Square,
    compare::{Match, unpack_value},
    generate::{check_interrupt, is_full, read_chunk, regions},
};
use crate::Result;

/// How many differences a structure lists in full.
const EXAMPLES: usize = 12;

#[derive(Default, Serialize)]
pub struct Report {
    /// Starts both worlds saved in the same chunk.
    pub shared: Vec<Shared>,
    /// By structure, the start chunks only one world has.
    pub left_only: BTreeMap<String, Vec<[i32; 2]>>,
    pub right_only: BTreeMap<String, Vec<[i32; 2]>>,
    /// By structure, the chunks whose references to it agree.
    pub references: BTreeMap<String, Match>,
}

#[derive(Serialize)]
pub struct Shared {
    pub id: String,
    pub chunk: [i32; 2],
    /// Whether the saved starts are the same NBT.
    pub same_record: bool,
    /// Blocks inside the pieces' boxes, where both worlds have the chunk.
    pub blocks: Match,
    /// Block entities there: their id, loot table and loot seed.
    pub block_entities: Match,
    /// Entities there: their id and position.
    pub entities: Match,
    pub examples: Vec<String>,
}

/// A chunk's `structures` compound.
fn records(chunk: &ChunkData) -> Option<&Compound> {
    chunk.extra.compound("structures")
}

/// The valid starts a chunk saved, by structure.
fn starts(chunk: &ChunkData) -> BTreeMap<&str, &Compound> {
    records(chunk)
        .and_then(|records| records.compound("starts"))
        .into_iter()
        .flat_map(Compound::iter)
        .filter_map(|(id, start)| Some((id, start.as_compound()?)))
        .filter(|(_, start)| start.str("id") != Some("INVALID"))
        .collect()
}

fn references(chunk: &ChunkData) -> BTreeMap<&str, Vec<i64>> {
    records(chunk)
        .and_then(|records| records.compound("References"))
        .into_iter()
        .flat_map(Compound::iter)
        .filter_map(|(id, chunks)| {
            let mut chunks = chunks.as_long_array()?.to_vec();
            chunks.sort_unstable();
            (!chunks.is_empty()).then_some((id, chunks))
        })
        .collect()
}

/// The boxes of a saved start's pieces.
fn boxes(start: &Compound) -> Vec<[i32; 6]> {
    start
        .compound_list("Children")
        .into_iter()
        .flatten()
        .filter_map(|piece| piece.int_array("BB")?.try_into().ok())
        .collect()
}

/// Where two saved starts differ: each key of the start and of each pair of
/// pieces that isn't the same in both.
fn record_differences(ours: &Compound, theirs: &Compound) -> Vec<String> {
    fn keys(label: &str, ours: &Compound, theirs: &Compound, found: &mut Vec<String>) {
        let all: BTreeSet<&str> = ours
            .iter()
            .chain(theirs.iter())
            .map(|(key, _)| key)
            .collect();
        for key in all.into_iter().filter(|&key| key != "Children") {
            let [a, b] = [ours.get(key), theirs.get(key)];
            if a != b {
                found.push(format!("record, {label}{key}: {a:?} / {b:?}"));
            }
        }
    }
    let pieces = |start: &Compound| -> Vec<Compound> {
        start
            .compound_list("Children")
            .into_iter()
            .flatten()
            .cloned()
            .collect()
    };
    let mut found = Vec::new();
    keys("", ours, theirs, &mut found);
    let [a, b] = [pieces(ours), pieces(theirs)];
    if a.len() != b.len() {
        found.push(format!("record, pieces: {} / {}", a.len(), b.len()));
    }
    for (index, (a, b)) in a.iter().zip(&b).enumerate() {
        keys(&format!("piece {index} "), a, b, &mut found);
    }
    found
}

/// The block state saved at a position, as `name[key=value,...]`.
fn state_at(chunk: &ChunkData, x: i32, y: i32, z: i32) -> Result<String> {
    let Some(blocks) = chunk
        .sections
        .iter()
        .find(|section| i32::from(section.y) == y >> 4)
        .and_then(|section| section.block_states.as_ref())
    else {
        return Ok("minecraft:air".into());
    };
    let entry = if let [only] = &blocks.palette[..] {
        only
    } else {
        let index = ((y & 15) << 8 | (z & 15) << 4 | (x & 15)) as usize;
        let bits = blocks.bits(Kind::BlockStates.min_bits());
        let data = blocks.data.as_deref().ok_or("missing palette data")?;
        blocks
            .palette
            .get(unpack_value(data, usize::from(bits), index) as usize)
            .ok_or("palette index out of bounds")?
    };
    let mut properties: Vec<_> = entry.properties.iter().flatten().collect();
    properties.sort_unstable();
    let properties: Vec<_> = properties
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect();
    Ok(if properties.is_empty() {
        entry.name.to_string()
    } else {
        format!("{}[{}]", entry.name, properties.join(","))
    })
}

/// What a block entity is compared by.
fn block_entity(chunk: &ChunkData, pos: [i32; 3]) -> Option<String> {
    let found = chunk
        .extra
        .compound_list("block_entities")?
        .find(|entity| [entity.int("x"), entity.int("y"), entity.int("z")] == pos.map(Some))?;
    Some(format!(
        "{} {} {}",
        found.str("id").unwrap_or("?"),
        found.str("LootTable").unwrap_or("-"),
        found
            .long("LootTableSeed")
            .map_or("-".into(), |seed| seed.to_string()),
    ))
}

/// The entities of an entity chunk inside any of `boxes`, as id and
/// position, sorted.
fn entities(
    storage: &mut RegionStorage,
    chunk: (i32, i32),
    boxes: &[[i32; 6]],
) -> Result<Vec<String>> {
    let Some(bytes) = storage.read(chunk.0, chunk.1)? else {
        return Ok(Vec::new());
    };
    let mut found: Vec<String> = EntityChunk::from_bytes(&bytes)?
        .entities
        .iter()
        .filter_map(|entity| {
            let [Tag::Double(x), Tag::Double(y), Tag::Double(z)] = entity.list("Pos")? else {
                return None;
            };
            let block = [x.floor() as i32, y.floor() as i32, z.floor() as i32];
            boxes
                .iter()
                .any(|bb| (0..3).all(|axis| (bb[axis]..=bb[axis + 3]).contains(&block[axis])))
                .then(|| format!("{} {x:.3} {y:.3} {z:.3}", entity.str("id").unwrap_or("?")))
        })
        .collect();
    found.sort_unstable();
    Ok(found)
}

pub fn worlds(left: &Path, right: &Path, square: Square) -> Result<Report> {
    let mut chunks = [left, right].map(|run| regions(run, square.dimension));
    let heights = square.dimension.heights();
    let mut entity_chunks = [left, right].map(|run| {
        RegionStorage::new(
            square.dimension.folder(run).join("entities"),
            Compression::default(),
            16,
        )
    });
    let mut report = Report::default();
    let mut shared = Vec::new();
    for (x, z) in square.positions() {
        check_interrupt()?;
        let [Some(a), Some(b)] = [
            read_chunk(&mut chunks[0], x, z)?,
            read_chunk(&mut chunks[1], x, z)?,
        ] else {
            continue;
        };
        if !is_full(&a) || !is_full(&b) {
            continue;
        }
        let (ours, theirs) = (starts(&a), starts(&b));
        for (&id, &start) in &ours {
            match theirs.get(id) {
                Some(&other) => shared.push((
                    id.to_owned(),
                    [x, z],
                    start.clone(),
                    record_differences(start, other),
                )),
                None => report.left_only.entry(id.into()).or_default().push([x, z]),
            }
        }
        for &id in theirs.keys().filter(|&&id| !ours.contains_key(id)) {
            report.right_only.entry(id.into()).or_default().push([x, z]);
        }
        let (ours, theirs) = (references(&a), references(&b));
        let ids: BTreeSet<&str> = ours.keys().chain(theirs.keys()).copied().collect();
        for id in ids {
            report
                .references
                .entry(id.into())
                .or_default()
                .record(ours.get(id) != theirs.get(id));
        }
    }

    for (id, chunk, start, record) in shared {
        let boxes = boxes(&start);
        let mut result = Shared {
            id,
            chunk,
            same_record: record.is_empty(),
            blocks: Match::default(),
            block_entities: Match::default(),
            entities: Match::default(),
            // Half the list at most, so differing blocks still show.
            examples: record.into_iter().take(EXAMPLES / 2).collect(),
        };
        let mut example = |text: String| {
            if result.examples.len() < EXAMPLES {
                result.examples.push(text);
            }
        };
        let touched: BTreeSet<(i32, i32)> = boxes
            .iter()
            .flat_map(|bb| {
                ((bb[2] >> 4)..=(bb[5] >> 4))
                    .flat_map(move |z| ((bb[0] >> 4)..=(bb[3] >> 4)).map(move |x| (x, z)))
            })
            .collect();
        let [min_x, min_z, max_x, max_z] = square.bounds();
        for (cx, cz) in touched {
            check_interrupt()?;
            if !(min_x..=max_x).contains(&cx) || !(min_z..=max_z).contains(&cz) {
                continue;
            }
            let [Some(a), Some(b)] = [
                read_chunk(&mut chunks[0], cx, cz)?,
                read_chunk(&mut chunks[1], cx, cz)?,
            ] else {
                continue;
            };
            if !is_full(&a) || !is_full(&b) {
                continue;
            }
            // Boxes overlap, so each block is looked at once.
            let mut seen = BTreeSet::new();
            for bb in &boxes {
                for y in bb[1].max(*heights.start())..=bb[4].min(*heights.end()) {
                    for z in bb[2].max(cz * 16)..=bb[5].min(cz * 16 + 15) {
                        for x in bb[0].max(cx * 16)..=bb[3].min(cx * 16 + 15) {
                            if !seen.insert([x, y, z]) {
                                continue;
                            }
                            let [ours, theirs] = [state_at(&a, x, y, z)?, state_at(&b, x, y, z)?];
                            result.blocks.record(ours != theirs);
                            if ours != theirs {
                                example(format!("{x} {y} {z}: {ours} / {theirs}"));
                            }
                            let pos = [x, y, z];
                            let [ours, theirs] = [block_entity(&a, pos), block_entity(&b, pos)];
                            if ours.is_some() || theirs.is_some() {
                                result.block_entities.record(ours != theirs);
                                if ours != theirs {
                                    example(format!("{x} {y} {z}: {ours:?} / {theirs:?}"));
                                }
                            }
                        }
                    }
                }
            }
            let ours = entities(&mut entity_chunks[0], (cx, cz), &boxes)?;
            let theirs = entities(&mut entity_chunks[1], (cx, cz), &boxes)?;
            compare_entities(&ours, &theirs, &mut result.entities, &mut example);
        }
        report.shared.push(result);
    }
    Ok(report)
}

fn compare_entities(
    ours: &[String],
    theirs: &[String],
    counts: &mut Match,
    mut example: impl FnMut(String),
) {
    // The two lists are sorted, so each match consumes exactly one copy.
    let mut right = theirs.iter().peekable();
    for entity in ours {
        while let Some(extra) = right.next_if(|other| *other < entity) {
            counts.record(true);
            example(format!("entity only on the right: {extra}"));
        }
        let missing = right.next_if_eq(&entity).is_none();
        counts.record(missing);
        if missing {
            example(format!("entity only on the left: {entity}"));
        }
    }
    for extra in right {
        counts.record(true);
        example(format!("entity only on the right: {extra}"));
    }
}

#[test]
fn repeated_entities_count_once_per_copy() {
    let left = ["a", "a", "b", "c", "c"].map(String::from);
    let right = ["a", "b", "b", "c", "c"].map(String::from);
    let mut counts = Match::default();
    let mut examples = Vec::new();
    compare_entities(&left, &right, &mut counts, |line| examples.push(line));
    assert_eq!((counts.total, counts.mismatches), (6, 2));
    assert_eq!(
        examples,
        ["entity only on the left: a", "entity only on the right: b"]
    );
}
