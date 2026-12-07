//! Dispensers and droppers: a rising edge of power, quasi-connectivity
//! included, throws one item out four ticks later.

use patinamc_data::{
    BlockState,
    property::{Direction, FACING},
};
use patinamc_protocol::{item::ItemStack, packets::block::BlockPos};

use super::{super::LOOKING_AWAY, simple::prime};
use crate::{
    block::{Behaviour, BlockWorld, DirectionExt, Effect, flags, redstone, relative},
    block_entity::{
        BlockEntityData, StorageBlockEntity, StorageKind,
        furnace::{self, Furnace, FurnaceKind},
    },
    container::resolve_chest_pair,
    inventory::same_kind,
    world::World,
};

/// How long after the signal the item leaves.
const DELAY: u32 = 4;
/// Level events: the click of a throw, of an empty dispenser and of a
/// launched projectile, and the puff of smoke out of the front.
const CLICK: i32 = 1000;
const CLICK_EMPTY: i32 = 1001;
const LAUNCH: i32 = 1002;
const SMOKE: i32 = 2000;

pub static DISPENSER: Behaviour = Behaviour {
    neighbour_changed: |level, pos, state| {
        let powered = level.is_powered(pos) || level.is_powered(relative(pos, Direction::Up));
        let triggered = state.get_str("triggered") == Some("true");
        if powered == triggered {
            return;
        }
        if powered {
            level.schedule_tick(pos, DELAY);
        }
        let value = if powered { "true" } else { "false" };
        if let Some(next) = state.with_str("triggered", value) {
            level.set_block(pos, next, flags::SEND);
        }
    },
    scheduled_tick: fire,
    ..LOOKING_AWAY
};

/// What became of an item a dispenser let go of, for the game thread to
/// finish: blocks know nothing of entities.
#[derive(Clone, Debug)]
pub enum Dispense {
    /// Thrown out as an item.
    Drop(ItemStack),
    /// Shot as the projectile the item is.
    Shoot(ItemStack),
}

fn fire(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
    let facing = state.get(FACING).unwrap_or(Direction::North);
    let dropper = state.block().name() == "minecraft:dropper";
    let Some(world) = level.world_mut() else {
        return;
    };
    let Some((slot, stack)) = pick(world, pos) else {
        level.level_event(None, CLICK_EMPTY, pos, 0);
        return;
    };
    let one = stack.with_count(1);
    let front = relative(pos, facing);
    if dropper && is_container(world, front) {
        // A dropper hands its item to a container in front, or keeps it.
        if insert(world, front, facing.opposite(), &one) {
            take(world, pos, slot);
            redstone::notify_comparators(level, front);
            redstone::notify_comparators(level, pos);
        }
        return;
    }
    take(world, pos, slot);
    let name = one.item().name();
    if !dropper && name == "minecraft:tnt" && prime(level, front) {
        level.level_event(None, CLICK, pos, 0);
    } else if !dropper && name == "minecraft:arrow" {
        level.effects.push(Effect::Dispense {
            pos,
            facing,
            item: Dispense::Shoot(one),
        });
        level.level_event(None, LAUNCH, pos, 0);
    } else {
        level.effects.push(Effect::Dispense {
            pos,
            facing,
            item: Dispense::Drop(one),
        });
        level.level_event(None, CLICK, pos, 0);
    }
    let direction = redstone::POWER_ORDER.iter().position(|&d| d == facing);
    level.level_event(None, SMOKE, pos, direction.unwrap_or(0) as i32);
    redstone::notify_comparators(level, pos);
}

/// One of the filled slots, each as likely as the next.
fn pick(world: &mut World, pos: BlockPos) -> Option<(usize, ItemStack)> {
    world.roll_container_loot(pos, 0.0);
    let storage = world.block_entity(pos)?.as_storage()?;
    let slots = &storage.items[..storage.kind.slots()];
    let filled = slots.iter().filter(|stack| !stack.is_empty()).count() as u32;
    if filled == 0 {
        return None;
    }
    let choice = world.rng.below(filled) as usize;
    let storage = world.block_entity(pos)?.as_storage()?;
    storage.items[..storage.kind.slots()]
        .iter()
        .enumerate()
        .filter(|(_, stack)| !stack.is_empty())
        .nth(choice)
        .map(|(slot, stack)| (slot, stack.clone()))
}

fn take(world: &mut World, pos: BlockPos, slot: usize) {
    if let Some(storage) = world
        .block_entity_mut(pos)
        .and_then(|entity| entity.as_storage_mut())
    {
        let stack = &storage.items[slot];
        storage.items[slot] = stack.with_count(stack.count() - 1);
    }
}

fn is_container(world: &World, pos: BlockPos) -> bool {
    let name = world.block(pos).block().name();
    world.block_entity(pos).is_some()
        || StorageKind::from_id(name).is_some()
        || FurnaceKind::from_id(name).is_some()
}

/// Puts one item into the container at `pos` through its `face`, in the
/// first slot that takes it. A container PatinaMC doesn't model takes none.
fn insert(world: &mut World, pos: BlockPos, face: Direction, stack: &ItemStack) -> bool {
    let name = world.block(pos).block().name();
    if let Some(kind) = FurnaceKind::from_id(name) {
        if world.block_entity(pos).is_none() {
            world.set_block_entity(pos, BlockEntityData::Furnace(Box::new(Furnace::new(kind))));
        }
        let Some(furnace) = world
            .block_entity_mut(pos)
            .and_then(|entity| entity.as_furnace_mut())
        else {
            return false;
        };
        // In at the top to smelt, at the sides to burn.
        let slot = match face {
            Direction::Up => furnace::INPUT,
            _ if kind.is_fuel(stack) => furnace::FUEL,
            _ => return false,
        };
        return match merged(&furnace.items[slot], stack) {
            Some(merged) => {
                furnace.set_slot(slot, merged);
                true
            }
            None => false,
        };
    }
    let Some(kind) = StorageKind::from_id(name) else {
        return false;
    };
    let (primary, secondary) = if kind.is_chest() {
        resolve_chest_pair(pos, |at| world.block(at))
    } else {
        (pos, None)
    };
    for half in std::iter::once(primary).chain(secondary) {
        if world.block_entity(half).is_none() {
            world.set_block_entity(
                half,
                BlockEntityData::Storage(StorageBlockEntity::new(kind)),
            );
        }
        world.roll_container_loot(half, 0.0);
        let Some(storage) = world
            .block_entity_mut(half)
            .and_then(|entity| entity.as_storage_mut())
        else {
            continue;
        };
        for slot in &mut storage.items[..kind.slots()] {
            if let Some(merged) = merged(slot, stack) {
                *slot = merged;
                return true;
            }
        }
    }
    false
}

/// `slot` with one more `stack` in it, if it has room for that.
fn merged(slot: &ItemStack, stack: &ItemStack) -> Option<ItemStack> {
    if slot.is_empty() {
        Some(stack.clone())
    } else if same_kind(slot, stack) && slot.count() < i32::from(slot.max_stack_size()) {
        Some(slot.with_count(slot.count() + 1))
    } else {
        None
    }
}

/// Where a dispensed item or projectile starts: just outside the front.
pub fn dispense_slot(pos: BlockPos, facing: Direction) -> [f64; 3] {
    let step = facing.step();
    std::array::from_fn(|axis| {
        f64::from([pos.x, pos.y, pos.z][axis]) + 0.5 + 0.7 * f64::from(step[axis])
    })
}
