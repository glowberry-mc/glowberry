//! Turns vanilla's crafting recipe JSON files into static data in rodata.
//! Shaped, shapeless and transmute recipes become flat slices of `Ingredient`
//! values; non-crafting recipes (smelting, stonecutting, smithing) are skipped
//! here until those workstations exist.

use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
    fs,
    path::Path,
};

use serde_json::Value;

pub fn generate(out_dir: &Path, data_root: &Path, registries: &Value) {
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
            _ => {}
        }
    }

    out.push_str("];\n");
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

fn format_ingredient(val: &Value, items: &HashMap<String, u32>) -> String {
    match val {
        Value::String(s) => {
            if let Some(tag) = s.strip_prefix('#') {
                format!("Ingredient::Tag({:?})", with_namespace(tag))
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
