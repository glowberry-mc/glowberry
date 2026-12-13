//! Recipe matching and cooking records. The crafting index groups recipes
//! by the number of occupied cells and retains recipe id order in each group.

use glowberry_bake::{Error, Image, Pod, Source, Span, Str, Writer, Zeroable, resource_path};
use serde_json::Value;

use crate::{ItemId, TagKey, recipes::Ingredient};

use super::{
    RecipeFiles,
    book::{ns, shaped_pattern},
};

include!(concat!(env!("OUT_DIR"), "/cooking_components.rs"));

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CookingKind {
    Smelting,
    Blasting,
    Smoking,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct CraftingRoot {
    pub recipes: Span<CraftingRecipe>,
    pub by_slots: [Span<u16>; 9],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct CraftingRecipe {
    pub(crate) id: Str,
    pub(crate) pattern: Span<IngredientRecord>,
    pub result: ItemId,
    pub count: u8,
    pub(crate) kind: u8,
    pub(crate) width: u8,
    pub(crate) height: u8,
    _padding: [u8; 2],
}

impl CraftingRecipe {
    pub(crate) const SHAPED: u8 = 0;
    pub(crate) const SHAPELESS: u8 = 1;
    pub(crate) const TRANSMUTE: u8 = 2;
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct IngredientRecord {
    items: Span<ItemId>,
    id: u16,
    registry: u8,
    kind: u8,
}

impl IngredientRecord {
    const EMPTY: u8 = 0;
    const ITEM: u8 = 1;
    const ITEMS: u8 = 2;
    const TAG: u8 = 3;

    pub fn encode(out: &mut Writer, value: Option<&Value>) -> Self {
        let mut raw = Self::zeroed();
        raw.kind = match value {
            None => Self::EMPTY,
            Some(Value::String(name)) => {
                if let Some(name) = name.strip_prefix('#') {
                    let tag = TagKey::lookup("minecraft:item", &ns(name))
                        .unwrap_or_else(|| panic!("unknown recipe item tag {name}"));
                    raw.id = tag.index;
                    raw.registry = tag.registry;
                    Self::TAG
                } else {
                    raw.id = item_id(name).0;
                    Self::ITEM
                }
            }
            Some(Value::Array(entries)) => {
                let items: Vec<_> = entries
                    .iter()
                    .map(|v| item_id(v.as_str().unwrap()))
                    .collect();
                raw.items = out.slice(&items);
                Self::ITEMS
            }
            Some(other) => panic!("unexpected ingredient JSON: {other}"),
        };
        raw
    }

    pub fn decode(self, image: &'static Image) -> Ingredient {
        match self.kind {
            Self::EMPTY => Ingredient::Empty,
            Self::ITEM => Ingredient::Item(ItemId(self.id)),
            Self::ITEMS => Ingredient::Items(image.slice(self.items)),
            Self::TAG => Ingredient::Tag(TagKey::new(self.registry, self.id)),
            _ => panic!("unknown recipe ingredient kind {}", self.kind),
        }
    }

    pub fn is_empty(self) -> bool {
        self.kind == Self::EMPTY
    }
}

fn item_id(name: &str) -> ItemId {
    ItemId::from_name(name).unwrap_or_else(|| panic!("unknown item in recipe: {name}"))
}

fn result_item_and_count(doc: &Value) -> Option<(ItemId, u8)> {
    let result = &doc["result"];
    if let Some(name) = result.as_str() {
        return Some((item_id(name), 1));
    }
    let item = item_id(result["id"].as_str()?);
    let count = u8::try_from(result["count"].as_u64().unwrap_or(1)).unwrap();
    Some((item, count))
}

#[cold]
pub(super) fn crafting(files: &RecipeFiles, out: &mut Writer) -> Result<CraftingRoot, Error> {
    let mut recipes = Vec::new();
    let mut by_slots: [Vec<u16>; 9] = std::array::from_fn(|_| Vec::new());
    for (id, doc) in files {
        let (kind, width, height, pattern) = match doc["type"].as_str() {
            Some("minecraft:crafting_shaped") => {
                let (width, height, cells) = shaped_pattern(doc);
                let pattern: Vec<_> = cells
                    .iter()
                    .map(|cell| IngredientRecord::encode(out, cell.as_ref()))
                    .collect();
                (CraftingRecipe::SHAPED, width, height, pattern)
            }
            Some("minecraft:crafting_shapeless") => {
                let pattern = doc["ingredients"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|ing| IngredientRecord::encode(out, Some(ing)))
                    .collect();
                (CraftingRecipe::SHAPELESS, 0, 0, pattern)
            }
            Some("minecraft:crafting_transmute") => {
                let pattern = [&doc["input"], &doc["material"]]
                    .into_iter()
                    .map(|ing| IngredientRecord::encode(out, Some(ing)))
                    .collect();
                (CraftingRecipe::TRANSMUTE, 0, 0, pattern)
            }
            _ => continue,
        };
        let slots = pattern.iter().filter(|cell| !cell.is_empty()).count();
        if !(1..=by_slots.len()).contains(&slots) {
            return Err(Error::new(format!(
                "recipe {id} fills {slots} crafting cells, expected 1 to 9"
            )));
        }
        let Some((result, count)) = result_item_and_count(doc) else {
            continue;
        };
        let (Ok(width), Ok(height)) = (u8::try_from(width), u8::try_from(height)) else {
            return Err(Error::new(format!(
                "recipe {id} has a pattern that is too large"
            )));
        };
        by_slots[slots - 1]
            .push(u16::try_from(recipes.len()).expect("crafting indices fit in u16"));
        recipes.push(CraftingRecipe {
            id: out.str(id),
            pattern: out.slice(&pattern),
            result,
            count,
            kind,
            width,
            height,
            _padding: [0; 2],
        });
    }
    Ok(CraftingRoot {
        recipes: out.slice(&recipes),
        by_slots: by_slots.each_ref().map(|list| out.slice(list)),
    })
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct CookingRoot {
    pub recipes: Span<CookingRecipe>,
    pub fuels: Span<Fuel>,
    pub providers: Span<FuelProvider>,
    pub speeds: [f32; 2],
}

/// An in-place record so an active furnace can cache its recipe in one pointer.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct CookingRecipe {
    pub(crate) id: Str,
    pub(crate) ingredient: IngredientRecord,
    pub ticks: i32,
    pub experience: f32,
    pub result: ItemId,
    pub count: u8,
    pub(crate) kind: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Fuel {
    pub item: ItemId,
    pub times: [u16; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct FuelProvider {
    pub id: Str,
    pub times: [u16; 2],
}

#[cold]
pub(super) fn cooking(
    source: &dyn Source,
    files: &RecipeFiles,
    out: &mut Writer,
) -> Result<CookingRoot, Error> {
    let mut recipes = Vec::new();
    for (id, doc) in files {
        let kind = match doc["type"].as_str() {
            Some("minecraft:smelting") => CookingKind::Smelting,
            Some("minecraft:blasting") => CookingKind::Blasting,
            Some("minecraft:smoking") => CookingKind::Smoking,
            _ => continue,
        };
        let (result, count) = result_item_and_count(doc).unwrap();
        recipes.push(CookingRecipe {
            id: out.str(id),
            kind: kind as u8,
            ingredient: IngredientRecord::encode(out, Some(&doc["ingredient"])),
            result,
            count,
            ticks: i32::try_from(doc["cookingtime"].as_u64().unwrap_or(200)).unwrap(),
            experience: doc["experience"].as_f64().unwrap_or(0.0) as f32,
        });
    }

    let mut factors = [0; 2];
    let mut speeds = [0.0; 2];
    for (index, mode) in ["normal", "fast"].into_iter().enumerate() {
        let factor = format!("minecraft:cooking/{mode}_burn_time_reduction_factor");
        let speed = format!("minecraft:cooking/{mode}_speed_multiplier");
        factors[index] = source
            .json(&resource_path("context_int_provider", &factor))?
            .as_u64()
            .unwrap();
        speeds[index] = source
            .json(&resource_path("context_float_provider", &speed))?
            .as_f64()
            .unwrap() as f32;
    }

    let mut providers = Vec::new();
    let mut fuels = Vec::new();
    for &(id, items) in DEFAULT_FUEL_PROVIDERS {
        let value = source.json(&resource_path("context_int_provider", id))?;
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
        let times =
            factors.map(|factor| u16::try_from(value["left"].as_u64().unwrap() / factor).unwrap());
        providers.push(FuelProvider {
            id: out.str(id),
            times,
        });
        fuels.extend(items.iter().map(|&item| Fuel {
            item: ItemId(item),
            times,
        }));
    }
    fuels.sort_unstable_by_key(|fuel| fuel.item);
    Ok(CookingRoot {
        recipes: out.slice(&recipes),
        fuels: out.slice(&fuels),
        providers: out.slice(&providers),
        speeds,
    })
}

/// The component report supplies the item groups. Only the five chances
/// come from the jar. Empty composters always take the first layer.
pub(super) fn compost(source: &dyn Source, out: &mut Writer) -> Result<Span<f32>, Error> {
    let mut chances = Vec::new();
    for &(id, _) in DEFAULT_COMPOST_PROVIDERS {
        let value = source.json(&resource_path("context_int_provider", id))?;
        if value == 1 {
            chances.push(1.0);
            continue;
        }
        let case = &value["cases"][0];
        let weights = &value["default"]["distribution"];
        let invalid = || Error::new(format!("unsupported compost provider {id}"));
        if value["type"] != "minecraft:number_dispatcher"
            || case["condition"]["blocks"] != "minecraft:composter"
            || case["condition"]["state"]["level"] != "0"
            || case["value"] != 1
            || value["default"]["type"] != "minecraft:weighted_list"
        {
            return Err(invalid());
        }
        let mut totals = [0.0; 2];
        for entry in weights.as_array().ok_or_else(invalid)? {
            let index = match entry["data"].as_u64() {
                Some(n @ 0..=1) => n as usize,
                _ => return Err(invalid()),
            };
            totals[index] += entry["weight"].as_f64().ok_or_else(invalid)?;
        }
        if totals[0] + totals[1] <= 0.0 {
            return Err(invalid());
        }
        chances.push((totals[1] / (totals[0] + totals[1])) as f32);
    }
    Ok(out.slice(&chances))
}

/// A stack can override its item's provider with another named provider.
pub fn compost_chance(item: ItemId, provider: Option<&str>) -> Option<f32> {
    let index = DEFAULT_COMPOST_PROVIDERS
        .iter()
        .position(|&(id, items)| match provider {
            Some(name) => id == name,
            None => items.binary_search(&item.0).is_ok(),
        })?;
    let data = super::content();
    Some(data.slice(data.compost)[index])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bad_crafting_cell_counts_report_the_recipe_id() {
        let id = "test:invalid_grid";
        for (doc, slots) in [
            (
                json!({"type": "minecraft:crafting_shaped", "pattern": []}),
                0,
            ),
            (
                json!({"type": "minecraft:crafting_shaped", "pattern": ["  ", " "]}),
                0,
            ),
            (
                json!({
                    "type": "minecraft:crafting_shaped",
                    "pattern": ["sssss", "sssss"],
                    "key": {"s": "minecraft:stone"},
                }),
                10,
            ),
            (
                json!({"type": "minecraft:crafting_shapeless", "ingredients": []}),
                0,
            ),
            (
                json!({
                    "type": "minecraft:crafting_shapeless",
                    "ingredients": vec!["minecraft:stone"; 10],
                }),
                10,
            ),
        ] {
            let error = crafting(&[(id.to_owned(), doc)], &mut Writer::new())
                .err()
                .expect("invalid crafting recipes must fail baking");
            assert_eq!(
                error.to_string(),
                format!("recipe {id} fills {slots} crafting cells, expected 1 to 9")
            );
        }
    }
}
