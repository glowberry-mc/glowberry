//! Validate effective generation definitions before passing anything to a
//! baker. A stock entry may point back into an override, so checking only
//! the files supplied by packs misses cycles.
use std::collections::{BTreeMap, BTreeSet};

use glowberry_bake::{Source, resource_path};
use serde_json::Value;

const KINDS: &[&str] = &[
    "biome",
    "carver",
    "feature",
    "placed_feature",
    "structure",
    "structure_set",
    "template_pool",
    "processor_list",
];
const MAX_FILES: usize = 1024;
const MAX_BYTES: usize = 8 << 20;
const MAX_DEPTH: usize = 16;
const MAX_WORK: usize = 65_536;

fn kind(path: &str) -> Option<&str> {
    path.strip_prefix("data/")?
        .split_once('/')?
        .1
        .strip_prefix("worldgen/")?
        .split_once('/')
        .map(|p| p.0)
}

/// A pack below vanilla can add an id but cannot replace a shipped one.
pub(super) fn apply_vanilla(
    entries: &mut BTreeMap<String, Vec<u8>>,
    packs: &mut BTreeMap<String, String>,
) -> Result<(), String> {
    let mut base = None;
    for registry in KINDS {
        let Some(path) = entries.keys().find(|p| kind(p) == Some(registry)) else {
            continue;
        };
        let blame = |e: String| format!("data pack {}, {path}: {e}", packs[path]);
        if base.is_none() {
            base = Some(crate::content::generation_source().map_err(&blame)?)
        }
        for file in base
            .as_ref()
            .unwrap()
            .resources(&format!("worldgen/{registry}"))
            .map_err(|e| blame(e.to_string()))?
        {
            entries.remove(&file.path);
            packs.remove(&file.path);
        }
    }
    Ok(())
}

pub(super) fn validate(
    entries: &BTreeMap<String, Vec<u8>>,
    packs: &BTreeMap<String, String>,
) -> Result<(), String> {
    let mut files = BTreeMap::new();
    let mut room = MAX_BYTES;
    for (path, bytes) in entries {
        let Some(registry) = kind(path) else { continue };
        let blame = || format!("data pack {}, {path}", packs[path]);
        let (namespace, rest) = path["data/".len()..].split_once('/').unwrap();
        let name = &rest["worldgen/".len() + registry.len() + 1..];
        let name = name
            .strip_suffix(".json")
            .ok_or_else(|| format!("{}: expected JSON", blame()))?;
        if namespace.len() + name.len() + 1 > 255
            || name.split('/').any(|part| matches!(part, "" | "." | ".."))
        {
            return Err(format!("{}: invalid generation id", blame()));
        }
        if !KINDS.contains(&registry) {
            return Err(format!("{}: unsupported worldgen/{registry}", blame()));
        }
        if files.len() >= MAX_FILES || bytes.len() > room {
            return Err(format!(
                "{}: generation files exceed {MAX_FILES} entries or 8 MiB",
                blame()
            ));
        }
        room -= bytes.len();
        let value: Value =
            serde_json::from_slice(bytes).map_err(|e| format!("{}: {e}", blame()))?;
        bounded(&value, 32).map_err(|e| format!("{}: {e}", blame()))?;
        files.insert(path.as_str(), value);
    }
    let Some((&first, _)) = files.first_key_value() else {
        return Ok(());
    };
    let blame = |path: &str, error: String| format!("data pack {}, {path}: {error}", packs[path]);
    let source = crate::content::generation_source().map_err(|e| blame(first, e))?;
    check(&*source, &files).map_err(|(path, error)| blame(path, error))?;
    for (index, &path) in files.keys().enumerate() {
        if kind(path) != Some("biome") {
            return Err(blame(path, "unsupported generation overlay".into()));
        }
        if index >= 48 {
            return Err(blame(path, "over 48 pack biomes".into()));
        }
    }
    Ok(())
}

fn bounded(value: &Value, depth: usize) -> Result<(), String> {
    if depth == 0 {
        return Err("more than 32 JSON levels".into());
    }
    match value {
        Value::Object(map) => {
            for (field, child) in map {
                if field.len() > 255 {
                    return Err("field name over 255 bytes".into());
                }
                bounded(child, depth - 1).map_err(|e| format!("{field}.{e}"))?;
            }
        }
        Value::Array(items) => {
            if items.len() > 512 {
                return Err("array over 512 entries".into());
            }
            for (i, child) in items.iter().enumerate() {
                bounded(child, depth - 1).map_err(|e| format!("[{i}]: {e}"))?;
            }
        }
        Value::String(s) if s.len() > 255 => return Err("string over 255 bytes".into()),
        _ => {}
    }
    Ok(())
}

#[derive(Default)]
struct Node {
    edges: Vec<(String, String)>,
    repeats: usize,
}

impl Node {
    fn link(&mut self, field: &str, to: &str, id: &str) {
        self.edges.push((
            field.to_owned(),
            resource_path(&format!("worldgen/{to}"), id),
        ));
    }

    // Both a placed feature and a selector have a field named feature.
    // Only the former leads to a configured feature.
    fn collect(&mut self, registry: &str, v: &Value, field: &str, target: &str) {
        match v {
            Value::Array(items) => {
                for item in items {
                    self.collect(registry, item, field, target)
                }
            }
            Value::Object(map) => {
                let placed = map.contains_key("placement") && map.contains_key("feature");
                let weighted = v["type"] == "minecraft:weighted_random_selector";
                for (key, child) in map {
                    let target = match (registry, key.as_str()) {
                        ("biome", "features") => "placed_feature",
                        ("biome", "carvers") => "carver",
                        ("feature" | "placed_feature", "feature") if placed => "feature",
                        (
                            "feature" | "placed_feature",
                            "feature" | "features" | "default" | "feature_true" | "feature_false"
                            | "vegetation_feature",
                        ) => "placed_feature",
                        (
                            "feature" | "placed_feature",
                            "fossil_processors" | "overlay_processors",
                        ) => "processor_list",
                        ("structure", "start_pool") => "template_pool",
                        ("structure_set", "structure") => "structure",
                        ("structure_set", "other_set") => "structure_set",
                        ("template_pool", "fallback") => "template_pool",
                        ("template_pool", "processors") => "processor_list",
                        ("template_pool", "feature") => "placed_feature",
                        _ => "",
                    };
                    if weighted
                        && key == "features"
                        && let Some(items) = child.as_array()
                    {
                        for entry in items {
                            self.collect(
                                registry,
                                &entry["data"],
                                "features.data",
                                "placed_feature",
                            );
                        }
                    } else {
                        self.collect(registry, child, key, target);
                    }
                }
            }
            Value::String(id) if !target.is_empty() => self.link(field, target, id),
            _ => {}
        }
    }
}

type Graph = BTreeMap<String, Node>;

#[derive(Clone, Copy)]
struct Size {
    depth: usize,
    work: usize,
}

fn measure<'a>(
    path: &'a str,
    graph: &'a Graph,
    active: &mut Vec<&'a str>,
    done: &mut BTreeMap<&'a str, Size>,
) -> Result<Size, String> {
    if active.contains(&path) {
        return Err(format!("cycle through {path}"));
    }
    if active.len() >= MAX_DEPTH {
        return Err(format!("dependency depth exceeds {MAX_DEPTH} at {path}"));
    }
    if let Some(size) = done.get(path) {
        return Ok(*size);
    }
    let node = graph
        .get(path)
        .ok_or_else(|| format!("unknown reference {path}"))?;
    active.push(path);
    let mut size = Size { depth: 1, work: 1 };
    for (field, child) in &node.edges {
        let child = measure(child, graph, active, done).map_err(|e| format!("{field}: {e}"))?;
        size.depth = size.depth.max(child.depth + 1);
        size.work = size
            .work
            .saturating_add(child.work.saturating_mul(node.repeats.max(1)));
        if size.depth > MAX_DEPTH {
            return Err(format!("{field}: dependency depth exceeds {MAX_DEPTH}"));
        }
        if size.work > MAX_WORK {
            return Err(format!("{field}: expanded work exceeds {MAX_WORK}"));
        }
    }
    active.pop();
    done.insert(path, size);
    Ok(size)
}

// A variant with no dedicated decoder must match a trusted definition.
// This also bounds inline providers, template sizes and processor counts.
// Only remove fields here if validated independently below.
fn fixed_fields(registry: &str, value: &Value) -> String {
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
            "template_pool" => &["fallback"],
            "carver" => &["probability"],
            _ => &[],
        };
        for field in mutable {
            map.remove(*field);
        }
    }
    fixed.to_string()
}

fn keys(v: &Value, allowed: &[&str]) -> Result<(), String> {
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

fn number(v: &Value, field: &str, min: f64, max: f64) -> Result<(), String> {
    if !v[field].as_f64().is_some_and(|n| (min..=max).contains(&n)) {
        return Err(format!("{field}: expected {min} to {max}"));
    }
    Ok(())
}

fn decode(registry: &str, v: &Value, stock: &BTreeSet<String>) -> Result<Node, String> {
    let mut node = Node::default();
    if !v.is_object() {
        return Err("expected an object".into());
    }
    let trusted = stock.contains(&fixed_fields(registry, v));
    match registry {
        "feature" if v["type"] == "minecraft:no_op" => keys(v, &["type"])?,
        "feature"
            if !trusted
                && matches!(
                    v["type"].as_str(),
                    Some(
                        "minecraft:sequence"
                            | "minecraft:simple_random_selector"
                            | "minecraft:overlay"
                    )
                ) =>
        {
            keys(v, &["type", "features"])?;
            ids(&v["features"], "features", 64)?;
            if v["features"] == serde_json::json!([]) {
                return Err("features: empty selection".into());
            }
        }
        "placed_feature" if !trusted => {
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
            ids(&v["carvers"], "carvers", 16)?;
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
        "template_pool" if trusted => {
            if !v["fallback"].is_string() {
                return Err("fallback: expected pool id".into());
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

// Relative feature order is a separate graph for each decoration step.
// Check it iteratively before the baker's recursive ordering walk.
#[derive(Default)]
struct Order(BTreeMap<usize, BTreeMap<String, BTreeSet<String>>>);

impl Order {
    fn add(&mut self, biome: &Value) -> Result<(), String> {
        for (i, list) in biome["features"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let edges = self.0.entry(i).or_default();
            let mut previous = None;
            for id in list
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                let id = resource_path("worldgen/placed_feature", id);
                if let Some(before) = previous {
                    edges.entry(before).or_default().insert(id.clone());
                }
                edges.entry(id.clone()).or_default();
                previous = Some(id);
            }
            if edges.len() > 256 {
                return Err(format!("features[{i}]: over 256 distinct placements"));
            }
        }
        Ok(())
    }

    fn check(&self) -> Result<(), String> {
        for (i, edges) in &self.0 {
            let mut incoming: BTreeMap<&String, usize> = edges.keys().map(|k| (k, 0)).collect();
            for to in edges.values().flatten() {
                *incoming.get_mut(to).unwrap() += 1;
            }
            let mut ready: Vec<_> = incoming
                .iter()
                .filter_map(|(&id, &n)| (n == 0).then_some(id))
                .collect();
            while let Some(id) = ready.pop() {
                for to in &edges[id] {
                    let n = incoming.get_mut(to).unwrap();
                    *n -= 1;
                    if *n == 0 {
                        ready.push(to)
                    }
                }
            }
            if let Some((id, _)) = incoming.iter().find(|(_, n)| **n != 0) {
                return Err(format!("features[{i}]: ordering cycle blocks {id}"));
            }
        }
        Ok(())
    }
}

fn check<'a>(base: &dyn Source, files: &BTreeMap<&'a str, Value>) -> Result<(), (&'a str, String)> {
    let Some((&first, _)) = files.first_key_value() else {
        return Ok(());
    };
    let mut graph = Graph::new();
    let mut order = Order::default();
    const EMPTY: &str = "data/minecraft/worldgen/template_pool/empty.json";
    for &registry in KINDS {
        let mut stock = BTreeSet::new();
        let mut decoration = BTreeSet::new();
        let changed = files.keys().any(|path| kind(path) == Some(registry));
        for file in base
            .resources(&format!("worldgen/{registry}"))
            .map_err(|e| (first, e.to_string()))?
        {
            let v = base.json(&file.path).map_err(|e| (first, e.to_string()))?;
            if changed {
                stock.insert(fixed_fields(registry, &v));
                if registry == "biome" {
                    decoration.insert((v["features"].to_string(), v["carvers"].to_string()));
                    if let Some((&path, new)) = files.get_key_value(file.path.as_str())
                        && new["carvers"] != v["carvers"]
                    {
                        // Built-in multi-noise sources share one list of carvers.
                        return Err((
                            path,
                            "carvers: cannot change a built-in biome's carver list".into(),
                        ));
                    }
                }
            }
            if registry == "biome" && changed && !files.contains_key(file.path.as_str()) {
                order.add(&v).map_err(|e| (first, e))?;
            }
            let mut node = Node::default();
            if file.path != EMPTY {
                node.collect(registry, &v, "", "");
            }
            graph.insert(file.path, node);
        }
        for (&path, value) in files.iter().filter(|(p, _)| kind(p) == Some(registry)) {
            let mut node = decode(registry, value, &stock).map_err(|e| (path, e))?;
            if registry == "biome" {
                if !decoration
                    .contains(&(value["features"].to_string(), value["carvers"].to_string()))
                {
                    return Err((
                        path,
                        "features and carvers must match a shipped biome".into(),
                    ));
                }
                order
                    .add(value)
                    .and_then(|()| order.check())
                    .map_err(|e| (path, e))?;
            }
            // The empty pool terminates lookup despite naming itself.
            if path == EMPTY {
                if value["fallback"] != "minecraft:empty"
                    || value["elements"] != serde_json::json!([])
                {
                    return Err((
                        path,
                        "the empty pool must be empty and fall back to itself".into(),
                    ));
                }
                node.edges.clear();
            }
            graph.insert(path.to_owned(), node);
        }
    }
    let mut done = BTreeMap::new();
    let mut room = MAX_WORK * 8;
    for &path in files.keys() {
        let size = measure(path, &graph, &mut Vec::new(), &mut done).map_err(|e| (path, e))?;
        room = room
            .checked_sub(size.work)
            .ok_or((path, "combined expanded work limit".into()))?;
    }
    // A change to a leaf may put a previously cheap stock parent over
    // budget. Check all the roots too, reusing the sizes above.
    for path in graph.keys() {
        if !done.contains_key(path.as_str()) {
            measure(path, &graph, &mut Vec::new(), &mut done)
                .map_err(|e| (first, format!("through {path}: {e}")))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packs::tests::Server;
    use serde_json::json;

    #[test]
    fn across_packs_and_stock() {
        let server = Server::new("generation-links");
        server.pack(
            "world/datapacks/a",
            &[(
                "data/test/worldgen/feature/loop.json",
                r#"{"type":"minecraft:sequence","features":["minecraft:trees_plains"]}"#,
            )],
        );
        server.pack(
            "world/datapacks/b",
            &[
                (
                    "data/minecraft/worldgen/feature/trees_plains.json",
                    r#"{"type":"minecraft:sequence","features":["test:loop"]}"#,
                ),
                (
                    "data/test/worldgen/placed_feature/loop.json",
                    r#"{"feature":"test:loop","placement":[]}"#,
                ),
            ],
        );
        let error = server.open(None).unwrap_err();
        for part in [
            "file/b",
            "worldgen/feature/trees_plains.json",
            "features",
            "cycle",
        ] {
            assert!(error.contains(part), "{error}");
        }
    }

    #[test]
    fn reference_packs() {
        let base = crate::content::generation_source().unwrap();
        let mut files = BTreeMap::new();
        for (from, to) in [
            (
                "feature/ice_cave_ore_iron_small",
                "feature/ice_cave_ore_iron",
            ),
            (
                "placed_feature/acacia_checked",
                "placed_feature/pine_checked",
            ),
            ("carver/cave_extra_underground", "carver/cave"),
            ("structure/shipwreck_beached", "structure/shipwreck_beached"),
            ("structure_set/jungle_temples", "structure_set/swamp_huts"),
            ("template_pool/empty", "template_pool/trail_ruins/roads"),
            ("processor_list/empty", "processor_list/high_wall"),
            ("biome/plains", "biome/plains"),
        ] {
            let v = base
                .json(&format!("data/minecraft/worldgen/{from}.json"))
                .unwrap();
            files.insert(format!("data/minecraft/worldgen/{to}.json"), v);
        }
        files
            .get_mut("data/minecraft/worldgen/biome/plains.json")
            .unwrap()["temperature"] = json!(0.125);
        files
            .get_mut("data/minecraft/worldgen/structure/shipwreck_beached.json")
            .unwrap()["is_beached"] = json!(false);
        check(
            &*base,
            &files.iter().map(|(p, v)| (p.as_str(), v.clone())).collect(),
        )
        .unwrap();
    }

    #[test]
    fn reject_bad_ranges_and_dangling_references() {
        for n in [json!(0), json!(-1), json!(257), json!(1.5), json!(1e100)] {
            let value =
                json!({"feature":"test:oak","placement":[{"type":"minecraft:count","count":n}]});
            assert!(
                decode("placed_feature", &value, &BTreeSet::new())
                    .err()
                    .unwrap()
                    .contains("count")
            );
        }
        let files = BTreeMap::from([(
            "data/test/worldgen/placed_feature/oak.json",
            json!({"feature":"test:missing","placement":[]}),
        )]);
        let base = crate::content::generation_source().unwrap();
        let (_, error) = check(&*base, &files).unwrap_err();
        assert!(
            error.contains("feature: unknown reference data/test/worldgen/feature/missing.json"),
            "{error}"
        );
    }

    #[test]
    fn incompatible_decoration_orders() {
        let mut order = Order::default();
        order
            .add(&json!({"features":[["test:a","test:b"]]}))
            .unwrap();
        order
            .add(&json!({"features":[[],["test:b","test:a"]]}))
            .unwrap();
        order.check().unwrap();
        order
            .add(&json!({"features":[["test:b","test:a"]]}))
            .unwrap();
        assert!(order.check().unwrap_err().contains("features[0]"));
    }

    #[test]
    fn graph_limits_include_repeated_and_cached_paths() {
        let mut graph = Graph::new();
        for n in 0..=MAX_DEPTH {
            let mut node = Node::default();
            if n != 0 {
                node.edges.push(("feature".into(), (n - 1).to_string()));
            }
            graph.insert(n.to_string(), node);
        }
        let mut done = BTreeMap::new();
        for path in graph
            .keys()
            .filter(|p| p.parse::<usize>().unwrap() < MAX_DEPTH)
        {
            measure(path, &graph, &mut vec![], &mut done).unwrap();
        }
        let path = MAX_DEPTH.to_string();
        assert!(
            measure(&path, &graph, &mut vec![], &mut done)
                .err()
                .unwrap()
                .contains("depth")
        );
        for node in graph.values_mut() {
            node.repeats = 256;
        }
        assert!(
            measure("2", &graph, &mut vec![], &mut BTreeMap::new())
                .err()
                .unwrap()
                .contains("work")
        );
    }
}
