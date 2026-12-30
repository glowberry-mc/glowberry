//! Lookups into the deferred crafting and cooking sections.

use std::sync::OnceLock;

use glowberry_bake::{Image, View};

use crate::{
    ItemId,
    bake::{
        content,
        recipes::{CookingRoot, CraftingRoot, IngredientRecord},
    },
    generation::current,
};

pub use crate::bake::recipes::{
    CookingKind, CookingRecipe, CraftingKind, CraftingRecipe, compost_chance,
};

pub(crate) fn crafting() -> View<CraftingRoot> {
    if let Some(views) = current().recipes {
        return views.crafting;
    }
    static CRAFTING: OnceLock<View<CraftingRoot>> = OnceLock::new();
    *CRAFTING.get_or_init(|| {
        let root = content();
        root.image().section(root.recipes.crafting)
    })
}

pub(crate) fn cooking() -> View<CookingRoot> {
    if let Some(views) = current().recipes {
        return views.cooking;
    }
    stock_cooking()
}

fn stock_cooking() -> View<CookingRoot> {
    static COOKING: OnceLock<View<CookingRoot>> = OnceLock::new();
    *COOKING.get_or_init(|| {
        let root = content();
        root.image().section(root.recipes.cooking)
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn replaced_cooking(wanted: impl Fn(&View<CookingRoot>) -> bool) -> View<CookingRoot> {
    crate::reload::replaced_cooking(wanted).unwrap_or_else(stock_cooking)
}

/// Nothing is replaced without packs.
#[cfg(target_arch = "wasm32")]
fn replaced_cooking(_: impl Fn(&View<CookingRoot>) -> bool) -> View<CookingRoot> {
    stock_cooking()
}

/// One slot of a crafting recipe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ingredient {
    Empty,
    Item(ItemId),
    Items(&'static [ItemId]),
    /// An item tag, such as `#minecraft:planks`.
    Tag(crate::TagKey),
}

impl Ingredient {
    /// Whether `item` satisfies this ingredient. `None` represents an empty
    /// slot in the crafting grid.
    pub fn matches(self, item: Option<ItemId>) -> bool {
        match (self, item) {
            (Self::Empty, None) => true,
            (Self::Item(expected), Some(actual)) => expected == actual,
            (Self::Items(expected), Some(actual)) => expected.contains(&actual),
            (Self::Tag(tag), Some(actual)) => tag.contains(actual.0),
            _ => false,
        }
    }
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

    fn matches(&self, image: &'static Image, recipe: &CraftingRecipe) -> bool {
        let items = &self.items[..self.count];
        match recipe.kind() {
            CraftingKind::Shaped => {
                if usize::from(recipe.width) != self.bw || recipe.pattern.len() != self.bw * self.bh
                {
                    return false;
                }
                let pattern = image.slice(recipe.pattern);
                self.match_shaped(image, pattern, false)
                    || (self.bw > 1 && self.match_shaped(image, pattern, true))
            }
            CraftingKind::Shapeless => {
                recipe.pattern.len() == items.len()
                    && match_shapeless(image, items, image.slice(recipe.pattern))
            }
            _ => true,
        }
    }

    fn match_shaped(
        &self,
        image: &'static Image,
        pattern: &[IngredientRecord],
        mirrored: bool,
    ) -> bool {
        for r in 0..self.bh {
            for c in 0..self.bw {
                let pc = if mirrored { self.bw - 1 - c } else { c };
                let item = self.grid[(self.min_r + r) * self.width + self.min_c + c];
                if !pattern[r * self.bw + pc].decode(image).matches(item) {
                    return false;
                }
            }
        }
        true
    }
}

/// Filters fixed layouts here and leaves component-dependent rules to the
/// caller. All candidates are in recipe id order, including mod recipes.
pub fn crafting_candidates(
    width: usize,
    height: usize,
    grid: &[Option<ItemId>],
) -> impl Iterator<Item = &'static CraftingRecipe> + '_ {
    GridBox::new(width, height, grid)
        .into_iter()
        .flat_map(|grid| {
            let root = crafting();
            let recipes = root.slice(root.recipes);
            root.slice(root.by_slots[grid.count - 1])
                .iter()
                .map(move |&index| &recipes[usize::from(index)])
                .filter(move |recipe| grid.matches(root.image(), recipe))
        })
}

impl CraftingRecipe {
    pub fn id(&self) -> &'static str {
        crafting().str(self.id)
    }

    pub fn kind(&self) -> CraftingKind {
        bytemuck::Contiguous::from_integer(self.kind).expect("baked crafting serializer")
    }

    pub fn ingredients<const N: usize>(&self) -> [Ingredient; N] {
        let root = crafting();
        let pattern = root.slice(self.pattern);
        debug_assert_eq!(pattern.len(), N);
        std::array::from_fn(|i| pattern[i].decode(root.image()))
    }

    pub fn result_patch(&self) -> Option<&'static [u8]> {
        let index = self.patch.checked_sub(1)?;
        let root = crafting();
        Some(root.slice(root.slice(root.patches)[usize::from(index)]))
    }

    pub fn adds_material_count(&self) -> bool {
        self.add_material_count != 0
    }
}

/// Take the first free match. Only a tag or a list can have taken the
/// wrong kind of item from a later ingredient.
fn match_shapeless(
    image: &'static Image,
    items: &[ItemId],
    ingredients: &[IngredientRecord],
) -> bool {
    let mut free = (1u16 << items.len()) - 1;
    let mut flexible = false;
    'next: for record in ingredients {
        let ingredient = record.decode(image);
        let mut remaining = free;
        while remaining != 0 {
            let i = remaining.trailing_zeros() as usize;
            if ingredient.matches(Some(items[i])) {
                free &= !(1 << i);
                flexible |= matches!(ingredient, Ingredient::Tag(_) | Ingredient::Items(_));
                continue 'next;
            }
            remaining &= remaining - 1;
        }
        return flexible
            && items.iter().any(|&item| ingredient.matches(Some(item)))
            && match_overlapping(image, items, ingredients);
    }
    true
}

/// Each occupied slot stores the full set of slots its ingredient can use,
/// so moving an ingredient never needs another tag lookup.
fn match_overlapping(
    image: &'static Image,
    items: &[ItemId],
    ingredients: &[IngredientRecord],
) -> bool {
    let mut slots = [0; 9];
    let mut free = (1u16 << items.len()) - 1;
    for record in ingredients {
        let ingredient = record.decode(image);
        let mut choices = 0;
        for (i, &item) in items.iter().enumerate() {
            if ingredient.matches(Some(item)) {
                choices |= 1 << i;
            }
        }
        if choices == 0 || !assign(choices, &mut slots, &mut free, &mut 0) {
            return false;
        }
    }
    true
}

/// Prefer a free slot. Otherwise try to move its occupant, visiting each
/// slot at most once across the whole search for this ingredient.
fn assign(choices: u16, slots: &mut [u16; 9], free: &mut u16, seen: &mut u16) -> bool {
    let available = choices & *free;
    if available != 0 {
        let i = available.trailing_zeros() as usize;
        *free &= !(1 << i);
        slots[i] = choices;
        return true;
    }
    while choices & !*seen != 0 {
        let i = (choices & !*seen).trailing_zeros() as usize;
        *seen |= 1 << i;
        if assign(slots[i], slots, free, seen) {
            slots[i] = choices;
            return true;
        }
    }
    false
}

impl CookingRecipe {
    /// A furnace keeps its recipe over a reload, so this looks in the image
    /// the record came from and not in the current one.
    pub fn id(&self) -> &'static str {
        let holds = |root: &View<CookingRoot>| {
            let all = root.slice(root.recipes);
            all.as_ptr_range().contains(&std::ptr::from_ref(self))
        };
        let mut root = cooking();
        if !holds(&root) {
            root = replaced_cooking(holds);
        }
        root.str(self.id)
    }
}

pub fn find_cooking_recipe(kind: CookingKind, item: ItemId) -> Option<&'static CookingRecipe> {
    let root = cooking();
    root.slice(root.recipes).iter().find(|recipe| {
        recipe.kind == kind as u8 && recipe.ingredient.decode(root.image()).matches(Some(item))
    })
}

pub fn cooking_recipe(id: &str) -> Option<&'static CookingRecipe> {
    let root = cooking();
    let recipes = root.slice(root.recipes);
    let index = recipes
        .binary_search_by(|recipe| root.str(recipe.id).cmp(id))
        .ok()?;
    Some(&recipes[index])
}

pub fn cooking_fuel(item: ItemId, fast: bool) -> Option<(i32, f32)> {
    let root = cooking();
    let fuels = root.slice(root.fuels);
    let index = fuels.binary_search_by_key(&item, |fuel| fuel.item).ok()?;
    let mode = usize::from(fast);
    Some((i32::from(fuels[index].times[mode]), root.speeds[mode]))
}

pub fn cooking_fuel_time(id: &str, fast: bool) -> Option<i32> {
    let root = cooking();
    let providers = root.slice(root.providers);
    let index = providers
        .binary_search_by(|provider| root.str(provider.id).cmp(id))
        .ok()?;
    Some(i32::from(providers[index].times[usize::from(fast)]))
}

pub fn cooking_speed(fast: bool) -> f32 {
    cooking().speeds[usize::from(fast)]
}

/// Transient view of encoded property sets and stonecutter displays for a
/// joining client, so sending `update_recipes` does not pin the whole recipe
/// book section in memory.
pub struct WorkstationUpdate(WorkstationUpdateInner);

enum WorkstationUpdateInner {
    Borrowed(&'static [u8]),
    Section(glowberry_bake::SectionData<crate::bake::recipe_book::BookRoot>),
}

impl std::ops::Deref for WorkstationUpdate {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match &self.0 {
            WorkstationUpdateInner::Borrowed(bytes) => bytes,
            WorkstationUpdateInner::Section(data) => data.slice(data.root().stations.update),
        }
    }
}

/// Encoded property sets and stonecutter displays for the joining client.
pub fn workstation_update() -> WorkstationUpdate {
    if let Some(views) = current().recipes {
        return WorkstationUpdate(WorkstationUpdateInner::Borrowed(
            views.book.slice(views.book.stations.update),
        ));
    }
    let data = crate::bake::section_data(|root| root.recipes.book);
    WorkstationUpdate(WorkstationUpdateInner::Section(data))
}

pub fn stonecutting(item: ItemId) -> impl Iterator<Item = (ItemId, i32)> {
    let book = crate::recipe_book::book();
    let records = book.slice(book.recipes);
    book.slice(book.stations.cuts)
        .iter()
        .filter_map(move |cut| {
            let pattern = records[usize::from(cut.recipe)].pattern;
            book.slice(pattern)[0]
                .decode(book.image())
                .matches(Some(item))
                .then_some((ItemId(cut.id), i32::from(cut.count)))
        })
}

pub enum SmithingResult {
    Transform(ItemId, i32),
    Trim(u16),
}

fn smithing() -> impl Iterator<Item = ([Ingredient; 3], u16, SmithingResult)> {
    let book = crate::recipe_book::book();
    let records = book.slice(book.recipes);
    book.slice(book.stations.smithing)
        .iter()
        .map(move |output| {
            let pattern = book.slice(records[usize::from(output.recipe)].pattern);
            let inputs = std::array::from_fn(|i| pattern[i].decode(book.image()));
            let result = match output.count {
                0 => SmithingResult::Trim(output.id),
                count => SmithingResult::Transform(ItemId(output.id), i32::from(count)),
            };
            (inputs, output.recipe, result)
        })
}

/// The items each input of a smithing table takes. An open table keeps the ones
/// it opened with over a reload.
#[derive(Default)]
pub struct SmithingInputs([Vec<u16>; 3]);

impl SmithingInputs {
    pub fn current() -> Self {
        let mut inputs = Self::default();
        for (ingredients, _, _) in smithing() {
            for (items, ingredient) in inputs.0.iter_mut().zip(ingredients) {
                match ingredient {
                    Ingredient::Empty => {}
                    Ingredient::Item(item) => items.push(item.0),
                    Ingredient::Items(more) => items.extend(more.iter().map(|item| item.0)),
                    Ingredient::Tag(tag) => items.extend(tag.ids()),
                }
            }
        }
        for items in &mut inputs.0 {
            items.sort_unstable();
            items.dedup();
        }
        inputs
    }

    pub fn accept(&self, slot: usize, item: ItemId) -> bool {
        self.0[slot].binary_search(&item.0).is_ok()
    }
}

pub fn find_smithing_recipe(items: [Option<ItemId>; 3]) -> Option<(u16, SmithingResult)> {
    smithing().find_map(|(inputs, recipe, result)| {
        inputs
            .into_iter()
            .zip(items)
            .all(|(ingredient, item)| ingredient.matches(item))
            .then_some((recipe, result))
    })
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod bench;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generation::BAKED;
    use glowberry_bake::Writer;
    use serde_json::json;

    #[test]
    fn shapeless_distinct_planks_leave_one_slot_for_the_last_ingredient() {
        let image = crafting().image();
        let mut writer = Writer::new();
        let [plank, iron, oak] = ["#planks", "iron_ingot", "oak_planks"]
            .map(|name| IngredientRecord::encode(&BAKED, &mut writer, Some(&json!(name))).unwrap());
        let planks = crate::tags::item::PLANKS.ids();
        let items: [ItemId; 9] = std::array::from_fn(|i| ItemId(planks[i]));
        let mut pattern = [plank; 9];
        pattern[8] = iron;
        assert!(!match_shapeless(image, &items, &pattern));

        // The first tag can move off the only oak slot, but two exact
        // ingredients cannot both take it.
        pattern[8] = oak;
        assert!(match_shapeless(image, &items, &pattern));
        pattern[7] = oak;
        assert!(!match_shapeless(image, &items, &pattern));
    }

    #[test]
    fn shapeless_bamboo_block_needs_all_nine_copies() {
        let mut grid = [ItemId::from_name("bamboo"); 9];
        let matches = |grid: &[_]| {
            crafting_candidates(3, 3, grid).any(|recipe| recipe.id() == "minecraft:bamboo_block")
        };
        assert!(matches(&grid));
        for slot in [4, 8] {
            grid[slot] = ItemId::from_name("dirt");
            assert!(!matches(&grid));
        }
    }

    #[test]
    fn shapeless_overlapping_tags_match_exhaustive_assignments() {
        let image = crafting().image();
        let mut writer = Writer::new();
        let pattern = ["#logs", "#oak_logs", "oak_log"]
            .map(|name| IngredientRecord::encode(&BAKED, &mut writer, Some(&json!(name))).unwrap());
        let ingredients = pattern.map(|record| record.decode(image));
        let choices = ["oak_log", "oak_wood", "birch_log", "dirt"]
            .map(|name| ItemId::from_name(name).unwrap());
        for a in choices {
            for b in choices {
                for c in choices {
                    let expected = [
                        [a, b, c],
                        [a, c, b],
                        [b, a, c],
                        [b, c, a],
                        [c, a, b],
                        [c, b, a],
                    ]
                    .into_iter()
                    .any(|order| {
                        ingredients
                            .iter()
                            .zip(order)
                            .all(|(ing, item)| ing.matches(Some(item)))
                    });
                    let items = [a, b, c];
                    assert_eq!(
                        match_shapeless(image, &items, &pattern),
                        expected,
                        "{items:?}"
                    );
                }
            }
        }
    }
}
