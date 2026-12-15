//! A map preview still names the old map. Only taking it allocates an id.

use super::{ComponentType, ItemStack, V, set, value};
use crate::{inventory::TakeMode, recipe_book::RecipeBook, world::Maps};

const ID: &str = "minecraft:map_id";
const PROCESS: &str = "minecraft:map_post_processing";

pub fn id(stack: &ItemStack) -> Option<i32> {
    match value(stack, ID)? {
        V::VarInt(id) => Some(*id),
        _ => None,
    }
}

/// None leaves the slot empty until the IO worker returns the header.
pub fn preview(
    maps: Option<&mut Maps>,
    grid: &[ItemStack],
    book: &RecipeBook,
) -> Option<ItemStack> {
    let stack = super::evaluate_grid(3, 3, grid, book);
    Some(
        if valid_preview(&stack, |id| {
            maps.map_or(Some(false), |maps| maps.can_extend(id))
        })? {
            stack
        } else {
            ItemStack::EMPTY
        },
    )
}

pub(crate) fn valid_preview(
    stack: &ItemStack,
    check: impl FnOnce(i32) -> Option<bool>,
) -> Option<bool> {
    if value(stack, PROCESS).is_none() {
        return Some(true);
    }
    id(stack).map_or(Some(false), check)
}

pub fn finish(
    maps: Option<&mut Maps>,
    stack: ItemStack,
    mode: TakeMode,
    has_room: impl FnOnce() -> bool,
) -> Option<ItemStack> {
    if value(&stack, PROCESS).is_none() {
        return Some(stack);
    }
    // A fresh map can never stack with a copy of its preview.
    if mode == TakeMode::Merge || mode == TakeMode::QuickMove && !has_room() {
        return None;
    }
    let maps = maps?;
    let source = id(&stack)?;
    let id = match value(&stack, PROCESS)? {
        V::VarInt(0) => maps.lock(source)?,
        V::VarInt(1) => maps.extend(source, mode == TakeMode::QuickMove)?,
        _ => return None,
    };
    let stack = stack.with_component(ComponentType::from_name(PROCESS)?, None);
    Some(set(&stack, ID, V::VarInt(id)))
}

pub fn cartography(
    maps: &mut Maps,
    source: &ItemStack,
    ingredient: &ItemStack,
) -> Option<ItemStack> {
    let id = id(source)?;
    let one = source.with_count(1);
    match ingredient.item().name() {
        "minecraft:map"
            if glowberry_data::tags::item::CLONABLE_MAPS.contains(source.item().0)
                && maps.has_header(id) =>
        {
            Some(one.with_count(2))
        }
        "minecraft:paper"
            if glowberry_data::tags::item::EXTENDABLE_MAPS.contains(source.item().0)
                && maps.can_extend(id)? =>
        {
            Some(set(&one, PROCESS, V::VarInt(1)))
        }
        "minecraft:glass_pane" if maps.can_lock(id) => Some(set(&one, PROCESS, V::VarInt(0))),
        _ => None,
    }
}
