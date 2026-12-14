//! A book is shared by every open screen. Only a real page change starts
//! a pulse. Repeated turns during it share the already scheduled tick.

use glowberry_data::{
    BlockState,
    property::{Direction, HAS_BOOK, POWERED},
    tags,
};
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};

use super::{Behaviour, BlockWorld, HORIZONTAL_AWAY, flags, relative, set};
use crate::{
    block::Effect,
    block_entity::{BlockEntityData, Lectern},
};

pub(super) static LECTERN: Behaviour = Behaviour {
    interact_item: |level, hit, state, actor, hand, stack| {
        let pos = hit.pos;
        if state.get(HAS_BOOK) == Some(true) {
            level.open_menu(actor.entity_id, pos);
        } else if tags::item::LECTERN_BOOKS.contains(stack.item().0) {
            level.effects.push(Effect::PutBook {
                entity_id: actor.entity_id,
                pos,
                hand,
            });
        } else {
            return false;
        }
        true
    },
    comparator_output: |level, pos, state| {
        if state.get(HAS_BOOK) != Some(true) {
            return 0;
        }
        level
            .blocks()
            .world()
            .and_then(|world| world.block_entity(pos))
            .and_then(|be| be.lectern())
            .map_or(0, Lectern::output)
    },
    power: |_, _, state, _| super::redstone::switch_power(state),
    strong_power: |_, _, state, towards| {
        if towards == Direction::Down {
            super::redstone::switch_power(state)
        } else {
            0
        }
    },
    scheduled_tick: |level, pos, state| {
        if state.get(POWERED) == Some(true) {
            write(level, pos, set(state, POWERED, false));
        }
    },
    after_replacement: |level, pos, state, moved| {
        if !moved && state.get(POWERED) == Some(true) {
            level.notify_neighbours(relative(pos, Direction::Down), state.block());
        }
    },
    ..HORIZONTAL_AWAY
};

fn write(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
    level.set_block(pos, state, flags::DEFAULT);
    level.notify_neighbours(relative(pos, Direction::Down), state.block());
}

pub(crate) fn insert(level: &mut BlockWorld<'_>, pos: BlockPos, stack: ItemStack) -> bool {
    let state = level.block(pos);
    if state.get(HAS_BOOK) != Some(false) || stack.is_empty() {
        return false;
    }
    let Some(entity) = level
        .blocks_mut()
        .world_mut()
        .and_then(|w| w.block_entity_mut(pos))
    else {
        return false;
    };
    let BlockEntityData::Lectern(desk) = &mut entity.data else {
        return false;
    };
    desk.book = stack;
    desk.page = 0;
    write(level, pos, set(set(state, HAS_BOOK, true), POWERED, false));
    level.play_sound(None, pos, "minecraft:item.book.put", 1.0, 1.0);
    true
}

/// Returns the book only for a successful take.
pub(crate) fn button(level: &mut BlockWorld<'_>, pos: BlockPos, button: i32) -> Option<ItemStack> {
    let state = level.block(pos);
    if state.get(HAS_BOOK) != Some(true) {
        return None;
    }
    let world = level.blocks_mut().world_mut()?;
    let desk = world.block_entity(pos)?.lectern()?;
    let page = match button {
        1 => desk.page - 1,
        2 => desk.page + 1,
        3 => 0,
        100.. => button - 100,
        _ => return None,
    }
    .clamp(0, desk.last_page());
    if page == desk.page && button != 3 {
        return None;
    }
    let BlockEntityData::Lectern(desk) = &mut world.block_entity_mut(pos)?.data else {
        return None;
    };
    desk.page = page;
    if button == 3 {
        let book = std::mem::take(&mut desk.book);
        write(level, pos, set(set(state, HAS_BOOK, false), POWERED, false));
        return Some(book);
    }
    write(level, pos, set(state, POWERED, true));
    level.schedule_tick(pos, 2);
    level.level_event(None, 1043, pos, 0);
    None
}
