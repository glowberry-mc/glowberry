//! Composters expose their level to players, machines and comparators alike.
//! There is no inventory to save. Only the delay at level seven needs a tick.

use glowberry_data::{
    BlockState, ItemId,
    property::{Direction, LEVEL},
    recipes::compost_chance,
};
use glowberry_protocol::{
    item::{Component, ComponentType, ComponentValue, ItemStack},
    packets::block::BlockPos,
};

use super::{Behaviour, BlockWorld, flags, set};
use crate::{
    block::{Effect, HeldItemChange, relative},
    block_entity::transfer::ContainerRules,
};

const FULL: u8 = 7;
const READY: u8 = 8;

pub(super) static COMPOSTER: Behaviour = Behaviour {
    interact_item: |level, hit, state, actor, hand, item| {
        let pos = hit.pos;
        let n = state.get(LEVEL).unwrap();
        if n == READY || item.is_empty() {
            return false;
        }
        let Some(layers) = layers(level, item, n) else {
            return false;
        };
        if n < FULL {
            add(level, pos, state, layers);
            if !actor.creative {
                actor.used(level, item);
                level.effects.push(Effect::ChangeHeldItem {
                    entity_id: actor.entity_id,
                    hand,
                    change: HeldItemChange::Replace(item.with_count(item.count() - 1)),
                });
            }
        }
        true
    },
    interact: |level, pos, state, _| empty(level, pos, state),
    on_write: |level, pos, state, old| {
        if state.get(LEVEL) == Some(FULL) && old != state {
            level.schedule_tick(pos, 20);
        }
    },
    scheduled_tick: |level, pos, state| {
        if state.get(LEVEL) == Some(FULL) {
            level.set_block(pos, set(state, LEVEL, READY), flags::DEFAULT);
            level.play_sound(None, pos, "minecraft:block.composter.ready", 1.0, 1.0);
        }
    },
    ..Behaviour::DEFAULT
};

pub(super) static CONTAINER: ContainerRules = ContainerRules {
    push_one: Some(|level, pos, face, item| {
        let state = level.block(pos);
        let n = state.get(LEVEL).unwrap();
        if face != Direction::Up || n >= FULL {
            return false;
        }
        let Some(layers) = layers(level, item, n) else {
            return false;
        };
        add(level, pos, state, layers);
        true
    }),
    pull_below: Some(|level, pos, insert| {
        let state = level.block(pos);
        if state.get(LEVEL) != Some(READY)
            || !level
                .world_mut()
                .is_some_and(|world| insert(world, &meal()))
        {
            return false;
        }
        level.set_block(pos, set(state, LEVEL, 0), flags::DEFAULT);
        true
    }),
    ..ContainerRules::OPAQUE
};

fn meal() -> ItemStack {
    ItemStack::new(ItemId::from_name("bone_meal").unwrap(), 1, None)
}

/// None rejects the stack. Zero consumes an item without raising the level.
fn layers(level: &mut BlockWorld<'_>, item: &ItemStack, n: u8) -> Option<u8> {
    use ComponentValue::{Bool, Int, Record, String};
    let chance = match item
        .patch()
        .and_then(|patch| patch.get(ComponentType::from_name("minecraft:compostable")?))
    {
        None => compost_chance(item.item(), None)?,
        Some(Some(Component::Other(Record(fields)))) => match fields.as_ref() {
            [Bool(true), Int(layers)] => return Some((*layers).clamp(0, i32::from(FULL)) as u8),
            [Bool(false), String(id)] => compost_chance(item.item(), Some(id))?,
            _ => return None,
        },
        _ => return None,
    };
    Some(u8::from(
        n == 0 || n == FULL || chance == 1.0 || level.world_mut()?.rng.next_f32() < chance,
    ))
}

fn add(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState, layers: u8) {
    if layers > 0 {
        let n = (state.get(LEVEL).unwrap() + layers).min(FULL);
        level.set_block(pos, set(state, LEVEL, n), flags::DEFAULT);
    }
    level.level_event(None, 1500, pos, i32::from(layers > 0));
}

pub(crate) fn empty(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) -> bool {
    if state.get(LEVEL) != Some(READY) {
        return false;
    }
    level.set_block(pos, set(state, LEVEL, 0), flags::DEFAULT);
    level.play_sound(None, pos, "minecraft:block.composter.empty", 1.0, 1.0);
    level.effects.push(Effect::DropItem {
        pos: relative(pos, Direction::Up),
        stack: meal(),
    });
    true
}

/// The farmer stops attempting seeds once the composter is full.
pub(crate) fn compost(level: &mut BlockWorld<'_>, pos: BlockPos, item: &ItemStack) -> bool {
    let state = level.block(pos);
    let Some(n) = state.get(LEVEL).filter(|&n| n < FULL) else {
        return false;
    };
    let Some(layers) = layers(level, item, n) else {
        return false;
    };
    add(level, pos, state, layers);
    true
}
