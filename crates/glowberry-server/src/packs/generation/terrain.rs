//! Pack terrain uses the ordinary compiler. Validate a closed subset before
//! handing it a graph. In particular no untrusted edge can enter a recursive
//! stock definition and return through an overridden leaf.
use std::collections::{BTreeMap, BTreeSet};

use glowberry_bake::{Source, resource_path};
use serde_json::Value;

use super::{
    kind,
    schema::{keys, number},
};

pub(super) const KINDS: &[&str] = &["noise", "density_function", "noise_settings"];
const FINAL: &str = "minecraft:overworld/final_density";
const SETTINGS: &str = "data/minecraft/worldgen/noise_settings/overworld.json";

fn noise(v: &Value) -> Result<(), String> {
    keys(
        v,
        &[
            "base_octave",
            "base_amplitude",
            "octave_count",
            "amplitude_modifiers",
        ],
    )?;
    let base = v["base_octave"]
        .as_i64()
        .filter(|n| (-16..=0).contains(n))
        .ok_or("base_octave: expected -16 to 0")?;
    number(v, "base_amplitude", 0.0001, 4.)?;
    let count = v
        .get("octave_count")
        .map_or(Some(1), Value::as_i64)
        .filter(|n| (1..=12).contains(n) && base + n <= 1)
        .ok_or("octave_count: expected 1 to 12 ending at or below octave zero")?;
    if let Some(modifiers) = v.get("amplitude_modifiers") {
        let list = modifiers
            .as_array()
            .ok_or("amplitude_modifiers: expected list")?;
        if list.len() != count as usize
            || !list
                .iter()
                .all(|n| n.as_f64().is_some_and(|v| (0.0..=4.).contains(&v)))
            || !list.iter().any(|n| n.as_f64().is_some_and(|v| v >= 0.0001))
        {
            return Err("amplitude_modifiers: expected one value from 0 to 4 per octave and a nonzero weight".into());
        }
    }
    Ok(())
}

struct Graph<'a> {
    files: &'a BTreeMap<&'a str, Value>,
    noises: BTreeSet<String>,
}

// Count expanded occurrences, even for shared definitions. The accepted
// grammar emits at most one node per visit and one slot per upscale.
#[derive(Default)]
struct Budget {
    visits: usize,
    slots: usize,
    interpolating: bool,
    active: Vec<String>,
}

impl Graph<'_> {
    fn density(&self, v: &Value, budget: &mut Budget, depth: usize) -> Result<(), String> {
        budget.visits += 1;
        if depth > 16 || budget.visits > 256 {
            return Err("density depth exceeds 16 or expanded work exceeds 256".into());
        }
        if let Some(id) = v.as_str() {
            let path = resource_path("worldgen/density_function", id);
            let next = self
                .files
                .get(path.as_str())
                .filter(|_| id.split_once(':').is_some_and(|(ns, _)| !ns.contains('/')))
                .ok_or_else(|| format!("expected a named pack density function, got {id}"))?;
            if budget.active.contains(&path) {
                return Err(format!("cycle through {id}"));
            }
            budget.active.push(path);
            self.density(next, budget, depth + 1)
                .map_err(|e| format!("{id}: {e}"))?;
            budget.active.pop();
            return Ok(());
        }
        if v.as_f64().is_some_and(|n| (-64.0..=64.).contains(&n)) {
            return Ok(());
        }
        let fields: &[&str] = match v["type"].as_str() {
            Some("minecraft:add" | "minecraft:sub" | "minecraft:min" | "minecraft:max") => {
                &["left", "right"]
            }
            Some("minecraft:mul") => {
                number(v, "right", -8., 8.)?;
                &["left", "right"]
            }
            Some(
                "minecraft:abs" | "minecraft:negate" | "minecraft:squeeze" | "minecraft:cache",
            ) => &["input"],
            Some("minecraft:upscale") => {
                keys(v, &["type", "input", "x", "y", "z"])?;
                for (axis, size) in [("x", 4), ("y", 8), ("z", 4)] {
                    if v[axis] != serde_json::json!({"cell_size":size,"mode":"interpolate_linear"})
                    {
                        return Err(format!(
                            "{axis}: expected interpolate_linear with cell_size {size}"
                        ));
                    }
                }
                if budget.interpolating {
                    return Err("upscale: nested lattice".into());
                }
                budget.slots += 1;
                if budget.slots > 16 {
                    return Err("upscale: over 16 lattice slots".into());
                }
                budget.interpolating = true;
                self.density(&v["input"], budget, depth + 1)
                    .map_err(|e| format!("input: {e}"))?;
                budget.interpolating = false;
                return Ok(());
            }
            Some("minecraft:noise") => {
                keys(v, &["type", "noise", "xz_scale", "y_scale"])?;
                number(v, "xz_scale", 0., 8.)?;
                number(v, "y_scale", 0., 8.)?;
                let id = v["noise"].as_str().ok_or("noise: expected id")?;
                if !self.noises.contains(id) {
                    return Err(format!("noise: unknown {id}"));
                }
                return Ok(());
            }
            Some("minecraft:gradient") => {
                keys(
                    v,
                    &[
                        "type",
                        "axis",
                        "from_coordinate",
                        "to_coordinate",
                        "from_value",
                        "to_value",
                    ],
                )?;
                if v["axis"] != "y" {
                    return Err("axis: expected y".into());
                }
                for field in ["from_coordinate", "to_coordinate"] {
                    if !matches!(v[field].as_i64(), Some(-2048..=2048)) {
                        return Err(format!("{field}: expected integer from -2048 to 2048"));
                    }
                }
                if v["from_coordinate"].as_i64() >= v["to_coordinate"].as_i64() {
                    return Err("to_coordinate: expected increasing gradient".into());
                }
                number(v, "from_value", -64., 64.)?;
                return number(v, "to_value", -64., 64.);
            }
            _ => {
                return Err(
                    "type: unsupported density function or constant outside -64 to 64".into(),
                );
            }
        };
        keys(
            v,
            if fields.len() == 1 {
                &["type", "input"]
            } else {
                &["type", "left", "right"]
            },
        )?;
        for field in fields {
            self.density(&v[*field], budget, depth + 1)
                .map_err(|e| format!("{field}: {e}"))?;
        }
        Ok(())
    }

    fn settings(&self, v: &Value, stock: &Value) -> Result<(), String> {
        let mut expected = stock.clone();
        if !matches!(v["sea_level"].as_i64(), Some(0..=128)) {
            return Err("sea_level: expected 0 to 128".into());
        }
        let root = &v["noise_router"]["final_density"];
        if root != FINAL {
            self.density(root, &mut Budget::default(), 1)
                .map_err(|e| format!("noise_router.final_density: {e}"))?;
        }
        expected["sea_level"] = v["sea_level"].clone();
        expected["noise_router"]["final_density"] = root.clone();
        if v["material_rule"] != "minecraft:overworld" {
            material(&v["material_rule"], 0, true, &mut 64)
                .map_err(|e| format!("material_rule: {e}"))?;
        }
        expected["material_rule"] = v["material_rule"].clone();
        let map = v.as_object().ok_or("settings: expected object")?;
        for key in expected.as_object().unwrap().keys().chain(map.keys()) {
            if expected.get(key) != map.get(key) {
                return Err(format!("{key}: expected overworld settings"));
            }
        }
        Ok(())
    }
}

fn material(v: &Value, depth: usize, fallback: bool, left: &mut usize) -> Result<(), String> {
    *left = left.checked_sub(1).ok_or("over 64 material rules")?;
    if depth > 4 {
        return Err("over four nested rules".into());
    }
    if !fallback && v == "minecraft:bedrock_floor" {
        return Ok(());
    }
    match v["type"].as_str() {
        Some("minecraft:block") => {
            keys(v, &["type", "result_state"])?;
            let id = v["result_state"]
                .as_str()
                .ok_or("result_state: expected block id")?;
            if !id.contains(':')
                || !glowberry_data::BlockId::from_name(id).is_some_and(|b| {
                    let state = b.default_state().data();
                    !state.is_air()
                        && state.fluid.is_empty()
                        && b.data().block_entity_type().is_none()
                })
            {
                return Err(format!("result_state: unsupported block {id}"));
            }
        }
        Some("minecraft:sequence") => {
            keys(v, &["type", "sequence"])?;
            let list = v["sequence"]
                .as_array()
                .filter(|l| (1..=8).contains(&l.len()))
                .ok_or("sequence: expected 1 to 8 rules")?;
            for (i, item) in list.iter().enumerate() {
                material(item, depth + 1, fallback && i + 1 == list.len(), left)
                    .map_err(|e| format!("sequence[{i}]: {e}"))?;
            }
        }
        Some("minecraft:condition") if !fallback => {
            keys(v, &["type", "if_true", "then_run"])?;
            if v["if_true"] != serde_json::json!({"type":"minecraft:above_preliminary_surface"}) {
                return Err("if_true: expected above_preliminary_surface".into());
            }
            material(&v["then_run"], depth + 1, false, left)
                .map_err(|e| format!("then_run: {e}"))?;
        }
        _ => return Err("type: unsupported rule or missing fallback block".into()),
    }
    Ok(())
}

pub(super) fn check<'a>(
    base: &dyn Source,
    files: &BTreeMap<&'a str, Value>,
) -> Result<(), (&'a str, String)> {
    let mut terrain = files
        .iter()
        .filter(|(p, _)| kind(p).is_some_and(|k| KINDS.contains(&k)))
        .peekable();
    let Some(&(&first, _)) = terrain.peek() else {
        return Ok(());
    };
    let resources = |k: &str| {
        base.resources(&format!("worldgen/{k}"))
            .map_err(|e| (first, e.to_string()))
    };
    let mut noises: BTreeSet<_> = resources("noise")?.into_iter().map(|f| f.id).collect();
    let functions: BTreeSet<_> = resources("density_function")?
        .into_iter()
        .map(|f| f.path)
        .collect();
    let settings: BTreeSet<_> = resources("noise_settings")?
        .into_iter()
        .map(|f| f.path)
        .collect();
    let stock = base.json(SETTINGS).map_err(|e| (first, e.to_string()))?;
    for &path in files.keys() {
        if kind(path) == Some("noise") {
            let (ns, name) = path[5..].split_once("/worldgen/noise/").unwrap();
            let id = format!("{ns}:{}", name.strip_suffix(".json").unwrap());
            if !noises.insert(id.clone())
                && !matches!(
                    id.as_str(),
                    "minecraft:surface"
                        | "minecraft:surface_secondary"
                        | "minecraft:clay_bands_offset"
                )
            {
                return Err((path, format!("noise: unsupported replacement of {id}")));
            }
        }
    }
    let graph = Graph { files, noises };
    for (&path, v) in terrain {
        match kind(path).unwrap() {
            "noise" => noise(v),
            "density_function"
                if (functions.contains(path)
                    && path != resource_path("worldgen/density_function", FINAL))
                    || path.starts_with(
                        "data/minecraft/worldgen/density_function/overworld_amplified/",
                    )
                    || path.starts_with(
                        "data/minecraft/worldgen/density_function/overworld_large_biomes/",
                    ) =>
            {
                Err("density_function: reserved by a shipped generator".into())
            }
            "density_function" => graph.density(v, &mut Budget::default(), 1),
            _ if settings.contains(path) && path != SETTINGS => {
                Err("noise_settings: only overworld replacements are supported".into())
            }
            _ => graph.settings(v, &stock),
        }
        .map_err(|e| (path, e))?;
    }
    Ok(())
}
