//! Stage a power change in breadth-first order. A falling edge first cuts
//! the affected paths, then lights them again from surviving inputs. Only
//! the final strengths are written, in order of first discovery.
use super::*;
use crate::block::{
    orientation::{Frame, Start},
    vanilla::Family,
};
use Direction::{Down, Up};
use std::collections::{HashMap, VecDeque};

impl<W: Host> Behaviour<W> {
    pub(crate) const EXPERIMENTAL_WIRE: Self = Behaviour {
        family: Family::Wire,
        neighbour_changed: |level, pos, state| {
            if level.source() == state.block() {
                return;
            }
            if !wire_base(level, pos) {
                level.effects.push(Effect::Drops { pos, state });
                level.set_block(pos, block::AIR, flags::DEFAULT);
            } else {
                settle(level, pos, level.incoming, false);
            }
        },
        on_write: |level, pos, state, old| {
            if old.block() != state.block() {
                settle(level, pos, None, true);
                for d in [Up, Down] {
                    level.notify_neighbours(relative(pos, d), state.block());
                }
                notify_neighbouring_wires(level, pos);
            }
        },
        after_replacement: |level, pos, state, moved| {
            if !moved {
                for d in POWER_ORDER {
                    level.notify_neighbours(relative(pos, d), state.block());
                }
                settle(level, pos, None, false);
                notify_neighbouring_wires(level, pos);
            }
        },
        ..Self::WIRE
    };
}

// Read power downhill only through a conductor. Still visit a lower
// wire when the support has just gone so it can lose that power.
#[derive(Clone, Copy)]
enum Walk {
    Inputs,
    Outputs,
}

fn paths<W: Host>(
    level: &BlockWorld<'_, W>,
    pos: BlockPos,
    frame: Frame,
    walk: Walk,
    mut visit: impl FnMut(BlockPos, Frame),
) {
    let covered = level.block(relative(pos, Up)).data().conducts_redstone();
    for height in [None, Some(Down), Some(Up)] {
        for side in frame.horizontal() {
            let beside = relative(pos, side);
            let at = match height {
                None => beside,
                Some(Down) if !level.block(beside).data().conducts_redstone() => {
                    relative(beside, Down)
                }
                Some(Up) if !covered => relative(beside, Up),
                _ => continue,
            };
            if !is_wire(level.block(at)) {
                continue;
            }
            if !matches!((walk, height), (Walk::Inputs, Some(Up)))
                || level.block(beside).data().conducts_redstone()
            {
                visit(at, frame.turn(side));
            }
        }
    }
}

fn settle<W: Host>(
    level: &mut BlockWorld<'_, W>,
    origin: BlockPos,
    incoming: Option<Frame>,
    placed: bool,
) {
    let wire = block::REDSTONE_WIRE.block();
    let frame = incoming
        .unwrap_or_else(|| level.draw_frame(origin, wire, Start::Wire))
        .flat();
    let state = level.block(origin);
    let mut power = HashMap::new();
    let mut changed = Vec::new();
    let mut pending = VecDeque::new();
    if is_wire(state) {
        pending.push_back((origin, frame));
    } else {
        paths(level, origin, frame, Walk::Outputs, |at, dir| {
            pending.push_back((at, dir))
        });
    }
    let mut relight = VecDeque::new();
    while let Some((pos, dir)) = pending.pop_front() {
        let previous = wire_power(level.block(pos));
        let old = power.get(&pos).copied().unwrap_or(previous);
        let mut next = 0;
        for side in POWER_ORDER {
            let at = relative(pos, side);
            next = next.max(level.power_given(at, level.block(at), side.opposite(), Wires::Ignore));
        }
        paths(level, pos, dir, Walk::Inputs, |at, _| {
            let value = power
                .get(&at)
                .copied()
                .unwrap_or_else(|| wire_power(level.block(at)));
            next = next.max(value.saturating_sub(1));
        });
        if old == next && pos == origin {
            // Removing a ceiling can open a path without changing this wire.
            paths(level, pos, dir, Walk::Outputs, |at, direction| {
                if wire_power(level.block(at)) + 1 < next {
                    pending.push_back((at, direction));
                }
            });
        } else if old != next {
            let falling = next < old;
            if power.insert(pos, if falling { 0 } else { next }).is_none() {
                changed.push((pos, dir));
            }
            if falling {
                relight.push_back((pos, dir));
            }
            paths(level, pos, dir, Walk::Outputs, |at, direction| {
                let value = power
                    .get(&at)
                    .copied()
                    .unwrap_or_else(|| wire_power(level.block(at)));
                if (falling && value > 0 && value < old) || (!falling && value + 1 < next) {
                    pending.push_back((at, direction));
                }
            });
        }
        if pending.is_empty() {
            std::mem::swap(&mut pending, &mut relight);
        }
    }
    changed.retain(|&(pos, _)| {
        let state = level.block(pos);
        let value = power[&pos];
        if !is_wire(state) || wire_power(state) == value {
            return false;
        }
        let keep = if placed && pos == origin {
            0
        } else {
            flags::KEEP_WIRE_SHAPE
        };
        level.set_block(pos, state.with(POWER, value).unwrap(), flags::SEND | keep);
        true
    });
    for &(pos, dir) in &changed {
        let state = level.block(pos);
        for side in dir.horizontal().into_iter().chain([Down]) {
            if side != Down && state.get_str(face_side(side)) == Some("none") {
                continue;
            }
            let at = relative(pos, side);
            let next = if side == Down { dir } else { dir.turn(side) };
            level.notify_from_wire(at, wire, next);
            if level.block(at).data().conducts_redstone() {
                for out in next.horizontal().into_iter().chain([Down, Up]) {
                    if out != side.opposite() {
                        let frame = if out.is_horizontal() {
                            next.turn(out)
                        } else {
                            next
                        };
                        level.notify_from_wire(relative(at, out), wire, frame);
                    }
                }
            }
        }
    }
    if let Some(world) = level.world_mut() {
        world.wire_orientations(&changed);
    }
}
