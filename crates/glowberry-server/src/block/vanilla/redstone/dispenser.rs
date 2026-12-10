//! Dispensers and droppers: a rising edge of power, quasi-connectivity
//! included, throws one item out four ticks later.

use glowberry_data::{
    BlockState,
    property::{Direction, FACING},
};
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};

use super::{super::LOOKING_AWAY, simple::prime};
use crate::{
    block::{Behaviour, BlockWorld, DirectionExt, Effect, flags, redstone, relative},
    block_entity::transfer::Container,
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
    let rules = level.rules;
    let Some(world) = level.world_mut() else {
        return;
    };
    let Some((slot, stack)) = pick(world, pos) else {
        level.level_event(None, CLICK_EMPTY, pos, 0);
        return;
    };
    let one = stack.with_count(1);
    let front = relative(pos, facing);
    if dropper {
        if let Some(target) = Container::at(world, rules, front) {
            target.unpack(world);
            if target.insert(world, facing.opposite(), &one, None) == 1 {
                take(world, pos, slot);
                let (first, second) = target.positions();
                redstone::notify_comparators(level, first);
                if let Some(second) = second {
                    redstone::notify_comparators(level, second);
                }
                redstone::notify_comparators(level, pos);
            }
            return;
        }
        // Keep the item when facing a block entity with unsupported storage.
        if world.block_entity(front).is_some() {
            return;
        }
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

/// Where a dispensed item or projectile starts: just outside the front.
pub fn dispense_slot(pos: BlockPos, facing: Direction) -> [f64; 3] {
    let step = facing.step();
    std::array::from_fn(|axis| {
        f64::from([pos.x, pos.y, pos.z][axis]) + 0.5 + 0.7 * f64::from(step[axis])
    })
}
