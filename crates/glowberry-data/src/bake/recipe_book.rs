//! Recipe book indexes, placement patterns, wire bytes and unlock triggers.

use std::collections::HashMap;

use glowberry_bake::{Error, Pod, Source, Span, Str, Writer, Zeroable, resource_path};

use crate::{StaticRegistry, SyncedRegistry, TagKey};

use super::{
    RecipeFiles,
    book::{self, Ids, Menu, Recipe, ns},
    recipes::IngredientRecord,
};

/// The recipe book screen that can place a recipe.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BookMenu {
    Crafting,
    Furnace,
    BlastFurnace,
    Smoker,
    /// Campfire, stonecutter and smithing recipes: in the book, but no
    /// screen places them.
    None,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct BookRoot {
    pub recipes: Span<BookRecord>,
    pub other: Span<Str>,
    pub displays: Span<BookDisplay>,
    pub unlocks: Unlocks,
    pub stations: super::workstations::Stations,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct BookRecord {
    pub id: Str,
    pub pattern: Span<IngredientRecord>,
    pub first_display: u16,
    pub display_count: u8,
    pub notify: u8,
    pub menu: u8,
    pub width: u8,
    pub height: u8,
    _padding: u8,
}

/// Where one recipe book display's bytes sit in the data image.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct BookDisplay {
    /// Index of the recipe in the book.
    pub recipe: u16,
    _padding: u16,
    pub(crate) entry: Span<u8>,
    pub(crate) display: Span<u8>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Unlocks {
    /// For item id `i`, the range in `by_item` is `starts[i]..starts[i + 1]`.
    pub starts: Span<u32>,
    pub by_item: Span<u16>,
    pub on_tick: Span<u16>,
    pub in_water: Span<u16>,
    pub occupied: Span<OccupiedUnlock>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct OccupiedUnlock {
    pub recipe: u16,
    pub min: u8,
    _padding: u8,
}

#[cold]
pub(super) fn bake(
    source: &dyn Source,
    files: &RecipeFiles,
    out: &mut Writer,
) -> Result<BookRoot, Error> {
    let registry = |name: &str| -> HashMap<&'static str, u32> {
        StaticRegistry::get(name)
            .unwrap_or_else(|| panic!("no registry {name}"))
            .entries
            .iter()
            .copied()
            .zip(0..)
            .collect()
    };
    let trim_patterns = SyncedRegistry::get("minecraft:trim_pattern")
        .expect("the trim pattern registry")
        .entries
        .iter()
        .map(|id| (*id).to_owned())
        .zip(0..)
        .collect();
    let read = |kind: &str, id: &str| {
        source
            .json(&resource_path(kind, id))
            .unwrap_or_else(|e| panic!("{e}"))
    };
    let ids = Ids {
        items: registry("minecraft:item"),
        slot_display: registry("minecraft:slot_display"),
        recipe_display: registry("minecraft:recipe_display"),
        category: registry("minecraft:recipe_book_category"),
        component: registry("minecraft:data_component_type"),
        trim_pattern: &trim_patterns,
        read: &read,
    };

    let mut learned = Vec::new();
    let mut stations = super::workstations::Builder::default();
    let mut other = Vec::new();
    let mut records = Vec::new();
    let mut first_display = 0u16;
    for (id, doc) in files {
        stations.add(&ids, learned.len(), id, doc)?;
        let Some(recipe) = book::learnable(&ids, id, doc)? else {
            other.push(out.str(id));
            continue;
        };
        let menu = match recipe.menu {
            Menu::Crafting => BookMenu::Crafting,
            Menu::Furnace => BookMenu::Furnace,
            Menu::BlastFurnace => BookMenu::BlastFurnace,
            Menu::Smoker => BookMenu::Smoker,
            Menu::None => BookMenu::None,
        };
        let pattern: Vec<_> = recipe
            .pattern
            .iter()
            .map(|cell| IngredientRecord::encode(out, cell.as_ref()))
            .collect::<Option<_>>()
            .ok_or_else(|| Error::new(format!("invalid ingredients in recipe {id}")))?;
        let (width, height) = recipe.shape.unwrap_or((0, 0));
        let display_count =
            u8::try_from(recipe.displays.len()).expect("recipe display count fits in u8");
        records.push(BookRecord {
            id: out.str(id),
            pattern: out.slice(&pattern),
            first_display,
            display_count,
            notify: u8::from(recipe.notify),
            menu: menu as u8,
            width: u8::try_from(width).unwrap(),
            height: u8::try_from(height).unwrap(),
            _padding: 0,
        });
        first_display = first_display
            .checked_add(u16::from(display_count))
            .expect("display ids fit in u16");
        learned.push(recipe);
    }

    let (blob, spans) = book::encode(&ids, &learned);
    let blob = out.slice(&blob);
    let at = |(start, end): (u32, u32)| blob.part(start as usize..end as usize);
    let displays: Vec<_> = spans
        .iter()
        .map(|span| BookDisplay {
            recipe: span.recipe,
            _padding: 0,
            entry: at(span.entry),
            display: at(span.display),
        })
        .collect();

    Ok(BookRoot {
        recipes: out.slice(&records),
        stations: stations.finish(out),
        other: out.slice(&other),
        displays: out.slice(&displays),
        unlocks: unlock_triggers(source, out, &learned, &ids)?,
    })
}

/// Each advancement rewards one recipe and completes on any criterion.
/// Knowing the recipe is one of those criteria. The others are indexed here.
#[cold]
fn unlock_triggers(
    source: &dyn Source,
    out: &mut Writer,
    recipes: &[Recipe],
    ids: &Ids<'_>,
) -> Result<Unlocks, Error> {
    let index_of = |id: &str| {
        let index = recipes.binary_search_by(|r| r.id.as_str().cmp(id)).ok()?;
        Some(u16::try_from(index).expect("recipe indices fit in u16"))
    };
    let mut by_item = vec![Vec::new(); ids.items.len()];
    let mut on_tick = Vec::new();
    let mut in_water = Vec::new();
    let mut occupied = Vec::new();
    for file in source.resources("advancement/recipes")? {
        let doc = source.json(&file.path)?;
        let Some(rewards) = doc["rewards"]["recipes"].as_array() else {
            continue;
        };
        let criteria = doc["criteria"].as_object().unwrap();
        let requirements = doc["requirements"].as_array().unwrap();
        assert_eq!(
            requirements.len(),
            1,
            "{}: unlocks need one group of criteria",
            file.id
        );
        assert_eq!(requirements[0].as_array().unwrap().len(), criteria.len());
        for reward in rewards {
            // A pack can replace a learnable recipe with a special one.
            let Some(recipe) = index_of(reward.as_str().unwrap()) else {
                continue;
            };
            for criterion in criteria.values() {
                let conditions = &criterion["conditions"];
                match criterion["trigger"].as_str().unwrap() {
                    "minecraft:recipe_unlocked" => {}
                    "minecraft:tick" => on_tick.push(recipe),
                    "minecraft:enter_block" => {
                        assert_eq!(conditions["blocks"], "minecraft:water", "{}", file.id);
                        in_water.push(recipe);
                    }
                    "minecraft:inventory_changed" => {
                        if let Some(min) = conditions["slots"]["occupied"]["min"].as_u64() {
                            occupied.push(OccupiedUnlock {
                                recipe,
                                min: u8::try_from(min).unwrap(),
                                _padding: 0,
                            });
                            continue;
                        }
                        let items = conditions["items"].as_array().unwrap();
                        assert_eq!(items.len(), 1, "{}: one item predicate", file.id);
                        let predicate = items[0].as_object().unwrap();
                        assert_eq!(predicate.len(), 1, "{}: items only", file.id);
                        let wanted = predicate["items"].as_str().unwrap();
                        if let Some(name) = wanted.strip_prefix('#') {
                            let tag = TagKey::lookup("minecraft:item", &ns(name))
                                .unwrap_or_else(|| panic!("unknown recipe unlock tag {name}"));
                            for &item in tag.ids() {
                                by_item[usize::from(item)].push(recipe);
                            }
                        } else {
                            by_item[ids.item(wanted) as usize].push(recipe);
                        }
                    }
                    other => panic!("{}: unlock trigger {other} isn't handled", file.id),
                }
            }
        }
    }
    let mut starts = Vec::with_capacity(by_item.len() + 1);
    let mut flat = Vec::new();
    for mut list in by_item {
        list.sort_unstable();
        list.dedup();
        starts.push(flat.len() as u32);
        flat.extend(list);
    }
    starts.push(flat.len() as u32);
    Ok(Unlocks {
        starts: out.slice(&starts),
        by_item: out.slice(&flat),
        on_tick: out.slice(&on_tick),
        in_water: out.slice(&in_water),
        occupied: out.slice(&occupied),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_cooking_display_reports_the_recipe() {
        let recipe = serde_json::json!({
            "type": "minecraft:smelting",
            "ingredient": "minecraft:cobblestone",
            "result": {"id": "minecraft:stone", "components": {"minecraft:lore": ["Test"]}}
        });
        let error = bake(
            &glowberry_bake::MemorySource::new([]),
            &[("test:bad_display".to_owned(), recipe)],
            &mut Writer::new(),
        )
        .err()
        .unwrap();
        assert!(error.to_string().contains("test:bad_display"));
    }
}
