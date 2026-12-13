//! Bakes the displays for learnable recipes in the 26.4 wire format so the
//! server can copy them into packets. Each display's index in recipe order
//! is the id that clients send in `place_recipe` and `recipe_book_seen_recipe`.
//!

use std::collections::HashMap;

use glowberry_bake::Error;
use serde_json::Value;

/// Ids from the static registries the encoding refers to.
pub struct Ids<'a> {
    pub items: HashMap<&'a str, u32>,
    pub slot_display: HashMap<&'a str, u32>,
    pub recipe_display: HashMap<&'a str, u32>,
    pub category: HashMap<&'a str, u32>,
    pub component: HashMap<&'a str, u32>,
    /// Synced registry: the network id is the index in sorted order.
    pub trim_pattern: &'a HashMap<String, u32>,
    /// Reads a resource by kind (`recipe`, `tags/item`) and namespaced id.
    pub read: &'a dyn Fn(&str, &str) -> Value,
}

pub fn ns(name: &str) -> String {
    if name.contains(':') {
        name.to_owned()
    } else {
        format!("minecraft:{name}")
    }
}

pub fn varint(out: &mut Vec<u8>, value: u32) {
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

pub(super) fn string(out: &mut Vec<u8>, value: &str) {
    varint(out, value.len() as u32);
    out.extend_from_slice(value.as_bytes());
}

fn non_negative(value: &Value) -> Option<u32> {
    i32::try_from(value.as_u64()?).ok()?.try_into().ok()
}

fn text_component(value: &Value) -> bool {
    match value {
        Value::String(_) => true,
        Value::Array(parts) => !parts.is_empty() && parts.iter().all(text_component),
        Value::Object(fields) => {
            let content = ["text", "translate", "keybind", "selector", "nbt", "object"]
                .iter()
                .any(|key| value[key].is_string())
                || value["score"].is_object();
            content
                && fields.get("extra").is_none_or(|extra| {
                    extra
                        .as_array()
                        .is_some_and(|parts| parts.iter().all(text_component))
                })
        }
        _ => false,
    }
}

/// The book display and crafting result share the same encoded patch.
pub(super) fn patch(out: &mut Vec<u8>, components: &Value) -> Option<()> {
    let Some(entries) = components.as_object() else {
        out.extend([0, 0]);
        return components.is_null().then_some(());
    };
    let types = crate::StaticRegistry::get("minecraft:data_component_type")?;
    varint(out, entries.len() as u32);
    varint(out, 0);
    for (name, value) in entries {
        let key = name.strip_prefix("minecraft:").unwrap_or(name);
        if key != name && entries.contains_key(key) {
            return None;
        }
        varint(out, types.id_of(&ns(name))?);
        match key {
            "suspicious_stew_effects" => {
                let effects = value.as_array()?;
                let ids = crate::StaticRegistry::get("minecraft:mob_effect")?;
                varint(out, effects.len() as u32);
                for effect in effects {
                    varint(out, ids.id_of(&ns(effect["id"].as_str()?))?);
                    varint(out, effect.get("duration").map_or(Some(160), non_negative)?);
                }
            }
            "damage" | "max_damage" | "repair_cost" | "map_id" => {
                let n = non_negative(value)?;
                if key == "max_damage" && n == 0 {
                    return None;
                }
                varint(out, n);
            }
            "dyed_color" => out.extend(i32::try_from(value.as_i64()?).ok()?.to_be_bytes()),
            "custom_name" | "item_name" if text_component(value) => {
                super::nbt::write_root(value, out)?
            }
            "enchantments" => {
                let levels = value.as_object()?;
                let ids = crate::SyncedRegistry::get("minecraft:enchantment")?;
                varint(out, levels.len() as u32);
                for (key, level) in levels {
                    varint(out, ids.id_of(&ns(key))?);
                    let level = level.as_u64().filter(|n| (1..=255).contains(n))?;
                    varint(out, level as u32);
                }
            }
            _ => return None,
        }
    }
    Some(())
}

impl Ids<'_> {
    pub fn item(&self, name: &str) -> u32 {
        let name = ns(name);
        *self
            .items
            .get(name.as_str())
            .unwrap_or_else(|| panic!("unknown item {name}"))
    }

    fn slot_type(&self, out: &mut Vec<u8>, name: &str) {
        varint(out, self.slot_display[format!("minecraft:{name}").as_str()]);
    }

    /// Writes an ingredient as a named tag or a list of item ids.
    pub fn write_ingredient_selection(&self, out: &mut Vec<u8>, ingredient: &Value) {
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

    /// Writes the ingredient selection as a `tag` slot display.
    fn ingredient(&self, out: &mut Vec<u8>, ingredient: &Value) {
        self.slot_type(out, "tag");
        self.write_ingredient_selection(out, ingredient);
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
    fn stack_display(
        &self,
        out: &mut Vec<u8>,
        item: &str,
        count: u32,
        components: &Value,
    ) -> Option<()> {
        self.slot_type(out, "item_stack");
        varint(out, self.item(item));
        varint(out, count);
        patch(out, components)
    }

    pub(super) fn result_display(&self, out: &mut Vec<u8>, result: &Value) -> Option<()> {
        let (item, count) = match result {
            Value::String(s) => (s.as_str(), 1),
            _ => (
                result["id"].as_str()?,
                result["count"].as_u64().unwrap_or(1) as u32,
            ),
        };
        self.stack_display(out, item, count, &result["components"])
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
        for value in (self.read)("tags/item", &ns(tag))["values"]
            .as_array()
            .unwrap()
        {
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
pub enum Menu {
    Crafting,
    Furnace,
    BlastFurnace,
    Smoker,
    None,
}

/// A learnable recipe, ready to write out.
pub struct Recipe {
    pub id: String,
    pub notify: bool,
    pub group: String,
    pub category: &'static str,
    pub menu: Menu,
    /// Grid size when the recipe is shaped; others fill the grid in order.
    pub shape: Option<(u32, u32)>,
    /// One per grid cell for shaped recipes (`None` for a gap), else the
    /// placement ingredients in order.
    pub pattern: Vec<Option<Value>>,
    /// Each display's encoded bytes.
    pub displays: Vec<Vec<u8>>,
}

/// A recipe's book data, or `None` for recipes vanilla never puts in a book
/// (the special ones).
#[cold]
pub fn learnable(ids: &Ids<'_>, id: &str, doc: &Value) -> Result<Option<Recipe>, Error> {
    let kind = doc["type"].as_str().unwrap_or_default();
    let invalid = || Error::new(format!("invalid display for recipe {id}"));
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
            let (width, height, cells) = shaped_pattern(doc).ok_or_else(invalid)?;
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
            ids.result_display(&mut out, &doc["result"])
                .ok_or_else(invalid)?;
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
            ids.result_display(&mut out, &doc["result"])
                .ok_or_else(invalid)?;
            station(&mut out, "crafting_table");
            recipe.pattern = ingredients.iter().cloned().map(Some).collect();
            recipe.displays.push(out);
        }
        "minecraft:crafting_transmute" => {
            let input = &doc["input"];
            let material = &doc["material"];
            let (min, max) = super::recipes::materials(doc).ok_or_else(invalid)?;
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
                    u64::from(materials) + result_count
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
                    Some(item) => ids
                        .stack_display(&mut out, item, count, components)
                        .ok_or_else(invalid)?,
                    None => {
                        // The result keeps the input's item: one stack per input item.
                        let inputs = ids.ingredient_items(input);
                        ids.slot_type(&mut out, "composite");
                        varint(&mut out, inputs.len() as u32);
                        for item in &inputs {
                            ids.stack_display(&mut out, item, count, components)
                                .ok_or_else(invalid)?;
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
            ids.result_display(&mut out, &doc["result"])
                .ok_or_else(invalid)?;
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
            ids.result_display(&mut out, &doc["result"])
                .ok_or_else(invalid)?;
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
            ids.result_display(&mut out, &doc["result"])
                .ok_or_else(invalid)?;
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
                ids.result_display(&mut out, &doc["result"])
                    .ok_or_else(invalid)?;
            }
            station(&mut out, "smithing_table");
            recipe.menu = Menu::None;
            recipe.category = "minecraft:smithing";
            recipe.group.clear();
            recipe.pattern = [template, base, addition]
                .into_iter()
                .map(|v| (!v.is_null()).then(|| v.clone()))
                .collect();
            recipe.displays.push(out);
        }
        // Special recipes (banner copies, fireworks, repairs, decorated pots)
        // and brewing never go in a book.
        _ => return Ok(None),
    }
    Ok(Some(recipe))
}

/// A shaped recipe's pattern trimmed to its smallest box, row by row.
pub(super) fn shaped_pattern(doc: &Value) -> Option<(u32, u32, Vec<Option<Value>>)> {
    let rows: Vec<Vec<char>> = doc["pattern"]
        .as_array()?
        .iter()
        .map(|row| Some(row.as_str()?.chars().collect()))
        .collect::<Option<_>>()?;
    let filled = |r: usize, c: usize| rows[r].get(c).is_some_and(|&ch| ch != ' ');
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    let used_rows: Vec<usize> = (0..rows.len())
        .filter(|&r| (0..width).any(|c| filled(r, c)))
        .collect();
    let Some(&r0) = used_rows.first() else {
        return Some((0, 0, Vec::new()));
    };
    let r1 = *used_rows.last().unwrap();
    let used_cols: Vec<usize> = (0..width)
        .filter(|&c| (0..rows.len()).any(|r| filled(r, c)))
        .collect();
    let (c0, c1) = (used_cols[0], *used_cols.last().unwrap());
    let key = doc["key"].as_object()?;
    let mut cells = Vec::new();
    for row in &rows[r0..=r1] {
        for c in c0..=c1 {
            cells.push(match row.get(c) {
                Some(' ') | None => None,
                Some(ch) => Some(key.get(&ch.to_string())?.clone()),
            });
        }
    }
    Some(((c1 - c0 + 1) as u32, (r1 - r0 + 1) as u32, cells))
}

/// Where one display's bytes went in the encoded book.
pub struct DisplaySpans {
    /// Index of its recipe.
    pub recipe: u16,
    /// Byte range of the full recipe book entry.
    pub entry: (u32, u32),
    /// Byte range of the display sent by `place_ghost_recipe`.
    pub display: (u32, u32),
}

/// Writes recipe book entries with display ids starting at 0 in recipe order.
#[cold]
pub fn encode(ids: &Ids<'_>, recipes: &[Recipe]) -> (Vec<u8>, Vec<DisplaySpans>) {
    let mut blob = Vec::new();
    let mut spans = Vec::new();
    let mut groups: HashMap<&str, u32> = HashMap::new();
    for (index, recipe) in recipes.iter().enumerate() {
        let group = (!recipe.group.is_empty()).then(|| {
            let next = groups.len() as u32;
            *groups.entry(recipe.group.as_str()).or_insert(next)
        });
        for display in &recipe.displays {
            let start = blob.len();
            varint(&mut blob, spans.len() as u32);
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
                ids.write_ingredient_selection(&mut blob, ingredient);
            }
            spans.push(DisplaySpans {
                recipe: u16::try_from(index).expect("recipe indices are u16"),
                entry: (start as u32, blob.len() as u32),
                display: (display_start as u32, display_end as u32),
            });
        }
    }
    (blob, spans)
}
