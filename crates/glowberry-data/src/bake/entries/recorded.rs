//! Reads the packs of the broken entries recording as vanilla did.
//! See tools/datapack-probe/README.md.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    path::Path,
};

use glowberry_bake::{Error, LayeredSource, MemorySource};

use crate::registries::{is_open, trial};

/// What vanilla opens a world with and Glowberry turns down, as it has no
/// code for what the entry asks.
const UNSUPPORTED: [&str; 6] = [
    "effect_condition_context",
    "effect_exponent",
    "effect_function",
    "effect_summon",
    "effect_tick",
    "painting_title_selector",
];

/// What isn't up to an entry's own file: tags, and registries that packs
/// can't add to yet.
const ELSEWHERE: [&str; 4] = [
    "damage_tag_missing",
    "pot_empty",
    "table_enchantment",
    "timeline_clock",
];

fn collect(folder: &Path, prefix: &str, files: &mut BTreeMap<String, Vec<u8>>) {
    for entry in folder.read_dir().unwrap() {
        let entry = entry.unwrap();
        let path = format!("{prefix}{}", entry.file_name().to_str().unwrap());
        if entry.file_type().unwrap().is_dir() {
            collect(&entry.path(), &format!("{path}/"), files);
        } else {
            files.insert(path, std::fs::read(entry.path()).unwrap());
        }
    }
}

/// The directory and the id of a registry's entry, or of a tag.
fn split(path: &str) -> Option<(&str, String)> {
    let (namespace, rest) = path.strip_prefix("data/")?.split_once('/')?;
    let kind = match rest.strip_prefix("tags/") {
        Some(tag) => &rest[.."tags/".len() + tag.find('/')?],
        None => &rest[..rest.find('/')?],
    };
    let name = rest[kind.len() + 1..].strip_suffix(".json")?;
    Some((kind, format!("{namespace}:{name}")))
}

fn open(files: BTreeMap<String, Vec<u8>>) -> Result<(), String> {
    let ids: Vec<_> = files.keys().filter_map(|path| split(path)).collect();
    let entries = ids.iter().filter(|(kind, _)| is_open(kind));
    let tags: HashSet<_> = ids
        .iter()
        .filter_map(|(kind, id)| Some((kind.strip_prefix("tags/")?, &**id)))
        .collect();
    let source = LayeredSource {
        base: crate::tests::files(),
        overlay: MemorySource::new(files.clone()),
    };
    let baked = trial::run(entries.map(|(kind, id)| (*kind, &**id)), || {
        super::super::try_entries(&source)
    })?;
    let named: BTreeSet<[String; 3]> = baked.map_err(|error: Error| error.to_string())?;
    let missing = named.iter().find(|[registry, tag, _]| {
        let kind = registry.trim_start_matches("minecraft:");
        !tags.contains(&(kind, &**tag))
    });
    match missing {
        Some([registry, tag, path]) => Err(format!("{path}: unknown {registry} tag #{tag}")),
        None => Ok(()),
    }
}

#[test]
fn broken_entries_are_refused_as_vanilla_refuses_them() {
    let Some(folders) = std::env::var_os("GLOWBERRY_PACK_BROKEN_TRACE") else {
        return;
    };
    let mut wrong = Vec::new();
    let mut cases = 0;
    for folder in std::env::split_paths(&folders) {
        let rows = std::fs::read_to_string(folder.join("broken.tsv")).unwrap();
        let mut case = "";
        for row in rows.lines() {
            match row.split('\t').collect::<Vec<_>>()[..] {
                ["case", name] => case = name,
                ["opened", opened] if !ELSEWHERE.contains(&case) => {
                    cases += 1;
                    let mut files = BTreeMap::new();
                    collect(&folder.join("packs").join(case).join("p"), "", &mut files);
                    let ours = open(files);
                    let expected = opened == "True" && !UNSUPPORTED.contains(&case);
                    if ours.is_ok() != expected {
                        wrong.push(format!("{case}: vanilla {opened}, ours {ours:?}"));
                    } else if let Err(error) = ours {
                        println!("{case}: {error}");
                    }
                }
                _ => {}
            }
        }
    }
    assert!(cases > 0);
    assert!(wrong.is_empty(), "{cases} cases\n{}", wrong.join("\n"));
}
