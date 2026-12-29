//! Tripwire and its hooks. A wire feels what is inside it and tells the
//! hook to its south or west, which works out the whole line: whether it
//! reaches a facing hook, and whether any wire in it is pressed.

use crate::block::Host;
use glowberry_data::{
    Aabb, BlockState, Property, block,
    property::{ATTACHED, DISARMED, Direction, FACING, POWERED},
};
use glowberry_protocol::packets::block::BlockPos;

use crate::block::{Behaviour, BlockWorld, DirectionExt, Felt, flags, relative};

/// How far a hook looks for its partner, in blocks.
const REACH: usize = 42;

/// How long a pressed wire or a tripped hook waits before looking again.
const RECHECK: u32 = 10;

impl<W: Host> Behaviour<W> {
    pub const TRIPWIRE: Self = Behaviour {
        on_write: |level, pos, state, old| {
            if old.block() != state.block() {
                tell_hooks(level, pos, state);
            }
        },
        // A wire that goes trips the line, as if something had walked into it.
        after_replacement: |level, pos, state, moved| {
            if !moved {
                tell_hooks(level, pos, state.with(POWERED, true).unwrap_or(state));
            }
        },
        // Shears cut the wire without setting the hooks off.
        before_break: |level, pos, state, actor| {
            let hand = actor.main_hand;
            if !hand.is_empty() && hand.item().name() == "minecraft:shears" {
                let cut = state.with(DISARMED, true).unwrap_or(state);
                level.set_block(pos, cut, 0);
            }
        },
        scheduled_tick: |level, pos, state| {
            if is(state, POWERED) {
                check(level, pos, state);
            }
        },
        ..Self::TRIPWIRE_SHAPE
    };

    pub const HOOK: Self = Behaviour {
        after_place: |level, pos, state| line_changed(level, pos, state, None, false),
        scheduled_tick: |level, pos, state| line_changed(level, pos, state, None, false),
        after_replacement: |level, pos, state, moved| {
            if moved {
                return;
            }
            if is(state, ATTACHED) || is(state, POWERED) {
                line_changed(level, pos, state, None, true);
            }
            if is(state, POWERED) {
                notify(level, pos, state);
            }
        },
        power: |_, _, state, _| 15 * u8::from(is(state, POWERED)),
        strong_power: |_, _, state, towards| {
            let into_holder = state.get(FACING).map(Direction::opposite) == Some(towards);
            15 * u8::from(into_holder && is(state, POWERED))
        },
        ..Self::WALL_ATTACHMENT
    };
}

pub fn is_tripwire(state: BlockState) -> bool {
    state.block() == block::TRIPWIRE.block()
}

fn is(state: BlockState, property: Property<bool>) -> bool {
    state.get(property) == Some(true)
}

/// Something is inside the wire's block: a slack wire looks at once.
pub fn entered<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    if !is(state, POWERED) {
        check(level, pos, state);
    }
}

/// A taut wire is a thin line; a slack one fills the lower half.
fn reach(pos: BlockPos, state: BlockState) -> Aabb {
    let [x, y, z] = [pos.x, pos.y, pos.z].map(f64::from);
    let (low, high) = if is(state, ATTACHED) {
        (0.0625, 0.15625)
    } else {
        (0.0, 0.5)
    };
    Aabb {
        min: [x, y + low, z],
        max: [x + 1.0, y + high, z + 1.0],
    }
}

fn check<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    let pressed = level.entities_in(&reach(pos, state), Felt::Anything) > 0;
    if pressed != is(state, POWERED) {
        let next = state.with(POWERED, pressed).unwrap_or(state);
        level.set_block(pos, next, flags::DEFAULT);
        tell_hooks(level, pos, next);
    }
    if pressed {
        level.schedule_tick(pos, RECHECK);
    }
}

/// Finds the hook that ends this wire's line to the south and to the west,
/// and has each work its line out with the wire as `state`.
fn tell_hooks<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    for direction in [Direction::South, Direction::West] {
        let mut at = pos;
        for distance in 1..REACH {
            at = relative(at, direction);
            let found = level.block(at);
            if found.block() == block::TRIPWIRE_HOOK.block() {
                if found.get(FACING) == Some(direction.opposite()) {
                    line_changed(level, at, found, Some((distance, state)), false);
                }
                break;
            }
            if !is_tripwire(found) {
                break;
            }
        }
    }
}

fn notify<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    let front = state.get(FACING).map(DirectionExt::opposite);
    let frame = level.initial_frame(front, Some(Direction::Up));
    level.fan(pos, state.block(), None, frame);
    if let Some(side) = front {
        level.fan(relative(pos, side), state.block(), None, frame);
    }
}

/// The click a hook makes for its change, if any. Power speaks first.
fn click<W: Host>(
    level: &mut BlockWorld<'_, W>,
    pos: BlockPos,
    was: (bool, bool),
    now: (bool, bool),
) {
    use glowberry_data::game_event::*;
    let (sound, pitch, event) = match (was, now) {
        ((_, false), (_, true)) => ("click_on", 0.6, BLOCK_ACTIVATE),
        ((_, true), (_, false)) => ("click_off", 0.5, BLOCK_DEACTIVATE),
        ((false, _), (true, _)) => ("attach", 0.7, BLOCK_ATTACH),
        ((true, _), (false, _)) => ("detach", 1.2 / level.varied(pos, 0.9, 0.2), BLOCK_DETACH),
        _ => return,
    };
    let sound = format!("minecraft:block.tripwire.{sound}");
    level.play_sound(None, pos, &sound, 0.4, pitch);
    level.emit_game_event(pos, event, level.block(pos));
}

/// Works out the line a hook at `pos` looks along and writes what follows:
/// the far hook first, then this one, then the wires between if the line
/// took hold or let go. `wire` is a wire of the line that is changing, by
/// its distance and the state to take it as, which need not be in the world
/// yet. A hook being `removed` only lets its partner go.
fn line_changed<W: Host>(
    level: &mut BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
    wire: Option<(usize, BlockState)>,
    removed: bool,
) {
    let Some(facing) = state.get(FACING) else {
        return;
    };
    // A hook that has gone has nothing to compare with, so it stays silent
    // and leaves the wires as they are.
    let was = if removed {
        (false, false)
    } else {
        (is(state, ATTACHED), is(state, POWERED))
    };
    let mut attached = !removed;
    let mut powered = false;
    let mut partner = 0;
    let mut wires = [None; REACH];
    let mut at = pos;
    for (distance, slot) in wires.iter_mut().enumerate().skip(1) {
        at = relative(at, facing);
        let found = level.block(at);
        if found.block() == block::TRIPWIRE_HOOK.block() {
            if found.get(FACING) == Some(facing.opposite()) {
                partner = distance;
            }
            break;
        }
        let changing = wire.filter(|&(index, _)| index == distance);
        let Some(found) = changing
            .map(|(_, state)| state)
            .or(Some(found).filter(|&found| is_tripwire(found)))
        else {
            attached = false;
            continue;
        };
        let disarmed = is(found, DISARMED);
        powered |= !disarmed && is(found, POWERED);
        *slot = Some(found);
        if changing.is_some() {
            level.schedule_tick(pos, RECHECK);
            attached &= !disarmed;
        }
    }
    attached &= partner > 1;
    powered &= attached;
    let now = (attached, powered);
    let dress = |hook: BlockState| {
        let hook = hook.with(ATTACHED, attached).unwrap_or(hook);
        hook.with(POWERED, powered).unwrap_or(hook)
    };
    if partner > 0 {
        let far = (0..partner).fold(pos, |at, _| relative(at, facing));
        let hook = dress(state.with(FACING, facing.opposite()).unwrap_or(state));
        level.set_block(far, hook, flags::DEFAULT);
        notify(level, far, hook);
        click(level, far, was, now);
    }
    click(level, pos, was, now);
    if !removed {
        let hook = dress(state);
        level.set_block(pos, hook, flags::DEFAULT);
        notify(level, pos, hook);
    }
    if was.0 != attached {
        let mut at = pos;
        for found in &wires[1..partner.max(1)] {
            at = relative(at, facing);
            // Each wire goes back as it was read, whatever has reshaped it
            // since: vanilla loses a connection this way too. One that has
            // gone stays gone.
            if let Some(found) = found
                && is_tripwire(level.block(at))
            {
                let found = found.with(ATTACHED, attached).unwrap_or(*found);
                level.set_block(at, found, flags::DEFAULT);
            }
        }
    }
}
