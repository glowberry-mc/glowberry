//! Blocks that react to a right click. Levers and buttons switch, and a few
//! blocks cycle a setting. Containers, workstations and the rest whose
//! behaviour isn't built yet still take the click, so the held block isn't
//! placed against them, as in vanilla.

use glowberry_data::{
    BlockId, BlockState,
    property::{CHARGES, COMPARATOR_MODE, Comparison, DELAY, HAS_RECORD, INVERTED, POWERED},
};
use glowberry_protocol::packets::block::{BlockHit, BlockPos, Hand};

use crate::block::{Effect, HeldItemChange};

use super::{Actor, Behaviour, BlockWorld, MOUNTED_BASE, Rules, flags, redstone, set};

fn use_respawn_block(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    _: BlockState,
    actor: &Actor<'_>,
) -> bool {
    level.effects.push(Effect::UseRespawnBlock {
        entity_id: actor.entity_id,
        pos,
    });
    true
}

pub(super) fn charge(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) -> bool {
    let Some(charges @ 0..=3) = state.get(CHARGES) else {
        return false;
    };
    level.set_block(pos, set(state, CHARGES, charges + 1), flags::DEFAULT);
    level.play_sound(None, pos, "minecraft:block.respawn_anchor.charge", 1.0, 1.0);
    true
}

pub(super) static ANCHOR: Behaviour = Behaviour {
    interact_item: |level, hit, state, actor, hand, item| {
        let pos = hit.pos;
        let charges = state.get(CHARGES).unwrap();
        if item.item().name() == "minecraft:glowstone" && charge(level, pos, state) {
            if !actor.creative {
                actor.used(level, item);
                level.effects.push(Effect::ChangeHeldItem {
                    entity_id: actor.entity_id,
                    hand,
                    change: HeldItemChange::Replace(item.with_count(item.count() - 1)),
                });
            }
            return true;
        }
        if hand == Hand::Off || actor.off_hand.item().name() == "minecraft:glowstone" && charges < 4
        {
            return false;
        }
        charges > 0 && use_respawn_block(level, pos, state, actor)
    },
    ..Behaviour::DEFAULT
};

/// Levers flip on each click.
pub static LEVER: Behaviour = Behaviour {
    interact: |level, pos, state, _| pull_lever(level, pos, state),
    after_replacement: redstone::switch_removed,
    power: |_, _, state, _| redstone::switch_power(state),
    strong_power: |_, _, state, towards| redstone::switch_strong_power(state, towards),
    ..MOUNTED_BASE
};

/// Buttons press on a click and pop back out after a while.
pub static BUTTON: Behaviour = Behaviour {
    interact: |level, pos, state, actor| press_button(level, pos, state, Some(actor.entity_id)),
    scheduled_tick: release_button,
    after_replacement: redstone::switch_removed,
    power: |_, _, state, _| redstone::switch_power(state),
    strong_power: |_, _, state, towards| redstone::switch_strong_power(state, towards),
    ..MOUNTED_BASE
};

pub(super) fn pull_lever(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) -> bool {
    let Some(powered) = state.get(POWERED) else {
        return false;
    };
    let pulled = set(state, POWERED, !powered);
    level.set_block(pos, pulled, flags::DEFAULT);
    redstone::notify_switch(level, pos, pulled);
    let pitch = if powered { 0.5 } else { 0.6 };
    level.play_sound(None, pos, "minecraft:block.lever.click", 0.3, pitch);
    true
}

/// Ticks a button stays in, by what it is made of.
fn press_ticks(state: BlockState) -> u32 {
    let name = state.block().name();
    if name.contains("stone_button") {
        20
    } else {
        30
    }
}

fn button_sound(state: BlockState, on: bool) -> String {
    let name = state.block().name();
    let set = if name.contains("stone_button") {
        "stone_button"
    } else if name.contains("bamboo") {
        "bamboo_wood_button"
    } else if name.contains("cherry") {
        "cherry_wood_button"
    } else if name.contains("crimson") || name.contains("warped") {
        "nether_wood_button"
    } else {
        "wooden_button"
    };
    let click = if on { "click_on" } else { "click_off" };
    format!("minecraft:block.{set}.{click}")
}

pub(super) fn press_button(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    except: Option<i32>,
) -> bool {
    match state.get(POWERED) {
        // Already in: the click is taken, nothing changes.
        Some(true) => true,
        Some(false) => {
            let pressed = set(state, POWERED, true);
            level.set_block(pos, pressed, flags::DEFAULT);
            redstone::notify_switch(level, pos, pressed);
            level.schedule_tick(pos, press_ticks(state));
            // The presser's client plays the click itself.
            let sound = button_sound(state, true);
            level.play_sound(except, pos, &sound, 1.0, 1.0);
            true
        }
        None => false,
    }
}

fn release_button(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
    if state.get(POWERED) == Some(true) {
        let released = set(state, POWERED, false);
        level.set_block(pos, released, flags::DEFAULT);
        redstone::notify_switch(level, pos, released);
        let sound = button_sound(state, false);
        level.play_sound(None, pos, &sound, 1.0, 1.0);
    }
}

/// Takes the click without doing anything yet.
fn take_click(_: &mut BlockWorld<'_>, _: BlockPos, _: BlockState, _: &Actor<'_>) -> bool {
    true
}

/// Opens a container screen for the clicking player.
fn open_menu(level: &mut BlockWorld<'_>, pos: BlockPos, _: BlockState, actor: &Actor<'_>) -> bool {
    level.open_menu(actor.entity_id, pos);
    true
}

fn cycle_delay(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    actor: &Actor<'_>,
) -> bool {
    let Some(delay) = state.get(DELAY).filter(|_| actor.may_build) else {
        return false;
    };
    level.set_block(pos, set(state, DELAY, delay % 4 + 1), flags::DEFAULT);
    true
}

fn toggle_comparator(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    actor: &Actor<'_>,
) -> bool {
    let Some(mode) = state.get(COMPARATOR_MODE).filter(|_| actor.may_build) else {
        return false;
    };
    let (next, pitch) = match mode {
        Comparison::Compare => (Comparison::Subtract, 0.55),
        Comparison::Subtract => (Comparison::Compare, 0.5),
    };
    let toggled = set(state, COMPARATOR_MODE, next);
    level.play_sound(None, pos, "minecraft:block.comparator.click", 0.3, pitch);
    level.set_block(pos, toggled, flags::SEND);
    redstone::refresh_output(level, pos, toggled);
    true
}

fn invert_detector(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    actor: &Actor<'_>,
) -> bool {
    let Some(inverted) = state.get(INVERTED).filter(|_| actor.may_build) else {
        return false;
    };
    let turned = set(state, INVERTED, !inverted);
    level.set_block(pos, turned, flags::SEND);
    super::redstone::measure_daylight(level, pos, turned);
    true
}

pub(super) fn sign(
    level: &mut BlockWorld<'_>,
    BlockHit { pos, .. }: BlockHit,
    _: BlockState,
    actor: &Actor<'_>,
    hand: Hand,
    _: &glowberry_protocol::item::ItemStack,
) -> bool {
    level.effects.push(Effect::UseSign {
        entity_id: actor.entity_id,
        pos,
        hand,
    });
    true
}

/// Jukeboxes only react with something in them.
fn when_filled(_: &mut BlockWorld<'_>, _: BlockPos, state: BlockState, _: &Actor<'_>) -> bool {
    state.get(HAS_RECORD) == Some(true)
}

/// Gives every vanilla block that reacts to a click its reaction.
pub fn register(rules: &mut Rules, block: BlockId, name: &str) {
    let ends = |suffix: &str| name.ends_with(suffix);
    let interact: super::super::Interact = match name {
        "repeater" => cycle_delay,
        "comparator" => toggle_comparator,
        "daylight_detector" => invert_detector,
        "jukebox" => when_filled,
        "crafting_table" | "chest" | "trapped_chest" | "barrel" | "furnace" | "blast_furnace"
        | "smoker" | "enchanting_table" | "anvil" | "chipped_anvil" | "damaged_anvil"
        | "grindstone" | "stonecutter" | "loom" | "cartography_table" | "smithing_table"
        | "dispenser" | "dropper" | "hopper" | "crafter" | "ender_chest" | "shulker_box"
        | "brewing_stand" | "beacon" => open_menu,
        _ if ends("copper_chest") || ends("_shulker_box") => open_menu,
        "bell" => take_click,
        _ if ends("_bed") => use_respawn_block,
        _ => return,
    };
    rules.set_interact(block, interact);
}
