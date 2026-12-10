use std::{collections::HashMap, fmt::Write, fs, path::Path};

use serde_json::Value;

pub(super) fn generate(
    out_dir: &Path,
    data: &Path,
    reports: &Path,
    registries: &Value,
    ids: &HashMap<String, u32>,
) {
    let mut entries: Vec<_> = ids.iter().collect();
    entries.sort_unstable_by_key(|(_, id)| **id);
    let mut out = String::from("static DEFINITIONS: &[Enchantment] = &[\n");
    for (name, _) in entries {
        let path = data.join(format!(
            "enchantment/{}.json",
            name.strip_prefix("minecraft:").unwrap()
        ));
        let json = super::read_json(&path);
        let min = cost(&json["min_cost"]);
        let max = cost(&json["max_cost"]);
        let weight = json["weight"].as_u64().unwrap();
        let max_level = json["max_level"].as_u64().unwrap();
        let anvil_cost = json["anvil_cost"].as_u64().unwrap();
        let supported = set(&json["supported_items"], ITEM);
        let primary = json
            .get("primary_items")
            .map_or_else(|| supported.clone(), |items| set(items, ITEM));
        let exclusive = set(&json["exclusive_set"], "minecraft:enchantment");
        let slots = json["slots"]
            .as_array()
            .unwrap()
            .iter()
            .fold(0, |mask, slot| {
                mask | match slot.as_str().unwrap() {
                    "mainhand" => 1,
                    "offhand" => 2,
                    "hand" => 3,
                    "feet" => 4,
                    "legs" => 8,
                    "chest" => 16,
                    "head" => 32,
                    "body" => 64,
                    "saddle" => 128,
                    "armor" => 60,
                    "any" => 255,
                    other => panic!("unknown enchantment slot {other}"),
                }
            });
        writeln!(&mut out, "Enchantment {{ name: {name:?}, slots: {slots}, weight: {weight}, max_level: {max_level}, min_cost: {min:?}, max_cost: {max:?}, anvil_cost: {anvil_cost}, supported: {supported}, primary: {primary}, exclusive: {exclusive}, effects: &[").unwrap();
        if let Some(effects) = json["effects"].as_object() {
            for (component, value) in effects {
                emit_effects(&mut out, component, value);
            }
        }
        out.push_str("] },\n");
    }
    out.push_str("];\n");
    let path = data.join("tags/enchantment");
    println!("cargo:rerun-if-changed={}", path.display());
    let mut table_entries = Vec::new();
    ordered_tag(&path, "minecraft:in_enchanting_table", &mut table_entries);
    let order = table_entries
        .iter()
        .map(|name| ids[name])
        .collect::<Vec<_>>();
    writeln!(&mut out, "pub static TABLE_ORDER: &[u32] = &{order:?};").unwrap();

    let mut items: Vec<_> = super::block_data::registry_entries(registries, "minecraft:item")
        .iter()
        .collect();
    items.sort_unstable_by_key(|(_, definition)| definition["protocol_id"].as_u64().unwrap());
    let mut enchantability = Vec::new();
    out.push_str("static REPAIR_MATERIALS: &[(u16, Set)] = &[\n");
    for (name, entry) in items {
        let id = entry["protocol_id"].as_u64().unwrap() as usize;
        let json = super::read_json(
            &reports.join(format!("{}.json", name.strip_prefix("minecraft:").unwrap())),
        );
        let components = &json["components"];
        if let Some(value) = components["minecraft:enchantable"]["value"].as_u64() {
            enchantability.resize(id + 1, 0);
            enchantability[id] = value as u8;
        }
        if let Some(value) = components.get("minecraft:repairable") {
            writeln!(&mut out, "({id}, {}),", set(&value["items"], ITEM)).unwrap();
        }
    }
    out.push_str("];\n");
    writeln!(
        &mut out,
        "static ITEM_ENCHANTABILITY: &[u8] = &{enchantability:?};"
    )
    .unwrap();
    fs::write(out_dir.join("enchantments.rs"), out).unwrap();
}

pub(super) fn ordered_tag(dir: &Path, id: &str, out: &mut Vec<String>) {
    let json =
        super::read_json(&dir.join(format!("{}.json", id.strip_prefix("minecraft:").unwrap())));
    for value in json["values"].as_array().unwrap() {
        let name = value.as_str().or_else(|| value["id"].as_str()).unwrap();
        if let Some(tag) = name.strip_prefix('#') {
            ordered_tag(dir, tag, out);
        } else if !out.iter().any(|existing| existing == name) {
            out.push(name.to_owned());
        }
    }
}

fn cost(json: &Value) -> (i64, i64) {
    (
        json["base"].as_i64().unwrap(),
        json["per_level_above_first"].as_i64().unwrap(),
    )
}

const ITEM: &str = "minecraft:item";

/// A set of one registry's entries: an id, a `#tag` or a list of ids.
fn set(json: &Value, registry: &str) -> String {
    if let Some(name) = json.as_str() {
        return name.strip_prefix('#').map_or_else(
            || format!("Set::One({name:?})"),
            |tag| format!("Set::Tag({})", super::tag_key(registry, tag)),
        );
    }
    if let Some(values) = json.as_array() {
        let values: Vec<_> = values.iter().map(|value| value.as_str().unwrap()).collect();
        return format!("Set::List(&{values:?})");
    }
    "Set::Empty".into()
}

fn amount(json: &Value) -> String {
    let number = |key| json[key].as_f64().unwrap() as f32;
    if let Some(value) = json.as_f64() {
        return format!("Amount::Constant({:?})", value as f32);
    }
    match json["type"].as_str().unwrap() {
        "minecraft:linear" => format!(
            "Amount::Linear({:?}, {:?})",
            number("base"),
            number("per_level_above_first")
        ),
        "minecraft:levels_squared" => format!("Amount::Squared({:?})", number("added")),
        "minecraft:fraction" => format!(
            "Amount::Fraction(&{}, &{})",
            amount(&json["numerator"]),
            amount(&json["denominator"])
        ),
        "minecraft:clamped" => format!(
            "Amount::Clamped(&{}, {:?}, {:?})",
            amount(&json["value"]),
            number("min"),
            number("max")
        ),
        other => panic!("unknown level value {other}"),
    }
}

fn condition(json: &Value) -> String {
    match json["type"].as_str() {
        None => "Condition::Always".into(),
        Some("minecraft:entity_properties") => {
            let target = match json["entity"].as_str() {
                Some("this") => "Victim",
                Some("attacker") => "Attacker",
                Some("direct_attacker") => "Direct",
                _ => return "Condition::Never".into(),
            };
            let entity = &json["predicate"]["minecraft:entity_type"];
            if entity.is_null()
                || json["predicate"]
                    .as_object()
                    .is_some_and(|keys| keys.len() != 1)
            {
                return "Condition::Never".into();
            }
            format!(
                "Condition::Entity(Target::{target}, {})",
                set(entity, "minecraft:entity_type")
            )
        }
        Some("minecraft:damage_source_properties") => {
            let predicate = &json["predicate"];
            if let Some(tags) = predicate["tags"].as_array() {
                let tags: Vec<_> = tags
                    .iter()
                    .map(|t| {
                        format!(
                            "({}, {})",
                            super::tag_key("minecraft:damage_type", t["id"].as_str().unwrap()),
                            t["expected"].as_bool().unwrap(),
                        )
                    })
                    .collect();
                return format!("Condition::DamageTags(&[{}])", tags.join(", "));
            }
            if let Some(direct) = predicate["is_direct"].as_bool() {
                return format!("Condition::Direct({direct})");
            }
            "Condition::Never".into()
        }
        Some("minecraft:match_tool") => {
            format!(
                "Condition::Tool({})",
                set(&json["predicate"]["items"], ITEM)
            )
        }
        Some("minecraft:all_of") => {
            let terms: Vec<_> = json["terms"]
                .as_array()
                .unwrap()
                .iter()
                .map(condition)
                .collect();
            format!("Condition::All(&[{}])", terms.join(", "))
        }
        Some("minecraft:inverted") => format!("Condition::Not(&{})", condition(&json["term"])),
        Some("minecraft:random_chance") => {
            let chance = &json["chance"];
            let value = chance.get("amount").unwrap_or(chance);
            format!("Condition::Chance({})", amount(value))
        }
        _ => "Condition::Never".into(),
    }
}

fn emit_effects(out: &mut String, component: &str, value: &Value) {
    let unconditional = match component {
        "minecraft:prevent_armor_change" => Some("Binding"),
        "minecraft:prevent_equipment_drop" => Some("Vanishing"),
        _ => None,
    };
    if let Some(action) = unconditional {
        writeln!(
            out,
            "Effect {{ condition: Condition::Always, action: Action::{action} }},"
        )
        .unwrap();
        return;
    }
    let Some(list) = value.as_array() else { return };
    for entry in list {
        let effect = &entry["effect"];
        let kind = effect["type"].as_str().unwrap_or_default();
        let value_kind = match component {
            "minecraft:damage" => Some("Damage"),
            "minecraft:knockback" => Some("Knockback"),
            "minecraft:damage_protection" => Some("Protection"),
            "minecraft:armor_effectiveness" => Some("ArmourEffectiveness"),
            "minecraft:item_damage" => Some("ItemDamage"),
            "minecraft:repair_with_xp" => Some("RepairWithXp"),
            "minecraft:ammo_use" => Some("AmmoUse"),
            "minecraft:block_experience" => Some("BlockExperience"),
            "minecraft:equipment_drops" => Some("EquipmentDrops"),
            _ => None,
        };
        let action = if let Some(value_kind) = value_kind {
            let (op, key) = match kind {
                "minecraft:add" => ("Add", "value"),
                "minecraft:multiply" => ("Multiply", "factor"),
                "minecraft:set" => ("Set", "value"),
                "minecraft:remove_binomial" => ("RemoveBinomial", "chance"),
                _ => continue,
            };
            format!(
                "Action::Value(ValueKind::{value_kind}, Operation::{op}, {})",
                amount(&effect[key])
            )
        } else {
            match (component, kind) {
                ("minecraft:attributes", _) => {
                    let attr = entry["attribute"].as_str().unwrap();
                    let id = entry["id"].as_str().unwrap();
                    let op = match entry["operation"].as_str().unwrap() {
                        "add_value" => 0,
                        "add_multiplied_base" => 1,
                        "add_multiplied_total" => 2,
                        other => panic!("unknown attribute operation {other}"),
                    };
                    format!(
                        "Action::Attribute({attr:?}, {id:?}, {op}, {})",
                        amount(&entry["amount"])
                    )
                }
                ("minecraft:post_attack", "minecraft:ignite")
                    if entry["enchanted"] == "attacker" && entry["affected"] == "victim" =>
                {
                    format!("Action::Ignite({})", amount(&effect["duration"]))
                }
                ("minecraft:projectile_spawned", "minecraft:ignite") => {
                    format!("Action::ProjectileIgnite({})", amount(&effect["duration"]))
                }
                ("minecraft:post_attack", "minecraft:apply_mob_effect")
                    if entry["enchanted"] == "attacker" && entry["affected"] == "victim" =>
                {
                    let Some(effect_id) = effect["to_apply"].as_str() else {
                        continue;
                    };
                    format!(
                        "Action::Inflict({effect_id:?}, {}, {}, {})",
                        amount(&effect["min_duration"]),
                        amount(&effect["max_duration"]),
                        amount(&effect["min_amplifier"])
                    )
                }
                ("minecraft:post_attack", "minecraft:all_of")
                    if entry["enchanted"] == "victim" && entry["affected"] == "attacker" =>
                {
                    let effects = effect["effects"].as_array().unwrap();
                    let damage = effects
                        .iter()
                        .find(|e| e["type"] == "minecraft:damage_entity");
                    let wear = effects
                        .iter()
                        .find(|e| e["type"] == "minecraft:change_item_damage");
                    let (Some(damage), Some(wear)) = (damage, wear) else {
                        continue;
                    };
                    if damage["damage_type"] != "minecraft:thorns" {
                        continue;
                    }
                    format!(
                        "Action::Retaliate({}, {}, {})",
                        amount(&damage["min_damage"]),
                        amount(&damage["max_damage"]),
                        amount(&wear["amount"])
                    )
                }
                ("minecraft:damage_immunity", _) => "Action::DamageImmunity".into(),
                ("minecraft:location_changed", "minecraft:replace_disk")
                    if effect["block_state"]["id"] == "minecraft:frosted_ice" =>
                {
                    format!("Action::Frost({})", amount(&effect["radius"]))
                }
                _ => continue,
            }
        };
        let predicate = if action.starts_with("Action::Frost") {
            "Condition::Always".to_owned()
        } else {
            condition(&entry["requirements"])
        };
        writeln!(
            out,
            "Effect {{ condition: {predicate}, action: {action} }},"
        )
        .unwrap();
    }
}
