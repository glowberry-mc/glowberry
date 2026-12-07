//! Builds the recipe book: every learnable recipe's book entries already
//! encoded for `recipe_book_add`, how each one is placed in a grid, and what
//! unlocks it (read from the `recipes/*` advancements).
//!

use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
    fs,
    path::Path,
};

use serde_json::Value;

/// Ids from the static registries the encoding refers to.
struct Ids<'a> {
    items: HashMap<&'a str, u32>,
    slot_display: HashMap<&'a str, u32>,
    recipe_display: HashMap<&'a str, u32>,
    category: HashMap<&'a str, u32>,
    component: HashMap<&'a str, u32>,
    mob_effect: HashMap<&'a str, u32>,
    /// Synced registry: the network id is the index in sorted order.
    trim_pattern: &'a HashMap<String, u32>,
    data_root: &'a Path,
}

fn registry<'a>(registries: &'a Value, name: &str) -> HashMap<&'a str, u32> {
    registries[name]["entries"]
        .as_object()
        .unwrap_or_else(|| panic!("no registry {name}"))
        .iter()
        .map(|(entry, info)| (entry.as_str(), info["protocol_id"].as_u64().unwrap() as u32))
        .collect()
}

fn ns(name: &str) -> String {
    if name.contains(':') {
        name.to_owned()
    } else {
        format!("minecraft:{name}")
    }
}

fn varint(out: &mut Vec<u8>, value: u32) {
    let mut value = value;
    loop {
        if value & !0x7f == 0 {
            out.push(value as u8);
            return;
        }
        out.push((value as u8 & 0x7f) | 0x80);
        value >>= 7;
    }
}

fn string(out: &mut Vec<u8>, value: &str) {
    varint(out, value.len() as u32);
    out.extend_from_slice(value.as_bytes());
}

impl Ids<'_> {
    fn item(&self, name: &str) -> u32 {
        let name = ns(name);
        *self
            .items
            .get(name.as_str())
            .unwrap_or_else(|| panic!("unknown item {name}"))
    }

    fn slot_type(&self, out: &mut Vec<u8>, name: &str) {
        varint(out, self.slot_display[format!("minecraft:{name}").as_str()]);
    }

    /// An ingredient as a holder set: a named tag, or the items themselves.
        match ingredient {
            Value::String(s) if s.starts_with('#') => {
                varint(out, 0);
                string(out, &ns(&s[1..]));
            }
            Value::String(s) => {
                varint(out, 2);
                varint(out, self.item(s));
            }
            Value::Array(list) => {
                varint(out, list.len() as u32 + 1);
                for entry in list {
                    varint(out, self.item(entry.as_str().unwrap()));
                }
            }
            other => panic!("unexpected ingredient {other}"),
        }
    }

    fn ingredient(&self, out: &mut Vec<u8>, ingredient: &Value) {
        self.slot_type(out, "tag");
    }

    fn optional_ingredient(&self, out: &mut Vec<u8>, ingredient: &Value) {
        if ingredient.is_null() {
            self.slot_type(out, "empty");
        } else {
            self.ingredient(out, ingredient);
        }
    }

    fn item_display(&self, out: &mut Vec<u8>, name: &str) {
        self.slot_type(out, "item");
        varint(out, self.item(name));
    }

    /// An `item_stack` slot display: item, count and component patch.
    fn stack_display(&self, out: &mut Vec<u8>, item: &str, count: u32, components: &Value) {
        self.slot_type(out, "item_stack");
        varint(out, self.item(item));
        varint(out, count);
        self.patch(out, components);
    }

    fn result_display(&self, out: &mut Vec<u8>, result: &Value) {
        let (item, count) = match result {
            Value::String(s) => (s.as_str(), 1),
            _ => (
                result["id"].as_str().unwrap(),
                result["count"].as_u64().unwrap_or(1) as u32,
            ),
        };
        self.stack_display(out, item, count, &result["components"]);
    }

    /// A component patch with added components only. Recipes only set
    /// suspicious stew effects, so that is all this writes.
    fn patch(&self, out: &mut Vec<u8>, components: &Value) {
        let Some(components) = components.as_object() else {
            varint(out, 0);
            varint(out, 0);
            return;
        };
        varint(out, components.len() as u32);
        varint(out, 0);
        for (name, value) in components {
            varint(out, self.component[name.as_str()]);
            match name.as_str() {
                "minecraft:suspicious_stew_effects" => {
                    let effects = value.as_array().unwrap();
                    varint(out, effects.len() as u32);
                    for effect in effects {
                        varint(out, self.mob_effect[effect["id"].as_str().unwrap()]);
                        varint(out, effect["duration"].as_u64().unwrap_or(160) as u32);
                    }
                }
                other => panic!("recipe result component {other} isn't encoded yet"),
            }
        }
    }

    fn display_type(&self, out: &mut Vec<u8>, name: &str) {
        varint(
            out,
            self.recipe_display[format!("minecraft:{name}").as_str()],
        );
    }

    /// An item tag's entries in the order its file lists them, as vanilla
    /// holds them.
    fn tag_items(&self, tag: &str, out: &mut Vec<String>) {
        let path = self.data_root.join("tags/item").join(format!(
            "{}.json",
            tag.strip_prefix("minecraft:").unwrap_or(tag)
        ));
        for value in super::read_json(&path)["values"].as_array().unwrap() {
            let id = value
                .as_str()
                .unwrap_or_else(|| value["id"].as_str().unwrap());
            match id.strip_prefix('#') {
                Some(nested) => self.tag_items(nested, out),
                None if !out.iter().any(|e| e == id) => out.push(id.to_owned()),
                None => {}
            }
        }
    }

    fn ingredient_items(&self, ingredient: &Value) -> Vec<String> {
        match ingredient {
            Value::String(s) => match s.strip_prefix('#') {
                Some(tag) => {
                    let mut items = Vec::new();
                    self.tag_items(&ns(tag), &mut items);
                    items
                }
                None => vec![ns(s)],
            },
            Value::Array(list) => list.iter().map(|e| ns(e.as_str().unwrap())).collect(),
            other => panic!("unexpected ingredient {other}"),
        }
    }
}

/// Which recipe book screen can place a recipe.
#[derive(Clone, Copy)]
enum Menu {
    Crafting,
    Furnace,
    BlastFurnace,
    Smoker,
    None,
}

/// A learnable recipe, ready to write out.
struct Recipe {
    id: String,
    notify: bool,
    group: String,
    category: &'static str,
    menu: Menu,
    /// Grid size when the recipe is shaped; others fill the grid in order.
    shape: Option<(u32, u32)>,
    /// One per grid cell for shaped recipes (`None` for a gap), else the
    /// placement ingredients in order.
    pattern: Vec<Option<Value>>,
    displays: Vec<Vec<u8>>,
}

pub fn generate(
    out_dir: &Path,
    data_root: &Path,
    registries: &Value,
    trim_patterns: &HashMap<String, u32>,
    item_tags: &BTreeMap<String, Vec<u32>>,
) {
    let ids = Ids {
        items: registry(registries, "minecraft:item"),
        slot_display: registry(registries, "minecraft:slot_display"),
        recipe_display: registry(registries, "minecraft:recipe_display"),
        category: registry(registries, "minecraft:recipe_book_category"),
        component: registry(registries, "minecraft:data_component_type"),
        mob_effect: registry(registries, "minecraft:mob_effect"),
        trim_pattern: trim_patterns,
        data_root,
    };

    // Brewing recipes live in a folder of their own and are never learnt.
    let recipe_dir = data_root.join("recipe");
    let mut names: Vec<String> = fs::read_dir(&recipe_dir)
        .unwrap()
        .filter_map(|entry| {
            let path = entry.unwrap().path();
            (path.extension()? == "json")
                .then(|| format!("minecraft:{}", path.file_stem().unwrap().to_str().unwrap()))
        })
        .collect();
    names.sort();

    let recipes: Vec<Recipe> = names
        .iter()
        .filter_map(|id| {
            let rel = id.strip_prefix("minecraft:").unwrap();
            let doc = super::read_json(&recipe_dir.join(format!("{rel}.json")));
            learnable(&ids, id, &doc)
        })
        .collect();
    // Every other recipe id, so `/recipe` can tell one that exists but
    // can't be learnt from one that doesn't exist.
    let mut others: Vec<String> = names
        .iter()
        .filter(|id| recipes.binary_search_by(|r| r.id.as_str().cmp(id)).is_err())
        .cloned()
        .chain(
            fs::read_dir(recipe_dir.join("brewing"))
                .unwrap()
                .map(|entry| {
                    let path = entry.unwrap().path();
                    let stem = path.file_stem().unwrap().to_str().unwrap();
                    format!("minecraft:brewing/{stem}")
                }),
        )
        .collect();
    others.sort();

    let mut blob = Vec::new();
    let mut spans = String::new();
    let mut book = String::new();
    let mut groups: HashMap<&str, u32> = HashMap::new();
    let mut display_id = 0u32;
    let owned_items = items_owned(&ids);
    for (index, recipe) in recipes.iter().enumerate() {
        let group = (!recipe.group.is_empty()).then(|| {
            let next = groups.len() as u32;
            *groups.entry(recipe.group.as_str()).or_insert(next)
        });
        let first_display = display_id;
        for display in &recipe.displays {
            let start = blob.len();
            varint(&mut blob, display_id);
            let display_start = blob.len();
            blob.extend_from_slice(display);
            let display_end = blob.len();
            // An optional varint: 0 for none, else the group id plus one.
            varint(&mut blob, group.map_or(0, |group| group + 1));
            varint(&mut blob, ids.category[recipe.category]);
            // Crafting requirements: every learnable recipe has them.
            let required: Vec<&Value> = recipe.pattern.iter().flatten().collect();
            blob.push(1);
            varint(&mut blob, required.len() as u32);
            for ingredient in required {
            }
            writeln!(
                spans,
                "    BookDisplay {{ recipe: {index}, entry: ({start}, {}), display: ({display_start}, {display_end}) }},",
                blob.len()
            )
            .unwrap();
            display_id += 1;
        }
        let menu = match recipe.menu {
            Menu::Crafting => "Crafting",
            Menu::Furnace => "Furnace",
            Menu::BlastFurnace => "BlastFurnace",
            Menu::Smoker => "Smoker",
            Menu::None => "None",
        };
        let shape = match recipe.shape {
            Some((w, h)) => format!("Some(({w}, {h}))"),
            None => "None".to_owned(),
        };
        let mut pattern = String::from("&[");
        for cell in &recipe.pattern {
            match cell {
                Some(ingredient) => {
                    pattern.push_str(&super::recipes::format_ingredient(ingredient, &owned_items))
                }
                None => pattern.push_str("Ingredient::Empty"),
            }
            pattern.push_str(", ");
        }
        pattern.push(']');
        writeln!(
            book,
            "    BookRecipe {{ id: {:?}, displays: ({first_display}, {}), notify: {}, menu: BookMenu::{menu}, shape: {shape}, pattern: {pattern} }},",
            recipe.id,
            recipe.displays.len(),
            recipe.notify,
        )
        .unwrap();
    }
    assert!(
        recipes.len() < usize::from(u16::MAX),
        "recipe indices are u16"
    );

    let unlocks = unlock_triggers(data_root, &recipes, &ids, item_tags);

    let mut out = String::new();
    out.push_str("// Generated from vanilla's recipes and recipe advancements.\n");
    writeln!(
        out,
        "pub static BOOK_RECIPES: &[BookRecipe] = &[\n{book}];\n\
         pub static BOOK_DISPLAYS: &[BookDisplay] = &[\n{spans}];\n\
         static BOOK_BYTES: &[u8] = include_bytes!(concat!(env!(\"OUT_DIR\"), \"/recipe_book.bin\"));\n\
         pub static OTHER_RECIPES: &[&str] = &{others:?};\n\
         {unlocks}"
    )
    .unwrap();
    fs::write(out_dir.join("recipe_book.bin"), blob).unwrap();
    fs::write(out_dir.join("recipe_book.rs"), out).unwrap();
}

/// The owned map `recipes::format_ingredient` takes.
fn items_owned(ids: &Ids<'_>) -> HashMap<String, u32> {
    ids.items
        .iter()
        .map(|(k, v)| ((*k).to_owned(), *v))
        .collect()
}

/// A recipe's book data, or `None` for recipes vanilla never puts in a book
/// (the special ones).
fn learnable(ids: &Ids<'_>, id: &str, doc: &Value) -> Option<Recipe> {
    let kind = doc["type"].as_str()?;
    let notify = doc["show_notification"].as_bool().unwrap_or(true);
    let group = doc["group"].as_str().unwrap_or("").to_owned();
    let category = doc["category"].as_str();
    let crafting_category = match category.unwrap_or("misc") {
        "building" => "minecraft:crafting_building_blocks",
        "redstone" => "minecraft:crafting_redstone",
        "equipment" => "minecraft:crafting_equipment",
        _ => "minecraft:crafting_misc",
    };
    let station = |out: &mut Vec<u8>, item: &str| ids.item_display(out, item);
    let mut recipe = Recipe {
        id: id.to_owned(),
        notify,
        group,
        category: crafting_category,
        menu: Menu::Crafting,
        shape: None,
        pattern: Vec::new(),
        displays: Vec::new(),
    };
    match kind {
        "minecraft:crafting_shaped" => {
            let (width, height, cells) = shaped_pattern(doc);
            let mut out = Vec::new();
            ids.display_type(&mut out, "crafting_shaped");
            varint(&mut out, width);
            varint(&mut out, height);
            varint(&mut out, cells.len() as u32);
            for cell in &cells {
                match cell {
                    Some(ingredient) => ids.ingredient(&mut out, ingredient),
                    None => ids.slot_type(&mut out, "empty"),
                }
            }
            ids.result_display(&mut out, &doc["result"]);
            station(&mut out, "crafting_table");
            recipe.shape = Some((width, height));
            recipe.pattern = cells;
            recipe.displays.push(out);
        }
        "minecraft:crafting_shapeless" => {
            let ingredients = doc["ingredients"].as_array().unwrap();
            let mut out = Vec::new();
            ids.display_type(&mut out, "crafting_shapeless");
            varint(&mut out, ingredients.len() as u32);
            for ingredient in ingredients {
                ids.ingredient(&mut out, ingredient);
            }
            ids.result_display(&mut out, &doc["result"]);
            station(&mut out, "crafting_table");
            recipe.pattern = ingredients.iter().cloned().map(Some).collect();
            recipe.displays.push(out);
        }
        "minecraft:crafting_transmute" => {
            let input = &doc["input"];
            let material = &doc["material"];
            let (min, max) = match &doc["material_count"] {
                Value::Null => (1, 1),
                Value::Number(n) => (n.as_u64().unwrap(), n.as_u64().unwrap()),
                bounds => (
                    bounds["min"].as_u64().unwrap_or(1),
                    bounds["max"].as_u64().unwrap_or(8),
                ),
            };
            let add_count = doc["add_material_count_to_result"]
                .as_bool()
                .unwrap_or(false);
            let result = &doc["result"];
            let (result_item, result_count, components) = match result {
                Value::String(s) => (Some(s.as_str()), 1, &Value::Null),
                _ => (
                    result["id"].as_str(),
                    result["count"].as_u64().unwrap_or(1),
                    &result["components"],
                ),
            };
            for materials in min..=max {
                let count = (if add_count {
                    materials + result_count
                } else {
                    result_count
                }) as u32;
                let mut out = Vec::new();
                ids.display_type(&mut out, "crafting_shapeless");
                varint(&mut out, materials as u32 + 1);
                ids.ingredient(&mut out, input);
                for _ in 0..materials {
                    ids.ingredient(&mut out, material);
                }
                match result_item {
                    Some(item) => ids.stack_display(&mut out, item, count, components),
                    None => {
                        // The result keeps the input's item: one stack per input item.
                        let inputs = ids.ingredient_items(input);
                        ids.slot_type(&mut out, "composite");
                        varint(&mut out, inputs.len() as u32);
                        for item in &inputs {
                            ids.stack_display(&mut out, item, count, components);
                        }
                    }
                }
                station(&mut out, "crafting_table");
                recipe.displays.push(out);
            }
            recipe.pattern.push(Some(input.clone()));
            recipe
                .pattern
                .extend((0..max).map(|_| Some(material.clone())));
        }
        "minecraft:crafting_dye" => {
            let target = &doc["target"];
            let dye = &doc["dye"];
            let dyes_with_colour = |out: &mut Vec<u8>| {
                ids.slot_type(out, "only_with_component");
                ids.ingredient(out, dye);
                varint(out, ids.component["minecraft:dye"]);
            };
            let mut out = Vec::new();
            ids.display_type(&mut out, "crafting_shapeless");
            varint(&mut out, 2);
            ids.ingredient(&mut out, target);
            dyes_with_colour(&mut out);
            ids.slot_type(&mut out, "dyed");
            dyes_with_colour(&mut out);
            ids.ingredient(&mut out, target);
            station(&mut out, "crafting_table");
            recipe.pattern = vec![Some(target.clone()), Some(dye.clone())];
            recipe.displays.push(out);
        }
        "minecraft:crafting_imbue" => {
            let material = &doc["material"];
            let source = &doc["source"];
            let mut out = Vec::new();
            ids.display_type(&mut out, "crafting_shaped");
            varint(&mut out, 3);
            varint(&mut out, 3);
            varint(&mut out, 9);
            for cell in 0..9 {
                if cell == 4 {
                    ids.slot_type(&mut out, "with_any_potion");
                    ids.ingredient(&mut out, source);
                } else {
                    ids.ingredient(&mut out, material);
                }
            }
            ids.slot_type(&mut out, "with_any_potion");
            ids.result_display(&mut out, &doc["result"]);
            station(&mut out, "crafting_table");
            recipe.pattern = (0..9)
                .map(|cell| Some(if cell == 4 { source } else { material }.clone()))
                .collect();
            recipe.displays.push(out);
        }
        "minecraft:smelting"
        | "minecraft:blasting"
        | "minecraft:smoking"
        | "minecraft:campfire_cooking" => {
            let category = category.unwrap_or("misc");
            let (menu, book_category, icon) = match kind {
                "minecraft:smelting" => (
                    Menu::Furnace,
                    match category {
                        "blocks" => "minecraft:furnace_blocks",
                        "food" => "minecraft:furnace_food",
                        _ => "minecraft:furnace_misc",
                    },
                    "furnace",
                ),
                "minecraft:blasting" => (
                    Menu::BlastFurnace,
                    match category {
                        "blocks" => "minecraft:blast_furnace_blocks",
                        _ => "minecraft:blast_furnace_misc",
                    },
                    "blast_furnace",
                ),
                "minecraft:smoking" => (Menu::Smoker, "minecraft:smoker_food", "smoker"),
                _ => (Menu::None, "minecraft:campfire", "campfire"),
            };
            let ingredient = &doc["ingredient"];
            let mut out = Vec::new();
            ids.display_type(&mut out, "furnace");
            ids.ingredient(&mut out, ingredient);
            ids.slot_type(&mut out, "any_fuel");
            ids.result_display(&mut out, &doc["result"]);
            station(&mut out, icon);
            varint(&mut out, doc["cookingtime"].as_u64().unwrap_or(200) as u32);
            let experience = doc["experience"].as_f64().unwrap_or(0.0) as f32;
            out.extend_from_slice(&experience.to_be_bytes());
            recipe.menu = menu;
            recipe.category = book_category;
            recipe.pattern = vec![Some(ingredient.clone())];
            recipe.displays.push(out);
        }
        "minecraft:stonecutting" => {
            let ingredient = &doc["ingredient"];
            let mut out = Vec::new();
            ids.display_type(&mut out, "stonecutter");
            ids.ingredient(&mut out, ingredient);
            ids.result_display(&mut out, &doc["result"]);
            station(&mut out, "stonecutter");
            recipe.menu = Menu::None;
            recipe.category = "minecraft:stonecutter";
            recipe.group.clear();
            recipe.pattern = vec![Some(ingredient.clone())];
            recipe.displays.push(out);
        }
        "minecraft:smithing_transform" | "minecraft:smithing_trim" => {
            let template = &doc["template"];
            let base = &doc["base"];
            let addition = &doc["addition"];
            let mut out = Vec::new();
            ids.display_type(&mut out, "smithing");
            ids.optional_ingredient(&mut out, template);
            ids.ingredient(&mut out, base);
            ids.optional_ingredient(&mut out, addition);
            if kind == "minecraft:smithing_trim" {
                ids.slot_type(&mut out, "smithing_trim");
                ids.ingredient(&mut out, base);
                ids.ingredient(&mut out, addition);
                let pattern = ns(doc["pattern"].as_str().unwrap());
                varint(&mut out, ids.trim_pattern[&pattern] + 1);
            } else {
                ids.result_display(&mut out, &doc["result"]);
            }
            station(&mut out, "smithing_table");
            recipe.menu = Menu::None;
            recipe.category = "minecraft:smithing";
            recipe.group.clear();
            recipe.pattern = [template, base, addition]
                .into_iter()
                .filter(|v| !v.is_null())
                .cloned()
                .map(Some)
                .collect();
            recipe.displays.push(out);
        }
        // Special recipes (banner copies, fireworks, repairs, decorated pots)
        // and brewing never go in a book.
        _ => return None,
    }
    Some(recipe)
}

/// A shaped recipe's pattern trimmed to its smallest box, row by row.
fn shaped_pattern(doc: &Value) -> (u32, u32, Vec<Option<Value>>) {
    let key = doc["key"].as_object().unwrap();
    let rows: Vec<Vec<char>> = doc["pattern"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row.as_str().unwrap().chars().collect())
        .collect();
    let filled = |r: usize, c: usize| rows[r].get(c).is_some_and(|&ch| ch != ' ');
    let width = rows.iter().map(Vec::len).max().unwrap();
    let used_rows: Vec<usize> = (0..rows.len())
        .filter(|&r| (0..width).any(|c| filled(r, c)))
        .collect();
    let used_cols: Vec<usize> = (0..width)
        .filter(|&c| (0..rows.len()).any(|r| filled(r, c)))
        .collect();
    let (r0, r1) = (used_rows[0], *used_rows.last().unwrap());
    let (c0, c1) = (used_cols[0], *used_cols.last().unwrap());
    let mut cells = Vec::new();
    for row in &rows[r0..=r1] {
        for c in c0..=c1 {
            cells.push(match row.get(c) {
                Some(' ') | None => None,
                Some(ch) => Some(key[&ch.to_string()].clone()),
            });
        }
    }
    ((c1 - c0 + 1) as u32, (r1 - r0 + 1) as u32, cells)
}

/// What unlocks each recipe: vanilla's `recipes/*` advancements reward one
/// recipe each and complete on any one of their criteria. Having the recipe
/// already is one of them, so only the others need checking.
fn unlock_triggers(
    data_root: &Path,
    recipes: &[Recipe],
    ids: &Ids<'_>,
    item_tags: &BTreeMap<String, Vec<u32>>,
) -> String {
    let index_of = |id: &str| {
        recipes
            .binary_search_by(|r| r.id.as_str().cmp(id))
            .unwrap_or_else(|_| panic!("advancement rewards unknown recipe {id}"))
    };
    let dir = data_root.join("advancement/recipes");
    let mut files = Vec::new();
    super::collect_json_ids(&dir, &dir, &mut files);
    files.sort();

    let item_count = ids.items.len();
    let mut by_item: Vec<Vec<usize>> = vec![Vec::new(); item_count];
    let mut on_tick = Vec::new();
    let mut in_water = Vec::new();
    let mut occupied = Vec::new();
    for file in files {
        let path = dir.join(format!("{}.json", file.strip_prefix("minecraft:").unwrap()));
        let doc = super::read_json(&path);
        let Some(rewards) = doc["rewards"]["recipes"].as_array() else {
            continue;
        };
        let criteria = doc["criteria"].as_object().unwrap();
        let requirements = doc["requirements"].as_array().unwrap();
        assert_eq!(
            requirements.len(),
            1,
            "{file}: unlocks need every criterion in one group"
        );
        assert_eq!(requirements[0].as_array().unwrap().len(), criteria.len());
        for reward in rewards {
            let recipe = index_of(reward.as_str().unwrap());
            for criterion in criteria.values() {
                let conditions = &criterion["conditions"];
                match criterion["trigger"].as_str().unwrap() {
                    "minecraft:recipe_unlocked" => {}
                    "minecraft:tick" => on_tick.push(recipe),
                    "minecraft:enter_block" => {
                        assert_eq!(conditions["blocks"], "minecraft:water", "{file}");
                        in_water.push(recipe);
                    }
                    "minecraft:inventory_changed" => {
                        if let Some(min) = conditions["slots"]["occupied"]["min"].as_u64() {
                            occupied.push((min, recipe));
                            continue;
                        }
                        let items = conditions["items"].as_array().unwrap();
                        assert_eq!(items.len(), 1, "{file}: one item predicate");
                        let predicate = items[0].as_object().unwrap();
                        assert_eq!(predicate.len(), 1, "{file}: items only");
                        let wanted = predicate["items"].as_str().unwrap();
                        let item_ids = match wanted.strip_prefix('#') {
                            Some(tag) => item_tags[&ns(tag)].clone(),
                            None => vec![ids.item(wanted)],
                        };
                        for item in item_ids {
                            by_item[item as usize].push(recipe);
                        }
                    }
                    other => panic!("{file}: unlock trigger {other} isn't handled"),
                }
            }
        }
    }

    let mut out = String::new();
    let mut starts = Vec::with_capacity(item_count + 1);
    let mut flat = Vec::new();
    for list in &mut by_item {
        list.sort_unstable();
        list.dedup();
        starts.push(flat.len() as u32);
        flat.extend(list.iter().map(|&r| r as u16));
    }
    starts.push(flat.len() as u32);
    writeln!(
        out,
        "/// For item id `i`, `UNLOCKS_BY_ITEM[UNLOCK_STARTS[i]..UNLOCK_STARTS[i + 1]]`\n\
         /// are the recipes having it unlocks.\n\
         static UNLOCK_STARTS: &[u32] = &{starts:?};\n\
         static UNLOCKS_BY_ITEM: &[u16] = &{flat:?};\n\
         pub static UNLOCK_ON_TICK: &[u16] = &{on_tick:?};\n\
         pub static UNLOCK_IN_WATER: &[u16] = &{in_water:?};\n\
         /// Recipes unlocked once at least this many inventory slots hold something.\n\
         pub static UNLOCK_WITH_OCCUPIED: &[(u8, u16)] = &{occupied:?};"
    )
    .unwrap();
    out
}
