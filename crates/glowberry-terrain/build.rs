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
    let quantise = |v: &Value| (v.as_f64().unwrap() as f32 * 10000.0) as i64;
    let report = read(path);
    let mut names: Vec<String> = Vec::new();
    let mut rows = String::new();
    for entry in report["biomes"].as_array().unwrap() {
        let biome = entry["biome"].as_str().unwrap().to_owned();
        let index = names.iter().position(|n| *n == biome).unwrap_or_else(|| {
            names.push(biome);
            names.len() - 1
        });
        let p = &entry["parameters"];
        let mut row: Vec<i64> = Vec::new();
        for name in ORDER {
            match &p[name] {
                Value::Array(range) => row.extend([quantise(&range[0]), quantise(&range[1])]),
                single => row.extend([quantise(single), quantise(single)]),
            }
        }
        row.push(quantise(&p["offset"]));
        row.push(index as i64);
        let row: Vec<String> = row
            .iter()
            .map(|v| i16::try_from(*v).unwrap().to_string())
            .collect();
        writeln!(rows, "[{}],", row.join(", ")).unwrap();
    }
    let names: Vec<String> = names.iter().map(|n| format!("{n:?}")).collect();
    let code = format!(
        "/// Biome names the parameter table refers to.\npub static NAMES: &[&str] = &[{}];\n/// The dimension's parameter list.\npub static ENTRIES: &[[i16; 14]] = &[\n{rows}];\n",
        names.join(", ")
    );
    fs::write(out, code).unwrap();
}
