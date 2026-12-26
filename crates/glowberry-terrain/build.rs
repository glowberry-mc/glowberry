//! Turns the overworld's and the Nether's biome parameter lists from the
//! data generator's reports (see `cargo xtask datagen`) into static tables.
//! Only Mojang's code can produce them, so they stay in the binary; the
//! worldgen definitions are baked into the terrain image at run time.

use std::{
    env,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

use serde_json::Value;

#[path = "src/climate/tree.rs"]
mod tree;

use tree::{Bounds, Built};

fn main() {
    let data_dir = env::var_os("GLOWBERRY_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/generated"));
    println!("cargo:rerun-if-env-changed=GLOWBERRY_DATA_DIR");
    println!("cargo:rerun-if-changed={}", data_dir.display());
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());

    biome_parameters(
        &data_dir.join("reports/biome_parameters/minecraft/overworld.json"),
        &out.join("biome_parameters.rs"),
    );
    biome_parameters(
        &data_dir.join("reports/biome_parameters/minecraft/nether.json"),
        &out.join("nether_biome_parameters.rs"),
    );

    // The terrain image's key: its baker and layout, and the biome order
    // the features baker reads from these tables.
    glowberry_bake::build::Fingerprint::new()
        .watch("src/bake.rs")
        .generated(&out.join("biome_parameters.rs"))
        .generated(&out.join("nether_biome_parameters.rs"))
        .emit();
}

fn read(path: &Path) -> Value {
    let text = fs::read_to_string(path).unwrap_or_else(|e| {
        panic!(
            "{}: {e}; run `cargo xtask datagen` or set GLOWBERRY_DATA_DIR",
            path.display()
        )
    });
    serde_json::from_str(&text).unwrap()
}

/// The parameter list as `[[i16; 14]]`: for each of temperature, humidity,
/// continentalness, erosion, depth and weirdness its quantised minimum and
/// maximum, then the quantised offset and the biome's index in `NAMES`.
fn biome_parameters(path: &Path, out: &Path) {
    const ORDER: [&str; 6] = [
        "temperature",
        "humidity",
        "continentalness",
        "erosion",
        "depth",
        "weirdness",
    ];
    // Quantised as vanilla stores parameters: the float times 10,000, truncated.
    let quantise =
        |v: &Value| i16::try_from((v.as_f64().unwrap() as f32 * 10000.0) as i64).unwrap();
    let report = read(path);
    let mut names: Vec<String> = Vec::new();
    let mut rows = String::new();
    let mut entries = Vec::new();
    for entry in report["biomes"].as_array().unwrap() {
        let biome = entry["biome"].as_str().unwrap().to_owned();
        let index = names.iter().position(|n| *n == biome).unwrap_or_else(|| {
            names.push(biome);
            names.len() - 1
        });
        let p = &entry["parameters"];
        let mut row = [0; 14];
        for (pair, name) in row.chunks_exact_mut(2).zip(ORDER) {
            let range = match &p[name] {
                Value::Array(range) => [quantise(&range[0]), quantise(&range[1])],
                single => [quantise(single); 2],
            };
            pair.copy_from_slice(&range);
        }
        row[12] = quantise(&p["offset"]);
        row[13] = i16::try_from(index).unwrap();
        entries.push(Bounds::of(&row));
        writeln!(rows, "{row:?},").unwrap();
    }
    let names: Vec<String> = names.iter().map(|n| format!("{n:?}")).collect();
    let code = format!(
        "/// Biome names the parameter table refers to.\npub static NAMES: &[&str] = &[{}];\n/// The dimension's parameter list.\npub static ENTRIES: &[[i16; 14]] = &[\n{rows}];\n",
        names.join(", ")
    );
    fs::write(out, code).unwrap();

    // Ranks affect lookups only. Keep them out of the terrain image key.
    let mut ranks = vec![0u16; entries.len()];
    assign_ranks(&Built::new(&entries), &mut ranks, &mut 0);
    fs::write(
        out.with_extension("ranks.rs"),
        format!("pub(super) static RANKS: &[u16] = &{ranks:?};\n"),
    )
    .unwrap();
}

fn assign_ranks(node: &Built, ranks: &mut [u16], next: &mut u16) {
    match node {
        Built::Entry(entry) => {
            ranks[usize::from(*entry)] = *next;
            *next += 1;
        }
        Built::Inner(_, children) => {
            for child in children {
                assign_ranks(child, ranks, next);
            }
        }
    }
}
