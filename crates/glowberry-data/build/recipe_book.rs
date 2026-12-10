//! Builds the recipe book's fact tables: every learnable recipe, how each
//! one is placed in a grid, and what unlocks it (read from the `recipes/*`
//! advancements). The encoded entries are baked into the data image at run
//! time by the same code, `src/bake/book.rs`.

use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
    fs,
    path::Path,
};

use serde_json::Value;

use super::book::{Ids, Menu, Recipe, learnable_recipes, ns};

fn registry<'a>(registries: &'a Value, name: &str) -> HashMap<&'a str, u32> {
    registries[name]["entries"]
        .as_object()
        .unwrap_or_else(|| panic!("no registry {name}"))
        .iter()
        .map(|(entry, info)| (entry.as_str(), info["protocol_id"].as_u64().unwrap() as u32))
        .collect()
}

pub fn generate(
    out_dir: &Path,
    data_root: &Path,
    registries: &Value,
    trim_patterns: &HashMap<String, u32>,
    item_tags: &BTreeMap<String, Vec<u32>>,
) {
    // `data_root` is vanilla's namespace; a resource path starts at `data/`.
    let root = data_root.parent().unwrap().parent().unwrap();
    let read = |kind: &str, id: &str| {
        super::read_json(&root.join(glowberry_bake::resource_path(kind, id)))
    };
    let ids = Ids {
        items: registry(registries, "minecraft:item"),
        slot_display: registry(registries, "minecraft:slot_display"),
        recipe_display: registry(registries, "minecraft:recipe_display"),
        category: registry(registries, "minecraft:recipe_book_category"),
        component: registry(registries, "minecraft:data_component_type"),
        mob_effect: registry(registries, "minecraft:mob_effect"),
        trim_pattern: trim_patterns,
        read: &read,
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

    let recipes = learnable_recipes(&ids, &names);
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

    let mut book = String::new();
    let mut display_id = 0u32;
    let owned_items = items_owned(&ids);
    for recipe in &recipes {
        let first_display = display_id;
        display_id += recipe.displays.len() as u32;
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
         /// How many displays the book has; the data image holds their bytes.\n\
         pub const BOOK_DISPLAY_COUNT: usize = {display_id};\n\
         pub static OTHER_RECIPES: &[&str] = &{others:?};\n\
         {unlocks}"
    )
    .unwrap();
    fs::write(out_dir.join("recipe_book.rs"), out).unwrap();
}

/// The owned map `recipes::format_ingredient` takes.
fn items_owned(ids: &Ids<'_>) -> HashMap<String, u32> {
    ids.items
        .iter()
        .map(|(k, v)| ((*k).to_owned(), *v))
        .collect()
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
