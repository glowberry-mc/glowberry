use super::{self as redstone, super::set};
use crate::block::{Actor, Behaviour, BlockWorld, Felt, Host, flags};
use glowberry_data::game_event::{BLOCK_ACTIVATE, BLOCK_DEACTIVATE};
use glowberry_data::{
    Aabb, BlockState,
    property::{COMPARATOR_MODE, Comparison, DELAY, INVERTED, POWERED},
};
use glowberry_protocol::packets::block::BlockPos;
impl<W: Host> Behaviour<W> {
    /// Levers flip on each click.
    pub const LEVER: Self = Behaviour {
        interact: |level, pos, state, _| pull_lever(level, pos, state),
        after_replacement: redstone::switch_removed,
        notify_support_on_edit: true,
        power: |_, _, state, _| redstone::switch_power(state),
        strong_power: |_, _, state, towards| redstone::switch_strong_power(state, towards),
        ..Self::MOUNTED_BASE
    };

    /// Wooden buttons press on a click or when an arrow lands in them, and pop
    /// back out after a while.
    pub const BUTTON: Self = Behaviour {
        interact: |level, pos, state, actor| press_button(level, pos, state, Some(actor.entity_id)),
        arrow_inside: Some(|level, pos, state| {
            if state.get(POWERED) == Some(false) && holds_arrow(level, pos, state) {
                press_button(level, pos, state, None);
            }
        }),
        press_ticks: 30,
        scheduled_tick: release_button,
        after_replacement: redstone::switch_removed,
        notify_support_on_edit: true,
        power: |_, _, state, _| redstone::switch_power(state),
        strong_power: |_, _, state, towards| redstone::switch_strong_power(state, towards),
        ..Self::MOUNTED_BASE
    };

    /// Stone ones don't give way to an arrow and pop back out sooner.
    pub const STONE_BUTTON: Self = Behaviour {
        arrow_inside: None,
        press_ticks: 20,
        ..Self::BUTTON
    };
}

pub fn pull_lever<W: Host>(
    level: &mut BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
) -> bool {
    let Some(powered) = state.get(POWERED) else {
        return false;
    };
    let pulled = set(state, POWERED, !powered);
    level.set_block(pos, pulled, flags::DEFAULT);
    redstone::notify_switch(level, pos, pulled);
    if powered {
        // Vanilla blames nobody for the way back.
        level.emit_machine_event(pos, BLOCK_DEACTIVATE);
    } else {
        level.emit_game_event(pos, BLOCK_ACTIVATE, state);
    }
    let pitch = if powered { 0.5 } else { 0.6 };
    level.play_sound(None, pos, "minecraft:block.lever.click", 0.3, pitch);
    true
}

/// Whether an arrow keeps the button in. It has to reach the button as it
/// stands now, which is thinner once pressed.
fn holds_arrow<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, state: BlockState) -> bool {
    if level.behaviour(state).arrow_inside.is_none() {
        return false;
    }
    let corner = [pos.x, pos.y, pos.z].map(f64::from);
    state.outline().boxes().iter().any(|shape| {
        let area = Aabb {
            min: std::array::from_fn(|axis| corner[axis] + shape.min[axis]),
            max: std::array::from_fn(|axis| corner[axis] + shape.max[axis]),
        };
        level.entities_in(&area, Felt::Arrows) > 0
    })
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

pub fn press_button<W: Host>(
    level: &mut BlockWorld<'_, W>,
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
            level.schedule_tick(pos, level.behaviour(state).press_ticks);
            // The presser's client plays the click itself.
            level.emit_game_event(pos, BLOCK_ACTIVATE, state);
            let sound = button_sound(state, true);
            level.play_sound(except, pos, &sound, 1.0, 1.0);
            true
        }
        None => false,
    }
}

fn release_button<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    if state.get(POWERED) == Some(true) {
        if holds_arrow(level, pos, state) {
            level.schedule_tick(pos, level.behaviour(state).press_ticks);
            return;
        }
        let released = set(state, POWERED, false);
        level.set_block(pos, released, flags::DEFAULT);
        redstone::notify_switch(level, pos, released);
        level.emit_game_event(pos, BLOCK_DEACTIVATE, state);
        let sound = button_sound(state, false);
        level.play_sound(None, pos, &sound, 1.0, 1.0);
    }
}

pub(super) fn cycle_delay<W: Host>(
    level: &mut BlockWorld<'_, W>,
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

pub(super) fn toggle_comparator<W: Host>(
    level: &mut BlockWorld<'_, W>,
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

pub(super) fn invert_detector<W: Host>(
    level: &mut BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
    actor: &Actor<'_>,
) -> bool {
    let Some(inverted) = state.get(INVERTED).filter(|_| actor.may_build) else {
        return false;
    };
    let turned = set(state, INVERTED, !inverted);
    level.set_block(pos, turned, flags::SEND);
    level.emit_game_event(pos, glowberry_data::game_event::BLOCK_CHANGE, turned);
    super::measure_daylight(level, pos, turned);
    true
}
