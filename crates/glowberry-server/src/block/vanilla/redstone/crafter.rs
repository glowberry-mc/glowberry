//! One scheduled pulse. Results and container items leave through the same face.
use crate::{
    block::{BlockWorld, DirectionExt, Dispense, Effect, flags, redstone, relative},
    block_entity::{StorageItems, transfer::Container},
    crafting,
    inventory::{TakeMode, take},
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
    if !world.roll_container_loot(pos, 0.0, None, Default::default()) {
        return;
    }
    let Some(storage) = world.block_entity(pos).and_then(|e| e.as_storage()) else {
        return;
    };
    let StorageItems::Crafter { slots, .. } = &*storage.items else {
        return;
    };
    let recipe = crafting::automatic(slots).and_then(|mut recipe| {
        let maps = world.maps();
        // Request the header here too if the map arrived after the rising edge.
        if !crafting::maps::valid_preview(&recipe.result, |id| maps.can_extend(id)).unwrap_or(false)
        {
            return None;
        }
        recipe.result =
            crafting::maps::finish(Some(maps), recipe.result, TakeMode::Single, || true)?;
        Some(recipe)
    });
    let Some(recipe) = recipe else {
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
    let Some(StorageItems::Crafter {
        slots, remaining, ..
    }) = world
        .block_entity_mut(pos)
        .and_then(|entity| entity.as_storage_mut())
        .map(|storage| &mut *storage.items)
    else {
        return;
    };
    let id = recipe.recipe.id();
    let mut crafted = None;
    for listener in glowberry_data::advancements::listeners("minecraft:crafter_recipe_crafted") {
        let conditions = listener.conditions();
        if conditions
            .as_ref()
            .and_then(|c| c.str("recipes"))
            .is_some_and(|r| {
                !r.starts_with('#')
                    && if r.contains(':') {
                        r != id
                    } else {
                        id.strip_prefix("minecraft:") != Some(r)
                    }
            })
        {
            continue;
        }
        if conditions.is_some_and(|c| c.contains("ingredients")) {
            crafted = Some(Dispense::Crafted(id, slots.as_slice().into()));
            break;
        }
        crafted = Some(Dispense::Crafted(id, Box::default()));
    }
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
    let target = Container::at(level.world().unwrap(), rules, relative(pos, facing))
        .filter(|target| target.unpack(level.world_mut().unwrap()));
    #[cfg(test)]
    if level.world().unwrap().trace.is_some() {
        level.world_mut().unwrap().block_random = glowberry_terrain::random::Legacy::new(42);
    }
    if let Some(item) = crafted {
        level.emit(Effect::Dispense { pos, facing, item });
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
                item: Dispense::Craft {
                    stack: stack.with_count(left),
                    try_vehicle: target.is_none(),
                },
            });
        }
    }
    redstone::notify_comparators(level, pos);
}
