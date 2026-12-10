//! Packs the vanilla worldgen data carvers and features need into one
//! minified JSON file the crate embeds: each biome's carvers and feature
//! steps, every carver, configured feature, placed feature and block state
//! provider by id, the processor lists features name, and the overworld's
//! biomes in its biome source's order. Structure templates become static
//! tables instead.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    env,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

use patinamc_nbt::{Compound, Limits, read_gzip_file};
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
    // Only the processor lists features name: the rest belong to structures.
    let mut processors = Map::new();
    collect(&worldgen.join("processor_list"), "", &mut processors);
    let named: HashSet<&str> = root["feature"]
        .as_object()
        .unwrap()
        .values()
        .flat_map(|feature| ["fossil_processors", "overlay_processors"].map(|key| &feature[key]))
        .filter_map(Value::as_str)
        .collect();
    processors.retain(|id, _| named.contains(id.as_str()));
    root.insert("processor_list".into(), Value::Object(processors));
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
    // Each dimension's biomes in the order its biome source lists them, which
    // decides how features are ordered within a step.
    for dimension in ["overworld", "nether"] {
        let report = data_dir.join(format!(
            "reports/biome_parameters/minecraft/{dimension}.json"
        ));
        let report: Value = serde_json::from_str(&fs::read_to_string(&report).unwrap()).unwrap();
        let mut order: Vec<Value> = Vec::new();
        for entry in report["biomes"].as_array().expect("a biome list") {
            if !order.contains(&entry["biome"]) {
                order.push(entry["biome"].clone());
            }
        }
        root.insert(format!("{dimension}_biomes"), Value::Array(order));
    }
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(
        out_dir.join("features.json"),
        Value::Object(root).to_string(),
    )
    .unwrap();
    write_block_tag_order(&data_dir, &out_dir.join("block_tag_order.rs"));
    write_templates(&data_dir, &out_dir.join("templates.rs"));
    write_sine_table(&out_dir.join("sine_table.rs"));
}

/// Emits a quarter-wave sine table (16,385 `f32` entries, 64 KiB in rodata)
/// covering Minecraft's 65,536-step quantised trig without calling `libm`.
fn write_sine_table(out_path: &Path) {
    let mut code = String::with_capacity(16_385 * 14 + 128);
    code.push_str("static QUARTER_SINE: [f32; 16385] = [\n");
    for i in 0..=16_384u32 {
        let bits = ((f64::from(i) * std::f64::consts::TAU / 65536.0).sin() as f32).to_bits();
        writeln!(code, "    f32::from_bits(0x{bits:08x}),").unwrap();
    }
    code.push_str("];\n");
    fs::write(out_path, code).unwrap();
}

/// Emits the fossil and spring templates `cargo xtask datagen` took from the server
/// jar as static rodata: each one's size, then each block's position and
/// state id in the file's order. The other templates there belong to
/// `patinamc-structures`.
fn write_templates(data_dir: &Path, out_path: &Path) {
    let structure = data_dir.join("data/minecraft/structure");
    let blocks: Value =
        serde_json::from_str(&fs::read_to_string(data_dir.join("reports/blocks.json")).unwrap())
            .unwrap();
    let mut files = Vec::new();
    for folder in ["fossil", "spring"] {
        let dir = structure.join(folder);
        println!("cargo:rerun-if-changed={}", dir.display());
        assert!(
            dir.is_dir(),
            "no structure templates at {}. Rerun `cargo xtask datagen`.",
            dir.display()
        );
        collect_templates(&dir, &format!("{folder}/"), &mut files);
    }
    let mut code = String::from("pub static TEMPLATES: &[(&str, Template)] = &[\n");
    for (id, path) in files {
        let (_, root) = read_gzip_file(&path, Limits::unlimited())
            .unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
        let root = root.into_compound().expect("a template is a compound");
        let ints = |tag: &Compound, key: &str| -> [u8; 3] {
            let mut list = tag.int_list(key).expect("a list of integers");
            std::array::from_fn(|_| {
                let value = list.next().expect("three integers");
                u8::try_from(value).expect("a template fits in a byte")
            })
        };
        let palette: Vec<u64> = root
            .compound_list("palette")
            .expect("a template has one palette")
            .map(|entry| state_id(&blocks, entry))
            .collect();
        writeln!(
            code,
            "    ({id:?}, Template {{ size: {:?}, blocks: &[",
            ints(&root, "size")
        )
        .unwrap();
        for block in root.compound_list("blocks").expect("a block list") {
            assert!(
                !block.contains("nbt"),
                "{id} has block entities, which templates don't carry yet"
            );
            let state = palette[block.int("state").expect("a palette index") as usize];
            writeln!(
                code,
                "        ({:?}, BlockState({state})),",
                ints(block, "pos")
            )
            .unwrap();
        }
        code.push_str("    ] }),\n");
    }
    code.push_str("];\n");
    fs::write(out_path, code).unwrap();
}

/// The id of the block state a template's palette entry names, from the data
/// generator's block report.
fn state_id(blocks: &Value, entry: &Compound) -> u64 {
    let name = entry.str("id").expect("a palette entry names a block");
    let wanted = entry.compound("properties");
    blocks[name]["states"]
        .as_array()
        .unwrap_or_else(|| panic!("no block {name}"))
        .iter()
        .find(|state| {
            wanted.is_none_or(|wanted| {
                wanted
                    .iter()
                    .all(|(key, value)| state["properties"][key].as_str() == value.as_str())
            })
        })
        .and_then(|state| state["id"].as_u64())
        .unwrap_or_else(|| panic!("no state of {name} matches {wanted:?}"))
}

/// Lists every template under `dir` with its namespaced id, in id order.
fn collect_templates(dir: &Path, prefix: &str, into: &mut Vec<(String, PathBuf)>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("reading {}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        let stem = path.file_stem().unwrap().to_str().unwrap().to_owned();
        if path.is_dir() {
            collect_templates(&path, &format!("{prefix}{stem}/"), into);
        } else if path.extension().is_some_and(|e| e == "nbt") {
            into.push((format!("minecraft:{prefix}{stem}"), path));
        }
    }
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
