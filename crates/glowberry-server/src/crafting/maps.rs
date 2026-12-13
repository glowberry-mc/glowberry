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
    if value(&stack, PROCESS).is_some() {
        let Some((maps, source)) = maps.zip(id(&stack)) else {
            return Some(ItemStack::EMPTY);
        };
        if !maps.can_extend(source)? {
            return Some(ItemStack::EMPTY);
        }
    }
    Some(stack)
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
    let id = maps?.extend(id(&stack)?, mode == TakeMode::QuickMove)?;
    let stack = stack.with_component(ComponentType::from_name(PROCESS)?, None);
    Some(set(&stack, ID, V::VarInt(id)))
}
