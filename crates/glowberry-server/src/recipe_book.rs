//! A player's recipe book: which recipes they have learnt, which the book
//! still shows as new, how each book screen was left, and the unlocks that
//! vanilla drives through its `recipes/*` advancements.
//!
//! Those advancements each reward one recipe and complete on any one of
//! their criteria: an item in the inventory, ten occupied slots, standing in
//! water, the first tick, or learning the recipe some other way. Glowberry has
//! no advancements, so this checks the same triggers itself. A recipe taken
//! with `/recipe take` stays taken because its advancement stays done; that
//! is remembered for the session only, as advancement progress isn't saved.

mod place;

use bytes::Bytes;
use glowberry_anvil::player::SavedRecipeBook;
use glowberry_data::{
    ItemId,
    recipe_book::{
        book_recipe, book_recipe_at, learnable_recipe_count, unlocked_by_item, unlocked_in_water,
        unlocked_on_tick, unlocked_with_occupied,
    },
};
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

/// Inventory slots that count for unlocks: armour, the main inventory, the
/// hotbar and the off hand (window slots 5 to 45).
pub const WATCHED_SLOTS: usize = 41;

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
    /// Recipes taken away after their unlock happened. Almost always `None`.
    taken: Option<Box<[u64]>>,
    pub settings: RecipeBookSettings,
    /// Learnt since the last flush, waiting to go out in one `recipe_book_add`.
    added: Vec<u16>,
    /// The item in each watched slot when unlocks were last checked, so only
    /// slots that changed fire, as vanilla's slot listener does.
    seen: [ItemId; WATCHED_SLOTS],
    /// The `limited_crafting` game rule: crafting only what the book has.
    pub limited: bool,
}

impl Default for RecipeBook {
    fn default() -> Self {
        Self {
            bits: vec![0; words() * 2].into_boxed_slice(),
            taken: None,
            settings: RecipeBookSettings::default(),
            added: Vec::new(),
            seen: [ItemId(0); WATCHED_SLOTS],
            limited: false,
        }
    }
}

impl RecipeBook {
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
        let words = words();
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

    pub fn save(&self) -> SavedRecipeBook {
        let ids = |bits| {
            ones(bits)
                .map(|i| book_recipe_at(i).id().to_owned())
                .collect()
        };
        SavedRecipeBook {
            recipes: ids(self.known_bits()),
            highlighted: ids(self.highlight_bits()),
            settings: RecipeBookKind::ALL
                .map(|book| [self.settings.open(book), self.settings.filtering(book)]),
        }
    }

    fn known_bits(&self) -> &[u64] {
        &self.bits[..words()]
    }

    fn highlight_bits(&self) -> &[u64] {
        &self.bits[words()..]
    }

    pub fn knows(&self, recipe: u16) -> bool {
        bit(self.known_bits(), recipe)
    }

    /// Whether limited crafting hides the result of recipe `id`.
    pub fn hides(&self, id: &str) -> bool {
        self.limited && book_recipe(id).is_some_and(|recipe| !self.knows(recipe))
    }

    /// Whether the recipe's unlock has already happened.
    fn unlocked(&self, recipe: u16) -> bool {
        self.knows(recipe)
            || self
                .taken
                .as_deref()
                .is_some_and(|taken| bit(taken, recipe))
    }

    /// Learns a recipe, as crafting it, its unlock or `/recipe give` does.
    /// Returns how many book entries that added.
    pub fn award(&mut self, recipe: u16) -> usize {
        if let Some(taken) = self.taken.as_deref_mut() {
            set_bit(taken, recipe, false);
        }
        if self.knows(recipe) {
            return 0;
        }
        let words = words();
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
        let words = words();
        set_bit(&mut self.bits[..words], recipe, false);
        set_bit(&mut self.bits[words..], recipe, false);
        let taken = self
            .taken
            .get_or_insert_with(|| vec![0; words].into_boxed_slice());
        set_bit(taken, recipe, true);
        self.added.retain(|&r| r != recipe);
        book_recipe_at(recipe).display_ids()
    }

    /// The player looked at a highlighted entry.
    pub fn seen(&mut self, recipe: u16) {
        let words = words();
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
        send(encode(&RecipeBookAdd {
            entries: &entries,
            replace: false,
        }));
    }

    /// Unlocks from what entered the inventory: `slots` are window slots 5
    /// to 45. Only slots whose item changed since the last check count.
    pub fn check_inventory(&mut self, slots: &[ItemStack]) {
        debug_assert_eq!(slots.len(), WATCHED_SLOTS);
        let mut changed = false;
        for (slot, stack) in slots.iter().enumerate() {
            let item = if stack.is_empty() {
                ItemId(0)
            } else {
                stack.item()
            };
            if std::mem::replace(&mut self.seen[slot], item) == item {
                continue;
            }
            changed = true;
            if item.0 == 0 {
                continue;
            }
            for &recipe in unlocked_by_item(item) {
                if !self.unlocked(recipe) {
                    self.award(recipe);
                }
            }
        }
        if changed {
            let occupied = slots.iter().filter(|stack| !stack.is_empty()).count();
            for (min, recipe) in unlocked_with_occupied() {
                if occupied >= usize::from(min) && !self.unlocked(recipe) {
                    self.award(recipe);
                }
            }
        }
    }

    /// Unlocks checked every tick: the first tick, and touching water.
    pub fn tick(&mut self, in_water: impl FnOnce() -> bool) {
        for &recipe in unlocked_on_tick() {
            if !self.unlocked(recipe) {
                self.award(recipe);
            }
        }
        let in_water_unlocks = unlocked_in_water();
        if in_water_unlocks.iter().any(|&r| !self.unlocked(r)) && in_water() {
            for &recipe in in_water_unlocks {
                if !self.unlocked(recipe) {
                    self.award(recipe);
                }
            }
        }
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
    use glowberry_data::{packets::play::clientbound, recipe_book::BookDisplay};

    use super::*;

    fn recipe(id: &str) -> u16 {
        book_recipe(id).unwrap()
    }

    fn stack(name: &str) -> ItemStack {
        ItemStack::new(ItemId::from_name(name).unwrap(), 1, None)
    }

    fn sent(action: impl FnOnce(&mut dyn FnMut(Bytes))) -> Vec<Bytes> {
        let mut out = Vec::new();
        action(&mut |body| out.push(body));
        out
    }

    #[test]
    fn a_log_unlocks_its_planks_with_a_toast() {
        let mut book = RecipeBook::default();
        let mut slots = vec![ItemStack::EMPTY; WATCHED_SLOTS];
        slots[31] = stack("minecraft:oak_log");
        book.check_inventory(&slots);
        let planks = recipe("minecraft:oak_planks");
        assert!(book.knows(planks));
        let packets = sent(|send| book.flush(&mut |b| send(b)));
        let [packet] = &packets[..] else {
            panic!("one recipe_book_add");
        };
        // The packet id fits in one varint byte.
        assert_eq!(i32::from(packet[0]), clientbound::RECIPE_BOOK_ADD);
        let body = &packet[1..];
        let display = BookDisplay::get(i32::from(book_recipe_at(planks).display_ids().start))
            .unwrap()
            .entry();
        let at = body
            .windows(display.len())
            .position(|w| w == display)
            .expect("the planks entry");
        // Notification and highlight, then `replace` is false at the very end.
        assert_eq!(body[at + display.len()], BOOK_NOTIFY | BOOK_HIGHLIGHT);
        assert_eq!(body.last(), Some(&0));
        // Nothing changed, so nothing new fires.
        book.check_inventory(&slots);
        assert!(sent(|send| book.flush(&mut |b| send(b))).is_empty());
    }

    #[test]
    fn the_crafting_table_comes_first_and_without_a_toast() {
        let mut book = RecipeBook::default();
        book.tick(|| false);
        let table = recipe("minecraft:crafting_table");
        assert!(book.knows(table));
        assert!(!book_recipe_at(table).notify());
    }

    #[test]
    fn taken_recipes_stay_taken_until_given_back() {
        let mut book = RecipeBook::default();
        let mut slots = vec![ItemStack::EMPTY; WATCHED_SLOTS];
        slots[0] = stack("minecraft:oak_log");
        book.check_inventory(&slots);
        let planks = recipe("minecraft:oak_planks");
        assert_eq!(book.take(planks), book_recipe_at(planks).display_ids());
        // The unlock already happened: moving the log about doesn't redo it.
        slots.swap(0, 1);
        book.check_inventory(&slots);
        assert!(!book.knows(planks));
        assert_eq!(book.award(planks), 1);
        assert!(book.knows(planks));
    }

    #[test]
    fn ten_full_slots_unlock_the_chest() {
        let mut book = RecipeBook::default();
        let mut slots = vec![ItemStack::EMPTY; WATCHED_SLOTS];
        for slot in &mut slots[..9] {
            *slot = stack("minecraft:dirt");
        }
        book.check_inventory(&slots);
        let chest = recipe("minecraft:chest");
        assert!(!book.knows(chest));
        slots[9] = stack("minecraft:dirt");
        book.check_inventory(&slots);
        assert!(book.knows(chest));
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
