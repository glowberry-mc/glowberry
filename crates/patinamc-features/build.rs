//! Packs the vanilla worldgen data carvers and features need into one
//! minified JSON file the crate embeds: each biome's carvers and feature
//! steps, every carver, configured feature, placed feature and block state
//! provider by id, and the overworld's biomes in its biome source's order.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    env,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

use serde_json::{Map, Value};

fn main() {
    let data_dir = env::var_os("PATINAMC_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/generated"));
    let version = data_dir.join("version.json");
    println!("cargo:rerun-if-env-changed=PATINAMC_DATA_DIR");
    println!("cargo:rerun-if-changed={}", version.display());
    assert!(
        version.exists(),
        "no vanilla data at {}. Run `cargo xtask datagen` first.",
        data_dir.display()
    );
    let worldgen = data_dir.join("data/minecraft/worldgen");
    let mut root = Map::new();
    for registry in [
        "carver",
        "feature",
        "placed_feature",
        "block_state_provider",
    ] {
        let mut entries = Map::new();
        collect(&worldgen.join(registry), "", &mut entries);
        root.insert(registry.into(), Value::Object(entries));
    }
    let mut biomes = Map::new();
    let mut files = Map::new();
    collect(&worldgen.join("biome"), "", &mut files);
    for (name, biome) in files {
        let mut kept = Map::new();
        for key in ["carvers", "features", "temperature", "temperature_modifier"] {
            if let Some(value) = biome.get(key) {
                kept.insert(key.into(), value.clone());
            }
        }
        biomes.insert(name, Value::Object(kept));
    }
    root.insert("biome".into(), Value::Object(biomes));
    // The overworld's biomes in the order its biome source lists them, which
    // decides how features are ordered within a step.
    let report = data_dir.join("reports/biome_parameters/minecraft/overworld.json");
    let report: Value = serde_json::from_str(&fs::read_to_string(&report).unwrap()).unwrap();
    let mut order: Vec<Value> = Vec::new();
    for entry in report["biomes"].as_array().expect("a biome list") {
        if !order.contains(&entry["biome"]) {
            order.push(entry["biome"].clone());
        }
    }
    root.insert("overworld_biomes".into(), Value::Array(order));
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(
        out_dir.join("features.json"),
        Value::Object(root).to_string(),
    )
    .unwrap();
    write_block_tag_order(&data_dir, &out_dir.join("block_tag_order.rs"));
}

/// Emits every block tag in vanilla's JSON declaration order (deduplicated) as
/// static rodata, for providers like `minecraft:random_block` that index a tag.
fn write_block_tag_order(data_dir: &Path, out_path: &Path) {
    let registries: Value = serde_json::from_str(
        &fs::read_to_string(data_dir.join("reports/registries.json")).unwrap(),
    )
    .unwrap();
    let mut block_ids: HashMap<String, u16> = HashMap::new();
    for (name, entry) in registries["minecraft:block"]["entries"]
        .as_object()
        .expect("block registry entries")
    {
        let id = entry["protocol_id"].as_u64().expect("protocol_id") as u16;
        block_ids.insert(name.clone(), id);
    }

    let mut raw: BTreeMap<String, Value> = BTreeMap::new();
    let mut entries = Map::new();
    collect(
        &data_dir.join("data/minecraft/tags/block"),
        "",
        &mut entries,
    );
    for (name, val) in entries {
        raw.insert(name, val);
    }

    let mut code = String::from("pub static BLOCK_TAG_ORDER: &[(&str, &[u16])] = &[\n");
    for name in raw.keys() {
        let mut ordered = Vec::new();
        let mut seen = HashSet::new();
        resolve_tag_order(
            name,
            &raw,
            &block_ids,
            &mut ordered,
            &mut seen,
            &mut Vec::new(),
        );
        writeln!(code, "    ({name:?}, &{ordered:?}),").unwrap();
    }
    code.push_str("];\n");
    fs::write(out_path, code).unwrap();
}

fn resolve_tag_order(
    name: &str,
    tags: &BTreeMap<String, Value>,
    ids: &HashMap<String, u16>,
    out: &mut Vec<u16>,
    seen: &mut HashSet<u16>,
    stack: &mut Vec<String>,
) {
    if stack.iter().any(|s| s == name) {
        return;
    }
    let Some(tag) = tags.get(name) else {
        return;
    };
    stack.push(name.to_owned());
    for value in tag["values"].as_array().expect("tag values") {
        let entry = match value {
            Value::String(s) => s.as_str(),
            Value::Object(o) => o["id"].as_str().expect("tag entry id"),
            _ => continue,
        };
        if let Some(sub) = entry.strip_prefix('#') {
            resolve_tag_order(sub, tags, ids, out, seen, stack);
        } else if let Some(&id) = ids.get(entry)
            && seen.insert(id)
        {
            out.push(id);
        }
    }
    stack.pop();
}

/// Reads every JSON file under `dir` into `into`, keyed by namespaced id.
fn collect(dir: &Path, prefix: &str, into: &mut Map<String, Value>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("reading {}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        let stem = path.file_stem().unwrap().to_str().unwrap().to_owned();
        if path.is_dir() {
            collect(&path, &format!("{prefix}{stem}/"), into);
        } else if path.extension().is_some_and(|e| e == "json") {
            let json = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
            into.insert(format!("minecraft:{prefix}{stem}"), json);
        }
    }
}
