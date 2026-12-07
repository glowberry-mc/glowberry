//! Power sources and consumers with one rule each: the redstone block, the
//! lamp, levers and buttons.

use patinamc_data::{
    BlockState,
    property::{LIT, POWERED},
};
use patinamc_protocol::packets::block::BlockPos;

use super::super::{attached::holder_direction, set};
use crate::block::{Behaviour, BlockWorld, flags, relative};

pub static REDSTONE_BLOCK: Behaviour = Behaviour {
    power: |_, _, _, _| 15,
    ..Behaviour::DEFAULT
};

/// Lamps light at once and go out four ticks after losing power, which
/// hides flicker.
pub static LAMP: Behaviour = Behaviour {
    placement: |context, block| {
        Some(set(
            block.default_state(),
            LIT,
            context.level.is_powered(context.pos()),
        ))
    },
    neighbour_changed: |level, pos, state| {
        let lit = state.get(LIT) == Some(true);
        if lit == level.is_powered(pos) {
            return;
        }
        if lit {
            level.schedule_tick(pos, 4);
        } else {
            level.set_block(pos, set(state, LIT, true), flags::SEND);
        }
    },
    scheduled_tick: |level, pos, state| {
        if state.get(LIT) == Some(true) && !level.is_powered(pos) {
            level.set_block(pos, set(state, LIT, false), flags::SEND);
        }
    },
    ..Behaviour::DEFAULT
};

/// A lever or button powers its neighbours, and strongly the block it is
/// mounted on.
pub fn switch_power(state: BlockState) -> u8 {
    if state.get(POWERED) == Some(true) {
        15
    } else {
        0
    }
}

pub fn switch_strong_power(state: BlockState, towards: patinamc_data::property::Direction) -> u8 {
    if towards == holder_direction(state) {
        switch_power(state)
    } else {
        0
    }
}

/// A switch that changed tells its own neighbours and those of the block it
/// is mounted on, which it powers strongly.
pub fn notify_switch(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
    level.notify_neighbours(pos);
    level.notify_neighbours(relative(pos, holder_direction(state)));
}

pub fn switch_removed(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState, moved: bool) {
    if !moved && state.get(POWERED) == Some(true) {
        notify_switch(level, pos, state);
    }
}
