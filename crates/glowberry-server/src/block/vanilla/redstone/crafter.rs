//! One scheduled pulse. Results and container items leave through the same face.
use crate::{
    block::{BlockWorld, DirectionExt, Dispense, Effect, flags, redstone, relative},
    block_entity::{StorageItems, transfer::Container},
    crafting,
    inventory::take,
};
use glowberry_data::{
    BlockState,
    property::{CRAFTING, Direction, FaceAlignment::*, ORIENTATION},
};
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};

pub(in crate::block) fn craft(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
    let Some(world) = level.world_mut() else {
        return;
    };
    world.roll_container_loot(pos, 0.0);
    let Some(storage) = world.block_entity(pos).and_then(|e| e.as_storage()) else {
        return;
    };
    let StorageItems::Crafter { slots, .. } = &*storage.items else {
        return;
    };
    let Some(recipe) = crafting::automatic(slots) else {
        level.level_event(None, 1050, pos, 0);
        return;
    };
    let facing = match state.get(ORIENTATION).unwrap() {
        NorthUp => Direction::North,
        SouthUp => Direction::South,
        EastUp => Direction::East,
        WestUp => Direction::West,
        UpEast | UpNorth | UpSouth | UpWest => Direction::Up,
        DownEast | DownNorth | DownSouth | DownWest => Direction::Down,
    };
    let storage = world
        .block_entity_mut(pos)
        .unwrap()
        .as_storage_mut()
        .unwrap();
    let StorageItems::Crafter {
        slots, remaining, ..
    } = &mut *storage.items
    else {
        unreachable!()
    };
    *remaining = 6;
    let mut outputs = smallvec::SmallVec::<[ItemStack; 4]>::new();
    outputs.push(recipe.result);
    for (i, slot) in slots.iter_mut().enumerate() {
        if slot.is_empty() {
            continue;
        }
        if recipe.keep == Some(i) {
            outputs.push(slot.with_count(1));
        } else if let Some(item) = crafting::crafting_remainder(slot.item()) {
            outputs.push(ItemStack::new(item, 1, None));
        }
        take(slot, 1);
    }
    world.wake_inventory_at(pos);
    level.set_block(pos, state.with(CRAFTING, true).unwrap(), flags::SEND);
    let rules = level.rules;
    let target = Container::at(level.world().unwrap(), rules, relative(pos, facing));
    if let Some(target) = target {
        target.unpack(level.world_mut().unwrap());
    }
    for stack in outputs {
        let mut left = stack.count();
        if let Some(target) = target {
            let added = target.insert(level.world_mut().unwrap(), facing.opposite(), &stack, None);
            if added > 0 {
                left -= added;
                let (first, second) = target.positions();
                crate::block::display::changed(level, first);
                if let Some(other) = second {
                    redstone::notify_comparators(level, other);
                }
            }
        }
        if left > 0 {
            level.emit(Effect::Dispense {
                pos,
                facing,
                item: Dispense::Drop(stack.with_count(left)),
            });
            level.level_event(None, 1049, pos, 0);
            let face = redstone::POWER_ORDER
                .iter()
                .position(|&d| d == facing)
                .unwrap();
            level.level_event(None, 2010, pos, face as i32);
        }
    }
    redstone::notify_comparators(level, pos);
}
