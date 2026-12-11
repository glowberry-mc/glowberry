//! Turns vanilla crafting and cooking recipes into static data.

use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
    fs,
    path::Path,
};

use serde_json::Value;

pub fn generate(out_dir: &Path, data_root: &Path, components: &Path, registries: &Value) {
    let items: HashMap<String, u32> = registries["minecraft:item"]["entries"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(name, entry)| (name.clone(), entry["protocol_id"].as_u64().unwrap() as u32))
        .collect();

    let recipe_dir = data_root.join("recipe");
    println!("cargo:rerun-if-changed={}", recipe_dir.display());

    let mut names = Vec::new();
    if recipe_dir.exists() {
        super::collect_json_ids(&recipe_dir, &recipe_dir, &mut names);
    }
    names.sort();

    let mut out = String::new();
    out.push_str("// Generated from vanilla's crafting recipes.\n");
    out.push_str("pub static CRAFTING_RECIPES: &[CraftingRecipe] = &[\n");

    let mut cooking = String::new();
    for id in &names {
        let rel = id.strip_prefix("minecraft:").unwrap_or(id);
        let path = recipe_dir.join(format!("{rel}.json"));
        let doc = super::read_json(&path);
        let Some(kind) = doc["type"].as_str() else {
            continue;
        };
        match kind {
            "minecraft:crafting_shaped" => emit_shaped(&mut out, id, &doc, &items),
            "minecraft:crafting_shapeless" => emit_shapeless(&mut out, id, &doc, &items),
            "minecraft:crafting_transmute" => emit_transmute(&mut out, id, &doc, &items),
            "minecraft:smelting" | "minecraft:blasting" | "minecraft:smoking" => {
                let kind = match kind {
                    "minecraft:smelting" => "Smelting",
                    "minecraft:blasting" => "Blasting",
                    _ => "Smoking",
                };
                let ingredient = format_ingredient(&doc["ingredient"], &items);
                let (result, count) = result_item_and_count(&doc, &items).unwrap();
                let ticks = doc["cookingtime"].as_u64().unwrap_or(200);
                let xp = doc["experience"].as_f64().unwrap_or(0.0) as f32;
                writeln!(cooking, "    CookingRecipe {{ id: {id:?}, kind: CookingKind::{kind}, ingredient: {ingredient}, result: ItemId({result}), count: {count}, ticks: {ticks}, experience: {xp:?} }},").unwrap();
            }
            _ => {}
        }
    }

    out.push_str("];\n");
    out.push_str("pub static COOKING_RECIPES: &[CookingRecipe] = &[\n");
    out.push_str(&cooking);
    out.push_str("];\n");
    emit_fuels(&mut out, data_root, components, &items);
    fs::write(out_dir.join("recipes.rs"), out).unwrap();
}

fn with_namespace(name: &str) -> String {
    if name.contains(':') {
        name.to_owned()
    } else {
        format!("minecraft:{name}")
    }
}

fn item_id(items: &HashMap<String, u32>, name: &str) -> u16 {
    let full = with_namespace(name);
    *items
        .get(&full)
        .unwrap_or_else(|| panic!("unknown item in recipe: {full}")) as u16
}

pub(super) fn format_ingredient(val: &Value, items: &HashMap<String, u32>) -> String {
    match val {
        Value::String(s) => {
            if let Some(tag) = s.strip_prefix('#') {
                format!("Ingredient::Tag({})", super::tag_key("minecraft:item", tag))
            } else {
                format!("Ingredient::Item(ItemId({}))", item_id(items, s))
            }
        }
        Value::Array(arr) => {
            let mut s = String::from("Ingredient::Items(&[");
            for (i, entry) in arr.iter().enumerate() {
                if i > 0 {
                    s.push_str(", ");
                }
                let name = entry
                    .as_str()
                    .unwrap_or_else(|| panic!("non-string entry in recipe ingredient: {entry}"));
                let id = item_id(items, name);
                write!(s, "ItemId({id})").unwrap();
            }
            s.push_str("])");
            s
        }
        other => panic!("unexpected ingredient JSON: {other}"),
    }
}

fn result_item_and_count(doc: &Value, items: &HashMap<String, u32>) -> Option<(u16, u8)> {
    let result = &doc["result"];
    if let Some(s) = result.as_str() {
        return Some((item_id(items, s), 1));
    }
    let id = item_id(items, result["id"].as_str()?);
    let count = result["count"].as_u64().unwrap_or(1) as u8;
    Some((id, count))
}

fn emit_shaped(out: &mut String, id: &str, doc: &Value, items: &HashMap<String, u32>) {
    let key_map: BTreeMap<char, String> = doc["key"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| {
            let mut chars = k.chars();
            let ch = chars.next().expect("empty shaped recipe key");
            assert!(chars.next().is_none(), "multi-char shaped recipe key: {k}");
            (ch, format_ingredient(v, items))
        })
        .collect();

    let rows: Vec<Vec<char>> = doc["pattern"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row.as_str().unwrap().chars().collect())
        .collect();

    // Trim empty outer rows and columns so the pattern can match anywhere in the grid.
    let (mut min_r, mut max_r) = (usize::MAX, 0usize);
    let (mut min_c, mut max_c) = (usize::MAX, 0usize);
    for (r, row) in rows.iter().enumerate() {
        for (c, &ch) in row.iter().enumerate() {
            if ch != ' ' {
                min_r = min_r.min(r);
                max_r = max_r.max(r);
                min_c = min_c.min(c);
                max_c = max_c.max(c);
            }
        }
    }
    if min_r == usize::MAX {
        return;
    }
    let width = max_c - min_c + 1;
    let height = max_r - min_r + 1;
    let mut pattern = String::from("&[");
    for (dr, row) in rows[min_r..=max_r].iter().enumerate() {
        for c in min_c..=max_c {
            if dr > 0 || c > min_c {
                pattern.push_str(", ");
            }
            let ch = row.get(c).copied().unwrap_or(' ');
            if ch == ' ' {
                pattern.push_str("Ingredient::Empty");
            } else {
                pattern.push_str(&key_map[&ch]);
            }
        }
    }
    pattern.push(']');

    let Some((res_id, count)) = result_item_and_count(doc, items) else {
        return;
    };
    writeln!(
        out,
        "    CraftingRecipe {{ id: {id:?}, kind: CraftingKind::Shaped {{ width: {width}, height: {height}, pattern: {pattern} }}, result: ItemId({res_id}), count: {count} }},"
    )
    .unwrap();
}

fn emit_shapeless(out: &mut String, id: &str, doc: &Value, items: &HashMap<String, u32>) {
    let mut list = String::from("&[");
    for (i, ing) in doc["ingredients"].as_array().unwrap().iter().enumerate() {
        if i > 0 {
            list.push_str(", ");
        }
        list.push_str(&format_ingredient(ing, items));
    }
    list.push(']');
    let Some((res_id, count)) = result_item_and_count(doc, items) else {
        return;
    };
    writeln!(
        out,
        "    CraftingRecipe {{ id: {id:?}, kind: CraftingKind::Shapeless {{ ingredients: {list} }}, result: ItemId({res_id}), count: {count} }},"
    )
    .unwrap();
}

fn emit_transmute(out: &mut String, id: &str, doc: &Value, items: &HashMap<String, u32>) {
    let input = format_ingredient(&doc["input"], items);
    let material = format_ingredient(&doc["material"], items);
    let Some((res_id, count)) = result_item_and_count(doc, items) else {
        return;
    };
    writeln!(
        out,
        "    CraftingRecipe {{ id: {id:?}, kind: CraftingKind::Transmute {{ input: {input}, material: {material} }}, result: ItemId({res_id}), count: {count} }},"
    )
    .unwrap();
}

// Vanilla's default fuel providers divide the same base time by the normal
// or fast furnace factor. Keep the resolved values in rodata.
fn emit_fuels(out: &mut String, data: &Path, components: &Path, items: &HashMap<String, u32>) {
    let providers = data.join("context_int_provider/cooking");
    let speeds = data.join("context_float_provider/cooking");
    println!("cargo:rerun-if-changed={}", providers.display());
    println!("cargo:rerun-if-changed={}", speeds.display());
    println!("cargo:rerun-if-changed={}", components.display());
    let read = |dir: &Path, id: &str| super::read_json(&dir.join(format!("{id}.json")));
    let factors = ["normal", "fast"].map(|mode| {
        read(&providers, &format!("{mode}_burn_time_reduction_factor"))
            .as_u64()
            .unwrap()
    });
    let multipliers = ["normal", "fast"].map(|mode| {
        read(&speeds, &format!("{mode}_speed_multiplier"))
            .as_f64()
            .unwrap() as f32
    });
    writeln!(out, "pub const COOKING_SPEEDS: [f32; 2] = {multipliers:?};").unwrap();

    let mut by_item = BTreeMap::new();
    let mut by_provider = BTreeMap::new();
    for (name, id) in items {
        let report = read(components, name.strip_prefix("minecraft:").unwrap());
        let fuel = &report["components"]["minecraft:cooking_fuel"];
        let Some(provider) = fuel["burn_time"].as_str() else {
            assert!(fuel.is_null(), "{name}: unsupported default fuel");
            continue;
        };
        assert_eq!(fuel["speed_multiplier"], "minecraft:cooking/speed_default");
        let times = *by_provider.entry(provider.to_owned()).or_insert_with(|| {
            let name = provider.strip_prefix("minecraft:cooking/").unwrap();
            let value = read(&providers, name);
            assert_eq!(value["type"], "minecraft:div");
            assert_eq!(value["right"]["condition"], "minecraft:block/fast_cooking");
            assert_eq!(
                value["right"]["on_false"],
                "minecraft:cooking/normal_burn_time_reduction_factor"
            );
            assert_eq!(
                value["right"]["on_true"],
                "minecraft:cooking/fast_burn_time_reduction_factor"
            );
            factors.map(|factor| u16::try_from(value["left"].as_u64().unwrap() / factor).unwrap())
        });
        by_item.insert(id, times);
    }
    out.push_str("pub static COOKING_FUELS: &[(ItemId, [u16; 2])] = &[\n");
    for (item, times) in by_item {
        writeln!(out, "    (ItemId({item}), {times:?}),").unwrap();
    }
    out.push_str("];\npub static COOKING_FUEL_PROVIDERS: &[(&str, [u16; 2])] = &[\n");
    for (provider, times) in by_provider {
        writeln!(out, "    ({provider:?}, {times:?}),").unwrap();
    }
    out.push_str("];\n");
}
