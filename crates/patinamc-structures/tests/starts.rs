//! Starts against vanilla: every structure this crate builds, over a wide
//! area of several seeds, must start in the same chunks with the same
//! pieces as `tools/structure-probe starts` dumped.
//!
//! Skips unless `PATINAMC_STRUCTURE_PROBE` points at a directory holding
//! `starts/<seed>.txt`. Each begins with a line `area <x1> <z1> <x2> <z2>
//! [structures]`: the chunks it covers and, if not all, the structures it
//! was asked for.

use std::collections::BTreeMap;

use patinamc_features::decoration::Heightmap;
use patinamc_nbt::{Compound, Limits, read_disk_compound_slice};
use patinamc_structures::{
    Start, Structures, Terrain,
    definition::{Kind, STRUCTURES},
};
use patinamc_terrain::{Estimate, Generator};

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
    let Some(dir) = std::env::var_os("PATINAMC_STRUCTURE_PROBE") else {
        eprintln!("PATINAMC_STRUCTURE_PROBE unset: structure starts not checked");
        return;
    };
    let only = std::env::var("PATINAMC_STRUCTURE_ONLY").ok();
    // How many differing starts to describe, in full when more than one.
    let shown = std::env::var("PATINAMC_STRUCTURE_WRONG")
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
        let seed: i64 = path.file_stem().unwrap().to_str().unwrap().parse().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let area: Vec<&str> = text
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("area "))
            .expect("an area line")
            .split(' ')
            .collect();
        let [x1, z1, x2, z2]: [i32; 4] = std::array::from_fn(|i| area[i].parse().unwrap());
        let asked: Vec<&str> = area
            .get(4)
            .map_or(Vec::new(), |list| list.split(',').collect());
        let vanilla = dumped(&text);
        let generator = Generator::new(seed);
        let terrain = Estimated(&generator);
        let wanted = |id: &str| {
            only.as_deref().is_none_or(|only| id.contains(only))
                && (asked.is_empty() || asked.iter().any(|asked| id.contains(asked)))
        };
        let structures = Structures::with_unbuilt(seed).keeping(wanted);
        let mut ours: BTreeMap<(String, i32, i32), std::sync::Arc<Start>> = BTreeMap::new();
        for z in z1..=z2 {
            for x in x1..=x2 {
                for start in structures.starts_in(&terrain, (x, z)) {
                    ours.insert((start.id().to_owned(), x, z), start);
                }
            }
        }
        for definition in STRUCTURES {
            if definition.kind == Kind::Unsupported || !wanted(definition.id) {
                continue;
            }
            let (mut missing, mut extra, mut differ) = (Vec::new(), Vec::new(), Vec::new());
            let mut matched = 0;
            for (key, tag) in vanilla.iter().filter(|(key, _)| key.0 == definition.id) {
                match ours.get(key) {
                    None => missing.push((key.1, key.2)),
                    Some(start) if start.nbt() != *tag => differ.push((key.1, key.2)),
                    Some(start) => {
                        // What was written must read back the same.
                        assert_eq!(Start::from_nbt(tag).as_ref(), Some(&**start));
                        matched += 1;
                    }
                }
            }
            for key in ours.keys().filter(|key| key.0 == definition.id) {
                if !vanilla.contains_key(key) {
                    extra.push((key.1, key.2));
                }
            }
            checked += matched;
            if !(missing.is_empty() && extra.is_empty() && differ.is_empty()) {
                report.push(format!(
                    "seed {seed} {}: {matched} match, {} missing {:?}, {} extra {:?}, {} differ {:?}",
                    definition.id,
                    missing.len(),
                    &missing[..missing.len().min(8)],
                    extra.len(),
                    &extra[..extra.len().min(8)],
                    differ.len(),
                    &differ[..differ.len().min(8)],
                ));
                for &(x, z) in differ.iter().take(shown) {
                    let key = (definition.id.to_owned(), x, z);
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
    assert!(report.is_empty(), "{}", report.join("\n"));
    assert!(
        only.is_some() || checked > 1000,
        "only {checked} starts checked"
    );
}
