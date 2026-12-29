//! Redstone torches: on unless the block they hang on is powered, two ticks
//! behind it, and burnt out for a while after switching too often.

use crate::block::Host;
use glowberry_data::{
    BlockState,
    property::{Direction, FACING, LIT},
};
use glowberry_protocol::packets::block::BlockPos;

use super::super::set;
use crate::block::{
    Behaviour, BlockWorld, DirectionExt, flags,
    redstone::{POWER_ORDER, Wires},
    relative,
};

/// The level event for a torch fizzling out.
const BURNT_OUT: i32 = 1502;
/// A torch that goes out this many times within [`MEMORY`] ticks burns out.
const MAX_TOGGLES: usize = 8;
const MEMORY: i64 = 60;
const RECOVERY: u32 = 160;

impl<W: Host> Behaviour<W> {
    pub const REDSTONE_TORCH: Self = Behaviour {
        neighbour_changed,
        scheduled_tick: tick,
        on_write: |level, pos, state, _| notify_around(level, pos, state),
        after_replacement: |level, pos, state, moved| {
            if !moved {
                notify_around(level, pos, state);
            }
        },
        power: |_, _, state, towards| {
            if state.get(LIT) == Some(true) && towards != holder(state) {
                15
            } else {
                0
            }
        },
        strong_power: |_, _, state, towards| {
            if state.get(LIT) == Some(true) && towards == Direction::Up {
                15
            } else {
                0
            }
        },
        ..Self::TORCH
    };

    pub const REDSTONE_WALL_TORCH: Self = Behaviour {
        placement: Self::WALL_TORCH.placement,
        supported: Self::WALL_TORCH.supported,
        reshape: Self::WALL_TORCH.reshape,
        ..Self::REDSTONE_TORCH
    };
}

/// Towards the block the torch hangs on.
fn holder(state: BlockState) -> Direction {
    state
        .get(FACING)
        .map_or(Direction::Down, DirectionExt::opposite)
}

/// Everything a torch powers hears when it changes, including the
/// neighbours of the block above, which it powers strongly.
fn notify_around<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    let front = holder(state);
    let frame = level.initial_frame(front.is_horizontal().then_some(front), Some(Direction::Up));
    for direction in POWER_ORDER {
        level.fan(
            relative(pos, direction),
            state.block(),
            None,
            frame.map(|f| f.turn(direction)),
        );
    }
}

fn holder_powered<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, state: BlockState) -> bool {
    let towards = holder(state);
    level.power_from(relative(pos, towards), towards.opposite(), Wires::Count) > 0
}

fn neighbour_changed<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    if state.get(LIT) == Some(holder_powered(level, pos, state))
        && !level.tick_runs_now(pos, state.block())
    {
        level.schedule_tick(pos, 2);
    }
}

fn tick<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    let powered = holder_powered(level, pos, state);
    let now = level.game_time();
    if let Some(world) = level.world_mut() {
        let stale = world
            .torch_toggles()
            .iter()
            .take_while(|&&(_, when)| now - when > MEMORY)
            .count();
        world.torch_toggles().drain(..stale);
    }
    if state.get(LIT) == Some(true) {
        if powered {
            level.set_block(pos, set(state, LIT, false), flags::DEFAULT);
            if toggled_too_often(level, pos, true) {
                level.level_event(None, BURNT_OUT, pos, 0);
                level.schedule_tick(pos, RECOVERY);
            }
        }
    } else if !powered && !toggled_too_often(level, pos, false) {
        level.set_block(pos, set(state, LIT, true), flags::DEFAULT);
    }
}

fn toggled_too_often<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, record: bool) -> bool {
    let now = level.game_time();
    let Some(world) = level.world_mut() else {
        return false;
    };
    if record {
        world.torch_toggles().push((pos, now));
    }
    world
        .torch_toggles()
        .iter()
        .filter(|&&(at, _)| at == pos)
        .nth(MAX_TOGGLES - 1)
        .is_some()
}
