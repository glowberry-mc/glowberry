//! Recipes a player can learn, their encoded book entries, placement
//! patterns and unlock triggers. Recipe indices refer to the sorted book;
//! display ids are separate and the client echoes them back.

use std::{ops::Range, sync::OnceLock};

use glowberry_bake::View;

use crate::{
    ItemId,
    bake::{
        content,
        recipe_book::{BookRecord, BookRoot},
    },
    recipes::Ingredient,
};

pub use crate::bake::recipe_book::BookDisplay;

fn book() -> View<BookRoot> {
    static BOOK: OnceLock<View<BookRoot>> = OnceLock::new();
    *BOOK.get_or_init(|| {
        let root = content();
        root.image().section(root.book)
    })
}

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

#[derive(Clone, Copy, Debug)]
pub struct BookRecipe(View<BookRecord>);

impl BookRecipe {
    pub fn id(&self) -> &'static str {
        self.0.str(self.0.id)
    }

    pub fn menu(&self) -> BookMenu {
        match self.0.menu {
            n if n == BookMenu::Crafting as u8 => BookMenu::Crafting,
            n if n == BookMenu::Furnace as u8 => BookMenu::Furnace,
            n if n == BookMenu::BlastFurnace as u8 => BookMenu::BlastFurnace,
            n if n == BookMenu::Smoker as u8 => BookMenu::Smoker,
            _ => BookMenu::None,
        }
    }

    pub fn notify(&self) -> bool {
        self.0.notify != 0
    }

    /// Width and height for shaped recipes. Others fill the grid row by row.
    pub fn shape(&self) -> Option<(u8, u8)> {
        (self.0.width != 0).then_some((self.0.width, self.0.height))
    }

    /// One entry per cell for shaped recipes, with `Ingredient::Empty`
    /// for a gap. Other recipes list their ingredients in order.
    pub fn pattern(&self) -> impl ExactSizeIterator<Item = Ingredient> + Clone {
        let view = self.0;
        view.slice(view.pattern)
            .iter()
            .map(move |cell| cell.decode(view.image()))
    }

    pub fn ingredients(&self) -> impl Iterator<Item = Ingredient> + Clone {
        self.pattern().filter(|i| *i != Ingredient::Empty)
    }

    pub fn display_ids(&self) -> Range<u16> {
        let start = self.0.first_display;
        start..start + u16::from(self.0.display_count)
    }
}

impl BookDisplay {
    pub fn get(id: i32) -> Option<&'static Self> {
        let book = book();
        book.slice(book.displays).get(usize::try_from(id).ok()?)
    }

    /// The encoded recipe book entry. `recipe_book_add` appends a flags byte.
    pub fn entry(&self) -> &'static [u8] {
        book().slice(self.entry)
    }

    /// The encoded display sent by `place_ghost_recipe`.
    pub fn display(&self) -> &'static [u8] {
        book().slice(self.display)
    }
}

pub fn book_recipe_at(index: u16) -> BookRecipe {
    let book = book();
    BookRecipe(
        book.image()
            .view(&book.slice(book.recipes)[usize::from(index)]),
    )
}

pub fn book_recipe_ids() -> impl ExactSizeIterator<Item = &'static str> {
    let book = book();
    book.slice(book.recipes)
        .iter()
        .map(move |recipe| book.str(recipe.id))
}

/// The index of a learnable recipe.
pub fn book_recipe(id: &str) -> Option<u16> {
    let book = book();
    book.slice(book.recipes)
        .binary_search_by(|recipe| book.str(recipe.id).cmp(id))
        .ok()
        .map(|index| index as u16)
}

/// Whether `id` names any recipe, learnable or not.
pub fn recipe_exists(id: &str) -> bool {
    let book = book();
    book_recipe(id).is_some()
        || book
            .slice(book.other)
            .binary_search_by(|&name| book.str(name).cmp(id))
            .is_ok()
}

pub fn learnable_recipe_count() -> u16 {
    book().recipes.len() as u16
}

/// How many recipes there are in all, as `/recipe give @s *` counts them.
pub fn recipe_count() -> usize {
    let book = book();
    book.recipes.len() + book.other.len()
}

/// Recipes that having `item` in the inventory unlocks.
pub fn unlocked_by_item(item: ItemId) -> &'static [u16] {
    let book = book();
    let item = usize::from(item.0);
    let starts = book.slice(book.unlocks.starts);
    match starts.get(item..=item + 1) {
        Some(&[start, end]) => &book.slice(book.unlocks.by_item)[start as usize..end as usize],
        _ => &[],
    }
}

pub fn unlocked_on_tick() -> &'static [u16] {
    let book = book();
    book.slice(book.unlocks.on_tick)
}

pub fn unlocked_in_water() -> &'static [u16] {
    let book = book();
    book.slice(book.unlocks.in_water)
}

pub fn unlocked_with_occupied() -> impl Iterator<Item = (u8, u16)> {
    let book = book();
    book.slice(book.unlocks.occupied)
        .iter()
        .map(|trigger| (trigger.min, trigger.recipe))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn displays_and_recipes_point_at_each_other() {
        for index in 0..learnable_recipe_count() {
            let recipe = book_recipe_at(index);
            assert!(
                !recipe.display_ids().is_empty(),
                "{} has no display",
                recipe.id()
            );
            for id in recipe.display_ids() {
                let display = BookDisplay::get(i32::from(id)).unwrap();
                assert_eq!(display.recipe, index);
            }
        }
        // Each entry opens with its own display id, a one-byte varint here.
        assert_eq!(BookDisplay::get(5).unwrap().entry()[0], 5);
    }

    #[test]
    fn unlocks_follow_the_recipe_advancements() {
        let oak_log = ItemId::from_name("minecraft:oak_log").unwrap();
        let planks = book_recipe("minecraft:oak_planks").unwrap();
        assert!(unlocked_by_item(oak_log).contains(&planks));
        let table = book_recipe("minecraft:crafting_table").unwrap();
        assert_eq!(unlocked_on_tick(), &[table]);
        assert_eq!(unlocked_in_water().len(), 11);
        let chest = book_recipe("minecraft:chest").unwrap();
        assert_eq!(unlocked_with_occupied().collect::<Vec<_>>(), [(10, chest)]);
        // Special recipes never go in a book.
        assert_eq!(book_recipe("minecraft:repair_item"), None);
        assert_eq!(book_recipe("minecraft:firework_rocket"), None);
        assert!(recipe_exists("minecraft:repair_item"));
        assert!(recipe_exists("minecraft:brewing/potion_water_nether_wart"));
        assert!(!recipe_exists("minecraft:nothing"));
    }

    fn varint(out: &mut Vec<u8>, mut value: u32) {
        while value >= 0x80 {
            out.push(value as u8 | 0x80);
            value >>= 7;
        }
        out.push(value as u8);
    }

    fn string(out: &mut Vec<u8>, text: &str) {
        varint(out, text.len() as u32);
        out.extend_from_slice(text.as_bytes());
    }

    fn item(name: &str) -> u32 {
        u32::from(ItemId::from_name(name).unwrap().0)
    }

    /// The oak planks book entry starts with a shapeless display. It sends
    /// the oak logs tag as an ingredient selection, four planks and a crafting table,
    /// then the group, building blocks category and the tag as a requirement.
    #[test]
    fn entries_follow_the_vanilla_wire_format() {
        let recipe = book_recipe_at(book_recipe("minecraft:oak_planks").unwrap());
        let id = recipe.display_ids().start;
        let mut display = Vec::new();
        varint(&mut display, 0); // crafting_shapeless
        varint(&mut display, 1);
        varint(&mut display, 6); // tag slot display for an ingredient selection
        varint(&mut display, 0); // a named tag
        string(&mut display, "minecraft:oak_logs");
        varint(&mut display, 5); // item_stack slot display
        varint(&mut display, item("minecraft:oak_planks"));
        varint(&mut display, 4);
        display.extend([0, 0]); // no components added or removed
        varint(&mut display, 4); // item slot display
        varint(&mut display, item("minecraft:crafting_table"));
        let entry = BookDisplay::get(i32::from(id)).unwrap();
        assert_eq!(entry.display(), display);

        let mut before = Vec::new();
        varint(&mut before, u32::from(id));
        before.extend(&display);
        let mut after = Vec::new();
        varint(&mut after, 0); // crafting_building_blocks
        after.push(1); // has requirements
        varint(&mut after, 1);
        varint(&mut after, 0); // a named tag
        string(&mut after, "minecraft:oak_logs");
        let bytes = entry.entry();
        let group = &bytes[before.len()..bytes.len() - after.len()];
        assert!(bytes.starts_with(&before) && bytes.ends_with(&after));
        // The group is an optional varint: present, so not zero.
        assert!(!group.is_empty() && group[0] != 0);
    }

    #[test]
    fn transmutes_have_a_display_per_material_count() {
        let maps = book_recipe_at(book_recipe("minecraft:map_cloning").unwrap());
        assert_eq!(maps.display_ids().len(), 8);
        assert_eq!(maps.ingredients().count(), 9);
        let bundle = book_recipe_at(book_recipe("minecraft:red_bundle").unwrap());
        assert_eq!(bundle.display_ids().len(), 1);
    }
}

#[cfg(test)]
#[path = "recipe_parity.rs"]
mod parity;
