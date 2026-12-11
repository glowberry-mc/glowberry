//! Turns the fossil and spring templates into static tables and writes the
//! sine table. The worldgen definitions carvers and features need are baked
//! into the features image at run time (`src/bake.rs`).

use std::{
    env,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

use glowberry_nbt::{Compound, Limits, read_gzip_file};
use serde_json::Value;

fn main() {
    let data_dir = env::var_os("GLOWBERRY_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/generated"));
    let version = data_dir.join("version.json");
    println!("cargo:rerun-if-env-changed=GLOWBERRY_DATA_DIR");
    println!("cargo:rerun-if-changed={}", version.display());
    assert!(
        version.exists(),
        "no vanilla data at {}. Run `cargo xtask datagen` first.",
        data_dir.display()
    );
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    write_templates(&data_dir, &out_dir.join("templates.rs"));
    write_sine_table(&out_dir.join("sine_table.rs"));

    // The features image's key: its baker and layout.
    glowberry_bake::build::Fingerprint::new()
        .watch("src/bake.rs")
        .watch("src/bake")
        .emit();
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
/// `glowberry-structures`.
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
