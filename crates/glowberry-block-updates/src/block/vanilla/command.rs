//! Command blocks as the update engine sees them: what power, data and the
//! block behind make of them. The host keeps their commands and runs them.
//!
//! Written against the `command_*` layouts of `tools/redstone-probe`.

use super::{BlockWorld, Host};
use super::{DirectionExt, Family, relative};
use glowberry_data::{
    BlockState,
    property::{CONDITIONAL, Direction, FACING},
};
use glowberry_protocol::packets::block::BlockPos;

use crate::block::{Behaviour, Effect};

/// What sets a command block off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    /// Power arriving, once.
    Impulse,
    /// Every tick for as long as it is powered or always active.
    Repeat,
    /// The command block that points at it.
    Chain,
}

impl Trigger {
    pub fn of<W: Host>(level: &BlockWorld<'_, W>, state: BlockState) -> Option<Self> {
        match level.behaviour(state).family {
            Family::ImpulseCommand => Some(Self::Impulse),
            Family::RepeatingCommand => Some(Self::Repeat),
            Family::ChainCommand => Some(Self::Chain),
            _ => None,
        }
    }
}

/// The part of a command block's data that decides when it runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CommandSwitch {
    /// Whether it had power when a neighbour last changed.
    pub powered: bool,
    /// Always active: it needs no power.
    pub auto: bool,
    /// Whether the block behind had succeeded when this was last set off.
    pub met: bool,
    /// How many times its last command succeeded.
    pub successes: i32,
}

impl CommandSwitch {
    pub fn active(self) -> bool {
        self.powered || self.auto
    }

    pub fn signal(self) -> u8 {
        self.successes.clamp(0, 15) as u8
    }
}

/// The way a command block passes its chain on.
pub fn facing(state: BlockState) -> Direction {
    state.get(FACING).unwrap_or(Direction::North)
}

pub fn is_conditional(state: BlockState) -> bool {
    state.get(CONDITIONAL) == Some(true)
}

/// Whether a block may run as far as the one behind it goes. Any command
/// block there will do, whichever way it faces.
pub fn condition<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, state: BlockState) -> bool {
    if !is_conditional(state) {
        return true;
    }
    let behind = relative(pos, facing(state).opposite());
    Trigger::of(level, level.block(behind)).is_some()
        && level
            .world()
            .and_then(|world| world.command_switch(behind))
            .is_some_and(|switch| switch.successes > 0)
}

/// Works out the condition and asks for the tick the command runs on.
pub fn set_off<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    let met = condition(level, pos, state);
    let Some(world) = level.world_mut() else {
        return;
    };
    let Some(switch) = world.command_switch(pos) else {
        return;
    };
    if switch.met != met {
        world.set_command_switch(pos, CommandSwitch { met, ..switch });
    }
    level.schedule_tick(pos, 1);
}

/// New data was written to the block. Turning `auto` on sets off a block
/// that has no power, unless it only follows others.
pub fn data_changed<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, was_auto: bool) {
    let state = level.block(pos);
    if matches!(Trigger::of(level, state), None | Some(Trigger::Chain)) {
        return;
    }
    if let Some(switch) = level.world().and_then(|world| world.command_switch(pos))
        && switch.auto
        && !was_auto
        && !switch.powered
    {
        set_off(level, pos, state);
    }
}

/// Reads the power again. Only its arrival sets a block off.
pub fn power_changed<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    let Some(switch) = level.world().and_then(|world| world.command_switch(pos)) else {
        return;
    };
    let powered = level.is_powered(pos);
    if powered == switch.powered {
        return;
    }
    let world = level.world_mut().expect("it has a switch");
    world.set_command_switch(pos, CommandSwitch { powered, ..switch });
    if powered && !switch.auto && Trigger::of(level, state) != Some(Trigger::Chain) {
        set_off(level, pos, state);
    }
}

impl<W: Host> Behaviour<W> {
    pub const COMMAND: Self = Behaviour {
        neighbour_changed: power_changed,
        scheduled_tick: |level, pos, _| level.effects.push(Effect::Command { pos }),
        comparator_output: |level, pos, _, _| {
            level
                .world()
                .and_then(|world| world.command_switch(pos))
                .map_or(0, CommandSwitch::signal)
        },
        interact: |level, pos, _, actor| {
            if actor.operator {
                level.open_menu(actor.entity_id, pos);
            }
            actor.operator
        },
        ..Self::LOOKING_AWAY
    };
}
