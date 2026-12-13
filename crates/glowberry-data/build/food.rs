use std::{fmt::Write, fs, path::Path};

use serde_json::Value;

pub(super) fn generate(out_dir: &Path, reports: &Path, registries: &Value) {
    println!("cargo:rerun-if-changed={}", reports.display());
    let mut items: Vec<_> = super::block_data::registry_entries(registries, "minecraft:item")
        .iter()
        .map(|(name, entry)| (name, entry["protocol_id"].as_u64().unwrap()))
        .collect();
    items.sort_unstable_by_key(|item| item.1);
    let mut out = String::from("static FOOD: &[(u16, Food)] = &[\n");
    for (name, id) in items {
        let path = reports.join(format!("{}.json", name.strip_prefix("minecraft:").unwrap()));
        let report = super::read_json(&path);
        let components = &report["components"];
        let food = &components["minecraft:food"];
        let consumable = &components["minecraft:consumable"];
        if consumable.is_null()
            || (food.is_null() && components.get("minecraft:potion_contents").is_none())
        {
            continue;
        }
        let nutrition = food["nutrition"].as_i64().unwrap_or_default();
        let saturation = food["saturation"].as_f64().unwrap_or(0.0) as f32;
        let always = food.is_null() || food["can_always_eat"].as_bool().unwrap_or(false);
        let seconds = consumable["consume_seconds"].as_f64().unwrap_or(1.6) as f32;
        let ticks = (seconds * 20.0) as u16;
        let sound = consumable["sound"].as_str();
        let remainder = components["minecraft:use_remainder"]["id"].as_str();
        writeln!(&mut out, "    ({id}, Food {{ nutrition: {nutrition}, saturation: {saturation:?}, always: {always}, ticks: {ticks}, sound: {sound:?}, remainder: {remainder:?}, effects: &[").unwrap();
        for group in consumable["on_consume_effects"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if group["type"].as_str() != Some("minecraft:apply_effects") {
                continue;
            }
            let probability = group["probability"].as_f64().unwrap_or(1.0) as f32;
            writeln!(&mut out, "        ({probability:?}, &[").unwrap();
            for effect in group["effects"].as_array().unwrap() {
                let id = effect["id"].as_str().unwrap();
                let duration = effect["duration"].as_i64().unwrap_or_default();
                let amplifier = effect["amplifier"].as_u64().unwrap_or_default();
                writeln!(&mut out, "            ({id:?}, {duration}, {amplifier}),").unwrap();
            }
            out.push_str("        ]),\n");
        }
        out.push_str("    ] }),\n");
    }
    out.push_str("];\n");
    fs::write(out_dir.join("food.rs"), out).unwrap();
}
