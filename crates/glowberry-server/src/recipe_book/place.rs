//! Placing a recipe from the book: the grid goes back into the inventory,
//! then the ingredients for one craft (or as many as fit, with shift) come
//! out of it. When the player lacks the ingredients, the grid is emptied and
//! the client is told to show a ghost of the recipe instead.
//!
//! Which item kind fills each ingredient is a matching problem: every
//! ingredient needs one kind with enough items for the whole amount, and a
//! kind can serve several ingredients if it has enough for each. Vanilla
//! leaves the choice between valid matchings to hash order; this prefers
//! kinds in inventory order (hotbar first), which is deterministic.

use glowberry_data::{
    ItemId,
    recipe_book::BookRecipe,
    recipes::{Ingredient, crafting_recipe},
};
use glowberry_protocol::item::ItemStack;

use crate::inventory::{max_size, same_kind, usable_for_crafting, with_count};

/// The player's slots as placing sees them: window slots 5 to 45, so armour,
/// main inventory, hotbar, then the off hand.
pub struct Pockets<'a> {
    pub slots: &'a mut [ItemStack],
    /// The selected hotbar slot, 0 to 8.
    pub selected: usize,
    /// Stacks with no room left in the inventory, to drop.
    pub thrown: &'a mut Vec<ItemStack>,
}

const HOTBAR: usize = 36 - 5;
const OFF_HAND: usize = 45 - 5;

/// The storage slots in vanilla's inventory order: hotbar, then the rest.
fn storage() -> impl Iterator<Item = usize> {
    (HOTBAR..HOTBAR + 9).chain(9 - 5..HOTBAR)
}

/// A crafting grid, or a furnace's input with its fuel and output.
pub struct Grid<'a> {
    pub width: usize,
    pub height: usize,
    pub cells: &'a mut [ItemStack],
    /// A furnace's fuel and output: both count as available ingredients,
    /// and the output is emptied along with the input.
    pub furnace: Option<(&'a ItemStack, &'a mut ItemStack)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placed {
    /// Nothing changed.
    Nothing,
    /// The grid was refilled.
    Filled,
    /// The ingredients aren't there: the grid was emptied and the client
    /// should show the recipe as a ghost.
    Ghost,
}

impl Pockets<'_> {
    /// A slot that can take more of `stack`: the hand, the off hand, then
    /// the first stack of the same kind with room.
    fn with_room(&self, stack: &ItemStack) -> Option<usize> {
        let has_room = |slot: usize| {
            let target = &self.slots[slot];
            !target.is_empty()
                && same_kind(target, stack)
                && max_size(target) > 1
                && target.count() < max_size(target)
        };
        [HOTBAR + self.selected, OFF_HAND]
            .into_iter()
            .chain(storage())
            .find(|&slot| has_room(slot))
    }

    fn free(&self) -> Option<usize> {
        storage().find(|&slot| self.slots[slot].is_empty())
    }

    /// Puts a stack back, topping up stacks first. What doesn't fit is thrown.
    fn put_back(&mut self, mut stack: ItemStack) {
        while !stack.is_empty() {
            let Some(slot) = self.with_room(&stack).or_else(|| self.free()) else {
                self.thrown.push(stack);
                return;
            };
            let target = &mut self.slots[slot];
            let moved = (max_size(&stack) - target.count()).min(stack.count());
            *target = if target.is_empty() {
                with_count(&stack, moved)
            } else {
                with_count(target, target.count() + moved)
            };
            stack = with_count(&stack, stack.count() - moved);
        }
    }

    /// Whether the grid's contents could all go back without dropping any.
    /// Stacks that would need fresh slots are pooled by item, as vanilla
    /// estimates it.
    fn can_take_back(&self, cells: &[ItemStack]) -> bool {
        let free = storage().filter(|&s| self.slots[s].is_empty()).count();
        let mut fresh: Vec<ItemStack> = Vec::new();
        for stack in cells.iter().filter(|s| !s.is_empty()) {
            if self.with_room(stack).is_some() {
                continue;
            }
            if fresh.len() > free {
                return false;
            }
            let full = fresh.len() >= free;
            let pooled = fresh.iter_mut().find(|other| {
                other.item() == stack.item()
                    && other.count() != max_size(other)
                    && other.count() + stack.count() <= max_size(other)
            });
            match pooled {
                Some(other) => *other = with_count(other, other.count() + stack.count()),
                None if full => return false,
                None => fresh.push(stack.clone()),
            }
        }
        true
    }

    /// Moves up to `count` of `item` from the inventory onto `cell`. Returns
    /// how many are still wanted, or `None` if no usable stack is left.
    fn fill(&mut self, cell: &mut ItemStack, item: ItemId, count: i32) -> Option<i32> {
        let slot = storage().find(|&slot| {
            let stack = &self.slots[slot];
            !stack.is_empty()
                && stack.item() == item
                && usable_for_crafting(stack)
                && (cell.is_empty() || same_kind(cell, stack))
        })?;
        let stack = &mut self.slots[slot];
        let moved = count.min(stack.count());
        *cell = if cell.is_empty() {
            with_count(stack, moved)
        } else {
            with_count(cell, cell.count() + moved)
        };
        *stack = with_count(stack, stack.count() - moved);
        Some(count - moved)
    }
}

/// Items available for crafting, by kind, in the order first seen.
#[derive(Default)]
struct Stock(Vec<(ItemId, i32)>);

impl Stock {
    fn add(&mut self, stack: &ItemStack) {
        if stack.is_empty() {
            return;
        }
        let count = stack.count().min(max_size(stack));
        match self.0.iter_mut().find(|(item, _)| *item == stack.item()) {
            Some((_, total)) => *total += count,
            None => self.0.push((stack.item(), count)),
        }
    }

    /// One item kind per ingredient, each with `amount` items to spare for
    /// it, or `None` if no such choice exists.
    fn pick(&self, ingredients: &[Ingredient], amount: i32) -> Option<Vec<ItemId>> {
        if amount <= 0 {
            return Some(Vec::new());
        }
        let candidates: Vec<Vec<usize>> = ingredients
            .iter()
            .map(|ingredient| {
                (0..self.0.len())
                    .filter(|&k| {
                        let (item, count) = self.0[k];
                        count >= amount && ingredient.matches(Some(item))
                    })
                    .collect()
            })
            .collect();
        let capacity: Vec<usize> = self.0.iter().map(|&(_, n)| (n / amount) as usize).collect();
        let mut users: Vec<Vec<usize>> = vec![Vec::new(); self.0.len()];
        for ingredient in 0..ingredients.len() {
            let mut visited = vec![false; self.0.len()];
            if !assign(ingredient, &candidates, &capacity, &mut users, &mut visited) {
                return None;
            }
        }
        let mut picked = vec![ItemId(0); ingredients.len()];
        for (kind, users) in users.iter().enumerate() {
            for &ingredient in users {
                picked[ingredient] = self.0[kind].0;
            }
        }
        Some(picked)
    }

    /// The most crafts the stock allows at once.
    fn most(&self, ingredients: &[Ingredient]) -> i32 {
        // No more than the largest matching stock of the scarcest ingredient.
        let bound = ingredients
            .iter()
            .map(|ingredient| {
                self.0
                    .iter()
                    .filter(|(item, _)| ingredient.matches(Some(*item)))
                    .map(|&(_, n)| n)
                    .max()
                    .unwrap_or(0)
            })
            .min()
            .unwrap_or(0);
        let (mut low, mut high) = (0, bound + 1);
        while high - low > 1 {
            let mid = (low + high) / 2;
            if self.pick(ingredients, mid).is_some() {
                low = mid;
            } else {
                high = mid;
            }
        }
        low
    }
}

/// Finds an item kind for `ingredient`, moving others to other kinds if
/// that frees one up (an augmenting path).
fn assign(
    ingredient: usize,
    candidates: &[Vec<usize>],
    capacity: &[usize],
    users: &mut [Vec<usize>],
    visited: &mut [bool],
) -> bool {
    for &kind in &candidates[ingredient] {
        if std::mem::replace(&mut visited[kind], true) {
            continue;
        }
        if users[kind].len() < capacity[kind] {
            users[kind].push(ingredient);
            return true;
        }
        for i in 0..users[kind].len() {
            let other = users[kind][i];
            if assign(other, candidates, capacity, users, visited) {
                users[kind][i] = ingredient;
                return true;
            }
        }
    }
    false
}

/// The grid cell each pattern entry goes to: shaped recipes keep their
/// shape from the top left, centred when narrower or shorter than half the
/// grid; others fill row by row.
fn layout(recipe: &BookRecipe, width: usize, height: usize) -> Vec<(usize, Ingredient)> {
    let (w, h) = recipe
        .shape()
        .map_or((width, height), |(w, h)| (usize::from(w), usize::from(h)));
    if w > width {
        return Vec::new();
    }
    let offset = |size: usize, grid: usize| {
        if (size as f32) < grid as f32 / 2.0 {
            (grid as f32 / 2.0 - size as f32 / 2.0) as usize
        } else {
            0
        }
    };
    let (top, left) = (offset(h, height), offset(w, width));
    recipe
        .pattern()
        .enumerate()
        .map_while(|(k, ingredient)| {
            let row = top + k / w;
            (row < height).then_some((row * width + left + k % w, ingredient))
        })
        .filter(|&(_, ingredient)| ingredient != Ingredient::Empty)
        .collect()
}

/// Whether the grid already holds `recipe`: clicking it again then adds
/// one more craft's worth.
fn holds(recipe: &BookRecipe, grid: &Grid<'_>) -> bool {
    if grid.furnace.is_some() {
        let input = &grid.cells[0];
        return !input.is_empty()
            && recipe
                .pattern()
                .next()
                .is_some_and(|i| i.matches(Some(input.item())));
    }
    let items: Vec<Option<ItemId>> = grid
        .cells
        .iter()
        .map(|s| (!s.is_empty()).then(|| s.item()))
        .collect();
    crafting_recipe(recipe.id()).is_some_and(|r| r.matches(grid.width, grid.height, &items))
}

/// Places `recipe` in the grid, as clicking it in the book does. Creative
/// players may overflow the inventory when the grid is cleared.
pub fn place(
    recipe: &BookRecipe,
    grid: &mut Grid<'_>,
    pockets: &mut Pockets<'_>,
    use_max: bool,
    creative: bool,
) -> Placed {
    let matches = holds(recipe, grid);
    if !creative && !pockets.can_take_back(grid.cells) {
        return Placed::Nothing;
    }
    let mut stock = Stock::default();
    for slot in storage() {
        let stack = &pockets.slots[slot];
        if usable_for_crafting(stack) {
            stock.add(stack);
        }
    }
    match &grid.furnace {
        // A furnace's own slots all count, whatever their state.
        Some((fuel, output)) => {
            for stack in grid.cells.iter().chain([*fuel, &**output]) {
                stock.add(stack);
            }
        }
        None => {
            for stack in grid.cells.iter().filter(|s| usable_for_crafting(s)) {
                stock.add(stack);
            }
        }
    }
    let ingredients: Vec<Ingredient> = recipe.ingredients().collect();
    if stock.pick(&ingredients, 1).is_none() {
        clear(grid, pockets);
        return Placed::Ghost;
    }

    let most = stock.most(&ingredients);
    let placed = grid.cells.iter().filter(|s| !s.is_empty());
    // Another click on a recipe already at its limit does nothing.
    if matches
        && placed
            .clone()
            .any(|s| most.min(max_size(s)) < s.count() + 1)
    {
        return Placed::Nothing;
    }
    let amount = if use_max {
        most
    } else if matches {
        placed
            .map(ItemStack::count)
            .min()
            .map_or(i32::MAX, |n| n + 1)
    } else {
        1
    };
    let Some(picked) = stock.pick(&ingredients, amount) else {
        return Placed::Nothing;
    };
    // No more than one stack of any chosen item per cell.
    let amount = picked
        .iter()
        .map(|item| i32::from(item.max_stack_size()))
        .fold(amount, i32::min);
    let Some(picked) = stock.pick(&ingredients, amount) else {
        return Placed::Nothing;
    };

    clear(grid, pockets);
    let mut next = picked.into_iter();
    for (cell, _) in layout(recipe, grid.width, grid.height) {
        let Some(item) = next.next() else { break };
        let mut wanted = amount;
        while wanted > 0 {
            match pockets.fill(&mut grid.cells[cell], item, wanted) {
                Some(left) => wanted = left,
                None => break,
            }
        }
    }
    Placed::Filled
}

/// Moves the grid (and a furnace's output) back into the inventory.
fn clear(grid: &mut Grid<'_>, pockets: &mut Pockets<'_>) {
    for cell in grid.cells.iter_mut() {
        pockets.put_back(std::mem::take(cell));
    }
    if let Some((_, output)) = &mut grid.furnace {
        pockets.put_back(std::mem::take(*output));
    }
}

#[cfg(test)]
mod tests {
    use glowberry_data::recipe_book::{book_recipe, book_recipe_at};

    use super::*;

    fn stack(name: &str, count: i32) -> ItemStack {
        ItemStack::new(ItemId::from_name(name).unwrap(), count, None)
    }

    fn recipe(id: &str) -> BookRecipe {
        book_recipe_at(book_recipe(id).unwrap())
    }

    /// Window slots 5 to 45 with `items` placed at window slots.
    fn pockets(items: &[(usize, ItemStack)]) -> Vec<ItemStack> {
        let mut slots = vec![ItemStack::EMPTY; 41];
        for (slot, stack) in items {
            slots[slot - 5] = stack.clone();
        }
        slots
    }

    fn run(
        recipe: &BookRecipe,
        size: usize,
        cells: &mut [ItemStack],
        slots: &mut [ItemStack],
        use_max: bool,
    ) -> Placed {
        let mut thrown = Vec::new();
        let mut grid = Grid {
            width: size,
            height: size,
            cells,
            furnace: None,
        };
        let mut pockets = Pockets {
            slots,
            selected: 0,
            thrown: &mut thrown,
        };
        place(recipe, &mut grid, &mut pockets, use_max, false)
    }

    fn look(stack: &ItemStack) -> Option<(&'static str, i32)> {
        (!stack.is_empty()).then(|| (stack.item().name(), stack.count()))
    }

    #[test]
    fn a_click_places_one_craft_and_shift_places_a_stack_worth() {
        let planks = recipe("minecraft:oak_planks");
        let mut slots = pockets(&[(36, stack("minecraft:oak_log", 20))]);
        let mut cells = vec![ItemStack::EMPTY; 4];
        assert_eq!(
            run(&planks, 2, &mut cells, &mut slots, false),
            Placed::Filled
        );
        assert_eq!(look(&cells[0]), Some(("minecraft:oak_log", 1)));
        assert_eq!(look(&slots[36 - 5]), Some(("minecraft:oak_log", 19)));
        // Clicking again with the recipe in place adds one more.
        run(&planks, 2, &mut cells, &mut slots, false);
        assert_eq!(look(&cells[0]), Some(("minecraft:oak_log", 2)));
        // Shift takes everything.
        run(&planks, 2, &mut cells, &mut slots, true);
        assert_eq!(look(&cells[0]), Some(("minecraft:oak_log", 20)));
        assert!(slots[36 - 5].is_empty());
    }

    #[test]
    fn shaped_recipes_keep_their_shape_and_centre_in_the_table() {
        // Sticks: a 1x2 column of planks.
        let sticks = recipe("minecraft:stick");
        let mut slots = pockets(&[(9, stack("minecraft:birch_planks", 4))]);
        let mut cells = vec![ItemStack::EMPTY; 9];
        run(&sticks, 3, &mut cells, &mut slots, false);
        let filled: Vec<usize> = (0..9).filter(|&i| !cells[i].is_empty()).collect();
        // One wide is under half of three, so it moves to the middle column.
        assert_eq!(filled, [1, 4]);
        // A torch in the 2x2 grid keeps to the left column.
        let torch = recipe("minecraft:torch");
        let mut slots = pockets(&[
            (9, stack("minecraft:coal", 1)),
            (10, stack("minecraft:stick", 1)),
        ]);
        let mut cells = vec![ItemStack::EMPTY; 4];
        run(&torch, 2, &mut cells, &mut slots, false);
        assert_eq!(look(&cells[0]), Some(("minecraft:coal", 1)));
        assert_eq!(look(&cells[2]), Some(("minecraft:stick", 1)));
    }

    #[test]
    fn missing_ingredients_empty_the_grid_for_a_ghost() {
        let table = recipe("minecraft:crafting_table");
        let mut slots = pockets(&[(9, stack("minecraft:oak_planks", 3))]);
        let mut cells = vec![
            stack("minecraft:dirt", 5),
            ItemStack::EMPTY,
            ItemStack::EMPTY,
            ItemStack::EMPTY,
        ];
        assert_eq!(run(&table, 2, &mut cells, &mut slots, false), Placed::Ghost);
        assert!(cells.iter().all(ItemStack::is_empty));
        // The dirt went back to the first free slot: the hotbar.
        assert_eq!(look(&slots[36 - 5]), Some(("minecraft:dirt", 5)));
    }

    #[test]
    fn mixed_planks_fill_a_crafting_table_recipe() {
        // Four planks of any kind: one oak and three spruce must both be used.
        let table = recipe("minecraft:crafting_table");
        let mut slots = pockets(&[
            (9, stack("minecraft:oak_planks", 1)),
            (10, stack("minecraft:spruce_planks", 3)),
        ]);
        let mut cells = vec![ItemStack::EMPTY; 4];
        assert_eq!(run(&table, 2, &mut cells, &mut slots, true), Placed::Filled);
        assert!(cells.iter().all(|cell| cell.count() == 1));
        assert!(slots.iter().all(ItemStack::is_empty));
    }

    #[test]
    fn damaged_or_named_items_are_not_used() {
        let sticks = recipe("minecraft:stick");
        let named = stack("minecraft:oak_planks", 2).with_component(
            glowberry_protocol::item::ComponentType::from_name("minecraft:custom_name").unwrap(),
            Some(glowberry_protocol::item::Component::Text(
                glowberry_protocol::Text::plain("Mine").to_nbt(),
            )),
        );
        let mut slots = pockets(&[(9, named)]);
        let mut cells = vec![ItemStack::EMPTY; 4];
        assert_eq!(
            run(&sticks, 2, &mut cells, &mut slots, false),
            Placed::Ghost
        );
    }

    #[test]
    fn a_full_inventory_keeps_the_grid() {
        let sticks = recipe("minecraft:stick");
        let mut items: Vec<(usize, ItemStack)> = (9..45)
            .map(|slot| (slot, stack("minecraft:stone", 64)))
            .collect();
        items[0].1 = stack("minecraft:oak_planks", 2);
        let mut slots = pockets(&items);
        let mut cells = vec![
            stack("minecraft:dirt", 1),
            ItemStack::EMPTY,
            ItemStack::EMPTY,
            ItemStack::EMPTY,
        ];
        assert_eq!(
            run(&sticks, 2, &mut cells, &mut slots, false),
            Placed::Nothing
        );
        assert_eq!(look(&cells[0]), Some(("minecraft:dirt", 1)));
    }
}
