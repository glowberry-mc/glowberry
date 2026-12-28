//! Validate effective generation definitions before passing anything to a
//! baker. A stock entry may point back into an override, so checking only
//! the files supplied by packs misses cycles.
mod schema;
mod terrain;
#[cfg(test)]
mod tests;

use schema::{decode, fixed_fields, supported};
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
    for registry in KINDS.iter().chain(terrain::KINDS) {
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
        if !KINDS.contains(&registry) && !terrain::KINDS.contains(&registry) {
            return Err(format!("{}: unsupported worldgen/{registry}", blame()));
        }
        if bytes.len() > room {
            return Err(format!("{}: generation files exceed 8 MiB", blame()));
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
    let mut counts = BTreeMap::new();
    for &path in files.keys() {
        let registry = kind(path).unwrap();
        let n = counts.entry(registry).or_insert(0);
        *n += 1;
        let limit = match registry {
            "noise_settings" => 8,
            "biome" => 48,
            "structure" | "structure_set" => 16,
            "carver" => 8,
            _ => 128,
        };
        if *n > limit {
            return Err(blame(path, format!("over {limit} {registry} entries")));
        }
    }
    let source = crate::content::generation_source().map_err(|e| blame(first, e))?;
    terrain::check(&*source, &files).map_err(|(path, error)| blame(path, error))?;
    files.retain(|p, _| !terrain::KINDS.contains(&kind(p).unwrap()));
    check(&*source, &files).map_err(|(path, error)| blame(path, error))?;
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

/// Ignore added placements when comparing the stock part of a biome.
/// A list may omit the empty steps at its end.
fn decoration_key(v: &Value, files: &BTreeMap<&str, Value>) -> String {
    let mut steps = v["features"].clone();
    if let Some(list) = steps.as_array_mut() {
        for step in list.iter_mut().filter_map(Value::as_array_mut) {
            step.retain(|id| {
                let Some(id) = id.as_str() else { return true };
                !id.contains(':')
                    || !files.contains_key(resource_path("worldgen/placed_feature", id).as_str())
            })
        }
        while list
            .last()
            .is_some_and(|step| step.as_array().is_some_and(Vec::is_empty))
        {
            list.pop();
        }
    }
    steps.to_string()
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
            if changed
                && matches!(
                    registry,
                    "feature" | "placed_feature" | "structure" | "biome" | "carver"
                )
            {
                stock.insert(fixed_fields(registry, &v));
                if registry == "biome" {
                    decoration.insert(decoration_key(&v, files));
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
                if !decoration.contains(&decoration_key(value, files)) {
                    return Err((
                        path,
                        "features must match a shipped biome plus pack placements".into(),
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
    for (&path, v) in files {
        supported(path, v, files, base, &graph).map_err(|e| (path, e))?;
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
