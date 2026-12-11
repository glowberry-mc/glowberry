//! Item enchantability and repair materials only exist in the item reports.

use std::{fmt::Write, fs, path::Path};

use serde_json::Value;

pub(super) fn generate(out_dir: &Path, reports: &Path, registries: &Value) {
    let mut out = String::new();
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
