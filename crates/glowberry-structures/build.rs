//! Writes the structure definitions, sets and jigsaw pools still compiled
//! into the server. Templates are baked at run time in `src/bake.rs`.

use std::{
    env,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

use serde_json::Value;

mod jigsaw_data;

/// Vanilla's decoration steps, in order.
const STEPS: [&str; 11] = [
    "raw_generation",
    "lakes",
    "local_modifications",
    "underground_structures",
    "surface_structures",
    "strongholds",
    "underground_ores",
    "underground_decoration",
    "fluid_springs",
    "vegetal_decoration",
    "top_layer_modification",
];

fn main() {
    glowberry_bake::build::Fingerprint::new()
        .watch("src/bake.rs")
        .watch("src/bake/")
        .watch("src/definition.rs")
        .emit();
    println!("cargo:rerun-if-changed=jigsaw_data.rs");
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
    let worldgen = data_dir.join("data/minecraft/worldgen");
    let structures = collect(&worldgen.join("structure"));
    let sets = collect(&worldgen.join("structure_set"));
    let blocks =
        serde_json::from_str(&fs::read_to_string(data_dir.join("reports/blocks.json")).unwrap())
            .unwrap();
    fs::write(out_dir.join("sets.rs"), write_sets(&structures, &sets)).unwrap();
    fs::write(
        out_dir.join("jigsaw.rs"),
        jigsaw_data::pools(&worldgen, &blocks),
    )
    .unwrap();
}

/// Every JSON file directly under `dir` by namespaced id, in id order: the
/// order vanilla's registry holds them in.
fn collect(dir: &Path) -> Vec<(String, Value)> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("reading {}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "json"))
        .collect();
    entries.sort();
    entries
        .into_iter()
        .map(|path| {
            let stem = path.file_stem().unwrap().to_str().unwrap();
            let json = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
            (format!("minecraft:{stem}"), json)
        })
        .collect()
}

fn write_sets(structures: &[(String, Value)], sets: &[(String, Value)]) -> String {
    let mut code = String::from("pub static STRUCTURES: &[Definition] = &[\n");
    for (id, json) in structures {
        let step = json["step"].as_str().expect("a decoration step");
        let step = STEPS
            .iter()
            .position(|s| *s == step)
            .unwrap_or_else(|| panic!("unknown step {step}"));
        let biomes = match &json["biomes"] {
            Value::String(tag) => format!(
                "Biomes::Tag({})",
                tag_key(
                    "worldgen_biome",
                    tag.strip_prefix('#').expect("a biome tag")
                )
            ),
            Value::Array(list) => format!("Biomes::List(&{list:?})"),
            other => panic!("unexpected biomes {other}"),
        };
        writeln!(
            code,
            "    Definition {{ id: {id:?}, step: {step}, biomes: {biomes}, kind: {} }},",
            kind(id, json)
        )
        .unwrap();
    }
    code.push_str("];\n\npub static SETS: &[Set] = &[\n");
    for (id, json) in sets {
        let members: Vec<String> = json["structures"]
            .as_array()
            .expect("a set's structures")
            .iter()
            .map(|entry| {
                let name = entry["structure"].as_str().expect("a structure id");
                let index = structures
                    .iter()
                    .position(|(id, _)| id == name)
                    .unwrap_or_else(|| panic!("no structure {name}"));
                format!("({index}, {})", entry["weight"])
            })
            .collect();
        writeln!(
            code,
            "    Set {{ id: {id:?}, spread: {}, rings: {}, structures: &[{}] }},",
            spread(&json["placement"], sets),
            rings(&json["placement"]),
            members.join(", ")
        )
        .unwrap();
    }
    code.push_str("];\n");
    code
}

fn rings(json: &Value) -> String {
    if json["type"] != "minecraft:concentric_rings" {
        return "None".into();
    }
    let preferred = json["preferred_biomes"]
        .as_str()
        .and_then(|tag| tag.strip_prefix('#'))
        .expect("a preferred biome tag");
    format!(
        "Some(RingSpread {{ distance: {}, spread: {}, count: {}, preferred: {} }})",
        json["distance"],
        json["spread"],
        json["count"],
        tag_key("worldgen_biome", preferred),
    )
}

/// The path of a vanilla tag's key. `glowberry-data` names a tag's const after
/// its path, in the module of its registry.
fn tag_key(registry: &str, tag: &str) -> String {
    let path = tag.trim_start_matches('#');
    let path = path.strip_prefix("minecraft:").unwrap_or(path);
    format!(
        "glowberry_data::tags::{registry}::{}",
        path.replace(['/', '.', '-'], "_").to_uppercase()
    )
}

/// A structure's kind and settings as a Rust expression. Kinds this crate
/// doesn't build yet are `Unsupported`, and never start.
fn kind(id: &str, json: &Value) -> String {
    let float = |key: &str| format!("{:?}", json[key].as_f64().expect("a number") as f32);
    match json["type"].as_str().expect("a structure type") {
        "minecraft:igloo" => "Kind::Igloo".into(),
        "minecraft:swamp_hut" => "Kind::SwampHut".into(),
        "minecraft:desert_pyramid" => "Kind::DesertPyramid".into(),
        "minecraft:jungle_temple" => "Kind::JungleTemple".into(),
        "minecraft:buried_treasure" => "Kind::BuriedTreasure".into(),
        "minecraft:stronghold" => "Kind::Stronghold".into(),
        "minecraft:fortress" => "Kind::Fortress".into(),
        "minecraft:ocean_monument" => "Kind::Monument".into(),
        "minecraft:woodland_mansion" => "Kind::Mansion".into(),
        "minecraft:nether_fossil" => {
            let height = &json["height"];
            assert_eq!(height["type"], "minecraft:uniform");
            assert_eq!(json["terrain_adaptation"], "beard_thin");
            format!(
                "Kind::NetherFossil {{ lowest: {}, below_top: {} }}",
                height["min_inclusive"]["absolute"], height["max_inclusive"]["below_top"]
            )
        }
        "minecraft:mineshaft" => format!(
            "Kind::Mineshaft {{ mesa: {} }}",
            json["mineshaft_type"] == "mesa"
        ),
        "minecraft:shipwreck" => format!("Kind::Shipwreck {{ beached: {} }}", json["is_beached"]),
        "minecraft:ocean_ruin" => format!(
            "Kind::OceanRuin {{ warm: {}, large: {}, cluster: {} }}",
            json["biome_temp"] == "warm",
            float("large_probability"),
            float("cluster_probability")
        ),
        "minecraft:jigsaw"
            if id.starts_with("minecraft:village_")
                || id.starts_with("minecraft:abandoned_camp_")
                || matches!(
                    id,
                    "minecraft:pillager_outpost"
                        | "minecraft:bastion_remnant"
                        | "minecraft:trail_ruins"
                        | "minecraft:ancient_city"
                        | "minecraft:trial_chambers"
                ) =>
        {
            let adjustment = match json["terrain_adaptation"].as_str() {
                None => "None".to_owned(),
                Some(name) => {
                    let adjustment = match name {
                        "beard_thin" => "Thin",
                        "beard_box" => "Box",
                        "bury" => "Bury",
                        "encapsulate" => "Encapsulate",
                        other => panic!("unexpected jigsaw terrain adjustment {other}"),
                    };
                    format!("Some(glowberry_terrain::Adjustment::{adjustment})")
                }
            };
            let project = json.get("project_start_to_heightmap").is_some();
            if project {
                assert_eq!(json["project_start_to_heightmap"], "WORLD_SURFACE_WG");
            }
            let anchor = json["start_jigsaw_name"]
                .as_str()
                .map_or_else(|| "None".into(), |name| format!("Some({name:?})"));
            let height = &json["start_height"];
            let heights = if let Some(height) = height["absolute"].as_i64() {
                [height, height]
            } else {
                assert_eq!(height["type"], "minecraft:uniform");
                [
                    height["min_inclusive"]["absolute"].as_i64().unwrap(),
                    height["max_inclusive"]["absolute"].as_i64().unwrap(),
                ]
            };
            let padding = json["dimension_padding"].as_i64().unwrap_or_default();
            let keep_water = json["liquid_settings"] != "ignore_waterlogging";
            let aliases = jigsaw_data::aliases(&json["pool_aliases"]);
            format!(
                "Kind::Jigsaw(Settings {{ pool: {}, depth: {}, distance: {}, heights: {heights:?}, reserve: {}, project: {project}, anchor: {anchor}, padding: {padding}, keep_water: {keep_water}, aliases: {aliases}, adjustment: {adjustment} }})",
                json["start_pool"],
                json["size"],
                json["max_distance_from_center"],
                json["use_expansion_hack"],
            )
        }
        "minecraft:ruined_portal" => {
            let setups: Vec<String> = json["setups"]
                .as_array()
                .expect("a portal's setups")
                .iter()
                .map(|setup| {
                    let float = |key: &str| setup[key].as_f64().expect("a number") as f32;
                    let ground = match setup["placement"].as_str().expect("a placement") {
                        "on_land_surface" => "Surface",
                        "partly_buried" => "PartlyBuried",
                        "on_ocean_floor" => "OceanFloor",
                        "in_mountain" => "Mountain",
                        "underground" => "Underground",
                        "in_nether" => "Nether",
                        other => panic!("unexpected portal placement {other}"),
                    };
                    format!(
                        "PortalSetup {{ ground: PortalGround::{ground}, weight: {:?}, \
                         air_pocket: {:?}, mossiness: {:?}, overgrown: {}, vines: {}, \
                         can_be_cold: {}, blackstone: {} }}",
                        float("weight"),
                        float("air_pocket_probability"),
                        float("mossiness"),
                        setup["overgrown"],
                        setup["vines"],
                        setup["can_be_cold"],
                        setup["replace_with_blackstone"],
                    )
                })
                .collect();
            format!("Kind::RuinedPortal {{ setups: &[{}] }}", setups.join(", "))
        }
        _ => "Kind::Unsupported".into(),
    }
}

/// A random spread placement as a Rust expression, or `None` for the
/// placements this crate doesn't work out yet.
fn spread(json: &Value, sets: &[(String, Value)]) -> String {
    let reduction = match json
        .get("frequency_reduction_method")
        .and_then(Value::as_str)
    {
        None => Some("Reduction::Default"),
        Some("legacy_type_1") => Some("Reduction::Regional"),
        Some("legacy_type_2") => Some("Reduction::Salted"),
        Some("legacy_type_3") => Some("Reduction::ChunkSeed"),
        Some(_) => None,
    };
    let (true, Some(reduction)) = (json["type"] == "minecraft:random_spread", reduction) else {
        return "None".into();
    };
    let frequency = json.get("frequency").and_then(Value::as_f64).unwrap_or(1.0) as f32;
    // A reduction this crate hasn't checked against vanilla only matters
    // when it can turn a start down.
    if frequency < 1.0 && reduction == "Reduction::Default" {
        return "None".into();
    }
    let exclusion = json.get("exclusion_zone").map_or_else(
        || "None".into(),
        |zone| {
            let id = zone["other_set"].as_str().expect("an exclusion set");
            let index = sets
                .binary_search_by_key(&id, |(name, _)| name.as_str())
                .expect("a registered set");
            format!("Some(({index}, {}))", zone["chunk_count"])
        },
    );
    format!(
        "Some(Spread {{ spacing: {}, separation: {}, salt: {}, triangular: {}, frequency: {frequency:?}, reduction: {reduction}, exclusion: {exclusion} }})",
        json["spacing"],
        json["separation"],
        json["salt"],
        json.get("spread_type")
            .is_some_and(|kind| kind == "triangular"),
    )
}
