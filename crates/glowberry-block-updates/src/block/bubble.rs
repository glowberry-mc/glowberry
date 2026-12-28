//! Bubble columns occupy full water sources and keep their direction in the block state.

use glowberry_data::{
    BlockState, FluidId, block,
    property::{DRAG, Direction},
};
use glowberry_protocol::packets::block::BlockPos;

use super::{Behaviour, BlockWorld, Host, NeighbourChange, flags, relative};

const START_DELAY: u32 = 20;
const RECHECK_DELAY: u32 = 5;

impl<W: Host> Behaviour<W> {
    pub const COLUMN_WATER: Self = Behaviour {
        on_write: |level, pos, state, _| schedule_start(level, pos, state),
        neighbour_changed: schedule_start,
        schedule_neighbour_ticks: |level, change| {
            if change.direction == Direction::Down {
                schedule_start(level, change.pos, change.state);
            }
        },
        scheduled_tick: |level, pos, state| {
            if state == block::WATER {
                rebuild(level, pos, state);
            }
        },
        ..Behaviour::DEFAULT
    };
}

impl<W: Host> Behaviour<W> {
    pub const BUBBLE_COLUMN: Self = Behaviour {
        wakes_beside_bubble: true,
        schedule_neighbour_ticks: |level, change: NeighbourChange| {
            level.schedule_fluid(change.pos, FluidId::WATER, 5);
            if change.direction == Direction::Down
                || (change.direction == Direction::Up && change.neighbour == block::WATER)
                || direction_from::<W>(
                    level.rules,
                    level.block(relative(change.pos, Direction::Down)),
                )
                .is_none()
            {
                level.schedule_shape_tick(change, RECHECK_DELAY);
            }
        },
        scheduled_tick: rebuild,
        ..Behaviour::DEFAULT
    };
}

pub fn drag(state: BlockState) -> Option<bool> {
    if state.block() == block::BUBBLE_COLUMN.block() {
        state.get(DRAG)
    } else {
        None
    }
}

pub fn column(drag: bool) -> BlockState {
    block::BUBBLE_COLUMN
        .with(DRAG, drag)
        .expect("column direction")
}

fn direction_from<W: Host>(rules: &W::Rules, below: BlockState) -> Option<bool> {
    drag(below).or_else(|| rules.bubble_base(below))
}

fn schedule_start<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    if state == block::WATER
        && can_occupy(state)
        && level
            .rules
            .bubble_base(level.block(relative(pos, Direction::Down)))
            .is_some()
    {
        level.schedule_tick_as(pos, state.block(), START_DELAY, 0);
    }
}

fn can_occupy(state: BlockState) -> bool {
    // Existing bubbles still carry a base change through the whole column
    // when a reload has stopped new bubbles forming in water.
    drag(state).is_some()
        || state == block::WATER
            && glowberry_data::tags::fluid::BUBBLE_COLUMN_CAN_OCCUPY.contains(FluidId::WATER.0)
}

fn rebuild<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    let direction = direction_from::<W>(level.rules, level.block(relative(pos, Direction::Down)));
    let replacement = direction
        .filter(|_| can_occupy(state))
        .map_or(block::WATER, column);
    if state != replacement {
        level.set_block(pos, replacement, flags::SEND);
    }
    let mut above = relative(pos, Direction::Up);
    while can_occupy(level.block(above)) && level.set_block(above, replacement, flags::SEND) {
        above = relative(above, Direction::Up);
    }
}
