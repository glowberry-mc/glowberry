//! Crafting grid evaluation and ingredient consumption for both the 2x2
//! player grid and the 3x3 crafting table.

use glowberry_data::{
    ItemId,
    recipes::{CraftingRecipe, find_crafting_recipe},
};
use glowberry_protocol::item::{Component, ComponentType, ItemStack};

use crate::{
    inventory::{max_size, same_kind, take, with_count},
    recipe_book::RecipeBook,
};

/// The recipe a `width x height` row-major grid makes, if any.
pub fn grid_recipe(
    width: usize,
    height: usize,
    grid: &[ItemStack],
) -> Option<&'static CraftingRecipe> {
    debug_assert_eq!(grid.len(), width * height);
    let mut items = [None; 9];
    for (dst, stack) in items.iter_mut().zip(grid) {
        if !stack.is_empty() {
            *dst = Some(stack.item());
        }
    }
    find_crafting_recipe(width, height, &items[..width * height])
}

/// Computes the crafting result for a `width x height` row-major grid.
/// Returns `ItemStack::EMPTY` when nothing matches, or when the
/// `limited_crafting` rule hides a recipe the player's book lacks.
pub fn evaluate_grid(
    width: usize,
    height: usize,
    grid: &[ItemStack],
    book: &RecipeBook,
) -> ItemStack {
    if let Some(recipe) = grid_recipe(width, height, grid) {
        if book.hides(recipe.id()) {
            return ItemStack::EMPTY;
        }
        let patch = recipe.transmute_input().and_then(|input| {
            grid.iter()
                .find(|s| !s.is_empty() && input.matches(Some(s.item())))
                .and_then(|s| s.patch().cloned())
        });
        return ItemStack::new(recipe.result, i32::from(recipe.count), patch);
    }
    if let Some((source, count)) = cloning_inputs(grid) {
        return crate::books::copy(&grid[source], count).unwrap_or_default();
    }
    repair_item(grid)
}

fn cloning_inputs(grid: &[ItemStack]) -> Option<(usize, i32)> {
    let mut source = None;
    let mut blanks = 0;
    for (i, stack) in grid.iter().enumerate().filter(|(_, s)| !s.is_empty()) {
        if glowberry_data::tags::item::BOOK_CLONING_TARGET.contains(stack.item().0) {
            blanks += 1;
        } else if source.is_none() && stack.item().name() == "minecraft:written_book" {
            source = Some(i);
        } else {
            return None;
        }
    }
    (blanks > 0).then_some((source?, blanks))
}

/// Teaches the player the recipe the grid makes, as taking its result does.
pub fn award_grid(width: usize, height: usize, grid: &[ItemStack], book: &mut RecipeBook) {
    if let Some(recipe) = grid_recipe(width, height, grid)
        .and_then(|r| glowberry_data::recipe_book::book_recipe(r.id()))
    {
        book.award(recipe);
    }
}

/// Vanilla's `minecraft:crafting_special_repairitem`: two damageable items of
/// the same kind combine their remaining durability plus a 5% bonus, stripping
/// enchantments (curses are not kept yet).
fn repair_item(grid: &[ItemStack]) -> ItemStack {
    let mut found: [Option<&ItemStack>; 2] = [None, None];
    let mut count = 0usize;
    for stack in grid {
        if stack.is_empty() {
            continue;
        }
        if count >= 2 {
            return ItemStack::EMPTY;
        }
        found[count] = Some(stack);
        count += 1;
    }
    let [Some(a), Some(b)] = found else {
        return ItemStack::EMPTY;
    };
    if a.item() != b.item() || a.count() != 1 || b.count() != 1 {
        return ItemStack::EMPTY;
    }
    let Some(max_damage) = a.item().max_damage() else {
        return ItemStack::EMPTY;
    };
    let max_damage = i32::from(max_damage);
    let dmg_a = a
        .integer_component("minecraft:damage", Some(0))
        .unwrap_or(0);
    let dmg_b = b
        .integer_component("minecraft:damage", Some(0))
        .unwrap_or(0);
    let rem_a = (max_damage - dmg_a).max(0);
    let rem_b = (max_damage - dmg_b).max(0);
    let repaired = (rem_a + rem_b + max_damage * 5 / 100).min(max_damage);
    let new_damage = (max_damage - repaired).max(0);
    let result = ItemStack::new(a.item(), 1, None);
    if new_damage > 0
        && let Some(kind) = ComponentType::from_name("minecraft:damage")
    {
        result.with_component(kind, Some(Component::Integer(new_damage)))
    } else {
        result
    }
}

/// Returns the container item left behind when `item` is consumed in crafting
/// (for example, an empty bucket from a milk bucket).
pub fn crafting_remainder(item: ItemId) -> Option<ItemId> {
    let name = match item.name() {
        "minecraft:water_bucket" | "minecraft:lava_bucket" | "minecraft:milk_bucket" => {
            "minecraft:bucket"
        }
        "minecraft:dragon_breath" | "minecraft:honey_bottle" => "minecraft:glass_bottle",
        _ => return None,
    };
    ItemId::from_name(name)
}

/// Consumes one item from every non-empty slot in `grid` after a craft,
/// placing crafting remainders back into the slot when possible or passing
/// them to `add_or_throw` (into the player's inventory, or dropped).
pub fn consume_grid(grid: &mut [ItemStack], add_or_throw: &mut impl FnMut(ItemStack)) {
    let original = cloning_inputs(grid).map(|(index, _)| index);
    for (i, slot) in grid.iter_mut().enumerate() {
        if slot.is_empty() || original == Some(i) {
            continue;
        }
        let remainder = crafting_remainder(slot.item()).map(|id| ItemStack::new(id, 1, None));
        take(slot, 1);
        let Some(rem) = remainder else {
            continue;
        };
        if slot.is_empty() {
            *slot = rem;
        } else if same_kind(slot, &rem) && slot.count() + rem.count() <= max_size(slot) {
            *slot = with_count(slot, slot.count() + rem.count());
        } else {
            add_or_throw(rem);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stack(name: &str, count: i32) -> ItemStack {
        ItemStack::new(ItemId::from_name(name).unwrap(), count, None)
    }

    fn grid_2x2(items: [&str; 4]) -> [ItemStack; 4] {
        items.map(|n| {
            if n.is_empty() {
                ItemStack::EMPTY
            } else {
                stack(n, 1)
            }
        })
    }

    fn grid_3x3(items: [&str; 9]) -> [ItemStack; 9] {
        items.map(|n| {
            if n.is_empty() {
                ItemStack::EMPTY
            } else {
                stack(n, 1)
            }
        })
    }

    #[test]
    fn survival_essentials_craft_with_vanilla_outputs() {
        // Oak log -> 4 oak planks (shapeless via tag #minecraft:oak_logs)
        let res = evaluate_grid(
            2,
            2,
            &grid_2x2(["oak_log", "", "", ""]),
            &RecipeBook::default(),
        );
        assert_eq!(res.item().name(), "minecraft:oak_planks");
        assert_eq!(res.count(), 4);

        // 2 planks vertically -> 4 sticks (shaped via tag #minecraft:planks)
        let res = evaluate_grid(
            2,
            2,
            &grid_2x2(["oak_planks", "", "birch_planks", ""]),
            &RecipeBook::default(),
        );
        assert_eq!(res.item().name(), "minecraft:stick");
        assert_eq!(res.count(), 4);

        // 4 planks -> 1 crafting table
        let res = evaluate_grid(
            2,
            2,
            &grid_2x2(["oak_planks", "spruce_planks", "birch_planks", "oak_planks"]),
            &RecipeBook::default(),
        );
        assert_eq!(res.item().name(), "minecraft:crafting_table");
        assert_eq!(res.count(), 1);

        // Coal + stick -> 4 torches
        let res = evaluate_grid(
            2,
            2,
            &grid_2x2(["coal", "", "stick", ""]),
            &RecipeBook::default(),
        );
        assert_eq!(res.item().name(), "minecraft:torch");
        assert_eq!(res.count(), 4);

        // 8 planks ring -> 1 chest
        let res = evaluate_grid(
            3,
            3,
            &grid_3x3([
                "oak_planks",
                "oak_planks",
                "oak_planks",
                "oak_planks",
                "",
                "oak_planks",
                "oak_planks",
                "oak_planks",
                "oak_planks",
            ]),
            &RecipeBook::default(),
        );
        assert_eq!(res.item().name(), "minecraft:chest");
        assert_eq!(res.count(), 1);

        // 8 cobblestone ring -> 1 furnace
        let res = evaluate_grid(
            3,
            3,
            &grid_3x3([
                "cobblestone",
                "cobblestone",
                "cobblestone",
                "cobblestone",
                "",
                "cobblestone",
                "cobblestone",
                "cobblestone",
                "cobblestone",
            ]),
            &RecipeBook::default(),
        );
        assert_eq!(res.item().name(), "minecraft:furnace");
        assert_eq!(res.count(), 1);

        // Mirrored stone axe pattern (left-facing vs right-facing)
        let left_axe = evaluate_grid(
            3,
            3,
            &grid_3x3([
                "cobblestone",
                "cobblestone",
                "",
                "cobblestone",
                "stick",
                "",
                "",
                "stick",
                "",
            ]),
            &RecipeBook::default(),
        );
        let right_axe = evaluate_grid(
            3,
            3,
            &grid_3x3([
                "",
                "cobblestone",
                "cobblestone",
                "",
                "stick",
                "cobblestone",
                "",
                "stick",
                "",
            ]),
            &RecipeBook::default(),
        );
        assert_eq!(left_axe.item().name(), "minecraft:stone_axe");
        assert_eq!(right_axe.item().name(), "minecraft:stone_axe");
    }

    #[test]
    fn cake_leaves_empty_buckets_in_the_grid() {
        let mut grid = grid_3x3([
            "milk_bucket",
            "milk_bucket",
            "milk_bucket",
            "sugar",
            "egg",
            "sugar",
            "wheat",
            "wheat",
            "wheat",
        ]);
        let res = evaluate_grid(3, 3, &grid, &RecipeBook::default());
        assert_eq!(res.item().name(), "minecraft:cake");
        assert_eq!(res.count(), 1);

        let mut overflow = Vec::new();
        consume_grid(&mut grid, &mut |s| overflow.push(s));
        assert!(overflow.is_empty());
        for slot in &grid[0..3] {
            assert_eq!(slot.item().name(), "minecraft:bucket");
            assert_eq!(slot.count(), 1);
        }
        for slot in &grid[3..9] {
            assert!(slot.is_empty());
        }
    }

    #[test]
    fn repair_item_combines_durability_with_five_percent_bonus() {
        let dmg_type = ComponentType::from_name("minecraft:damage").unwrap();
        // Iron pickaxe has max_damage = 250.
        // Remaining: 50 + 50 + 5% (12) = 112 -> new damage = 250 - 112 = 138.
        let a = stack("iron_pickaxe", 1).with_component(dmg_type, Some(Component::Integer(200)));
        let b = stack("iron_pickaxe", 1).with_component(dmg_type, Some(Component::Integer(200)));
        let grid = [a, b, ItemStack::EMPTY, ItemStack::EMPTY];
        let res = evaluate_grid(2, 2, &grid, &RecipeBook::default());
        assert_eq!(res.item().name(), "minecraft:iron_pickaxe");
        assert_eq!(
            res.integer_component("minecraft:damage", Some(0)),
            Some(138)
        );
    }
}
