use std::sync::LazyLock;

use glowberry_data::{ItemId, tags};
use glowberry_nbt::Tag;
use glowberry_protocol::item::{Component, ComponentType, ComponentValue, ItemStack};

use super::Profession;

use crate::inventory::{max_size, same_kind, take};

pub const MEAL: i32 = 12;
const SLOTS: usize = 8;
static FOOD: LazyLock<ComponentType> = LazyLock::new(|| {
    ComponentType::from_name("minecraft:villager_food").expect("villager food component")
});
static WHEAT: LazyLock<ItemId> =
    LazyLock::new(|| ItemId::from_name("minecraft:wheat").expect("vanilla wheat"));

/// Villagers which have never picked up an item need no backing slots.
#[derive(Clone, Default)]
pub struct Inventory(Option<Box<[ItemStack; SLOTS]>>);

impl Inventory {
    pub(crate) fn slots(&self) -> &[ItemStack; SLOTS] {
        static EMPTY: [ItemStack; SLOTS] = [const { ItemStack::EMPTY }; SLOTS];
        self.0.as_deref().unwrap_or(&EMPTY)
    }
    pub(super) fn read(value: &Tag) -> Option<Self> {
        let mut inventory = Self::default();
        for entry in value.as_list()? {
            let saved = entry.as_compound()?;
            let stack = ItemStack::from_nbt(saved).ok()?;
            // Leave entries with unrecognised fields in the mob's extra NBT.
            let mut written = stack.to_nbt(|_| {})?;
            if saved.get("count").is_none() {
                written.remove("count");
            }
            if written != *saved || !inventory.add(stack).is_empty() {
                return None;
            }
        }
        Some(inventory)
    }

    pub(super) fn write(&self) -> Tag {
        Tag::list(
            self.0
                .iter()
                .flat_map(|slots| slots.iter())
                .filter_map(|stack| stack.to_nbt(|_| {}).map(Tag::compound))
                .collect::<Vec<_>>(),
        )
    }

    pub fn wants(&self, stack: &ItemStack, profession: &Profession) -> bool {
        let item = stack.item();
        !stack.is_empty()
            && (nutrition(stack).is_some()
                || tags::item::VILLAGER_PICKS_UP.contains(item.0)
                || profession.requested_items.contains(&item.name()))
            && self.0.as_ref().is_none_or(|slots| {
                slots.iter().any(|slot| {
                    slot.is_empty() || (same_kind(slot, stack) && slot.count() < max_size(slot))
                })
            })
    }

    /// Adds as much as fits, returning the remainder of the dropped stack.
    pub fn add(&mut self, mut stack: ItemStack) -> ItemStack {
        let slots = self
            .0
            .get_or_insert_with(|| Box::new([const { ItemStack::EMPTY }; SLOTS]));
        for slot in slots.iter_mut().filter(|slot| !slot.is_empty()) {
            if same_kind(slot, &stack) {
                let moved = take(&mut stack, (max_size(slot) - slot.count()).max(0));
                *slot = slot.with_count(slot.count() + moved.count());
            }
            if stack.is_empty() {
                return stack;
            }
        }
        for slot in slots.iter_mut().filter(|slot| slot.is_empty()) {
            let limit = max_size(&stack);
            *slot = take(&mut stack, limit);
            if stack.is_empty() {
                break;
            }
        }
        stack
    }

    pub(crate) fn store_equipment(&mut self, index: u8, stack: ItemStack) {
        self.0.get_or_insert_with(Default::default)[usize::from(index)] = stack;
    }

    pub fn slots_mut(&mut self) -> &mut [ItemStack] {
        self.0
            .as_mut()
            .map_or(&mut [], |slots| slots.as_mut_slice())
    }

    /// A visit to the composter turns up to nine wheat into bread.
    pub fn bake_bread(&mut self) -> ItemStack {
        let bread = ItemId::from_name("bread").unwrap();
        let slots = self.slots_mut();
        let count = |item| {
            slots
                .iter()
                .filter(|s| s.item() == item)
                .map(ItemStack::count)
                .sum::<i32>()
        };
        let loaves = (count(*WHEAT) / 3).min(3);
        if loaves == 0 || count(bread) > 36 {
            return ItemStack::EMPTY;
        }
        let mut left = loaves * 3;
        for slot in slots.iter_mut().filter(|s| s.item() == *WHEAT) {
            left -= take(slot, left).count();
            if left == 0 {
                break;
            }
        }
        self.add(ItemStack::new(bread, loaves, None))
    }

    pub fn food_points(&self) -> i32 {
        self.0
            .iter()
            .flat_map(|slots| slots.iter())
            .filter_map(|stack| nutrition(stack).map(|value| value.saturating_mul(stack.count())))
            .fold(0, i32::saturating_add)
    }

    pub fn eat_meal(&mut self, mut points: i32) -> i32 {
        if let Some(slots) = &mut self.0 {
            for slot in slots.iter_mut() {
                if points >= MEAL {
                    break;
                }
                if let Some(value) = nutrition(slot) {
                    let count = if value == 0 {
                        slot.count()
                    } else {
                        ((MEAL.saturating_sub(points) - 1) / value + 1).min(slot.count())
                    };
                    take(slot, count);
                    points = points.saturating_add(count.saturating_mul(value));
                }
            }
        }
        // Keep the excess from the final bite.
        points - MEAL
    }

    /// A villager shares half a large stack, or what it holds above 24.
    pub fn share(
        &mut self,
        target_food: i32,
        profession: &Profession,
        recipient: &Profession,
    ) -> [ItemStack; 3] {
        let share_food =
            self.food_points() >= 2 * MEAL && (profession.shares_wheat || target_food < MEAL);
        let Some(slots) = self.0.as_deref_mut() else {
            return [ItemStack::EMPTY; 3];
        };
        let food = if share_food {
            split(slots, |stack| nutrition(stack).is_some())
        } else {
            ItemStack::EMPTY
        };
        let wheat = if profession.shares_wheat
            && slots
                .iter()
                .filter(|slot| slot.item() == *WHEAT)
                .map(ItemStack::count)
                .sum::<i32>()
                > i32::from(WHEAT.max_stack_size()) / 2
        {
            split(slots, |stack| stack.item() == *WHEAT)
        } else {
            ItemStack::EMPTY
        };
        let supplies = if recipient.requested_items.is_empty() {
            ItemStack::EMPTY
        } else {
            split(slots, |stack| {
                let item = stack.item().name();
                recipient.requested_items.contains(&item)
                    && !profession.requested_items.contains(&item)
            })
        };
        [food, wheat, supplies]
    }
}

fn nutrition(stack: &ItemStack) -> Option<i32> {
    match stack.patch().and_then(|patch| patch.get(*FOOD)) {
        Some(Some(Component::Other(ComponentValue::VarInt(value)))) => Some(*value),
        Some(_) => None,
        None => stack.item().villager_food(),
    }
}

fn share_count(stack: &ItemStack) -> i32 {
    if stack.count() > max_size(stack) / 2 {
        stack.count() / 2
    } else {
        (stack.count() - 24).max(0)
    }
}

fn split(slots: &mut [ItemStack], matches: impl Fn(&ItemStack) -> bool) -> ItemStack {
    for slot in slots.iter_mut().filter(|slot| matches(slot)) {
        let count = share_count(slot);
        if count > 0 {
            return take(slot, count);
        }
    }
    ItemStack::EMPTY
}

#[cfg(test)]
mod tests {
    use glowberry_nbt::Compound;
    use glowberry_protocol::{Reader, item::StackCodec};

    use super::super::profession;
    use super::*;

    fn stack(name: &str, count: i32) -> ItemStack {
        ItemStack::new(ItemId::from_name(name).unwrap(), count, None)
    }

    fn custom_bread(nutrition: i32, count: i32) -> Compound {
        Compound::new()
            .with("id", "minecraft:bread")
            .with("count", count)
            .with(
                "components",
                Compound::new().with(
                    "minecraft:villager_food",
                    Compound::new().with("nutrition", nutrition),
                ),
            )
    }

    #[test]
    fn villagers_share_large_stacks_then_eat_only_a_meal() {
        let mut donor = Inventory::default();
        let mut recipient = Inventory::default();
        let bread = stack("minecraft:bread", 30);
        assert!(donor.add(bread).is_empty());
        let [food, _, _] = donor.share(
            recipient.food_points(),
            profession("minecraft:none"),
            profession("minecraft:none"),
        );
        assert_eq!(food.count(), 6);
        assert!(recipient.add(food).is_empty());
        assert_eq!(recipient.eat_meal(1), 1);
        assert_eq!(recipient.food_points(), 12);
        assert_eq!(donor.food_points(), 96);

        assert!(recipient.add(stack("minecraft:carrot", 8)).is_empty());
        assert!(recipient.add(stack("minecraft:potato", 2)).is_empty());
        assert!(recipient.add(stack("minecraft:beetroot", 2)).is_empty());
        assert_eq!(recipient.food_points(), 24);
        for seed in ["minecraft:wheat_seeds", "minecraft:beetroot_seeds"] {
            assert!(recipient.wants(&stack(seed, 1), profession("minecraft:farmer")));
        }
    }

    #[test]
    fn a_profession_picks_up_and_shares_its_configured_items() {
        let farmer = profession("minecraft:farmer");
        let recipient = Profession {
            requested_items: &["minecraft:wheat_seeds", "minecraft:string"],
            ..Profession::default()
        };
        let mut inv = Inventory::default();
        let seeds = stack("minecraft:wheat_seeds", 64);
        let string = stack("minecraft:string", 64);
        assert!(!inv.wants(&string, farmer));
        assert!(inv.wants(&string, &recipient));
        for stack in [
            seeds,
            string,
            stack("minecraft:wheat", 64),
            stack("minecraft:bread", 64),
        ] {
            assert!(inv.add(stack).is_empty());
        }

        let [food, wheat, supplies] = inv.share(12, farmer, &recipient);
        assert_eq!((food.item().name(), food.count()), ("minecraft:bread", 32));
        assert_eq!(
            (wheat.item().name(), wheat.count()),
            ("minecraft:wheat", 32)
        );
        assert_eq!(
            (supplies.item().name(), supplies.count()),
            ("minecraft:string", 32)
        );
    }

    #[test]
    fn custom_food_nutrition_round_trips_through_saved_and_wire_stacks() {
        let saved = custom_bread(7, 2);
        let bread = ItemStack::from_nbt(&saved).unwrap();
        assert_eq!(
            bread.to_nbt(|_| panic!("lost villager food")).unwrap(),
            saved
        );

        let mut wire = Vec::new();
        bread.encode(&mut wire, StackCodec::Untrusted).unwrap();
        let decoded = ItemStack::decode(&mut Reader::new(&wire), StackCodec::Untrusted).unwrap();
        assert_eq!(
            decoded.to_nbt(|_| panic!("lost villager food")).unwrap(),
            saved
        );
        for stack in [bread, decoded] {
            let mut inv = Inventory::default();
            assert!(inv.add(stack).is_empty());
            assert_eq!(inv.food_points(), 14);
            assert_eq!(inv.eat_meal(0), 2);
            assert_eq!(inv.food_points(), 0);
        }
    }

    #[test]
    fn saved_inventory_combines_matching_stacks() {
        let items = Tag::list(vec![
            Tag::compound(custom_bread(7, 3)),
            Tag::compound(custom_bread(7, 5)),
        ]);
        let inventory = Inventory::read(&items).unwrap();

        assert_eq!(
            inventory.write(),
            Tag::list(vec![Tag::compound(custom_bread(7, 8))])
        );
    }

    #[test]
    fn hungry_villagers_eat_the_whole_zero_nutrition_stack_before_the_next_slot() {
        let items = Tag::list(vec![
            Tag::compound(custom_bread(0, 5)),
            Tag::compound(stack("minecraft:bread", 4).to_nbt(|_| {}).unwrap()),
        ]);
        let mut inventory = Inventory::read(&items).unwrap();

        assert_eq!(inventory.eat_meal(0), 0);
        assert_eq!(
            inventory.write(),
            Tag::list(vec![Tag::compound(
                stack("minecraft:bread", 1).to_nbt(|_| {}).unwrap()
            )])
        );
    }
}
