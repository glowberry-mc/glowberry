//! Bakes the vanilla data structures need into static tables: every
//! structure and structure set from the data generator's output, and the
//! structure templates `cargo xtask datagen` took from the server jar.
//! Nothing here is parsed or held on the heap at run time.

use std::{
    env,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

use glowberry_nbt::{Compound, Limits, Tag, read_gzip_file, to_disk_bytes};
use serde_json::Value;

mod jigsaw_data;

/// How much of a folder's templates the binary carries.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Baked {
    /// Sizes alone, which is all a start needs for its pieces' boxes: the
    /// folder isn't placed yet, so it carries no blocks it never sets.
    Sizes,
    /// Every block.
    Whole,
    /// Every block but air, for templates whose placement leaves air out.
    /// Most of an ocean ruin's file is air.
    Solid,
}

/// The template folders this crate knows. Fossils belong to
/// `glowberry-features`.
const TEMPLATE_DIRS: [(&str, Baked); 13] = [
    ("abandoned_camp", Baked::Solid),
    ("ancient_city", Baked::Whole),
    ("bastion", Baked::Whole),
    ("igloo", Baked::Whole),
    ("nether_fossils", Baked::Solid),
    ("pillager_outpost", Baked::Solid),
    ("ruined_portal", Baked::Whole),
    ("shipwreck", Baked::Whole),
    ("trail_ruins", Baked::Whole),
    ("trial_chambers", Baked::Whole),
    ("underwater_ruin", Baked::Solid),
    ("village", Baked::Solid),
    ("woodland_mansion", Baked::Whole),
];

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
        .emit();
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
        out_dir.join("templates.rs"),
        write_templates(&data_dir, &blocks),
    )
    .unwrap();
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
                "Kind::Jigsaw(crate::pieces::jigsaw::Settings {{ pool: {}, depth: {}, distance: {}, heights: {heights:?}, reserve: {}, project: {project}, anchor: {anchor}, padding: {padding}, keep_water: {keep_water}, aliases: {aliases}, adjustment: {adjustment} }})",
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

/// Emits each template as static tables: its palettes, its blocks in the
/// file's order, and the save data and entities it carries as binary NBT.
fn write_templates(data_dir: &Path, blocks: &Value) -> String {
    let root = data_dir.join("data/minecraft/structure");
    let mut code = String::from("pub static TEMPLATES: &[(&str, Template)] = &[\n");
    let mut files = Vec::new();
    let mut placed_flags = Vec::new();
    for (folder, placed) in TEMPLATE_DIRS {
        let dir = root.join(folder);
        println!("cargo:rerun-if-changed={}", dir.display());
        assert!(
            dir.is_dir(),
            "no structure templates at {}. Rerun `cargo xtask datagen`.",
            dir.display()
        );
        let from = files.len();
        collect_templates(&dir, &format!("{folder}/"), &mut files);
        placed_flags.extend(std::iter::repeat_n(placed, files.len() - from));
    }
    let mut files: Vec<_> = files.into_iter().zip(placed_flags).collect();
    // Sorted by id, so a lookup at run time is a binary search.
    files.sort();
    for ((id, path), placed) in files {
        let (_, root) = read_gzip_file(&path, Limits::unlimited())
            .unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
        let root = root.into_compound().expect("a template is a compound");
        write_template(&mut code, &id, &root, blocks, placed);
    }
    code.push_str("];\n");
    code
}

fn write_template(code: &mut String, id: &str, root: &Compound, blocks: &Value, baked: Baked) {
    let bytes = |tag: &Compound, key: &str| -> [u8; 3] {
        let mut list = tag.int_list(key).expect("a list of integers");
        std::array::from_fn(|_| {
            let value = list.next().expect("three integers");
            u8::try_from(value).expect("a template fits in a byte")
        })
    };
    if baked == Baked::Sizes {
        writeln!(
            code,
            "    ({id:?}, Template {{ size: {:?}, palettes: &[], blocks: &[], data: &[], entities: &[], connectors: &[] }}),",
            bytes(root, "size"),
        )
        .unwrap();
        return;
    }
    let palette = |entries: &mut dyn Iterator<Item = &Compound>| -> String {
        let states: Vec<String> = entries
            .map(|entry| format!("BlockState({})", state_id(blocks, entry)))
            .collect();
        format!("&[{}]", states.join(", "))
    };
    // A template holds one palette, or several of the same length to pick from.
    let palettes: Vec<Vec<&Compound>> = match root.list("palettes") {
        Some(lists) => lists
            .iter()
            .map(|list| {
                let entries = list.as_list().expect("a palette is a list");
                entries
                    .iter()
                    .map(|e| e.as_compound().expect("a state"))
                    .collect()
            })
            .collect(),
        None => vec![
            root.compound_list("palette")
                .expect("a template's palette")
                .collect(),
        ],
    };
    let is_air = |state: usize| {
        palettes.iter().all(|palette| {
            let entry = palette[state];
            entry.str("Name").or_else(|| entry.str("id")) == Some("minecraft:air")
        })
    };
    let connectors = jigsaw_data::connectors(root, &palettes[0]);
    let palettes: Vec<String> = palettes
        .iter()
        .map(|entries| palette(&mut entries.iter().copied()))
        .collect();
    writeln!(
        code,
        "    ({id:?}, Template {{ size: {:?}, palettes: &[{}], blocks: &[",
        bytes(root, "size"),
        palettes.join(", ")
    )
    .unwrap();
    let mut data = Vec::new();
    let kept = root
        .compound_list("blocks")
        .expect("a block list")
        .filter(|block| {
            let state = block.int("state").expect("a palette index") as usize;
            baked != Baked::Solid || !is_air(state)
        });
    for (index, block) in kept.enumerate() {
        let state = block.int("state").expect("a palette index");
        writeln!(code, "        ({:?}, {state}),", bytes(block, "pos")).unwrap();
        if let Some(nbt) = block.compound("nbt") {
            data.push(format!("({index}, {})", literal(nbt)));
        }
    }
    writeln!(code, "    ], data: &[{}], entities: &[", data.join(", ")).unwrap();
    for entity in root.compound_list("entities").into_iter().flatten() {
        let pos: Vec<f64> = entity.double_list("pos").expect("a position").collect();
        let block: Vec<i32> = entity.int_list("blockPos").expect("a block").collect();
        let nbt = entity.compound("nbt").expect("an entity's data");
        writeln!(code, "        ({pos:?}, {block:?}, {}),", literal(nbt)).unwrap();
    }
    writeln!(code, "    ], connectors: &[{connectors}] }}),").unwrap();
}

/// A compound as a byte string literal of unnamed binary NBT.
fn literal(compound: &Compound) -> String {
    let bytes = to_disk_bytes("", &Tag::compound(compound.clone())).expect("writable NBT");
    let mut out = String::with_capacity(bytes.len() * 4 + 3);
    out.push_str("b\"");
    for byte in bytes {
        write!(out, "\\x{byte:02x}").unwrap();
    }
    out.push('"');
    out
}

/// The id of the block state a template's palette entry names, from the data
/// generator's block report.
fn state_id(blocks: &Value, entry: &Compound) -> u64 {
    let name = entry
        .str("Name")
        .or_else(|| entry.str("id"))
        .expect("a palette entry names a block");
    let wanted = entry
        .compound("Properties")
        .or_else(|| entry.compound("properties"));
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
