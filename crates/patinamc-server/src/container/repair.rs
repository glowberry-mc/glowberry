//! Anvil and grindstone results. Payment and block updates happen on take.

use patinamc_data::{
    ItemId,
    enchantments::{Enchantment as Definition, compatible, definition},
    tag,
};
use patinamc_nbt::Tag;
use patinamc_protocol::item::{Component, ComponentType, Enchantment, ItemStack};
use smallvec::SmallVec;

use crate::{enchantments, inventory::same_stack};

pub(super) const PRICE_LIMIT: i32 = 40;

pub(super) struct AnvilResult {
    pub stack: ItemStack,
    pub price: i32,
    pub material_count: i32,
    pub rename_only: bool,
}

impl Default for AnvilResult {
    fn default() -> Self {
        Self {
            stack: ItemStack::EMPTY,
            price: 0,
            material_count: 0,
            rename_only: false,
        }
    }
}

fn integer(stack: &ItemStack, name: &str) -> i32 {
    stack.integer_component(name, Some(0)).unwrap_or_default()
}

fn with_integer(stack: &ItemStack, name: &str, value: i32) -> ItemStack {
    let ty = ComponentType::from_name(name).expect("repair component");
    stack.with_component(ty, Some(Component::Integer(value)))
}

fn max_damage(stack: &ItemStack) -> i32 {
    if stack.has_unit_component("minecraft:unbreakable") {
        return 0;
    }
    stack
        .integer_component(
            "minecraft:max_damage",
            stack.item().max_damage().map(i32::from),
        )
        .unwrap_or_default()
}

pub(super) fn book(stack: &ItemStack) -> bool {
    stack.item().name() == "minecraft:enchanted_book"
        || matches!(
            enchantments::component(stack, "minecraft:stored_enchantments"),
            Some(Some(_))
        )
}

fn name(stack: &ItemStack) -> Option<&str> {
    match enchantments::component(stack, "minecraft:custom_name") {
        Some(Some(Component::Text(value))) => {
            value.as_str().or_else(|| value.as_compound()?.str("text"))
        }
        _ => None,
    }
}

fn next_prior_cost(cost: i32) -> i32 {
    cost.saturating_mul(2).saturating_add(1)
}

fn set_level(enchants: &mut SmallVec<[Enchantment; 8]>, id: i32, level: u8) {
    if let Some(entry) = enchants.iter_mut().find(|entry| entry.id == id) {
        entry.level = level;
    } else {
        enchants.push(Enchantment { id, level });
    }
}

pub(super) fn anvil(
    base: &ItemStack,
    added: &ItemStack,
    rename: Option<&str>,
    creative: bool,
) -> AnvilResult {
    if base.is_empty()
        || matches!(
            enchantments::component(base, "minecraft:enchantments"),
            Some(None)
        ) && !book(base)
    {
        return AnvilResult::default();
    }

    let stored = book(base);
    let mut stack = base.clone();
    let mut enchants: SmallVec<[Enchantment; 8]> =
        enchantments::list(base, stored).iter().copied().collect();
    let mut price = 0i32;
    let mut material_count = 0;
    let max = max_damage(base);
    let damage = integer(base, "minecraft:damage");
    let from_book = book(added);
    if !added.is_empty() && max > 0 && enchantments::repairable(base, added.item()) {
        let per_material = max / 4;
        if damage <= 0 || per_material == 0 {
            return AnvilResult::default();
        }
        material_count = added.count().min(1 + (damage - 1) / per_material);
        price = material_count;
        stack = with_integer(
            &stack,
            "minecraft:damage",
            damage
                .saturating_sub(material_count.saturating_mul(per_material))
                .max(0),
        );
    } else if !added.is_empty() {
        if !from_book && (base.item() != added.item() || max == 0) {
            return AnvilResult::default();
        }
        if max > 0 && !from_book {
            let remaining =
                i64::from(max_damage(added)) - i64::from(integer(added, "minecraft:damage"));
            let repaired = (i64::from(damage) - remaining - i64::from(max) * 12 / 100)
                .clamp(0, i64::from(i32::MAX)) as i32;
            if repaired < damage {
                stack = with_integer(&stack, "minecraft:damage", repaired);
                price += 2;
            }
        }
        let mut accepted = false;
        let mut rejected = false;
        for &incoming in enchantments::list(added, from_book) {
            let Some(def) = definition(incoming.id) else {
                continue;
            };
            let conflicts = enchants
                .iter()
                .filter(|existing| {
                    existing.id != incoming.id && !compatible(existing.id, incoming.id)
                })
                .count() as i32;
            price = price.saturating_add(conflicts);
            if conflicts != 0 || !(creative || stored || def.supported.contains_item(base.item())) {
                rejected = true;
                continue;
            }
            accepted = true;
            let current = enchants
                .iter()
                .find(|existing| existing.id == incoming.id)
                .map_or(0, |entry| entry.level);
            let combined = if current == incoming.level {
                current.saturating_add(1)
            } else {
                current.max(incoming.level)
            }
            .min(def.max_level);
            set_level(&mut enchants, incoming.id, combined);
            let fee = if from_book {
                (def.anvil_cost / 2).max(1)
            } else {
                def.anvil_cost
            };
            price = if base.count() > 1 {
                PRICE_LIMIT
            } else {
                price.saturating_add(i32::from(fee) * i32::from(combined))
            };
        }
        if rejected && !accepted {
            return AnvilResult::default();
        }
    }

    let changed_name = if let Some(new_name) = rename.filter(|name| !name.trim().is_empty()) {
        if name(base) == Some(new_name) {
            false
        } else {
            let ty = ComponentType::from_name("minecraft:custom_name").expect("name component");
            stack = stack.with_component(ty, Some(Component::Text(Tag::from(new_name))));
            true
        }
    } else if enchantments::component(base, "minecraft:custom_name")
        .is_some_and(|value| value.is_some())
    {
        let ty = ComponentType::from_name("minecraft:custom_name").expect("name component");
        stack = stack.with_component(ty, None);
        true
    } else {
        false
    };
    let rename_only = price == 0 && changed_name;
    price = price.saturating_add(i32::from(changed_name));
    if price == 0 {
        return AnvilResult::default();
    }
    let base_prior = integer(base, "minecraft:repair_cost");
    let added_prior = integer(added, "minecraft:repair_cost");
    price = price.saturating_add(base_prior).saturating_add(added_prior);
    if rename_only {
        price = price.min(PRICE_LIMIT - 1);
    }
    if price >= PRICE_LIMIT && !creative {
        stack = ItemStack::EMPTY;
    } else {
        let prior = base_prior.max(added_prior);
        stack = with_integer(
            &stack,
            "minecraft:repair_cost",
            if rename_only {
                prior
            } else {
                next_prior_cost(prior)
            },
        );
        if !enchants.is_empty() {
            stack = enchantments::with_list(&stack, stored, &enchants);
        }
    }
    AnvilResult {
        stack,
        price,
        material_count,
        rename_only,
    }
}

fn curse(id: i32) -> bool {
    tag("minecraft:enchantment", "minecraft:curse")
        .is_some_and(|ids| ids.binary_search(&(id as u32)).is_ok())
}

pub(super) fn grind(first: &ItemStack, second: &ItemStack) -> ItemStack {
    if first.count() > 1 || second.count() > 1 || first.is_empty() && second.is_empty() {
        return ItemStack::EMPTY;
    }
    let (base, added) = if first.is_empty() {
        (second, first)
    } else {
        (first, second)
    };
    let stored = book(base);
    let mut stack = base.clone();
    if added.is_empty() {
        if enchantments::list(base, stored).is_empty() {
            return ItemStack::EMPTY;
        }
    } else {
        if base.item() != added.item() {
            return ItemStack::EMPTY;
        }
        let max = max_damage(base);
        if max > 0 {
            let other_max = max_damage(added);
            let maximum = max.max(other_max);
            let remaining = i64::from(max) + i64::from(other_max)
                - i64::from(integer(base, "minecraft:damage"))
                - i64::from(integer(added, "minecraft:damage"))
                + i64::from(maximum) * 5 / 100;
            stack = with_integer(&stack, "minecraft:max_damage", maximum);
            stack = with_integer(
                &stack,
                "minecraft:damage",
                (i64::from(maximum) - remaining).clamp(0, i64::from(maximum)) as i32,
            );
        } else if base.max_stack_size() >= 2 && same_stack(base, added) {
            stack = stack.with_count(2);
        } else {
            return ItemStack::EMPTY;
        }
    }

    let mut curses: SmallVec<[Enchantment; 8]> = enchantments::list(base, stored)
        .iter()
        .copied()
        .filter(|entry| curse(entry.id))
        .collect();
    for incoming in enchantments::list(added, book(added))
        .iter()
        .filter(|entry| curse(entry.id))
    {
        if !curses.iter().any(|existing| existing.id == incoming.id) {
            curses.push(*incoming);
        }
    }
    stack = enchantments::with_list(&stack, stored, &curses);
    if stored && curses.is_empty() && stack.item().name() == "minecraft:enchanted_book" {
        let kind =
            ComponentType::from_name("minecraft:stored_enchantments").expect("stored enchantments");
        stack = stack.with_component(kind, None);
        stack = ItemStack::new(
            ItemId::from_name("minecraft:book").expect("book"),
            stack.count(),
            stack.patch().cloned(),
        );
    }
    let repair_cost = (0..curses.len()).fold(0, |cost, _| next_prior_cost(cost));
    with_integer(&stack, "minecraft:repair_cost", repair_cost)
}

pub(super) fn grind_xp(stacks: &[ItemStack; 2]) -> i32 {
    stacks
        .iter()
        .flat_map(|stack| enchantments::list(stack, book(stack)))
        .filter(|entry| !curse(entry.id))
        .filter_map(|entry| {
            Some(Definition::cost_at(
                definition(entry.id)?.min_cost,
                entry.level,
            ))
        })
        .sum()
}
