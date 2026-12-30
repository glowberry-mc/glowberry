//! The recipe book holds known and highlighted entries and queues changes for the client.
//! Unlocks belong to the player's advancement progress.

mod place;

use bytes::Bytes;
use glowberry_anvil::player::SavedRecipeBook;
use glowberry_data::recipe_book::{book_recipe, book_recipe_at, learnable_recipe_count};
use glowberry_protocol::{
    encode,
    item::ItemStack,
    packets::inventory::{
        BOOK_HIGHLIGHT, BOOK_NOTIFY, RecipeBookAdd, RecipeBookKind, RecipeBookRemove,
        RecipeBookSettings,
    },
};
use tracing::error;

pub use place::{Grid, Placed, Pockets, place};

/// Tags and lists need the full advancement predicate after crafting.
pub(crate) fn may_match_recipe(filter: &str, id: &str) -> bool {
    filter.starts_with('#') || filter == id || id.strip_prefix("minecraft:") == Some(filter)
}

fn words() -> usize {
    usize::from(learnable_recipe_count()).div_ceil(64)
}

fn bit(bits: &[u64], index: u16) -> bool {
    bits[usize::from(index / 64)] & (1 << (index % 64)) != 0
}

fn set_bit(bits: &mut [u64], index: u16, on: bool) {
    let word = &mut bits[usize::from(index / 64)];
    if on {
        *word |= 1 << (index % 64);
    } else {
        *word &= !(1 << (index % 64));
    }
}

fn ones(bits: &[u64]) -> impl Iterator<Item = u16> + '_ {
    bits.iter().enumerate().flat_map(|(word, &value)| {
        (0..64)
            .filter(move |b| value & (1 << b) != 0)
            .map(move |b| (word * 64 + b) as u16)
    })
}

pub struct RecipeBook {
    /// Known recipes, then highlighted ones: two bitsets over the recipe book.
    bits: Box<[u64]>,
    pub settings: RecipeBookSettings,
    /// Learnt since the last flush, waiting to go out in one `recipe_book_add`.
    added: Vec<u16>,
    /// Inputs for advancement checks after a menu returns to the game.
    pub crafted: Vec<(&'static str, Box<[ItemStack]>)>,
    /// The `limited_crafting` game rule: crafting only what the book has.
    pub limited: bool,
    /// Known recipes that a reload took away, and whether each is highlighted.
    /// They are saved, and known again if a later reload brings them back.
    gone: Vec<(&'static str, bool)>,
}

/// A book's recipes by id, to carry them over a reload.
#[cfg(not(target_arch = "wasm32"))]
pub struct Loose {
    known: Vec<(&'static str, bool)>,
    added: Vec<&'static str>,
}

impl Default for RecipeBook {
    fn default() -> Self {
        Self {
            // Allocate lazily on first recipe learnt so joining players do not
            // load the baked recipe book section when they know no recipes.
            bits: Box::default(),
            settings: RecipeBookSettings::default(),
            added: Vec::new(),
            crafted: Vec::new(),
            limited: false,
            gone: Vec::new(),
        }
    }
}

impl RecipeBook {
    pub fn crafted(&mut self, id: &'static str, inputs: &[ItemStack]) {
        if glowberry_data::advancements::listeners("minecraft:recipe_crafted")
            .iter()
            .any(|l| {
                l.conditions()
                    .as_ref()
                    .and_then(|c| c.str("recipes"))
                    .is_none_or(|r| may_match_recipe(r, id))
            })
        {
            self.crafted.push((id, inputs.into()));
        }
    }

    /// The book saved in a player's file. Recipes Glowberry doesn't know are
    /// dropped with an error, as vanilla drops them.
    pub fn load(saved: Option<SavedRecipeBook>, name: &str) -> Self {
        let mut book = Self::default();
        let Some(saved) = saved else {
            return book;
        };
        for (book_type, [open, filtering]) in RecipeBookKind::ALL.into_iter().zip(saved.settings) {
            book.settings.set(book_type, open, filtering);
        }
        if saved.recipes.is_empty() && saved.highlighted.is_empty() {
            return book;
        }
        let words = book.ensure_bits();
        for (ids, offset) in [(&saved.recipes, 0), (&saved.highlighted, words)] {
            for id in ids {
                match book_recipe(id) {
                    Some(index) => set_bit(&mut book.bits[offset..], index, true),
                    None => {
                        error!(name, recipe = %id, "tried to load an unknown recipe; removed it")
                    }
                }
            }
        }
        book
    }

    /// The recipes by id, before a reload gives them new numbers.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn loosen(&self) -> Loose {
        let id = |recipe| book_recipe_at(recipe).id();
        Loose {
            known: ones(self.known_bits())
                .map(|recipe| (id(recipe), bit(self.highlight_bits(), recipe)))
                .chain(self.gone.iter().copied())
                .collect(),
            added: self.added.iter().copied().map(id).collect(),
        }
    }

    /// Takes the recipes back under the numbers in use now.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn renumber(&mut self, loose: Loose) {
        self.bits = Box::default();
        self.gone = Vec::new();
        if !loose.known.is_empty() {
            let words = self.ensure_bits();
            for (id, highlighted) in loose.known {
                let Some(recipe) = book_recipe(id) else {
                    self.gone.push((id, highlighted));
                    continue;
                };
                set_bit(&mut self.bits[..words], recipe, true);
                set_bit(&mut self.bits[words..], recipe, highlighted);
            }
        }
        self.added = loose.added.into_iter().filter_map(book_recipe).collect();
    }

    pub fn save(&self) -> SavedRecipeBook {
        let ids = |bits, gone: fn(&(&str, bool)) -> bool| {
            ones(bits)
                .map(|i| book_recipe_at(i).id())
                .chain(self.gone.iter().filter(|r| gone(r)).map(|(id, _)| *id))
                .map(str::to_owned)
                .collect()
        };
        SavedRecipeBook {
            recipes: ids(self.known_bits(), |_| true),
            highlighted: ids(self.highlight_bits(), |(_, highlighted)| *highlighted),
            settings: RecipeBookKind::ALL
                .map(|book| [self.settings.open(book), self.settings.filtering(book)]),
        }
    }

    fn ensure_bits(&mut self) -> usize {
        if self.bits.is_empty() {
            let count = words();
            self.bits = vec![0; count * 2].into_boxed_slice();
            count
        } else {
            self.bits.len() / 2
        }
    }

    fn known_bits(&self) -> &[u64] {
        &self.bits[..self.bits.len() / 2]
    }

    fn highlight_bits(&self) -> &[u64] {
        &self.bits[self.bits.len() / 2..]
    }

    pub fn knows(&self, recipe: u16) -> bool {
        !self.bits.is_empty() && bit(self.known_bits(), recipe)
    }

    /// Whether limited crafting hides the result of recipe `id`.
    pub fn hides(&self, id: &str) -> bool {
        self.limited && book_recipe(id).is_some_and(|recipe| !self.knows(recipe))
    }

    pub fn pending(&self) -> &[u16] {
        &self.added
    }

    /// Learns a recipe, as crafting it, its unlock or `/recipe give` does.
    /// Returns how many book entries that added.
    pub fn award(&mut self, recipe: u16) -> usize {
        if self.knows(recipe) {
            return 0;
        }
        let words = self.ensure_bits();
        set_bit(&mut self.bits[..words], recipe, true);
        set_bit(&mut self.bits[words..], recipe, true);
        self.added.push(recipe);
        book_recipe_at(recipe).display_ids().len()
    }

    /// Forgets a recipe, as `/recipe take` does. Returns its display ids
    /// for `recipe_book_remove`, empty if it wasn't known.
    pub fn take(&mut self, recipe: u16) -> std::ops::Range<u16> {
        if !self.knows(recipe) {
            return 0..0;
        }
        let words = self.bits.len() / 2;
        set_bit(&mut self.bits[..words], recipe, false);
        set_bit(&mut self.bits[words..], recipe, false);
        self.added.retain(|&r| r != recipe);
        book_recipe_at(recipe).display_ids()
    }

    /// The player looked at a highlighted entry.
    pub fn seen(&mut self, recipe: u16) {
        if self.bits.is_empty() {
            return;
        }
        let words = self.bits.len() / 2;
        set_bit(&mut self.bits[words..], recipe, false);
    }

    /// The join sync: settings, then every known entry, replacing whatever
    /// the client had. Nothing is announced as new.
    pub fn send_all(&self, send: &mut impl FnMut(Bytes)) {
        send(encode(&self.settings));
        let entries: Vec<(u16, u8)> = ones(self.known_bits())
            .flat_map(|recipe| {
                let flags = if bit(self.highlight_bits(), recipe) {
                    BOOK_HIGHLIGHT
                } else {
                    0
                };
                book_recipe_at(recipe)
                    .display_ids()
                    .map(move |display| (display, flags))
            })
            .collect();
        send(encode(&RecipeBookAdd {
            entries: &entries,
            replace: true,
        }));
    }

    /// Sends what was learnt since the last flush, with a toast for recipes
    /// that show one.
    pub fn flush(&mut self, send: &mut impl FnMut(Bytes)) {
        if self.added.is_empty() {
            return;
        }
        let entries: Vec<(u16, u8)> = self
            .added
            .drain(..)
            .flat_map(|recipe| {
                let recipe = book_recipe_at(recipe);
                let flags = BOOK_HIGHLIGHT | if recipe.notify() { BOOK_NOTIFY } else { 0 };
                recipe.display_ids().map(move |display| (display, flags))
            })
            .collect();
        if self.added.capacity() > 64 {
            self.added = Vec::new();
        }
        send(encode(&RecipeBookAdd {
            entries: &entries,
            replace: false,
        }));
    }

    /// Sends `recipe_book_remove` for display ids that were taken away.
    pub fn send_removed(displays: &[u16], send: &mut impl FnMut(Bytes)) {
        if !displays.is_empty() {
            send(encode(&RecipeBookRemove(displays)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recipe(id: &str) -> u16 {
        book_recipe(id).unwrap()
    }

    #[test]
    fn saves_and_loads_vanilla_ids_and_flags() {
        let mut book = RecipeBook::default();
        book.award(recipe("minecraft:oak_planks"));
        book.award(recipe("minecraft:stick"));
        book.seen(recipe("minecraft:stick"));
        book.settings.set(RecipeBookKind::Furnace, true, true);
        let saved = book.save();
        assert_eq!(saved.recipes, ["minecraft:oak_planks", "minecraft:stick"]);
        assert_eq!(saved.highlighted, ["minecraft:oak_planks"]);
        assert_eq!(saved.settings[1], [true, true]);
        let mut with_unknown = saved.clone();
        with_unknown.recipes.push("modded:thing".into());
        let loaded = RecipeBook::load(Some(with_unknown), "test");
        assert_eq!(loaded.save(), saved);
    }
}
