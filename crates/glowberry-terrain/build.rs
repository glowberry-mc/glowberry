//! Gathers the overworld's and the Nether's worldgen definitions from the
//! data generator's output (see `cargo xtask datagen`) into one minified JSON
//! blob, and their biome parameter lists into static tables, so nothing is
//! read from disk at run time.

use std::{
    collections::BTreeMap,
    env,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

use serde_json::{Map, Value};

fn main() {
    let data_dir = env::var_os("GLOWBERRY_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/generated"));
    println!("cargo:rerun-if-env-changed=GLOWBERRY_DATA_DIR");
    println!("cargo:rerun-if-changed={}", data_dir.display());
    let worldgen = data_dir.join("data/minecraft/worldgen");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());

    let mut blob = Map::new();
    for kind in [
        "noise",
        "density_function",
        "material_rule",
        "material_condition",
    ] {
        blob.insert(kind.into(), Value::Object(registry(&worldgen.join(kind))));
    }
    blob.insert(
        "noise_settings".into(),
        read(&worldgen.join("noise_settings/overworld.json")),
    );
    blob.insert(
        "nether_noise_settings".into(),
        read(&worldgen.join("noise_settings/nether.json")),
    );
    // Only what the surface rules ask of a biome.
    let biomes = registry(&worldgen.join("biome"))
        .into_iter()
        .map(|(id, biome)| {
            let keep: Map<String, Value> = ["temperature", "temperature_modifier"]
                .into_iter()
                .filter_map(|k| Some((k.to_owned(), biome.get(k)?.clone())))
                .collect();
            (id, Value::Object(keep))
        })
        .collect();
    blob.insert("biome".into(), Value::Object(biomes));
    fs::write(
        out.join("worldgen.json"),
        serde_json::to_string(&Value::Object(blob)).unwrap(),
    )
    .unwrap();

    biome_parameters(
        &data_dir.join("reports/biome_parameters/minecraft/overworld.json"),
        &out.join("biome_parameters.rs"),
    );
    biome_parameters(
        &data_dir.join("reports/biome_parameters/minecraft/nether.json"),
        &out.join("nether_biome_parameters.rs"),
    );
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

/// Every JSON file under `dir`, keyed by its id. End definitions are left
/// out; nothing here generates them yet.
fn registry(dir: &Path) -> Map<String, Value> {
    fn walk(dir: &Path, prefix: &str, out: &mut BTreeMap<String, Value>) {
        for entry in fs::read_dir(dir).unwrap().map(Result::unwrap) {
            let path = entry.path();
            let name = entry.file_name().into_string().unwrap();
            if path.is_dir() {
                if name == "end" {
                    continue;
                }
                walk(&path, &format!("{prefix}{name}/"), out);
            } else if let Some(stem) = name.strip_suffix(".json") {
                out.insert(format!("minecraft:{prefix}{stem}"), read(&path));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, "", &mut out);
    out.into_iter().collect()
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
