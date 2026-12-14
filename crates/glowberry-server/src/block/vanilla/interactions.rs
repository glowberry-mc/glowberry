//! Block clicks happen before the tool gets a turn. A secondary click
//! with either hand occupied goes straight to the tool.

use glowberry_data::{
    BlockId, BlockState, ItemId, block,
    property::{AGE, BITES, Direction, FACING, LIT, WATERLOGGED},
    recipes::{CookingKind, find_cooking_recipe},
    tags,
};
use glowberry_protocol::{
    item::ItemStack,
    packets::block::{BlockHit, BlockPos, Hand},
};

use super::{Actor, Behaviour, BlockWorld, ItemPlacement, UseResult, flags, has, relative, set};
use crate::{
    block::{DirectionExt, Effect, HeldItemChange, horizontal_facing},
    block_entity::BlockEntityData,
};

fn consume(level: &mut BlockWorld<'_>, actor: &Actor<'_>, hand: Hand, item: &ItemStack) {
    if !actor.creative {
        level.effects.push(Effect::ChangeHeldItem {
            entity_id: actor.entity_id,
            hand,
            change: HeldItemChange::Replace(item.with_count(item.count() - 1)),
        });
    }
}

pub(super) fn cake(
    level: &mut BlockWorld<'_>,
    hit: BlockHit,
    state: BlockState,
    actor: &Actor<'_>,
    hand: Hand,
    item: &ItemStack,
) -> bool {
    let pos = hit.pos;
    let bites = state.get(BITES);
    if bites == Some(0)
        && tags::item::CANDLES.contains(item.item().0)
        && let Some(cake) = BlockId::from_name(&format!("{}_cake", item.item().name()))
    {
        level.play_sound(
            Some(actor.entity_id),
            pos,
            "minecraft:block.cake.add_candle",
            1.0,
            1.0,
        );
        level.set_block(pos, cake.default_state(), flags::DEFAULT);
        consume(level, actor, hand, item);
        return true;
    }
    if bites.is_none() {
        if matches!(
            item.item().name(),
            "minecraft:flint_and_steel" | "minecraft:fire_charge"
        ) {
            return false;
        }
        if item.is_empty() && actor.may_build && hit.cursor[1] > 0.5 && snuff(level, pos, state) {
            return true;
        }
    }
    if hand != Hand::Main || !(actor.hungry || actor.creative) {
        return false;
    }
    level.effects.push(Effect::EatCake {
        entity_id: actor.entity_id,
    });
    let next = match bites {
        Some(6) => block::AIR,
        n => set(block::CAKE, BITES, n.unwrap_or(0) + 1),
    };
    level.set_block(pos, next, flags::DEFAULT);
    if bites.is_none() {
        level.effects.push(Effect::Drops { pos, state });
    }
    true
}

pub(super) fn snuff(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) -> bool {
    if state.get(LIT) != Some(true) {
        return false;
    }
    level.set_block(pos, set(state, LIT, false), flags::DEFAULT);
    level.play_sound(None, pos, "minecraft:block.candle.extinguish", 1.0, 1.0);
    true
}

pub(crate) fn lightable(state: BlockState) -> bool {
    state.get(LIT) == Some(false)
        && state.get(WATERLOGGED) != Some(true)
        && (has(tags::block::CANDLES, state)
            || has(tags::block::CANDLE_CAKES, state)
            || has(tags::block::CAMPFIRES, state))
}

/// A splash or a shovel puts out a fire without filling the block.
pub(crate) fn douse(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
    if has(tags::block::CAMPFIRES, state) {
        level.level_event(None, 1009, pos, 0);
        level.set_block(pos, set(state, LIT, false), flags::DEFAULT);
    } else {
        snuff(level, pos, state);
    }
}

/// Waterlogging and extinguishing are a single state change. Like a bucket
/// pour, an incoming source starts a water tick in the container itself.
pub(crate) fn waterlog(level: &mut BlockWorld<'_>, pos: BlockPos, wet: BlockState) {
    if wet.get(LIT) == Some(true) && has(tags::block::CAMPFIRES, wet) {
        level.play_sound(
            None,
            pos,
            "minecraft:entity.generic.extinguish_fire",
            1.0,
            1.0,
        );
        level.set_block(pos, set(wet, LIT, false), flags::DEFAULT);
    } else if !has(tags::block::CANDLES, wet) || !snuff(level, pos, wet) {
        level.set_block(pos, wet, flags::DEFAULT);
    }
    level.schedule_fluid(pos, glowberry_data::FluidId::WATER, 5);
}

pub(super) fn cook(
    level: &mut BlockWorld<'_>,
    hit: BlockHit,
    _: BlockState,
    actor: &Actor<'_>,
    hand: Hand,
    item: &ItemStack,
) -> bool {
    if item.is_empty() {
        return false;
    }
    let Some(recipe) = find_cooking_recipe(CookingKind::Campfire, item.item()) else {
        return false;
    };
    let Some(world) = level.world_mut() else {
        return false;
    };
    let pos = hit.pos;
    let free = match world.block_entity(pos).map(|be| &be.data) {
        Some(BlockEntityData::Campfire(fire)) => fire.items.iter().position(ItemStack::is_empty),
        // Older saves can lack the block entity. Register its ticker on first use.
        None => {
            world.set_block_entity(pos, BlockEntityData::Campfire(Box::default()));
            Some(0)
        }
        Some(_) => return false,
    };
    // A full fire still takes a food click, so the player doesn't eat it.
    if let Some(slot) = free {
        let BlockEntityData::Campfire(fire) = &mut world.block_entity_mut(pos).unwrap().data else {
            unreachable!()
        };
        fire.insert(slot, item, recipe);
        level.sync_block_entity(pos);
        consume(level, actor, hand, item);
    }
    true
}

fn plant_name(name: &str) -> &str {
    match name {
        "azalea_bush" => "azalea",
        "flowering_azalea_bush" => "flowering_azalea",
        other => other,
    }
}

pub(super) static POT: Behaviour = Behaviour {
    interact_item: |level, hit, state, actor, hand, item| {
        let held = item.item().name().trim_start_matches("minecraft:");
        let plant = tags::block::FLOWER_POTS
            .ids()
            .iter()
            .map(|&id| BlockId(id))
            .find(|pot| {
                pot.name()
                    .strip_prefix("minecraft:potted_")
                    .is_some_and(|n| plant_name(n) == held)
            });
        let empty = state == block::FLOWER_POT;
        if let Some(plant) = plant {
            if empty {
                level.set_block(hit.pos, plant.default_state(), flags::DEFAULT);
                consume(level, actor, hand, item);
            }
        } else if !empty
            && hand == Hand::Main
            && let Some(name) = state.block().name().strip_prefix("minecraft:potted_")
            && let Some(plant) = ItemId::from_name(plant_name(name))
        {
            level.set_block(hit.pos, block::FLOWER_POT, flags::DEFAULT);
            level.effects.push(Effect::ChangeHeldItem {
                entity_id: actor.entity_id,
                hand,
                change: HeldItemChange::Give(ItemStack::new(plant, 1, None)),
            });
        }
        true
    },
    ..Behaviour::DEFAULT
};

pub(crate) fn light_ore(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
    if state.get(LIT) == Some(false) {
        level.set_block(pos, set(state, LIT, true), flags::DEFAULT);
    }
}

pub(crate) static ORE: Behaviour = Behaviour {
    attack: light_ore,
    interact_item: |level, hit, state, actor, _, item| {
        light_ore(level, hit.pos, state);
        // A block item can still be placed against the ore.
        level.rules.item(item.item()) == ItemPlacement::None
            || !super::Placing::new(level, actor, item, hit).fits()
    },
    random_tick: |level, pos, state, _| {
        level.set_block(pos, set(state, LIT, false), flags::DEFAULT);
    },
    ..Behaviour::DEFAULT
};

pub(super) fn tool(
    level: &mut BlockWorld<'_>,
    actor: &Actor<'_>,
    item: &ItemStack,
    hit: BlockHit,
    state: BlockState,
) -> Option<UseResult> {
    let pos = hit.pos;
    let id = item.item().0;
    let above = relative(pos, Direction::Up);
    let clear = || hit.face != Direction::Down && level.block(above).data().is_air();
    let (next, sound) = if tags::item::HOES.contains(id) {
        if state == block::ROOTED_DIRT {
            harvest(
                level,
                pos,
                item,
                "minecraft:till/rooted_dirt",
                relative(pos, hit.face),
            );
            (block::DIRT, "minecraft:item.hoe.till")
        } else if clear() && state == block::COARSE_DIRT {
            (block::DIRT, "minecraft:item.hoe.till")
        } else if clear() && has(tags::block::TURNS_INTO_FARMLAND, state) {
            (block::FARMLAND, "minecraft:item.hoe.till")
        } else {
            return None;
        }
    } else if tags::item::SHOVELS.contains(id) {
        if state.get(LIT) == Some(true) && has(tags::block::CAMPFIRES, state) {
            douse(level, pos, state);
            return Some(UseResult::WoreTool);
        }
        if !clear() || !has(tags::block::TURNS_INTO_DIRT_PATH, state) {
            return None;
        }
        (block::DIRT_PATH, "minecraft:item.shovel.flatten")
    } else if item.item().name() == "minecraft:shears" {
        if state == block::PUMPKIN && !actor.sneaking {
            let facing = if hit.face.is_horizontal() {
                hit.face
            } else {
                horizontal_facing(actor.yaw).opposite()
            };
            level.play_sound(
                Some(actor.entity_id),
                pos,
                "minecraft:block.pumpkin.carve",
                1.0,
                1.0,
            );
            harvest(
                level,
                pos,
                item,
                "minecraft:carve/pumpkin",
                relative(pos, facing),
            );
            level.set_block(
                pos,
                set(block::CARVED_PUMPKIN, FACING, facing),
                flags::DEFAULT,
            );
        } else if matches!(
            state.block().name(),
            "minecraft:kelp"
                | "minecraft:twisting_vines"
                | "minecraft:weeping_vines"
                | "minecraft:cave_vines"
        ) && state.get(AGE)? < 25
        {
            level.play_sound(
                Some(actor.entity_id),
                pos,
                "minecraft:block.growing_plant.crop",
                1.0,
                1.0,
            );
            level.set_block(pos, set(state, AGE, 25), flags::DEFAULT);
        } else {
            return None;
        }
        return Some(UseResult::WoreTool);
    } else {
        return None;
    };
    level.set_block(pos, next, flags::DEFAULT);
    level.play_sound(Some(actor.entity_id), pos, sound, 1.0, 1.0);
    Some(UseResult::WoreTool)
}

/// Roll the interaction table against the original block, before the
/// harvested state replaces it. Keep the two berry pools separate.
pub(super) fn harvest(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    tool: &ItemStack,
    table: &str,
    drop_at: BlockPos,
) {
    let state = level.block(pos);
    let Some(world) = level.world_mut() else {
        return;
    };
    if !world.game_rules().get_bool("minecraft:block_drops", true) {
        return;
    }
    let mut rng = world.rng.clone();
    let stacks = crate::loot::interaction_drops(
        table,
        &crate::loot::Breaking {
            state,
            pos,
            tool,
            breaker: true,
            luck: 0.0,
            explosion_radius: None,
            block_at: &|at| world.block(at),
        },
        &mut rng,
    );
    world.rng = rng;
    level
        .effects
        .extend(stacks.into_iter().map(|stack| Effect::DropItem {
            pos: drop_at,
            stack,
        }));
}

/// Players and dispensers both finish placing the fluid before releasing a mob.
pub(crate) fn pour_at(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    source: BlockState,
) -> Option<BlockPos> {
    let old = level.block(pos);
    if old == block::VOID_AIR {
        return None;
    }
    let wet = (source == block::WATER)
        .then(|| old.with(WATERLOGGED, true))
        .flatten();
    let next = match wet {
        Some(wet) => wet,
        None if old.data().is_air()
            || old.data().is_replaceable()
            || !level.rules.counts_as_solid(old) =>
        {
            source
        }
        None => return None,
    };
    if old == next {
        return Some(pos);
    }
    if next == source && !old.data().is_air() && old.data().fluid.is_empty() {
        level.effects.push(Effect::Drops { pos, state: old });
        if !level.rules.is_fire(old) {
            level.level_event(
                None,
                glowberry_protocol::packets::block::LevelEvent::DESTROY_BLOCK,
                pos,
                i32::from(old.id()),
            );
        }
        level.set_block(pos, block::AIR, flags::DEFAULT);
    }
    if wet.is_some() {
        waterlog(level, pos, next);
        Some(pos)
    } else {
        level.set_block(pos, next, flags::DEFAULT).then_some(pos)
    }
}
