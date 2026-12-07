//! Bakes the ordered creature lists and biome-specific appearance rules.

use std::{fmt::Write as _, path::Path};

use super::{IdMaps, read_json};

pub fn generate(out: &mut String, root: &Path, ids: &IdMaps) {
    let mut biomes: Vec<_> = ids["minecraft:worldgen/biome"].iter().collect();
    biomes.sort_unstable_by_key(|&(_, id)| *id);
    let entities = &ids["minecraft:entity_type"];
    out.push_str("pub(crate) static CREATURE_SPAWNS: &[crate::spawns::BiomeSpawns] = &[\n");
    let mut max_probability = 0.0_f32;
    for (name, _) in biomes {
        let file = root.join(format!("worldgen/biome/{}.json", &name[10..]));
        println!("cargo:rerun-if-changed={}", file.display());
        let biome = read_json(&file);
        let attributes = &biome["attributes"];
        let chance = attributes["minecraft:gameplay/creature_world_gen_spawn_probability"]
            .as_f64()
            .unwrap_or(0.1) as f32;
        max_probability = max_probability.max(chance);
        let entries = &attributes["minecraft:gameplay/natural_mob_spawns"]["argument"]["spawns_by_category"]
            ["creature"];
        writeln!(
            out,
            "crate::spawns::BiomeSpawns {{ probability: {chance:?}, entries: &["
        )
        .unwrap();
        for entry in entries.as_array().into_iter().flatten() {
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
            writeln!(out, "crate::spawns::SpawnEntry {{ entity: crate::EntityTypeId({entity}), weight: {weight}, min: {min}, max: {max} }},").unwrap();
        }
        out.push_str("] },\n");
    }
    out.push_str("];\n");
    writeln!(
        out,
        "pub(crate) const MAX_CREATURE_PROBABILITY: f32 = {max_probability:?};"
    )
    .unwrap();
    variants(out, root, ids);
}

/// Registry variants that can be selected solely from the spawn biome.
fn variants(out: &mut String, root: &Path, ids: &IdMaps) {
    out.push_str(
        "pub(crate) static SPAWN_VARIANTS: &[(&str, &[crate::spawns::VariantRule])] = &[\n",
    );
    for registry in super::SYNCED_REGISTRIES
        .iter()
        .filter(|r| r.ends_with("_variant"))
    {
        let name = format!("minecraft:{registry}");
        let mut entries: Vec<_> = ids[&name].iter().collect();
        entries.sort_unstable_by_key(|&(_, id)| *id);
        let mut rules = String::new();
        for (entry, id) in entries {
            let file = root.join(registry).join(format!("{}.json", &entry[10..]));
            println!("cargo:rerun-if-changed={}", file.display());
            let variant = read_json(&file);
            for rule in variant["spawn_conditions"].as_array().into_iter().flatten() {
                let condition = &rule["condition"];
                let biome = match condition["type"].as_str() {
                    None => None,
                    Some("minecraft:biome") => {
                        let Some(biome) = condition["biomes"].as_str() else {
                            continue;
                        };
                        Some(biome)
                    }
                    Some(_) => continue,
                };
                let priority = rule["priority"].as_i64().unwrap();
                writeln!(rules, "crate::spawns::VariantRule {{ id: {id}, priority: {priority}, biome: {biome:?} }},").unwrap();
            }
        }
        if !rules.is_empty() {
            writeln!(out, "({name:?}, &[{rules}]),").unwrap();
        }
    }
    out.push_str("];\n");
}
