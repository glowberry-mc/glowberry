//! The recipe book: every recipe a player can learn, its book entries
//! already encoded for `recipe_book_add`, how the book places it, and what
//! unlocks it, from vanilla's recipes and its `recipes/*` advancements. The
//! encoded entries are in the data image; the rest is static.
//!
//! A recipe's index in [`BOOK_RECIPES`] is how players' books refer to it.
//! A display id is an index in the image's displays; the client echoes it
//! back.

use crate::{ItemId, recipes::Ingredient};

include!(concat!(env!("OUT_DIR"), "/recipe_book.rs"));

/// The recipe book screen that can place a recipe.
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

#[derive(Debug)]
pub struct BookRecipe {
    pub id: &'static str,
    /// First display id and how many displays follow it. Most recipes have
    /// one; a transmute with a range of materials has one per count.
    pub displays: (u16, u8),
    /// Whether unlocking it shows a toast.
    pub notify: bool,
    pub menu: BookMenu,
    /// Width and height for shaped recipes. Others fill the grid row by row.
    pub shape: Option<(u8, u8)>,
    /// Where each ingredient goes: one entry per cell for shaped recipes,
    /// with `Ingredient::Empty` for a gap, else the ingredients in order.
    pub pattern: &'static [Ingredient],
}

impl BookRecipe {
    /// The ingredients to gather, gaps left out.
    pub fn ingredients(&self) -> impl Iterator<Item = Ingredient> + Clone {
        self.pattern
            .iter()
            .copied()
            .filter(|i| *i != Ingredient::Empty)
    }

    pub fn display_ids(&self) -> std::ops::Range<u16> {
        self.displays.0..self.displays.0 + u16::from(self.displays.1)
    }
}

pub use crate::bake::BookDisplay;

impl BookDisplay {
    pub fn get(id: i32) -> Option<&'static Self> {
        let content = crate::bake::content();
        content
            .slice(content.book_displays)
            .get(usize::try_from(id).ok()?)
    }

    /// The encoded recipe book entry. `recipe_book_add` appends a flags byte.
    pub fn entry(&self) -> &'static [u8] {
        crate::bake::content().slice(self.entry)
    }

    /// The encoded display sent by `place_ghost_recipe`.
    pub fn display(&self) -> &'static [u8] {
        crate::bake::content().slice(self.display)
    }
}

/// The index of a recipe in [`BOOK_RECIPES`], if it can be learnt.
pub fn book_recipe(id: &str) -> Option<u16> {
    BOOK_RECIPES
        .binary_search_by(|recipe| recipe.id.cmp(id))
        .ok()
        .map(|index| index as u16)
}

/// Whether `id` names any recipe, learnable or not.
pub fn recipe_exists(id: &str) -> bool {
    book_recipe(id).is_some() || OTHER_RECIPES.binary_search(&id).is_ok()
}

/// How many recipes there are in all, as `/recipe give @s *` counts them.
pub fn recipe_count() -> usize {
    BOOK_RECIPES.len() + OTHER_RECIPES.len()
}

/// Recipes that having `item` in the inventory unlocks.
pub fn unlocked_by_item(item: ItemId) -> &'static [u16] {
    let item = usize::from(item.0);
    match (UNLOCK_STARTS.get(item), UNLOCK_STARTS.get(item + 1)) {
        (Some(&start), Some(&end)) => &UNLOCKS_BY_ITEM[start as usize..end as usize],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn displays_and_recipes_point_at_each_other() {
        for (index, recipe) in BOOK_RECIPES.iter().enumerate() {
            assert!(recipe.displays.1 > 0, "{} has no display", recipe.id);
            for id in recipe.display_ids() {
                let display = BookDisplay::get(i32::from(id)).unwrap();
                assert_eq!(display.recipe as usize, index);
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
        assert_eq!(UNLOCK_ON_TICK, &[table]);
        assert_eq!(UNLOCK_IN_WATER.len(), 11);
        let chest = book_recipe("minecraft:chest").unwrap();
        assert_eq!(UNLOCK_WITH_OCCUPIED, &[(10, chest)]);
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
        let recipe = &BOOK_RECIPES[usize::from(book_recipe("minecraft:oak_planks").unwrap())];
        let id = recipe.displays.0;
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
        let maps = &BOOK_RECIPES[usize::from(book_recipe("minecraft:map_cloning").unwrap())];
        assert_eq!(maps.displays.1, 8);
        assert_eq!(maps.ingredients().count(), 9);
        let bundle = &BOOK_RECIPES[usize::from(book_recipe("minecraft:red_bundle").unwrap())];
        assert_eq!(bundle.displays.1, 1);
    }
}
