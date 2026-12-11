//! Spawn categories are entity type properties from the extractor.

use std::{collections::HashMap, fmt::Write as _, path::Path};

use super::read_json;

const CATEGORIES: [(&str, &str); 7] = [
    ("monster", "Monster"),
    ("creature", "Creature"),
    ("ambient", "Ambient"),
    ("axolotls", "Axolotls"),
    ("underground_water_creature", "UndergroundWaterCreature"),
    ("water_creature", "WaterCreature"),
    ("water_ambient", "WaterAmbient"),
];

pub(super) fn generate(out: &mut String, path: &Path, entities: &HashMap<String, u32>) {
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
