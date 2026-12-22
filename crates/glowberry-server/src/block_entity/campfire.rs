//! Four independent recipes. Vanilla keeps the completed timers even after
//! the food drops, until the next item takes the slot or the fire cools.

use glowberry_data::recipes::{CookingKind, CookingRecipe, find_cooking_recipe};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::item::{ItemStack, public_data};

use super::{load_items, save_items};

pub const ID: &str = "minecraft:campfire";

#[derive(Clone, Debug, Default)]
pub struct Campfire {
    pub items: [ItemStack; 4],
    elapsed: [i32; 4],
    total: [i32; 4],
    pub(crate) extra: Compound,
}

impl Campfire {
    pub fn load(mut data: Compound) -> Self {
        let mut fire = Self::default();
        load_items(data.remove("Items"), &mut fire.items);
        for (key, values) in [
            ("CookingTimes", &mut fire.elapsed),
            ("CookingTotalTimes", &mut fire.total),
        ] {
            if let Some(Tag::IntArray(times)) = data.remove(key) {
                for (slot, &time) in values.iter_mut().zip(&times) {
                    *slot = time.max(0);
                }
            }
        }
        for key in ["id", "x", "y", "z", "keepPacked"] {
            data.remove(key);
        }
        fire.extra = data;
        fire
    }

    pub fn save(&self, mut data: Compound) -> Compound {
        data.insert("components", Compound::new());
        for (key, value) in self.extra.iter() {
            data.insert(key, value.clone());
        }
        data.insert("CookingTimes", Tag::int_array(self.elapsed));
        data.insert("CookingTotalTimes", Tag::int_array(self.total));
        self.write_items(&mut data);
        data
    }

    fn write_items(&self, data: &mut Compound) {
        save_items(data, &self.items);
        if !data.contains("Items") {
            data.insert("Items", Tag::list(Vec::new()));
        }
    }

    pub fn update(&self) -> Tag {
        let mut data = Compound::new();
        self.write_items(&mut data);
        public_data(data)
    }

    pub fn insert(&mut self, slot: usize, stack: &ItemStack, recipe: &CookingRecipe) {
        self.items[slot] = stack.with_count(1);
        self.elapsed[slot] = 0;
        self.total[slot] = recipe.ticks;
    }

    pub fn active(&self, lit: bool) -> bool {
        if lit {
            self.items.iter().any(|item| !item.is_empty())
        } else {
            self.elapsed.iter().any(|&time| time > 0)
        }
    }

    pub fn tick(&mut self, lit: bool) -> [ItemStack; 4] {
        std::array::from_fn(|slot| {
            let time = &mut self.elapsed[slot];
            let stack = &mut self.items[slot];
            if !lit {
                *time = (*time - 2).clamp(0, self.total[slot]);
            } else if !stack.is_empty() {
                *time = time.saturating_add(1);
                if *time >= self.total[slot] {
                    let input = std::mem::take(stack);
                    return match find_cooking_recipe(CookingKind::Campfire, input.item()) {
                        Some(recipe) => ItemStack::new(recipe.result, recipe.count.into(), None),
                        None => input,
                    };
                }
            }
            ItemStack::EMPTY
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glowberry_data::ItemId;

    #[test]
    fn cooled_food_finishes_in_its_saved_slot_and_only_items_go_to_the_client() {
        let mut fire = Campfire::default();
        let ingredients = [
            ("mutton", "minecraft:cooked_mutton"),
            ("rabbit", "minecraft:cooked_rabbit"),
            ("kelp", "minecraft:dried_kelp"),
        ]
        .into_iter()
        .enumerate();
        for (slot, (name, _)) in ingredients.clone() {
            let item = ItemId::from_name(name).unwrap();
            let recipe = find_cooking_recipe(CookingKind::Campfire, item).unwrap();
            fire.insert(slot + 1, &ItemStack::new(item, 8, None), recipe);
        }
        for _ in 0..599 {
            assert!(fire.tick(true).iter().all(ItemStack::is_empty));
        }
        fire.tick(false);
        let saved = fire.save(Compound::new());
        let update = fire.update();
        let client = update.as_compound().unwrap();
        assert_eq!(client.list("Items"), saved.list("Items"));
        assert!(!client.contains("CookingTimes"));
        let mut loaded = Campfire::load(saved);
        for _ in 0..2 {
            assert!(loaded.tick(true).iter().all(ItemStack::is_empty));
        }
        let drops = loaded.tick(true);
        assert!(drops[0].is_empty());
        for (slot, (_, output)) in ingredients {
            assert_eq!(drops[slot + 1].item().name(), output);
            assert_eq!(drops[slot + 1].count(), 1);
        }
        assert!(!loaded.active(true));
    }
}
