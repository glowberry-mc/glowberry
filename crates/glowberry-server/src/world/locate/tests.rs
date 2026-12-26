use super::*;
use crate::world::generation::{End, Nether, Overworld};
use glowberry_data::{SyncedRegistry, TagKey};
use std::sync::atomic::{AtomicUsize, Ordering};

const BIOMES: &str = "minecraft:worldgen/biome";

/// What vanilla answered to one `/locate biome`: the member and block.
struct Case {
    dimension: String,
    from: [i32; 3],
    key: String,
    found: Option<(String, [i32; 3])>,
}

fn cases(trace: &str) -> Vec<Case> {
    let mut rows = trace.lines();
    let mut cases = Vec::new();
    while let Some(row) = rows.next() {
        let Some(command) = row.strip_prefix("command\t") else {
            continue;
        };
        let words: Vec<_> = command.split(' ').collect();
        let [
            "execute",
            "in",
            dimension,
            "positioned",
            x,
            y,
            z,
            "run",
            "locate",
            "biome",
            key,
        ] = words[..]
        else {
            continue;
        };
        let reply = rows.next().unwrap().split('\t').nth(2).unwrap();
        let reply: serde_json::Value = serde_json::from_str(reply).unwrap();
        let found = reply["with"].as_array().map(|args| {
            let name = args[0][""].as_str().unwrap();
            let name = name
                .split_once(" (")
                .map_or(name, |(_, id)| id.trim_end_matches(')'));
            let at = &args[1]["with"][0]["with"];
            let number = |value: &serde_json::Value| {
                let value = value.get("").unwrap_or(value);
                value
                    .as_i64()
                    .or_else(|| value.as_str()?.parse().ok())
                    .unwrap() as i32
            };
            (name.to_owned(), [0, 1, 2].map(|axis| number(&at[axis])))
        });
        cases.push(Case {
            dimension: dimension.to_owned(),
            from: [x, y, z].map(|n| n.parse::<f64>().unwrap().floor() as i32),
            key: key.to_owned(),
            found,
        });
    }
    cases
}

#[test]
fn biomes_match_vanilla() {
    let Some(dir) = std::env::var_os("GLOWBERRY_LOCATE_TRACE") else {
        return;
    };
    let trace = std::path::Path::new(&dir).join("locate/locate.tsv");
    let cases = cases(&std::fs::read_to_string(trace).unwrap());
    assert!(!cases.is_empty());
    let (overworld, nether, end) = (
        Overworld::new(42, true),
        Nether::new(42, true),
        End::new(42, true),
    );
    let registry = SyncedRegistry::get(BIOMES).unwrap();
    let next = AtomicUsize::new(0);
    let wrong = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                while let Some(case) = cases.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let (generator, low, high): (&dyn Staged, _, _) = match &*case.dimension {
                        "minecraft:overworld" => (&overworld, -63, 320),
                        "minecraft:the_nether" => (&nether, 1, 256),
                        _ => (&end, 1, 256),
                    };
                    let wanted = match case.key.strip_prefix('#') {
                        Some(tag) => TagKey::lookup(BIOMES, tag).unwrap().ids().to_vec(),
                        None => vec![registry.id_of(&case.key).unwrap() as u16],
                    };
                    let (reply, result) = channel();
                    let mut search = Some(BiomeSearch {
                        from: case.from,
                        heights: heights(case.from[1], low, high),
                        wanted,
                        ring: 0,
                        reply,
                    });
                    while let Some(rest) = search {
                        search = rest.run(generator);
                    }
                    let found = result
                        .recv()
                        .unwrap()
                        .map(|(at, id)| (registry.entries[usize::from(id)].to_owned(), at));
                    if found != case.found {
                        wrong.lock().unwrap().push(format!(
                            "{} {:?} {}: {found:?}, not {:?}",
                            case.dimension, case.from, case.key, case.found
                        ));
                    }
                }
            });
        }
    });
    let wrong = wrong.into_inner().unwrap();
    assert!(
        wrong.is_empty(),
        "{} of {} differ:\n{}",
        wrong.len(),
        cases.len(),
        wrong[..wrong.len().min(20)].join("\n")
    );
}
