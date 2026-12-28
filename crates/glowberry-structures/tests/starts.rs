//! Starts against vanilla: every structure this crate builds, over a wide
//! area of several seeds, must start in the same chunks with the same
//! pieces as `tools/structure-probe starts` dumped.
//!
//! Skips unless `GLOWBERRY_STRUCTURE_PROBE` points at a directory holding
//! `starts/<seed>.txt`, with `nether_` or `end_` before the seed for the other
//! dimensions. Each begins with `area <x1> <z1> <x2> <z2> [structures]`, the chunks
//! it covers and, if not all, the structures it was asked for.

use std::collections::BTreeMap;

use glowberry_features::decoration::Heightmap;
use glowberry_nbt::{Compound, Limits, read_disk_compound_slice};
use glowberry_structures::{
    Start, Structures, Terrain,
    definition::{Kind, structures as definitions},
};
use glowberry_terrain::{Estimate, Generator};

struct Estimated<'a>(&'a Generator);

impl Terrain for Estimated<'_> {
    fn height(&self, heightmap: Heightmap, x: i32, z: i32) -> i32 {
        self.0
            .base_height(x, z, heightmap == Heightmap::WorldSurfaceWg)
    }
    fn biome(&self, [x, y, z]: [i32; 3]) -> u16 {
        self.0.biome_at_quart(x, y, z)
    }

    fn biome_with_previous(&self, cell: [i32; 3], last: &mut Option<u16>) -> u16 {
        self.0.biome_at_quart_with_previous(cell, last)
    }
    fn column_may_have_biome(&self, x: i32, z: i32, tag: glowberry_data::TagKey) -> bool {
        self.0
            .column_may_have_biome(&mut glowberry_terrain::Scratch::default(), x, z, |id| {
                tag.contains(id)
            })
    }
    fn sea_level(&self) -> i32 {
        self.0.sea_level()
    }
    fn column(&self, x: i32, z: i32) -> Box<[Estimate]> {
        self.0.base_column(x, z)
    }
    fn is_cold(&self, biome: u16, block: [i32; 3]) -> bool {
        self.0.is_cold(biome, block)
    }
}

/// The Nether's ground: the same everywhere up a column of biomes.
struct EstimatedNether<'a>(&'a glowberry_terrain::Nether);

impl Terrain for EstimatedNether<'_> {
    fn height(&self, heightmap: Heightmap, x: i32, z: i32) -> i32 {
        self.0
            .base_height(x, z, heightmap == Heightmap::WorldSurfaceWg)
    }
    fn biome(&self, [x, _, z]: [i32; 3]) -> u16 {
        self.0.biome_at_quart(x, z)
    }
    fn sea_level(&self) -> i32 {
        self.0.sea_level()
    }
    fn min_y(&self) -> i32 {
        self.0.noise_min_y()
    }
    fn top_y(&self) -> i32 {
        self.0.noise_max_y()
    }
    fn column(&self, x: i32, z: i32) -> Box<[Estimate]> {
        self.0.base_column(x, z)
    }
    fn is_cold(&self, _: u16, _: [i32; 3]) -> bool {
        false
    }
}

/// Every start of `structures` in a box of chunks, by structure id and chunk.
fn found(
    structures: &Structures,
    terrain: &impl Terrain,
    [x1, z1, x2, z2]: [i32; 4],
) -> BTreeMap<(String, i32, i32), std::sync::Arc<Start>> {
    let mut ours = BTreeMap::new();
    for z in z1..=z2 {
        for x in x1..=x2 {
            for start in structures.starts_in(terrain, (x, z)) {
                ours.insert((start.id().to_owned(), x, z), start);
            }
        }
    }
    ours
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len() / 2)
        .map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

/// Vanilla's starts from a dump, by structure id and chunk.
fn dumped(text: &str) -> BTreeMap<(String, i32, i32), Compound> {
    let mut starts = BTreeMap::new();
    let mut current = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("start ") {
            let fields: Vec<&str> = rest.split(' ').collect();
            current = Some((
                fields[1].to_owned(),
                fields[2].parse().unwrap(),
                fields[3].parse().unwrap(),
            ));
        } else if let Some(hex) = line.strip_prefix("nbt ") {
            let bytes = unhex(hex);
            let tag = read_disk_compound_slice(&mut &bytes[..], Limits::unlimited()).unwrap();
            starts.insert(current.take().expect("a start before its nbt"), tag);
        }
    }
    starts
}

#[test]
fn starts_match_vanilla() {
    let Some(dir) = std::env::var_os("GLOWBERRY_STRUCTURE_PROBE") else {
        eprintln!("GLOWBERRY_STRUCTURE_PROBE unset: structure starts not checked");
        return;
    };
    let only = std::env::var("GLOWBERRY_STRUCTURE_ONLY").ok();
    // How many differing starts to describe, in full when more than one.
    let shown = std::env::var("GLOWBERRY_STRUCTURE_WRONG")
        .ok()
        .and_then(|count| count.parse().ok())
        .unwrap_or(1);
    let mut files: Vec<_> = std::fs::read_dir(std::path::Path::new(&dir).join("starts"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no start dumps");
    let mut report = Vec::new();
    let mut checked = 0;
    for path in files {
        let stem = path.file_stem().unwrap().to_str().unwrap();
        let nether = stem.strip_prefix("nether_");
        let end = stem.strip_prefix("end_");
        let seed: i64 = nether.or(end).unwrap_or(stem).parse().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let area: Vec<&str> = text
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("area "))
            .expect("an area line")
            .split(' ')
            .collect();
        let corners: [i32; 4] = std::array::from_fn(|i| area[i].parse().unwrap());
        let asked: Vec<&str> = area
            .get(4)
            .map_or(Vec::new(), |list| list.split(',').collect());
        let vanilla = dumped(&text);
        let wanted = |id: &str| {
            only.as_deref().is_none_or(|only| id.contains(only))
                && (asked.is_empty() || asked.iter().any(|asked| id.contains(asked)))
        };
        // Where two biomes are equally near, vanilla's answer hangs on
        // what its thread looked up last. A start that turns on such a
        // cell is left out of the count.
        let mut tied: Box<dyn Fn(&Compound) -> bool> = Box::new(|_| false);
        let ours = if end.is_some() {
            let structures = Structures::end(seed).keeping(wanted);
            found(&structures, &glowberry_terrain::End::new(seed), corners)
        } else if nether.is_some() {
            let generator = std::rc::Rc::new(glowberry_terrain::Nether::new(seed));
            let structures = Structures::nether_with_unbuilt(seed).keeping(wanted);
            let ours = found(&structures, &EstimatedNether(&generator), corners);
            tied = Box::new(move |start| {
                let first = start
                    .list("Children")
                    .and_then(|pieces| pieces[0].as_compound());
                first
                    .and_then(|piece| Some((piece.int("TPX")?, piece.int("TPZ")?)))
                    .is_some_and(|(x, z)| generator.biome_tied(x >> 2, z >> 2))
            });
            ours
        } else {
            let generator = Generator::new(seed);
            let structures = Structures::with_unbuilt(seed).keeping(wanted);
            found(&structures, &Estimated(&generator), corners)
        };
        for definition in definitions() {
            if matches!(definition.kind(), Kind::Unsupported) || !wanted(definition.id()) {
                continue;
            }
            let (mut missing, mut extra, mut differ) = (Vec::new(), Vec::new(), Vec::new());
            let mut matched = 0;
            for (key, tag) in vanilla.iter().filter(|(key, _)| key.0 == definition.id()) {
                match ours.get(key) {
                    None if tied(tag) => eprintln!("{stem} {key:?}: a tie between biomes"),
                    None => missing.push((key.1, key.2)),
                    Some(start) if start.nbt() != *tag => differ.push((key.1, key.2)),
                    Some(start) => {
                        // What was written must read back the same.
                        assert_eq!(
                            Start::from_nbt(definition.id(), tag).as_ref(),
                            Some(&**start)
                        );
                        matched += 1;
                    }
                }
            }
            for (key, start) in ours.iter().filter(|(key, _)| key.0 == definition.id()) {
                if vanilla.contains_key(key) {
                    continue;
                }
                if tied(&start.nbt()) {
                    eprintln!("{stem} {key:?}: a tie between biomes");
                } else {
                    extra.push((key.1, key.2));
                }
            }
            checked += matched;
            if !(missing.is_empty() && extra.is_empty() && differ.is_empty()) {
                report.push(format!(
                    "{stem} {}: {matched} match, {} missing {:?}, {} extra {:?}, {} differ {:?}",
                    definition.id(),
                    missing.len(),
                    &missing[..missing.len().min(8)],
                    extra.len(),
                    &extra[..extra.len().min(8)],
                    differ.len(),
                    &differ[..differ.len().min(8)],
                ));
                for &(x, z) in differ.iter().take(shown) {
                    let key = (definition.id().to_owned(), x, z);
                    let (ours, theirs) = (ours[&key].nbt(), &vanilla[&key]);
                    let pieces = |tag: &Compound| tag.list("Children").map_or(0, <[_]>::len);
                    report.push(format!(
                        "  at {x} {z}: {} pieces ours, {} theirs",
                        pieces(&ours),
                        pieces(theirs)
                    ));
                    if shown > 1 {
                        report.push(format!("    ours   {ours:?}\n    theirs {theirs:?}"));
                    }
                }
            }
        }
    }
    eprintln!("{checked} starts match");
    assert!(report.is_empty(), "{}", report.join("\n"));
    assert!(
        only.is_some() || checked > 1000,
        "only {checked} starts checked"
    );
}

#[test]
fn overlay_keeps_piece_order_and_expands_only_the_start() {
    use glowberry_nbt::Tag;
    use glowberry_structures::Bounds;

    let boxes = [
        Bounds::spanning([4, 3, 2], [12, 6, 8]),
        Bounds::spanning([-3, 2, 6], [2, 4, 10]),
    ];
    let tag = Compound::new().with("ChunkX", 0).with("ChunkZ", 0).with(
        "Children",
        Tag::list(boxes.map(|b| Tag::from(Compound::new().with("BB", b.nbt())))),
    );
    let (bounds, pieces) = Start::saved_bounds("minecraft:stronghold", &tag, |b| b).unwrap();
    assert_eq!(pieces, boxes);
    assert_eq!(bounds, Bounds::spanning([-15, -10, -10], [24, 18, 22]));
}

#[test]
fn saved_overlay_bounds_reject_inversion_and_saturate_at_the_limits() {
    use glowberry_nbt::Tag;
    use glowberry_structures::Bounds;
    let read = |bounds: Bounds| {
        let child = Compound::new().with("BB", bounds.nbt());
        let tag = Compound::new()
            .with("ChunkX", 0)
            .with("ChunkZ", 0)
            .with("Children", Tag::list([Tag::from(child)]));
        Start::saved_bounds("minecraft:stronghold", &tag, |b| b)
    };
    let bounds = Bounds::spanning([i32::MIN, 0, 1], [2, 3, i32::MAX]);
    let (outer, pieces) = read(bounds).unwrap();
    assert_eq!(
        outer,
        Bounds::spanning([i32::MIN, -12, -11], [14, 15, i32::MAX])
    );
    assert_eq!(pieces, [bounds]);
    assert!(
        read(Bounds {
            min: [0, 1, 0],
            max: [0; 3]
        })
        .is_none()
    );
}
