//! Brewing uses the base potion as well as the bottle item. Grouping by
//! reagent lets stands reject an invalid ingredient without scanning recipes.
use std::sync::OnceLock;

use glowberry_bake::{Error, Pod, Source, Span, View, Writer, Zeroable, resource_path};
use serde_json::Value;

use super::{
    RecipeFiles,
    book::{ingredient_items, ns},
    recipes::BREWING_FUELS,
};
use crate::{
    ItemId, StaticRegistry,
    generation::{Generation, current},
};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Root {
    recipes: Span<Recipe>,
    fuels: Span<Fuel>,
    stacks: Span<Span<u8>>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Recipe {
    reagent: ItemId,
    bottle: ItemId,
    potion: u16,
    result: ItemId,
    contents: u16,
    /// Zero for a plain bottle, otherwise a one-based index of a saved stack.
    stack: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Fuel {
    pub uses: i32,
    pub speed: f32,
}

struct Inputs {
    reagents: Vec<ItemId>,
    bottles: Vec<ItemId>,
    potions: Vec<u16>,
}

/// A recipe input with no `potion_contents` takes any bottle of its item.
pub const ANY_POTION: u16 = u16::MAX;

fn potion(value: &Value) -> Option<u16> {
    StaticRegistry::get("minecraft:potion")?
        .id_of(&ns(value.as_str()?))?
        .try_into()
        .ok()
}

fn potions(tags: &Generation, value: &Value) -> Option<Vec<u16>> {
    match value {
        Value::String(name) if name.starts_with('#') => {
            let tag = tags.lookup("minecraft:potion", &ns(&name[1..]))?;
            Some(tags.ids(tag).to_vec())
        }
        Value::Array(values) => values.iter().map(potion).collect(),
        value => Some(vec![potion(value)?]),
    }
}

// Vanilla ignores keys it doesn't read, so packs may carry comments and
// other extras; only a missing or unknown id rejects the recipe.
fn inputs(tags: &Generation, doc: &Value) -> Option<Inputs> {
    let input = &doc["input"];
    let potions = match input.get("potion_contents") {
        None => vec![ANY_POTION],
        Some(contents) => potions(tags, contents.get("potions")?)?,
    };
    Some(Inputs {
        reagents: ingredient_items(tags, &doc["reagent"]["item"])?,
        bottles: ingredient_items(tags, &input["item"])?,
        potions,
    })
}

/// The common case costs two ids. Only a pack with a custom result needs
/// a full saved stack, encoded once regardless of how many inputs match.
fn result(output: &Value) -> Option<(ItemId, u16, Vec<u8>)> {
    let item = ItemId::from_name(output["id"].as_str()?)?;
    let count = output.get("count").map_or(Some(1), Value::as_i64)?;
    if item.0 == 0 || !(1..=99).contains(&count) {
        return None;
    }
    if count == 1
        && let Some(components) = output["components"].as_object()
        && components.len() == 1
        && let Some(contents) = components
            .get("minecraft:potion_contents")
            .or_else(|| components.get("potion_contents"))
        && contents.as_object()?.len() == 1
        && let Some(base) = contents.get("potion")
    {
        return Some((item, potion(base)?, Vec::new()));
    }
    let mut stack = glowberry_nbt::Compound::new()
        .with("id", item.name())
        .with("count", count as i32);
    if let Some(components) = output.get("components") {
        let components = components.as_object()?;
        let mut patch = glowberry_nbt::Compound::new();
        for (key, value) in components {
            let key = match key.strip_prefix('!') {
                Some(name) => format!("!{}", ns(name)),
                None => ns(key),
            };
            if patch.contains(&key) {
                return None;
            }
            let mut value = value.clone();
            if key == "minecraft:potion_contents"
                && let Some(base) = value.get_mut("potion")
            {
                potion(base)?;
                *base = Value::from(ns(base.as_str()?));
            }
            if key == "minecraft:potion_duration_scale" {
                patch.insert(key, value.as_f64()? as f32);
            } else {
                let mut bytes = Vec::new();
                super::nbt::write_root(&value, &mut bytes)?;
                let tag =
                    glowberry_nbt::read_network(&bytes[..], glowberry_nbt::Limits::unlimited())
                        .ok()?;
                patch.insert(key, tag);
            }
        }
        if patch.iter().any(|(key, _)| {
            key.strip_prefix('!')
                .is_some_and(|name| patch.contains(name))
        }) {
            return None;
        }
        stack.insert("components", patch);
    }
    let mut bytes = Vec::new();
    glowberry_nbt::Tag::compound(stack)
        .try_write_network(&mut bytes)
        .ok()?;
    Some((item, 0, bytes))
}

/// A reload leaves out a pack's recipe with predicates the baker can't use.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn supported(tags: &Generation, doc: &Value) -> bool {
    inputs(tags, doc).is_some() && result(&doc["output"]).is_some()
}

pub(super) fn bake(
    source: &dyn Source,
    files: RecipeFiles<'_>,
    out: &mut Writer,
) -> Result<Root, Error> {
    let mut recipes = Vec::new();
    let mut stacks = Vec::new();
    for (name, doc) in files.docs {
        if doc["type"] != "minecraft:brewing" {
            continue;
        }
        let invalid = || Error::new(format!("invalid brewing recipe {name}"));
        let inputs = inputs(files.tags, doc).ok_or_else(invalid)?;
        let (result, contents, bytes) = result(&doc["output"]).ok_or_else(invalid)?;
        let stack = if bytes.is_empty() {
            0
        } else {
            stacks.push(out.slice_shared(&bytes));
            u16::try_from(stacks.len()).map_err(|_| invalid())?
        };
        for reagent in inputs.reagents {
            for &bottle in &inputs.bottles {
                for &potion in &inputs.potions {
                    recipes.push(Recipe {
                        reagent,
                        bottle,
                        potion,
                        result,
                        contents,
                        stack,
                    });
                }
            }
        }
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
        stacks: out.slice(&stacks),
    })
}

fn data() -> View<Root> {
    if let Some(views) = current().recipes {
        return views.brewing;
    }
    static SECTION: OnceLock<View<Root>> = OnceLock::new();
    *SECTION.get_or_init(|| super::section(|root| root.recipes.brewing))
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

#[derive(Debug, PartialEq, Eq)]
pub enum Product {
    Bottle(ItemId, u16),
    /// Full item stack encoded as network NBT.
    Stack(&'static [u8]),
}

/// `potion` is the bottle's base potion, if it has one.
pub fn brew(reagent: ItemId, bottle: ItemId, potion: Option<u16>) -> Option<Product> {
    let recipe = candidates(reagent)
        .iter()
        .find(|r| r.bottle == bottle && (r.potion == ANY_POTION || Some(r.potion) == potion))?;
    Some(if recipe.stack == 0 {
        Product::Bottle(recipe.result, recipe.contents)
    } else {
        let root = data();
        Product::Stack(root.slice(root.slice(root.stacks)[usize::from(recipe.stack - 1)]))
    })
}

pub fn fuel(item: ItemId) -> Option<Fuel> {
    let index = BREWING_FUELS
        .binary_search_by_key(&item.0, |entry| entry.0)
        .ok()?;
    let root = data();
    Some(root.slice(root.fuels)[index])
}
