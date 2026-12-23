//! Recipe book indexes, placement patterns, and wire bytes.

use std::collections::HashMap;

use glowberry_bake::{Error, Pod, Span, Str, Writer, Zeroable};

use crate::{StaticRegistry, SyncedRegistry};

use super::{
    RecipeFiles,
    book::{self, Ids, Menu},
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

#[cold]
pub(super) fn bake<'a>(
    files: RecipeFiles<'a>,
    out: &mut Writer,
    recipe_ids: &mut Vec<&'a str>,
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
    let ids = Ids {
        tags: files.tags,
        items: registry("minecraft:item"),
        slot_display: registry("minecraft:slot_display"),
        recipe_display: registry("minecraft:recipe_display"),
        category: registry("minecraft:recipe_book_category"),
        component: registry("minecraft:data_component_type"),
        trim_pattern: &trim_patterns,
    };

    let mut learned = Vec::new();
    let mut stations = super::workstations::Builder::default();
    let mut other = Vec::new();
    let mut records = Vec::new();
    let mut first_display = 0u16;
    for (id, doc) in files.docs {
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
            .map(|cell| IngredientRecord::encode(files.tags, out, cell.as_ref()))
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
        recipe_ids.push(id);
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
            RecipeFiles {
                docs: &[("test:bad_display".to_owned(), recipe)],
                tags: &crate::generation::BAKED,
            },
            &mut Writer::new(),
            &mut Vec::new(),
        )
        .err()
        .unwrap();
        assert!(error.to_string().contains("test:bad_display"));
    }
}
