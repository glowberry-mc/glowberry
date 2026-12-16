//! Doors, trapdoors and fence gates swing with redstone power, and a
//! powered hopper stops moving items.

use crate::block::Host;
use glowberry_data::{
    BlockState, FluidId,
    property::{DOUBLE_BLOCK_HALF, Direction, ENABLED, OPEN, POWERED, TallHalf, WATERLOGGED},
};
use glowberry_protocol::packets::block::BlockPos;

use super::super::set;
use crate::block::{BlockWorld, flags, relative};

/// What the block is made of, as its sounds name it.
fn material(state: BlockState) -> &'static str {
    let name = state.block().name();
    if name.contains("iron_") {
        "iron"
    } else if name.contains("copper_") {
        "copper"
    } else if name.contains("bamboo") {
        "bamboo_wood"
    } else if name.contains("cherry") {
        "cherry_wood"
    } else if name.contains("crimson") || name.contains("warped") {
        "nether_wood"
    } else {
        "wooden"
    }
}

/// The swing of a door (`door`), trapdoor (`trapdoor`) or gate.
pub fn swing_sound(state: BlockState, kind: &str, open: bool) -> String {
    let action = if open { "open" } else { "close" };
    match (kind, material(state)) {
        ("fence_gate", "wooden") => format!("minecraft:block.fence_gate.{action}"),
        (_, material) => format!("minecraft:block.{material}_{kind}.{action}"),
    }
}

/// A door answers to power at either half.
pub fn door_powered<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, state: BlockState) -> bool {
    let other = match state.get(DOUBLE_BLOCK_HALF) {
        Some(TallHalf::Upper) => Direction::Down,
        _ => Direction::Up,
    };
    level.is_powered(pos) || level.is_powered(relative(pos, other))
}

pub(super) fn swing_event(open: bool) -> u16 {
    if open {
        glowberry_data::game_event::BLOCK_OPEN
    } else {
        glowberry_data::game_event::BLOCK_CLOSE
    }
}

/// The other half follows through its shape update.
pub fn door_changed<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    let powered = door_powered(level, pos, state);
    // Its other half changing isn't news.
    if level.source() == state.block() || state.get(POWERED) == Some(powered) {
        return;
    }
    if state.get(OPEN) != Some(powered) {
        level.emit_game_event(pos, swing_event(powered), state);
        let sound = swing_sound(state, "door", powered);
        level.play_sound(None, pos, &sound, 1.0, 1.0);
    }
    let swung = set(set(state, POWERED, powered), OPEN, powered);
    level.set_block(pos, swung, flags::SEND);
}

pub fn trapdoor_changed<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    let powered = level.is_powered(pos);
    if state.get(POWERED) == Some(powered) {
        return;
    }
    if state.get(OPEN) != Some(powered) {
        level.emit_game_event(pos, swing_event(powered), state);
        let sound = swing_sound(state, "trapdoor", powered);
        level.play_sound(None, pos, &sound, 1.0, 1.0);
    }
    let swung = set(set(state, POWERED, powered), OPEN, powered);
    level.set_block(pos, swung, flags::SEND);
    if state.get(WATERLOGGED) == Some(true) {
        level.schedule_fluid(pos, FluidId::WATER, 5);
    }
}

pub fn gate_changed<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    let powered = level.is_powered(pos);
    if state.get(POWERED) == Some(powered) {
        return;
    }
    let swung = set(set(state, POWERED, powered), OPEN, powered);
    level.set_block(pos, swung, flags::SEND);
    if state.get(OPEN) != Some(powered) {
        level.emit_game_event(pos, swing_event(powered), state);
        let sound = swing_sound(state, "fence_gate", powered);
        level.play_sound(None, pos, &sound, 1.0, 1.0);
    }
}

/// The state a door, trapdoor or gate is placed in beside power.
pub fn placed(state: BlockState, powered: bool) -> BlockState {
    set(set(state, POWERED, powered), OPEN, powered)
}

/// Power turns a hopper off.
pub fn hopper_changed<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    let enabled = !level.is_powered(pos);
    if state.get(ENABLED) != Some(enabled) {
        level.set_block(pos, set(state, ENABLED, enabled), flags::SEND);
    }
}
