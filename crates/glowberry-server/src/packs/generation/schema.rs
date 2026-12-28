//! Forms accepted by the generation bakers.
use super::{Graph, Node, kind};
use glowberry_bake::{Source, resource_path};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

// A variant with no dedicated decoder must match a trusted definition.
// This also bounds inline providers, template sizes and processor counts.
// Only remove fields here if validated independently below.
pub(super) fn fixed_fields(registry: &str, value: &Value) -> String {
    let mut fixed = value.clone();
    if let Some(map) = fixed.as_object_mut() {
        let mutable: &[&str] = match registry {
            "biome" => &[
                "temperature",
                "downfall",
                "has_precipitation",
                "features",
                "carvers",
            ],
            "structure" if value["type"] == "minecraft:shipwreck" => &["is_beached"],
            "feature" if value["type"] == "minecraft:ore" => {
                &["size", "discard_chance_on_air_exposure"]
            }
            "carver" => &["probability"],
            _ => &[],
        };
        for field in mutable {
            map.remove(*field);
        }
    }
    fixed.to_string()
}

pub(super) fn keys(v: &Value, allowed: &[&str]) -> Result<(), String> {
    let obj = v.as_object().ok_or("expected object")?;
    if let Some(field) = obj.keys().find(|k| !allowed.contains(&k.as_str())) {
        return Err(format!("unsupported field {field}"));
    }
    Ok(())
}

fn ids(value: &Value, field: &str, max: usize) -> Result<(), String> {
    let list = value
        .as_array()
        .ok_or_else(|| format!("{field}: expected list"))?;
    if list.len() > max || !list.iter().all(Value::is_string) {
        return Err(format!("{field}: expected up to {max} named entries"));
    }
    Ok(())
}

pub(super) fn number(v: &Value, field: &str, min: f64, max: f64) -> Result<(), String> {
    if !v[field].as_f64().is_some_and(|n| (min..=max).contains(&n)) {
        return Err(format!("{field}: expected {min} to {max}"));
    }
    Ok(())
}

// Only allow definitions that the existing consumers can use. Many stock
// forms rely on the particular table they appear in, even when their JSON
// happens to look interchangeable.
pub(super) fn supported(
    path: &str,
    v: &Value,
    files: &BTreeMap<&str, Value>,
    base: &dyn Source,
    graph: &Graph,
) -> Result<(), String> {
    let registry = kind(path).unwrap();
    let simple_structure = |v: &Value| {
        matches!(
            v["type"].as_str(),
            Some(
                "minecraft:shipwreck"
                    | "minecraft:jungle_temple"
                    | "minecraft:swamp_hut"
                    | "minecraft:desert_pyramid"
                    | "minecraft:igloo"
            )
        )
    };
    let stock = |path: &str| -> Result<Option<Value>, String> {
        match base.read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|e| e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    };
    match registry {
        "biome" | "carver" => {}
        "feature" => match v["type"].as_str() {
            Some(
                "minecraft:no_op"
                | "minecraft:simple_block"
                | "minecraft:ore"
                | "minecraft:scattered_ore",
            ) => {}
            // Shipped ore sequences only. Do not let untrusted selectors
            // nest random walks or expand the same placement repeatedly.
            Some("minecraft:sequence")
                if v["features"].as_array().is_some_and(|steps| {
                    steps
                        .iter()
                        .all(|s| s["feature"]["type"] == "minecraft:ore")
                }) => {}
            _ => return Err("unsupported feature type".into()),
        },
        "placed_feature" => {
            let id = v["feature"]
                .as_str()
                .ok_or("feature: expected named feature")?;
            if !id.contains(':') {
                return Err("feature: expected full resource id".into());
            }
            let target = resource_path("worldgen/feature", id);
            if checked_tree(v) {
                if files.contains_key(target.as_str())
                    || stock(&target)?.is_none_or(|f| f["type"] != "minecraft:tree")
                {
                    return Err("feature: expected an unmodified shipped tree".into());
                }
            } else if !files.contains_key(target.as_str()) {
                return Err("feature: expected a pack feature".into());
            }
        }
        "structure" => {
            if !simple_structure(v) || stock(path)?.is_some_and(|old| old["type"] != v["type"]) {
                return Err("type: unsupported structure or change of saved piece type".into());
            }
        }
        "structure_set" => {
            if stock(path)?.is_some_and(|old| old["placement"]["type"] != "minecraft:random_spread")
            {
                return Err("placement: cannot replace concentric rings".into());
            }
            for (i, member) in v["structures"].as_array().unwrap().iter().enumerate() {
                let id = member["structure"].as_str().unwrap();
                let target = resource_path("worldgen/structure", id);
                if !files.contains_key(target.as_str())
                    && !stock(&target)?.is_some_and(|v| simple_structure(&v))
                {
                    return Err(format!("structures[{i}].structure: unsupported {id}"));
                }
            }
        }
        "template_pool" => {
            if v["fallback"] != "minecraft:empty" {
                return Err("fallback: expected minecraft:empty".into());
            }
            for item in v["elements"].as_array().unwrap() {
                let id = item["element"]["feature"].as_str().unwrap();
                if !files.contains_key(resource_path("worldgen/placed_feature", id).as_str()) {
                    return Err(format!(
                        "elements.feature: expected a pack placement, got {id}"
                    ));
                }
            }
            if graph.values().any(|n| {
                n.edges
                    .iter()
                    .any(|(key, to)| key == "start_pool" && to == path)
            }) {
                return Err("elements: cannot replace a structure's start pool".into());
            }
        }
        "processor_list" => {
            if graph.values().any(|n| {
                n.edges
                    .iter()
                    .any(|(key, to)| key.ends_with("_processors") && to == path)
            }) {
                return Err("processors: fossil lists are unsupported".into());
            }
        }
        _ => return Err("unsupported generation registry".into()),
    }
    Ok(())
}

fn checked_tree(v: &Value) -> bool {
    v["placement"].as_array().is_some_and(|list| {
        list.len() == 1
            && list[0]["type"] == "minecraft:block_predicate_filter"
            && list[0]["predicate"]["type"] == "minecraft:would_survive"
    })
}

fn grid(v: &Value) -> Result<(), String> {
    keys(v, &["placement", "structures"])?;
    let p = &v["placement"];
    keys(p, &["type", "spacing", "separation", "salt"])?;
    if p["type"] != "minecraft:random_spread" {
        return Err("placement.type: expected random_spread".into());
    }
    let spacing = p["spacing"]
        .as_u64()
        .filter(|n| (16..=128).contains(n))
        .ok_or("placement.spacing: expected 16 to 128")?;
    if !p["separation"].as_u64().is_some_and(|n| n < spacing) {
        return Err("placement.separation: expected zero to spacing minus one".into());
    }
    if !p["salt"].as_u64().is_some_and(|n| n <= i32::MAX as u64) {
        return Err("placement.salt: expected a nonnegative integer".into());
    }
    let entries = v["structures"]
        .as_array()
        .filter(|v| (1..=8).contains(&v.len()))
        .ok_or("structures: expected 1 to 8 members")?;
    for (i, entry) in entries.iter().enumerate() {
        keys(entry, &["structure", "weight"])?;
        if !matches!(entry["weight"].as_u64(), Some(1..=256)) {
            return Err(format!("structures[{i}].weight: expected 1 to 256"));
        }
        if !entry["structure"]
            .as_str()
            .is_some_and(|s| s.split_once(':').is_some_and(|(ns, _)| !ns.contains('/')))
        {
            return Err(format!(
                "structures[{i}].structure: expected full resource id"
            ));
        }
    }
    Ok(())
}

pub(super) fn decode(registry: &str, v: &Value, stock: &BTreeSet<String>) -> Result<Node, String> {
    let mut node = Node::default();
    if !v.is_object() {
        return Err("expected an object".into());
    }
    let trusted = !stock.is_empty() && stock.contains(&fixed_fields(registry, v));
    match registry {
        "structure_set" => grid(v)?,
        "feature" if trusted && v["type"] == "minecraft:ore" => {
            if !matches!(v["size"].as_u64(), Some(1..=64)) {
                return Err("size: expected 1 to 64".into());
            }
            number(v, "discard_chance_on_air_exposure", 0., 1.)?;
        }
        "feature" if v["type"] == "minecraft:simple_block" => {
            keys(v, &["type", "to_place"])?;
            keys(&v["to_place"], &["id"])?;
            let id = v["to_place"]["id"]
                .as_str()
                .ok_or("to_place.id: expected block")?;
            if !id.contains(':')
                || !glowberry_data::BlockId::from_name(id)
                    .is_some_and(|b| b.data().block_entity_type().is_none())
            {
                return Err(format!("to_place.id: unsupported block {id}"));
            }
        }
        "feature" if v["type"] == "minecraft:no_op" => keys(v, &["type"])?,
        "placed_feature" if !(trusted && checked_tree(v)) => {
            keys(v, &["feature", "placement"])?;
            if !v["feature"].is_string() {
                return Err("feature: expected a named feature".into());
            }
            let list = v["placement"]
                .as_array()
                .ok_or("placement: expected list")?;
            if list.len() > 16 {
                return Err("placement: over 16 modifiers".into());
            }
            node.repeats = 1;
            for (i, modifier) in list.iter().enumerate() {
                match modifier["type"].as_str() {
                    Some("minecraft:height_range") => {
                        keys(modifier, &["type", "height"])?;
                        let h = &modifier["height"];
                        keys(h, &["type", "min_inclusive", "max_inclusive"])
                            .map_err(|e| format!("placement[{i}].height: {e}"))?;
                        let anchor = |field: &str| -> Result<i64, String> {
                            keys(&h[field], &["absolute"])
                                .map_err(|e| format!("placement[{i}].height.{field}: {e}"))?;
                            h[field]["absolute"].as_i64().filter(|n|(-64..=319).contains(n)).ok_or_else(||format!("placement[{i}].height.{field}.absolute: expected -64 to 319"))
                        };
                        if h["type"] != "minecraft:uniform" {
                            return Err(format!(
                                "placement[{i}].height.type: expected minecraft:uniform"
                            ));
                        }
                        if anchor("min_inclusive")? > anchor("max_inclusive")? {
                            return Err(format!(
                                "placement[{i}].height.max_inclusive: below min_inclusive"
                            ));
                        }
                    }
                    Some("minecraft:heightmap") => {
                        keys(modifier, &["type", "heightmap"])?;
                        if modifier["heightmap"] != "WORLD_SURFACE_WG" {
                            return Err(format!(
                                "placement[{i}].heightmap: expected WORLD_SURFACE_WG"
                            ));
                        }
                    }
                    Some("minecraft:count") => {
                        keys(modifier, &["type", "count"])?;
                        let n = modifier["count"]
                            .as_u64()
                            .filter(|n| (1..=256).contains(n))
                            .ok_or_else(|| format!("placement[{i}].count: expected 1 to 256"))?;
                        node.repeats *= n as usize;
                        if node.repeats > 4096 {
                            return Err(format!("placement[{i}].count: over 4096 attempts"));
                        }
                    }
                    Some("minecraft:biome" | "minecraft:in_square") => keys(modifier, &["type"])?,
                    Some("minecraft:rarity_filter") => {
                        keys(modifier, &["type", "chance"])?;
                        if !modifier["chance"]
                            .as_u64()
                            .is_some_and(|n| (1..=65536).contains(&n))
                        {
                            return Err(format!("placement[{i}].chance: expected 1 to 65536"));
                        }
                    }
                    _ => return Err(format!("placement[{i}].type: unsupported modifier")),
                }
            }
        }
        "biome" => {
            number(v, "temperature", -2., 2.)?;
            number(v, "downfall", 0., 1.)?;
            if !v["has_precipitation"].is_boolean() {
                return Err("has_precipitation: expected boolean".into());
            }
            if !v["carvers"].is_string() {
                ids(&v["carvers"], "carvers", 8)?;
            }
            let carvers = v["carvers"]
                .as_array()
                .map_or_else(|| std::slice::from_ref(&v["carvers"]), Vec::as_slice);
            if carvers
                .iter()
                .any(|id| !id.as_str().is_some_and(|name| name.contains(':')))
            {
                return Err("carvers: expected full ids".into());
            }
            let steps = v["features"].as_array().ok_or("features: expected list")?;
            if steps.len() > 11 {
                return Err("features: over 11 steps".into());
            }
            for (i, step) in steps.iter().enumerate() {
                ids(step, &format!("features[{i}]"), 128)?;
            }
            if !trusted {
                return Err("unsupported biome attributes or effects".into());
            }
        }
        "template_pool" => {
            keys(v, &["elements", "fallback"])?;
            if !v["fallback"].is_string() {
                return Err("fallback: expected pool id".into());
            }
            let entries = v["elements"].as_array().ok_or("elements: expected array")?;
            if entries.len() > 16 {
                return Err("elements: over 16 choices".into());
            }
            for (i, entry) in entries.iter().enumerate() {
                keys(entry, &["element", "weight"])?;
                if !entry["weight"]
                    .as_u64()
                    .is_some_and(|n| (1..=16).contains(&n))
                {
                    return Err(format!("elements[{i}].weight: expected 1 to 16"));
                }
                let element = &entry["element"];
                keys(element, &["element_type", "feature", "projection"])?;
                if element["element_type"] != "minecraft:feature_pool_element"
                    || element["projection"] != "rigid"
                    || !element["feature"]
                        .as_str()
                        .is_some_and(|id| id.contains(':'))
                {
                    return Err(format!(
                        "elements[{i}].element: expected a rigid feature with a full id"
                    ));
                }
            }
        }
        "processor_list" => {
            keys(v, &["processors"])?;
            let list = v["processors"]
                .as_array()
                .ok_or("processors: expected array")?;
            if list.len() > 8 {
                return Err("processors: over 8 processors".into());
            }
            for (i, processor) in list.iter().enumerate() {
                keys(processor, &["processor_type", "integrity"])?;
                if processor["processor_type"] != "minecraft:block_rot" {
                    return Err(format!(
                        "processors[{i}].processor_type: expected block_rot"
                    ));
                }
                number(processor, "integrity", 0., 1.)
                    .map_err(|e| format!("processors[{i}].{e}"))?;
            }
        }
        "carver" if trusted => number(v, "probability", 0., 1.)?,
        "structure" if trusted && v["type"] == "minecraft:shipwreck" => {
            if !v["is_beached"].is_boolean() {
                return Err("is_beached: expected boolean".into());
            }
        }
        _ if !trusted => {
            let field = match registry {
                "structure_set" => "placement or structures",
                "processor_list" => "processors",
                "template_pool" => "elements",
                _ => "type or configuration",
            };
            return Err(format!("unsupported {registry} {field}"));
        }
        _ => {}
    }
    node.collect(registry, v, "", "");
    Ok(node)
}
