use std::{fmt::Write, fs, path::Path};

use serde_json::Value;

pub(super) fn generate(out_dir: &Path, reports: &Path, registries: &Value) {
    println!("cargo:rerun-if-changed={}", reports.display());
    let mut items: Vec<_> = super::block_data::registry_entries(registries, "minecraft:item")
        .iter()
        .map(|(name, entry)| (name, entry["protocol_id"].as_u64().unwrap()))
        .collect();
    items.sort_unstable_by_key(|item| item.1);
    let mut out = String::from("static CONSUMABLES: &[(u16, Consumable)] = &[\n");
    let mut cooldowns = String::from("static COOLDOWNS: &[(u16, u16, Option<&str>)] = &[\n");
    for (name, id) in items {
        let path = reports.join(format!("{}.json", name.strip_prefix("minecraft:").unwrap()));
        let report = super::read_json(&path);
        let components = &report["components"];
        let cooldown = &components["minecraft:use_cooldown"];
        if let Some(seconds) = cooldown["seconds"].as_f64() {
            let ticks = (seconds as f32 * 20.) as u16;
            let group = cooldown["cooldown_group"].as_str();
            writeln!(cooldowns, "    ({id}, {ticks}, {group:?}),").unwrap();
        }
        let food = &components["minecraft:food"];
        let consumable = &components["minecraft:consumable"];
        if consumable.is_null() {
            continue;
        }
        let food = if food.is_null() {
            "None".to_owned()
        } else {
            let nutrition = food["nutrition"].as_i64().unwrap();
            let saturation = food["saturation"].as_f64().unwrap() as f32;
            let always = food["can_always_eat"].as_bool().unwrap_or(false);
            format!(
                "Some(Food {{ nutrition: {nutrition}, saturation: {saturation:?}, always: {always} }})"
            )
        };
        let omen = components["minecraft:ominous_bottle_amplifier"].as_u64();
        let seconds = consumable["consume_seconds"].as_f64().unwrap_or(1.6) as f32;
        let ticks = (seconds * 20.0) as u16;
        let drink = consumable["animation"] == "drink";
        let sound = consumable["sound"].as_str();
        let remainder = components["minecraft:use_remainder"]["id"].as_str();
        writeln!(&mut out, "    ({id}, Consumable {{ food: {food}, omen: {omen:?}, ticks: {ticks}, drink: {drink}, sound: {sound:?}, remainder: {remainder:?}, effects: &[").unwrap();
        for group in consumable["on_consume_effects"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let action = match group["type"].as_str().unwrap() {
                "minecraft:clear_all_effects" => Some("Action::Clear".to_owned()),
                "minecraft:remove_effects" => {
                    let effects = &group["effects"];
                    let names = effects
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or(std::slice::from_ref(effects));
                    for name in names {
                        let name = name.as_str().expect("effect id or tag");
                        writeln!(out, "        Action::Remove({name:?}),").unwrap();
                    }
                    continue;
                }
                "minecraft:play_sound" => Some(format!(
                    "Action::Sound({:?})",
                    group["sound"].as_str().unwrap()
                )),
                "minecraft:teleport_randomly" => {
                    let diameter = group["diameter"].as_f64().unwrap_or(16.0) as f32;
                    let trail = group["directional_particles"].as_bool().unwrap_or(true);
                    Some(format!("Action::Teleport({diameter:?}, {trail})"))
                }
                "minecraft:apply_effects" => None,
                unknown => panic!("unsupported consume effect {unknown}"),
            };
            if let Some(action) = action {
                writeln!(&mut out, "        {action},").unwrap();
                continue;
            }
            let probability = group["probability"].as_f64().unwrap_or(1.0) as f32;
            writeln!(&mut out, "        Action::Apply({probability:?}, &[").unwrap();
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
    out.push_str(&cooldowns);
    out.push_str("];\n");
    fs::write(out_dir.join("food.rs"), out).unwrap();
}
