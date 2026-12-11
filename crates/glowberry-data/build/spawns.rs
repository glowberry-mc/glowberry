//! Bakes ordered biome spawn lists and biome-specific appearance rules.

use std::{collections::HashMap, fmt::Write as _, path::Path};

use serde_json::Value;

use super::{IdMaps, read_json};

pub fn generate(
    out: &mut String,
    root: &Path,
    category_report: &Path,
    ids: &IdMaps,
    synced: &[String],
) {
    world_spawn_targets(out, root);
    let mut biomes: Vec<_> = ids["minecraft:worldgen/biome"].iter().collect();
    biomes.sort_unstable_by_key(|&(_, id)| *id);
    let entities = &ids["minecraft:entity_type"];
    let biomes: Vec<_> = biomes
        .into_iter()
        .map(|(name, _)| {
            let file = root.join(format!("worldgen/biome/{}.json", &name[10..]));
            println!("cargo:rerun-if-changed={}", file.display());
            read_json(&file)
        })
        .collect();
    out.push_str("pub(crate) static BIOME_CLIMATES: &[crate::BiomeClimate] = &[\n");
    for biome in &biomes {
        let temperature = biome["temperature"].as_f64().expect("biome temperature") as f32;
        let frozen = biome["temperature_modifier"] == "frozen";
        let precipitation = biome["has_precipitation"]
            .as_bool()
            .expect("biome precipitation");
        writeln!(out, "crate::BiomeClimate {{ temperature: {temperature:?}, frozen: {frozen}, precipitation: {precipitation} }},").unwrap();
    }
    out.push_str("];\n");
    out.push_str("pub(crate) static CREATURE_SPAWNS: &[crate::spawns::BiomeSpawns] = &[\n");
    let mut max_probability = 0.0_f32;
    for (id, biome) in biomes.iter().enumerate() {
        let chance = biome["attributes"]["minecraft:gameplay/creature_world_gen_spawn_probability"]
            .as_f64()
            .unwrap_or(0.1) as f32;
        max_probability = max_probability.max(chance);
        writeln!(out, "crate::spawns::BiomeSpawns {{ probability: {chance:?}, entries: NATURAL_SPAWNS[{id}][1].entries }},").unwrap();
    }
    out.push_str("];\n");
    writeln!(
        out,
        "pub(crate) const MAX_CREATURE_PROBABILITY: f32 = {max_probability:?};"
    )
    .unwrap();

    out.push_str("pub(crate) static NATURAL_SPAWNS: &[[crate::spawns::SpawnList; 7]] = &[\n");
    for biome in &biomes {
        let natural = &biome["attributes"]["minecraft:gameplay/natural_mob_spawns"];
        assert!(natural.is_null() || natural["modifier"] == "overlay");
        let lists = &natural["argument"]["spawns_by_category"];
        out.push_str("[\n");
        for (category, _) in CATEGORIES {
            let list = lists[category].as_array().map_or(&[][..], Vec::as_slice);
            spawn_list(out, list, entities);
            out.push_str(",\n");
        }
        out.push_str("],\n");
    }
    out.push_str("];\n");
    structure_overrides(out, root, entities);
    entity_categories(out, category_report, entities);
    light(out, root);
    variants(out, root, ids, synced);
}

fn world_spawn_targets(out: &mut String, root: &Path) {
    // Keep this order in step with the terrain generator's climate samples.
    let parameters = [
        "temperature",
        "vegetation",
        "continents",
        "erosion",
        "depth",
        "ridges",
    ];
    let path = root.join("worldgen/noise_settings/overworld.json");
    println!("cargo:rerun-if-changed={}", path.display());
    let settings = read_json(&path);
    let targets = settings["spawn_target"]
        .as_array()
        .filter(|targets| !targets.is_empty())
        .expect("overworld noise settings must contain spawn targets");
    out.push_str(
        "/// Overworld spawn targets in climate sample order. Absent ranges are unconstrained.\n\
         pub static OVERWORLD_SPAWN_TARGETS: &[[Option<[f32; 2]>; 6]] = &[\n",
    );
    for target in targets {
        let mut ranges = [None; 6];
        for (name, range) in target.as_object().expect("spawn target must be an object") {
            let index = name
                .strip_prefix("minecraft:overworld/")
                .and_then(|name| parameters.iter().position(|parameter| *parameter == name))
                .unwrap_or_else(|| panic!("unknown overworld spawn target parameter {name}"));
            let [min, max]: [f32; 2] = serde_json::from_value(range.clone())
                .unwrap_or_else(|err| panic!("invalid spawn target range for {name}: {err}"));
            assert!(
                min.is_finite() && max.is_finite() && min <= max,
                "invalid spawn target bounds for {name}: {min} to {max}"
            );
            ranges[index] = Some([min, max]);
        }
        writeln!(out, "{ranges:?},").unwrap();
    }
    out.push_str("];\n");
}

fn spawn_list(out: &mut String, list: &[Value], entities: &HashMap<String, u32>) {
    let weight: u64 = list
        .iter()
        .map(|entry| entry["weight"].as_u64().unwrap_or(1))
        .sum();
    writeln!(
        out,
        "crate::spawns::SpawnList {{ weight: {weight}, entries: &["
    )
    .unwrap();
    for entry in list {
        let entity = entities[entry["type"].as_str().unwrap()];
        let weight = entry["weight"].as_u64().unwrap_or(1);
        let count = &entry["count"];
        let (min, max) = if let Some(count) = count.as_u64() {
            (count, count)
        } else {
            assert_eq!(count["type"], "minecraft:uniform");
            (
                count["min_inclusive"].as_u64().unwrap(),
                count["max_inclusive"].as_u64().unwrap(),
            )
        };
        writeln!(out, "crate::spawns::SpawnEntry {{ entity: crate::EntityTypeId({entity}), weight: {weight}, min: {min}, max: {max}, padding: 0 }},").unwrap();
    }
    out.push_str("] }");
}

fn structure_overrides(out: &mut String, root: &Path, entities: &HashMap<String, u32>) {
    let folder = root.join("worldgen/structure");
    println!("cargo:rerun-if-changed={}", folder.display());
    let mut files: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|file| file.unwrap().path())
        .filter(|file| {
            file.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    files.sort_unstable();
    let settings: Vec<_> = files
        .iter()
        .map(|file| (file.file_stem().unwrap().to_str().unwrap(), read_json(file)))
        .collect();
    out.push_str(
        "pub(crate) static STRUCTURE_SPAWNS: [&[crate::spawns::StructureSpawns]; 7] = [\n",
    );
    for (category, _) in CATEGORIES {
        out.push_str("&[\n");
        for (name, data) in &settings {
            let entry = &data["spawn_overrides"][category];
            let Some(list) = entry["spawns"].as_array() else {
                continue;
            };
            let padding = if data["terrain_adaptation"].as_str().unwrap_or("none") == "none" {
                0
            } else {
                12
            };
            let bounds = match entry["bounding_box"].as_str().unwrap() {
                "piece" => "crate::spawns::SpawnBounds::Piece".to_owned(),
                "full" => format!("crate::spawns::SpawnBounds::Full {{ padding: {padding} }}"),
                unknown => panic!("unknown structure spawn bounds {unknown}"),
            };
            write!(out, "crate::spawns::StructureSpawns {{ id: \"minecraft:{name}\", bounds: {bounds}, list: ").unwrap();
            spawn_list(out, list, entities);
            out.push_str(" },\n");
        }
        out.push_str("],\n");
    }
    out.push_str("];\n");
}

const CATEGORIES: [(&str, &str); 7] = [
    ("monster", "Monster"),
    ("creature", "Creature"),
    ("ambient", "Ambient"),
    ("axolotls", "Axolotls"),
    ("underground_water_creature", "UndergroundWaterCreature"),
    ("water_creature", "WaterCreature"),
    ("water_ambient", "WaterAmbient"),
];

fn entity_categories(
    out: &mut String,
    path: &Path,
    entities: &std::collections::HashMap<String, u32>,
) {
    println!("cargo:rerun-if-changed={}", path.display());
    assert!(
        path.is_file(),
        "Run `cargo xtask datagen` to extract entity categories."
    );
    let report = read_json(path);
    let mut categories = vec!["None".to_owned(); entities.len()];
    assert_eq!(report.as_object().unwrap().len(), categories.len());
    for (entity, &id) in entities {
        let category = report[entity]
            .as_str()
            .expect("vanilla entity has a category");
        if category != "misc" {
            let (_, variant) = CATEGORIES
                .iter()
                .find(|&&(name, _)| name == category)
                .unwrap();
            categories[id as usize] = format!("Some(crate::spawns::Category::{variant})");
        }
    }
    writeln!(
        out,
        "pub(crate) static ENTITY_SPAWN_CATEGORIES: &[Option<crate::spawns::Category>] = &[{}];",
        categories.join(", ")
    )
    .unwrap();
}

fn light(out: &mut String, root: &Path) {
    let timeline = root.join("timeline/day.json");
    println!("cargo:rerun-if-changed={}", timeline.display());
    for (name, constant) in [
        ("overworld", "OVERWORLD_MONSTER_LIGHT"),
        ("the_nether", "NETHER_MONSTER_LIGHT"),
        ("the_end", "END_MONSTER_LIGHT"),
    ] {
        let path = root.join(format!("dimension_type/{name}.json"));
        println!("cargo:rerun-if-changed={}", path.display());
        let dimension = read_json(&path);
        let block = dimension["monster_spawn_block_light_limit"]
            .as_u64()
            .unwrap();
        // A single number, or a range the light is drawn from.
        let sky = &dimension["monster_spawn_light_level"];
        let (min, max) = if let Some(level) = sky.as_u64() {
            (level, level)
        } else {
            assert_eq!(sky["type"], "minecraft:uniform");
            (
                sky["min_inclusive"].as_u64().unwrap(),
                sky["max_inclusive"].as_u64().unwrap(),
            )
        };
        writeln!(
            out,
            "pub(crate) const {constant}: (u8, u8, u8) = ({block}, {min}, {max});"
        )
        .unwrap();
    }
    let timeline = read_json(&timeline);
    let frames = timeline["tracks"]["minecraft:gameplay/sky_light_level"]["keyframes"]
        .as_array()
        .unwrap();
    out.push_str("pub(crate) const OVERWORLD_SKY_LIGHT: &[(i64, f32)] = &[\n");
    for frame in frames {
        let time = frame["ticks"].as_i64().unwrap();
        let level = frame["value"].as_f64().unwrap() as f32;
        writeln!(out, "({time}, {level:?}),").unwrap();
    }
    out.push_str("];\n");
}

/// Registry variants that can be selected solely from the spawn biome.
fn variants(out: &mut String, root: &Path, ids: &IdMaps, synced: &[String]) {
    out.push_str(
        "pub(crate) static SPAWN_VARIANTS: &[(&str, &[crate::spawns::VariantRule])] = &[\n",
    );
    for name in synced.iter().filter(|name| name.ends_with("_variant")) {
        let registry = name.strip_prefix("minecraft:").unwrap();
        let mut entries: Vec<_> = ids[name].iter().collect();
        entries.sort_unstable_by_key(|&(_, id)| *id);
        let mut rules = String::new();
        for (entry, id) in entries {
            let file = root.join(registry).join(format!("{}.json", &entry[10..]));
            println!("cargo:rerun-if-changed={}", file.display());
            let variant = read_json(&file);
            for rule in variant["spawn_conditions"].as_array().into_iter().flatten() {
                let condition = &rule["condition"];
                const BIOME: &str = "minecraft:worldgen/biome";
                let biome = match condition["type"].as_str() {
                    None => "Any".to_owned(),
                    Some("minecraft:biome") => match condition["biomes"].as_str() {
                        Some(biome) => match biome.strip_prefix('#') {
                            Some(tag) => format!("Tag({})", super::tag_key(BIOME, tag)),
                            None => format!("One({})", ids[BIOME][biome]),
                        },
                        None => continue,
                    },
                    Some(_) => continue,
                };
                let priority = rule["priority"].as_i64().unwrap();
                writeln!(rules, "crate::spawns::VariantRule {{ id: {id}, priority: {priority}, biome: crate::spawns::VariantBiome::{biome} }},").unwrap();
            }
        }
        if !rules.is_empty() {
            writeln!(out, "({name:?}, &[{rules}]),").unwrap();
        }
    }
    out.push_str("];\n");
}
