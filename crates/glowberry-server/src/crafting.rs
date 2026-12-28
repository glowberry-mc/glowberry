//! Crafting grid evaluation and ingredient consumption for both the 2x2
//! player grid and the 3x3 crafting table.

mod fireworks;
pub mod maps;

use glowberry_data::{
    ItemId,
    recipes::{CraftingKind, CraftingRecipe, crafting_candidates},
    tags,
};
use glowberry_protocol::{
    Reader,
    item::{
        Component, ComponentPatch, ComponentType, ComponentValue as V, Enchantment, ItemStack,
        StackCodec, dye_id,
    },
};

use crate::{
    dyes, enchantments,
    inventory::{max_size, same_kind, take, with_count},
    recipe_book::RecipeBook,
};

pub(crate) struct Craft {
    pub recipe: &'static CraftingRecipe,
    pub result: ItemStack,
    /// A book or patterned banner remains in its original cell.
    pub keep: Option<usize>,
}

pub(crate) fn automatic(grid: &[ItemStack; 9]) -> Option<Craft> {
    find(3, 3, grid)
}

fn find(width: usize, height: usize, grid: &[ItemStack]) -> Option<Craft> {
    debug_assert_eq!(grid.len(), width * height);
    let mut items = [None; 9];
    for (dst, stack) in items.iter_mut().zip(grid) {
        if !stack.is_empty() {
            *dst = Some(stack.item());
        }
    }
    crafting_candidates(width, height, &items[..grid.len()])
        .find_map(|recipe| assemble(recipe, grid))
}

/// Uses the baked recipe as a proxy for the flower block's effect. A pack
/// overriding the recipe can therefore also change mooshroom stew.
pub(crate) fn stew_effect(flower: &ItemStack) -> Option<(crate::effects::EffectId, i32)> {
    use crate::loot::farm_stack;
    let grid = [
        farm_stack("bowl", 1),
        farm_stack("brown_mushroom", 1),
        farm_stack("red_mushroom", 1),
        flower.clone(),
    ];
    let stew = find(2, 2, &grid)?.result;
    let V::List(effects) = value(&stew, "minecraft:suspicious_stew_effects")? else {
        return None;
    };
    let [V::Record(effect)] = effects.as_ref() else {
        return None;
    };
    let [V::VarInt(id), V::VarInt(duration)] = effect.as_ref() else {
        return None;
    };
    let id = crate::effects::EffectId::registry()
        .entries
        .get(usize::try_from(*id).ok()?)?;
    Some((crate::effects::EffectId::named(id)?, *duration))
}

pub fn grid_recipe(
    width: usize,
    height: usize,
    grid: &[ItemStack],
) -> Option<&'static CraftingRecipe> {
    find(width, height, grid).map(|craft| craft.recipe)
}

pub fn evaluate_grid(
    width: usize,
    height: usize,
    grid: &[ItemStack],
    book: &RecipeBook,
) -> ItemStack {
    find(width, height, grid)
        .filter(|craft| !book.hides(craft.recipe.id()))
        .map_or(ItemStack::EMPTY, |craft| craft.result)
}

fn value<'a>(stack: &'a ItemStack, key: &str) -> Option<&'a V> {
    match enchantments::component(stack, key)?? {
        Component::Other(v) => Some(v),
        _ => None,
    }
}

fn set(stack: &ItemStack, name: &str, value: V) -> ItemStack {
    stack.with_component(
        ComponentType::from_name(name).unwrap(),
        Some(Component::Other(value)),
    )
}

fn layers(banner: &ItemStack) -> &[V] {
    match value(banner, "minecraft:banner_patterns") {
        Some(V::List(layers)) => layers,
        _ => &[],
    }
}

fn assemble(recipe: &'static CraftingRecipe, grid: &[ItemStack]) -> Option<Craft> {
    use CraftingKind::*;
    let occupied = || grid.iter().enumerate().filter(|(_, s)| !s.is_empty());
    let base = |source: &ItemStack| {
        let item = if recipe.result.0 == 0 {
            source.item()
        } else {
            recipe.result
        };
        ItemStack::new(item, recipe.count.into(), source.patch().cloned())
    };
    let plain = || base(&ItemStack::EMPTY);
    let mut keep = None;
    let result = match recipe.kind() {
        Shaped | Shapeless => plain(),
        Repair => {
            let mut items = occupied();
            repair(items.next()?.1, items.next()?.1)?
        }
        Pot => {
            if grid.len() != 9 {
                return None;
            }
            let sides = [1, 3, 5, 7].map(|i| &grid[i]);
            for (stack, ingredient) in sides.into_iter().zip(recipe.ingredients::<4>()) {
                if !ingredient.matches(Some(stack.item())) {
                    return None;
                }
            }
            let pot = plain();
            if sides
                .iter()
                .all(|s| s.item().name() == "minecraft:brick" && s.patch().is_none())
            {
                pot
            } else {
                let faces = sides.map(|s| V::Optional(Some(Box::new(V::Stack(s.with_count(1))))));
                set(&pot, "minecraft:pot_decorations", V::Record(faces.into()))
            }
        }
        Imbue | Extend => {
            let [centre, edge] = recipe.ingredients();
            for (i, stack) in occupied() {
                if !(if i == 4 { centre } else { edge }).matches(Some(stack.item())) {
                    return None;
                }
            }
            let source = &grid[4];
            if recipe.kind() == Extend {
                value(source, "minecraft:map_id")?;
                set(&base(source), "minecraft:map_post_processing", V::VarInt(1))
            } else {
                let potion = "minecraft:potion_contents";
                match enchantments::component(source, potion) {
                    Some(contents) => ItemStack::new(
                        recipe.result,
                        recipe.count.into(),
                        ComponentPatch::from_changes([(
                            ComponentType::from_name(potion)?,
                            contents.cloned(),
                        )])
                        .ok()?,
                    ),
                    None => plain(),
                }
            }
        }
        Banner => {
            let [banner] = recipe.ingredients();
            let mut original = None;
            for (i, stack) in occupied() {
                if !banner.matches(Some(stack.item())) || layers(stack).len() > 6 {
                    return None;
                }
                if !layers(stack).is_empty() {
                    if original.is_some() {
                        return None;
                    }
                    original = Some(stack);
                    keep = Some(i);
                }
            }
            base(original?)
        }
        Star => fireworks::star(recipe, grid, plain())?,
        Rocket => fireworks::rocket(recipe, grid, plain())?,
        kind @ (Transmute | Dye | Book | Fade | Shield) => {
            let [target, ingredient] = recipe.ingredients();
            // Each stack is classed on its own, as in vanilla: the dye or
            // banner side wins for fades and shields, the target side for the
            // rest, and a second target rejects the grid.
            let target_first = !matches!(kind, Fade | Shield);
            let mut found = None;
            for (i, stack) in occupied() {
                let item = Some(stack.item());
                let extra = ingredient.matches(item);
                if target.matches(item) && (target_first || !extra) {
                    if found.replace(i).is_some() {
                        return None;
                    }
                } else if !extra {
                    return None;
                }
            }
            let index = found?;
            let source = &grid[index];
            let others = occupied().filter(|(i, _)| *i != index).map(|(_, s)| s);
            let result = combine(recipe, source, base(source), others)?;
            let result = apply_patch(recipe, result)?;
            if kind == Transmute && result.count() == 1 && same_kind(&result, source) {
                return None;
            }
            return Some(Craft {
                recipe,
                result,
                keep: (kind == Book).then_some(index),
            });
        }
    };
    Some(Craft {
        recipe,
        result: apply_patch(recipe, result)?,
        keep,
    })
}

fn combine<'a>(
    recipe: &CraftingRecipe,
    source: &ItemStack,
    result: ItemStack,
    mut others: impl Iterator<Item = &'a ItemStack>,
) -> Option<ItemStack> {
    use CraftingKind::*;
    let result = match recipe.kind() {
        Transmute => {
            let count = result.count()
                + if recipe.adds_material_count() {
                    others.count() as i32
                } else {
                    0
                };
            result.with_count(count)
        }
        Book => crate::books::copy(&result, others.count() as i32)?,
        Shield => {
            if !layers(source).is_empty() {
                return None;
            }
            let banner = others.next()?;
            let colour = dye_id(
                banner
                    .item()
                    .name()
                    .split_once(':')?
                    .1
                    .strip_suffix("_banner")?,
            )?;
            let mut shield = set(&result, "minecraft:base_color", V::VarInt(colour));
            if !layers(banner).is_empty() {
                shield = set(
                    &shield,
                    "minecraft:banner_patterns",
                    V::List(layers(banner).into()),
                );
            }
            shield
        }
        Dye => {
            let mut colours = [0; 9];
            let mut count = 0;
            if let Some(V::Int(rgb)) = value(source, "minecraft:dyed_color") {
                colours[0] = *rgb as u32;
                count += 1;
            }
            for dye in others {
                colours[count] = dyes::DYES[dyes::colour(dye)?];
                count += 1;
            }
            set(
                &result,
                "minecraft:dyed_color",
                V::Int(dyes::mix(&colours[..count])),
            )
        }
        Fade => fireworks::fade(result, others)?,
        _ => unreachable!(),
    };
    Some(result)
}

fn apply_patch(recipe: &CraftingRecipe, mut result: ItemStack) -> Option<ItemStack> {
    if let Some(bytes) = recipe.result_patch()
        && let Some(patch) =
            ComponentPatch::decode(&mut Reader::new(bytes), StackCodec::Trusted).ok()?
    {
        for (key, component) in patch.added() {
            result = result.with_component(*key, Some(component.clone()));
        }
    }
    Some(result)
}

/// Combine remaining uses, taking the higher durability limit and the
/// strongest level of each curse. Everything else starts from the prototype.
fn repair(a: &ItemStack, b: &ItemStack) -> Option<ItemStack> {
    if a.item() != b.item() || a.count() != 1 || b.count() != 1 {
        return None;
    }
    let prototype = a.item().max_damage().map(i32::from);
    let durability = |s: &ItemStack| {
        let limit = s.integer_component("minecraft:max_damage", prototype)?;
        let damage = s.integer_component("minecraft:damage", prototype.map(|_| 0))?;
        Some((limit, i64::from(limit) - i64::from(damage)))
    };
    let (first, left) = durability(a)?;
    let (second, right) = durability(b)?;
    let limit = first.max(second);
    let damage = (i64::from(limit) - left - right - i64::from(limit) / 20)
        .clamp(0, i64::from(i32::MAX)) as i32;
    let mut result = ItemStack::new(a.item(), 1, None);
    for (key, n, default) in [
        ("minecraft:max_damage", limit, prototype),
        ("minecraft:damage", damage, prototype.map(|_| 0)),
    ] {
        if Some(n) != default {
            result =
                result.with_component(ComponentType::from_name(key)?, Some(Component::Integer(n)));
        }
    }
    let mut curses: Vec<Enchantment> = Vec::new();
    for entry in enchantments::list(a, false)
        .iter()
        .chain(enchantments::list(b, false))
    {
        if tags::enchantment::CURSE.contains(entry.id as u32) {
            if let Some(existing) = curses.iter_mut().find(|e| e.id == entry.id) {
                existing.level = existing.level.max(entry.level);
            } else {
                curses.push(*entry);
            }
        }
    }
    if !curses.is_empty() {
        result = enchantments::with_list(&result, false, &curses);
    }
    Some(result)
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

/// Consumes one item from every non-empty slot in `grid` after a craft, even
/// if a reload has taken the recipe away since the result was shown, placing
/// crafting remainders back into the slot when possible or passing
/// them to `add_or_throw` (into the player's inventory, or dropped).
pub fn consume_grid(
    grid: &mut [ItemStack],
    book: &mut RecipeBook,
    add_or_throw: &mut impl FnMut(ItemStack),
) {
    let side = if grid.len() == 4 { 2 } else { 3 };
    let mut keep = None;
    if let Some(craft) = find(side, side, grid) {
        keep = craft.keep;
        book.crafted(craft.recipe.id(), grid);
        if let Some(index) = glowberry_data::recipe_book::book_recipe(craft.recipe.id()) {
            book.award(index);
        }
    }
    for (i, slot) in grid.iter_mut().enumerate() {
        if slot.is_empty() || keep == Some(i) {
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
    fn map_cloning_counts_occupied_cells_and_keeps_the_id() {
        let mut grid = grid_2x2(["map", "filled_map", "", "map"]);
        grid[0] = grid[0].with_count(4);
        grid[1] = set(&grid[1], "minecraft:map_id", V::VarInt(81));
        let mut book = RecipeBook::default();
        book.limited = true;
        assert!(evaluate_grid(2, 2, &grid, &book).is_empty());
        book.award(glowberry_data::recipe_book::book_recipe("minecraft:map_cloning").unwrap());
        let result = evaluate_grid(2, 2, &grid, &book);
        assert!(same_kind(&result, &grid[1]));
        assert_eq!(result.count(), 3);
        consume_grid(&mut grid, &mut book, &mut |_| unreachable!());
        assert_eq!(grid[0].count(), 3);
        assert!(grid[1..].iter().all(ItemStack::is_empty));
    }

    #[test]
    fn a_pot_needs_four_sides_around_an_empty_centre() {
        let book = RecipeBook::default();
        let mut grid = grid_3x3([
            "",
            "brick",
            "",
            "brick",
            "",
            "brick",
            "",
            "angler_pottery_sherd",
            "",
        ]);
        let pot = evaluate_grid(3, 3, &grid, &book);
        assert_eq!(pot.item().name(), "minecraft:decorated_pot");
        assert!(value(&pot, "minecraft:pot_decorations").is_some());
        grid.swap(4, 7);
        assert!(evaluate_grid(3, 3, &grid, &book).is_empty());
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
        consume_grid(&mut grid, &mut RecipeBook::default(), &mut |s| {
            overflow.push(s)
        });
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
