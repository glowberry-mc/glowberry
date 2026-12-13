//! Brewing uses the base potion as well as the bottle item. Grouping by
//! reagent lets stands reject an invalid ingredient without scanning recipes.
use std::sync::OnceLock;

use glowberry_bake::{Error, Pod, Source, Span, View, Writer, Zeroable, resource_path};
use serde_json::Value;

use super::{RecipeFiles, book::ns, recipes::BREWING_FUELS};
use crate::{ItemId, StaticRegistry};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Root {
    recipes: Span<Recipe>,
    fuels: Span<Fuel>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Recipe {
    reagent: ItemId,
    bottle: ItemId,
    potion: u16,
    result: ItemId,
    contents: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Fuel {
    pub uses: i32,
    pub speed: f32,
}

pub(super) fn bake(
    source: &dyn Source,
    files: &RecipeFiles,
    out: &mut Writer,
) -> Result<Root, Error> {
    let potions = StaticRegistry::get("minecraft:potion").expect("potion registry");
    let mut recipes = Vec::new();
    for (name, doc) in files {
        if doc["type"] != "minecraft:brewing" {
            continue;
        }
        let invalid = || Error::new(format!("invalid brewing recipe {name}"));
        let item = |v: &Value| {
            v.as_str()
                .and_then(|id| ItemId::from_name(&ns(id)))
                .ok_or_else(invalid)
        };
        let potion = |v: &Value| {
            v.as_str()
                .and_then(|id| potions.id_of(&ns(id)))
                .and_then(|id| u16::try_from(id).ok())
                .ok_or_else(invalid)
        };
        recipes.push(Recipe {
            reagent: item(&doc["reagent"]["item"])?,
            bottle: item(&doc["input"]["item"])?,
            potion: potion(&doc["input"]["potion_contents"]["potions"])?,
            result: item(&doc["output"]["id"])?,
            contents: potion(&doc["output"]["components"]["minecraft:potion_contents"]["potion"])?,
        });
    }
    // Preserve resource order when two recipes match the same inputs.
    recipes.sort_by_key(|r| r.reagent);
    let mut fuels = Vec::new();
    for &(_, uses, speed) in BREWING_FUELS {
        let uses = source
            .json(&resource_path("context_int_provider", uses))?
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .ok_or_else(|| Error::new("invalid brewing fuel uses"))?;
        let speed = source
            .json(&resource_path("context_float_provider", speed))?
            .as_f64()
            .ok_or_else(|| Error::new("invalid brewing fuel speed"))? as f32;
        fuels.push(Fuel { uses, speed });
    }
    Ok(Root {
        recipes: out.slice(&recipes),
        fuels: out.slice(&fuels),
    })
}

fn data() -> View<Root> {
    static SECTION: OnceLock<View<Root>> = OnceLock::new();
    *SECTION.get_or_init(|| super::section(|root| root.brewing))
}

fn candidates(reagent: ItemId) -> &'static [Recipe] {
    let root = data();
    let all = root.slice(root.recipes);
    let start = all.partition_point(|r| r.reagent < reagent);
    &all[start..start + all[start..].partition_point(|r| r.reagent == reagent)]
}

pub fn is_reagent(item: ItemId) -> bool {
    !candidates(item).is_empty()
}

pub fn brew(reagent: ItemId, bottle: ItemId, potion: u16) -> Option<(ItemId, u16)> {
    let recipe = candidates(reagent)
        .iter()
        .find(|r| r.bottle == bottle && r.potion == potion)?;
    Some((recipe.result, recipe.contents))
}

pub fn fuel(item: ItemId) -> Option<Fuel> {
    let index = BREWING_FUELS
        .binary_search_by_key(&item.0, |entry| entry.0)
        .ok()?;
    let root = data();
    Some(root.slice(root.fuels)[index])
}
