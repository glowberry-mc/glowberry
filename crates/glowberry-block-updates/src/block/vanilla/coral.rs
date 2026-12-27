//! Dry coral has a grace period. A pending tick checks for water again
//! so flooding the coral before the deadline saves it.

use crate::block::Host;
use glowberry_data::{
    BlockState,
    property::{FACING, WATERLOGGED},
};
use glowberry_protocol::packets::block::BlockPos;

use super::{
    Behaviour, BlockWorld, flags,
    plants::{schedule_water, survives},
    relative, set,
};
use crate::block::NEIGHBOUR_ORDER;

fn drying<W: Host>(
    level: &BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
) -> Option<BlockState> {
    if state.get(WATERLOGGED) == Some(true) {
        return None;
    }
    let dead = dead_form(state)?;
    NEIGHBOUR_ORDER
        .into_iter()
        .all(|side| !level.is_water(relative(pos, side)))
        .then_some(dead)
}

fn check<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    if drying(level, pos, state).is_some()
        && let Some(world) = level.world_mut()
    {
        let delay = 60 + world.coral_delay();
        level.schedule_tick_as(pos, state.block(), delay, 0);
    }
}

fn die<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    if let Some(dead) = drying(level, pos, state) {
        let mut next = set(dead, WATERLOGGED, false);
        if let Some(face) = state.get(FACING) {
            next = set(next, FACING, face);
        }
        level.set_block(pos, next, flags::SEND);
    }
}

fn dead_form(state: BlockState) -> Option<BlockState> {
    use glowberry_data::block::*;
    Some(match state.block().default_state() {
        TUBE_CORAL => DEAD_TUBE_CORAL,
        BRAIN_CORAL => DEAD_BRAIN_CORAL,
        BUBBLE_CORAL => DEAD_BUBBLE_CORAL,
        FIRE_CORAL => DEAD_FIRE_CORAL,
        HORN_CORAL => DEAD_HORN_CORAL,
        TUBE_CORAL_FAN => DEAD_TUBE_CORAL_FAN,
        BRAIN_CORAL_FAN => DEAD_BRAIN_CORAL_FAN,
        BUBBLE_CORAL_FAN => DEAD_BUBBLE_CORAL_FAN,
        FIRE_CORAL_FAN => DEAD_FIRE_CORAL_FAN,
        HORN_CORAL_FAN => DEAD_HORN_CORAL_FAN,
        TUBE_CORAL_WALL_FAN => DEAD_TUBE_CORAL_WALL_FAN,
        BRAIN_CORAL_WALL_FAN => DEAD_BRAIN_CORAL_WALL_FAN,
        BUBBLE_CORAL_WALL_FAN => DEAD_BUBBLE_CORAL_WALL_FAN,
        FIRE_CORAL_WALL_FAN => DEAD_FIRE_CORAL_WALL_FAN,
        HORN_CORAL_WALL_FAN => DEAD_HORN_CORAL_WALL_FAN,
        TUBE_CORAL_BLOCK => DEAD_TUBE_CORAL_BLOCK,
        BRAIN_CORAL_BLOCK => DEAD_BRAIN_CORAL_BLOCK,
        BUBBLE_CORAL_BLOCK => DEAD_BUBBLE_CORAL_BLOCK,
        FIRE_CORAL_BLOCK => DEAD_FIRE_CORAL_BLOCK,
        HORN_CORAL_BLOCK => DEAD_HORN_CORAL_BLOCK,
        _ => return None,
    })
}

impl<W: Host> Behaviour<W> {
    pub const CORAL_BLOCK: Self = Behaviour {
        after_place: check,
        schedule_neighbour_ticks: |level, change| check(level, change.pos, change.state),
        scheduled_tick: die,
        ..Behaviour::DEFAULT
    };
}

// Plants and fans also dry when a bucket drains the same block.
impl<W: Host> Behaviour<W> {
    pub const CORAL_PLANT: Self = Behaviour {
        on_write: |level, pos, state, _| check(level, pos, state),
        schedule_neighbour_ticks: |level, change| {
            if survives(level, change.pos, change.state) {
                check(level, change.pos, change.state);
            }
            schedule_water(level, change);
        },
        scheduled_tick: die,
        ..Behaviour::DEFAULT
    };
}
