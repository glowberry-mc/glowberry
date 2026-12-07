//! Vanilla's crafting and cooking recipes as static data in rodata.

use crate::ItemId;

include!(concat!(env!("OUT_DIR"), "/recipes.rs"));

/// One slot of a crafting recipe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ingredient {
    Empty,
    Item(ItemId),
    Items(&'static [ItemId]),
    /// Item tag id, e.g. `"minecraft:planks"`.
    Tag(&'static str),
}

impl Ingredient {
    /// Whether `item` satisfies this ingredient. `None` represents an empty
    /// slot in the crafting grid.
    pub fn matches(self, item: Option<ItemId>) -> bool {
        match (self, item) {
            (Self::Empty, None) => true,
            (Self::Item(expected), Some(actual)) => expected == actual,
            (Self::Items(expected), Some(actual)) => expected.contains(&actual),
            (Self::Tag(tag), Some(actual)) => crate::tag("minecraft:item", tag)
                .is_some_and(|ids| ids.binary_search(&u32::from(actual.0)).is_ok()),
            _ => false,
        }
    }
}

#[derive(Debug)]
pub struct CraftingRecipe {
    pub id: &'static str,
    pub kind: CraftingKind,
    pub result: ItemId,
    pub count: u8,
}

#[derive(Debug)]
pub enum CraftingKind {
    Shaped {
        width: u8,
        height: u8,
        /// Row-major `width * height` ingredients, trimmed to the minimal box.
        pattern: &'static [Ingredient],
    },
    Shapeless {
        ingredients: &'static [Ingredient],
    },
    Transmute {
        input: Ingredient,
        material: Ingredient,
    },
}

/// The occupied part of a crafting grid: its bounding box and the items in
/// it, row by row.
struct GridBox<'a> {
    grid: &'a [Option<ItemId>],
    width: usize,
    min_r: usize,
    min_c: usize,
    bw: usize,
    bh: usize,
    items: [ItemId; 9],
    count: usize,
}

impl<'a> GridBox<'a> {
    fn new(width: usize, height: usize, grid: &'a [Option<ItemId>]) -> Option<Self> {
        debug_assert_eq!(grid.len(), width * height);
        let (mut min_r, mut max_r) = (usize::MAX, 0usize);
        let (mut min_c, mut max_c) = (usize::MAX, 0usize);
        let mut items = [ItemId(0); 9];
        let mut count = 0usize;
        for r in 0..height {
            for c in 0..width {
                if let Some(item) = grid[r * width + c] {
                    min_r = min_r.min(r);
                    max_r = max_r.max(r);
                    min_c = min_c.min(c);
                    max_c = max_c.max(c);
                    items[count] = item;
                    count += 1;
                }
            }
        }
        (count > 0).then(|| Self {
            grid,
            width,
            min_r,
            min_c,
            bw: max_c - min_c + 1,
            bh: max_r - min_r + 1,
            items,
            count,
        })
    }

    fn matches(&self, recipe: &CraftingRecipe) -> bool {
        let items = &self.items[..self.count];
        let (grid, width, min_r, min_c, bw, bh) = (
            self.grid, self.width, self.min_r, self.min_c, self.bw, self.bh,
        );
        match recipe.kind {
            CraftingKind::Shaped {
                width: rw,
                height: rh,
                pattern,
            } => {
                usize::from(rw) == bw
                    && usize::from(rh) == bh
                    && (match_shaped(grid, width, min_r, min_c, bw, bh, pattern, false)
                        || (bw > 1
                            && match_shaped(grid, width, min_r, min_c, bw, bh, pattern, true)))
            }
            CraftingKind::Shapeless { ingredients } => {
                ingredients.len() == items.len() && match_shapeless(items, ingredients, 0, 0)
            }
            CraftingKind::Transmute { input, material } => {
                items.len() == 2
                    && ((input.matches(Some(items[0])) && material.matches(Some(items[1])))
                        || (input.matches(Some(items[1])) && material.matches(Some(items[0]))))
            }
        }
    }
}

/// Returns the first static crafting recipe that matches a `width x height`
/// row-major grid of optional items.
pub fn find_crafting_recipe(
    width: usize,
    height: usize,
    grid: &[Option<ItemId>],
) -> Option<&'static CraftingRecipe> {
    let grid = GridBox::new(width, height, grid)?;
    CRAFTING_RECIPES.iter().find(|recipe| grid.matches(recipe))
}

impl CraftingRecipe {
    /// Whether this recipe matches a `width x height` row-major grid.
    pub fn matches(&self, width: usize, height: usize, grid: &[Option<ItemId>]) -> bool {
        GridBox::new(width, height, grid).is_some_and(|grid| grid.matches(self))
    }
}

/// A crafting recipe by id.
pub fn crafting_recipe(id: &str) -> Option<&'static CraftingRecipe> {
    CRAFTING_RECIPES
        .binary_search_by_key(&id, |recipe| recipe.id)
        .ok()
        .map(|i| &CRAFTING_RECIPES[i])
}

#[allow(clippy::too_many_arguments)]
fn match_shaped(
    grid: &[Option<ItemId>],
    grid_width: usize,
    min_r: usize,
    min_c: usize,
    bw: usize,
    bh: usize,
    pattern: &[Ingredient],
    mirrored: bool,
) -> bool {
    for r in 0..bh {
        for c in 0..bw {
            let pc = if mirrored { bw - 1 - c } else { c };
            let item = grid[(min_r + r) * grid_width + (min_c + c)];
            if !pattern[r * bw + pc].matches(item) {
                return false;
            }
        }
    }
    true
}

/// Exact bipartite match for up to 9 shapeless ingredients using a bitmask of
/// used grid items.
fn match_shapeless(
    items: &[ItemId],
    ingredients: &[Ingredient],
    ing_index: usize,
    used_mask: u16,
) -> bool {
    if ing_index == ingredients.len() {
        return true;
    }
    let ingredient = ingredients[ing_index];
    for (i, &item) in items.iter().enumerate() {
        let bit = 1u16 << i;
        if (used_mask & bit) == 0
            && ingredient.matches(Some(item))
            && match_shapeless(items, ingredients, ing_index + 1, used_mask | bit)
        {
            return true;
        }
    }
    false
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CookingKind {
    Smelting,
    Blasting,
    Smoking,
}

#[derive(Debug)]
pub struct CookingRecipe {
    pub id: &'static str,
    pub kind: CookingKind,
    pub ingredient: Ingredient,
    pub result: ItemId,
    pub count: u8,
    pub ticks: i32,
    pub experience: f32,
}

pub fn find_cooking_recipe(kind: CookingKind, item: ItemId) -> Option<&'static CookingRecipe> {
    COOKING_RECIPES
        .iter()
        .find(|recipe| recipe.kind == kind && recipe.ingredient.matches(Some(item)))
}

pub fn cooking_recipe(id: &str) -> Option<&'static CookingRecipe> {
    COOKING_RECIPES
        .binary_search_by_key(&id, |recipe| recipe.id)
        .ok()
        .map(|i| &COOKING_RECIPES[i])
}
