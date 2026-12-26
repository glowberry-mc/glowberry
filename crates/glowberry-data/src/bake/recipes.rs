//! Recipe matching and cooking records. The crafting index groups recipes
//! by the number of occupied cells and retains recipe id order in each group.

use glowberry_bake::{Error, Image, Pod, Source, Span, Str, Writer, Zeroable, resource_path};
use serde_json::Value;

use crate::{ItemId, TagKey, generation::Generation, recipes::Ingredient};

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
    Campfire,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct CraftingRoot {
    pub recipes: Span<CraftingRecipe>,
    pub patches: Span<Span<u8>>,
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
    pub(crate) add_material_count: u8,
    pub(crate) patch: u16,
}

/// A serializer selects behaviour, never a particular recipe id or namespace.
/// Definitions from packs and compiled mods use this same table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, bytemuck::Contiguous)]
#[repr(u8)]
pub enum CraftingKind {
    Shaped,
    Shapeless,
    Transmute,
    Dye,
    Imbue,
    Pot,
    Banner,
    Shield,
    Book,
    Extend,
    Repair,
    Star,
    Fade,
    Rocket,
}

impl CraftingKind {
    pub fn lookup(serializer: &str) -> Option<Self> {
        Some(match serializer {
            "minecraft:crafting_shaped" => Self::Shaped,
            "minecraft:crafting_shapeless" => Self::Shapeless,
            "minecraft:crafting_transmute" => Self::Transmute,
            "minecraft:crafting_dye" => Self::Dye,
            "minecraft:crafting_imbue" => Self::Imbue,
            "minecraft:crafting_decorated_pot" => Self::Pot,
            "minecraft:crafting_special_bannerduplicate" => Self::Banner,
            "minecraft:crafting_special_shielddecoration" => Self::Shield,
            "minecraft:crafting_special_bookcloning" => Self::Book,
            "minecraft:crafting_special_mapextending" => Self::Extend,
            "minecraft:crafting_special_repairitem" => Self::Repair,
            "minecraft:crafting_special_firework_star" => Self::Star,
            "minecraft:crafting_special_firework_star_fade" => Self::Fade,
            "minecraft:crafting_special_firework_rocket" => Self::Rocket,
            _ => return None,
        })
    }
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

    /// `None` for something that isn't an ingredient. Vanilla counts a tag
    /// that is missing or has nothing in it among those.
    pub fn encode(tags: &Generation, out: &mut Writer, value: Option<&Value>) -> Option<Self> {
        let item = |name: &str| ItemId::from_name(name).filter(|id| id.0 != 0);
        let mut raw = Self::zeroed();
        raw.kind = match value {
            None => Self::EMPTY,
            Some(Value::String(name)) => {
                if let Some(name) = name.strip_prefix('#') {
                    let tag = tags
                        .lookup("minecraft:item", &ns(name))
                        .filter(|&tag| !tags.ids(tag).is_empty())?;
                    raw.id = tag.index;
                    raw.registry = tag.registry;
                    Self::TAG
                } else {
                    raw.id = item(name)?.0;
                    Self::ITEM
                }
            }
            Some(Value::Array(entries)) if !entries.is_empty() => {
                let items: Vec<_> = entries
                    .iter()
                    .map(|v| item(v.as_str()?))
                    .collect::<Option<_>>()?;
                raw.items = out.slice(&items);
                Self::ITEMS
            }
            Some(_) => return None,
        };
        Some(raw)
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

fn result_item_and_count(doc: &Value) -> Option<(ItemId, u8)> {
    let result = &doc["result"];
    if let Some(name) = result.as_str() {
        return Some((ItemId::from_name(name)?, 1));
    }
    let item = ItemId::from_name(result["id"].as_str()?)?;
    let count = u8::try_from(result["count"].as_u64().unwrap_or(1)).ok()?;
    Some((item, count))
}

/// Both the display list and the matching index expand this range.
pub(super) fn materials(doc: &Value) -> Option<(u8, u8)> {
    let number = |n: &Value| u8::try_from(n.as_u64()?).ok();
    let range = match &doc["material_count"] {
        Value::Null => (1, 1),
        n @ Value::Number(_) => (number(n)?, number(n)?),
        Value::Object(bounds) => (
            bounds.get("min").map_or(Some(1), number)?,
            bounds.get("max").map_or(Some(8), number)?,
        ),
        _ => return None,
    };
    (1 <= range.0 && range.0 <= range.1 && range.1 <= 8).then_some(range)
}

#[cold]
pub(super) fn crafting(files: RecipeFiles<'_>, out: &mut Writer) -> Result<CraftingRoot, Error> {
    use CraftingKind::*;
    let mut recipes = Vec::new();
    let mut patches = Vec::new();
    let mut by_slots: [Vec<u16>; 9] = std::array::from_fn(|_| Vec::new());
    for (id, doc) in files.docs {
        let Some(kind) = doc["type"].as_str().and_then(CraftingKind::lookup) else {
            continue;
        };
        let invalid = || Error::new(format!("invalid {kind:?} recipe {id}"));
        let mut pattern = Vec::new();
        let mut width = 0;
        let mut height = 0;
        let mut field = |key: &str| -> Result<(), Error> {
            let ingredient = doc.get(key).ok_or_else(invalid)?;
            pattern.push(
                IngredientRecord::encode(files.tags, out, Some(ingredient)).ok_or_else(invalid)?,
            );
            Ok(())
        };
        let (min, max) = match kind {
            Shaped => {
                let (w, h, cells) = shaped_pattern(doc).ok_or_else(invalid)?;
                width = u8::try_from(w).map_err(|_| invalid())?;
                height = u8::try_from(h).map_err(|_| invalid())?;
                pattern = cells
                    .iter()
                    .map(|v| IngredientRecord::encode(files.tags, out, v.as_ref()))
                    .collect::<Option<_>>()
                    .ok_or_else(invalid)?;
                let slots = pattern.iter().filter(|cell| !cell.is_empty()).count();
                (slots, slots)
            }
            Shapeless => {
                pattern = doc["ingredients"]
                    .as_array()
                    .ok_or_else(invalid)?
                    .iter()
                    .map(|ing| IngredientRecord::encode(files.tags, out, Some(ing)))
                    .collect::<Option<_>>()
                    .ok_or_else(invalid)?;
                (pattern.len(), pattern.len())
            }
            Transmute => {
                field("input")?;
                field("material")?;
                let (min, max) = materials(doc).ok_or_else(invalid)?;
                (usize::from(min) + 1, usize::from(max) + 1)
            }
            Dye | Fade => {
                field("target")?;
                field("dye")?;
                (2, 9)
            }
            Imbue | Extend => {
                field(if kind == Imbue { "source" } else { "map" })?;
                field("material")?;
                (9, 9)
            }
            Pot => {
                for key in ["back", "left", "right", "front"] {
                    field(key)?;
                }
                (4, 4)
            }
            Banner => {
                field("banner")?;
                (2, 2)
            }
            Shield => {
                field("target")?;
                field("banner")?;
                (2, 2)
            }
            Book => {
                field("source")?;
                field("material")?;
                (2, 9)
            }
            Repair => (2, 2),
            Star => {
                for key in ["fuel", "dye", "trail", "twinkle"] {
                    field(key)?;
                }
                for key in ["small_ball", "large_ball", "star", "creeper", "burst"] {
                    pattern.push(
                        IngredientRecord::encode(files.tags, out, doc["shapes"].get(key))
                            .ok_or_else(invalid)?,
                    );
                }
                (2, 9)
            }
            Rocket => {
                for key in ["shell", "fuel", "star"] {
                    field(key)?;
                }
                (2, 9)
            }
        };
        if !(1..=by_slots.len()).contains(&min) {
            return Err(Error::new(format!(
                "recipe {id} fills {min} crafting cells, expected 1 to 9"
            )));
        }
        if width > 3 || height > 3 {
            return Err(invalid());
        }
        let result = &doc["result"];
        // Air is never a recipe result. Zero means inherit the source item.
        let item = match result.as_str().or_else(|| result["id"].as_str()) {
            Some(name) => ItemId::from_name(name)
                .filter(|id| id.0 != 0)
                .ok_or_else(invalid)?,
            None if matches!(kind, Transmute | Extend | Repair) => ItemId(0),
            None => return Err(invalid()),
        };
        let count = result
            .get("count")
            .map_or(Some(1), Value::as_u64)
            .filter(|c| (1..=99).contains(c))
            .ok_or_else(invalid)? as u8;
        let mut patch = 0;
        if let Some(components) = result.get("components")
            && !components.as_object().ok_or_else(invalid)?.is_empty()
        {
            let mut bytes = Vec::new();
            super::book::patch(&mut bytes, components).ok_or_else(invalid)?;
            patches.push(out.slice(&bytes));
            patch = u16::try_from(patches.len()).map_err(|_| invalid())?;
        }
        let add_count = kind == Transmute
            && doc["add_material_count_to_result"]
                .as_bool()
                .unwrap_or(false);
        if add_count && usize::from(count) + max - 1 > 99 {
            return Err(invalid());
        }
        for group in &mut by_slots[min - 1..max] {
            group.push(u16::try_from(recipes.len()).map_err(|_| invalid())?);
        }
        recipes.push(CraftingRecipe {
            id: out.str(id),
            pattern: out.slice(&pattern),
            result: item,
            count,
            kind: kind as u8,
            width,
            add_material_count: u8::from(add_count),
            patch,
        });
    }
    Ok(CraftingRoot {
        recipes: out.slice(&recipes),
        patches: out.slice(&patches),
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
    files: RecipeFiles<'_>,
    out: &mut Writer,
) -> Result<CookingRoot, Error> {
    let mut recipes = Vec::new();
    for (id, doc) in files.docs {
        let kind = match doc["type"].as_str() {
            Some("minecraft:smelting") => CookingKind::Smelting,
            Some("minecraft:blasting") => CookingKind::Blasting,
            Some("minecraft:smoking") => CookingKind::Smoking,
            Some("minecraft:campfire_cooking") => CookingKind::Campfire,
            _ => continue,
        };
        let invalid = |field: &str| {
            let path = resource_path("recipe", id);
            Error::new(format!("invalid cooking {field} in {id} ({path})"))
        };
        let (result, count) = result_item_and_count(doc).ok_or_else(|| invalid("result"))?;
        recipes.push(CookingRecipe {
            id: out.str(id),
            kind: kind as u8,
            ingredient: IngredientRecord::encode(files.tags, out, Some(&doc["ingredient"]))
                .ok_or_else(|| Error::new(format!("invalid cooking ingredient in {id}")))?,
            result,
            count,
            ticks: i32::try_from(doc["cookingtime"].as_u64().unwrap_or(
                if kind == CookingKind::Campfire {
                    600
                } else {
                    200
                },
            ))
            .map_err(|_| invalid("time"))?,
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
    use crate::generation::BAKED;
    use serde_json::json;

    fn crafting(docs: &[(String, Value)], out: &mut Writer) -> Result<CraftingRoot, Error> {
        super::crafting(RecipeFiles { docs, tags: &BAKED }, out)
    }

    #[test]
    fn invalid_result_components_name_the_recipe_at_bake_time() {
        let recipe = |components| {
            (
                "test:patched".to_owned(),
                json!({
                    "type": "minecraft:crafting_shapeless",
                    "ingredients": ["minecraft:paper"],
                    "result": {"id": "minecraft:book", "components": components},
                }),
            )
        };
        for components in [
            json!({"damage": -1}),
            json!({"max_damage": 0}),
            json!({"repair_cost": 2147483648_u64}),
            json!({"map_id": 2147483648_u64}),
            json!({"suspicious_stew_effects": [{"id": "speed", "duration": 4294967296_u64}]}),
            json!({"enchantments": {"sharpness": 0}}),
            json!({"custom_name": true}),
            json!({"item_name": {"colour": "red"}}),
            json!({"custom_name": [{"text": "hello"}, 2]}),
        ] {
            let err = crafting(&[recipe(components)], &mut Writer::new())
                .err()
                .unwrap();
            assert!(err.to_string().contains("test:patched"));
        }
        let valid = json!({
            "damage": 0, "max_damage": 1, "map_id": i32::MAX,
            "enchantments": {"sharpness": 255},
            "custom_name": ["A ", {"text": "book"}],
            "item_name": {"translate": "item.minecraft.book"}
        });
        crafting(&[recipe(valid)], &mut Writer::new()).unwrap();
        let empty = crafting(&[recipe(json!({}))], &mut Writer::new()).unwrap();
        assert!(empty.patches.is_empty());
    }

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
