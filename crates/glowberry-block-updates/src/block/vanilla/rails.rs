//! The two ends of a rail determine its neighbours, including over steps.

use glowberry_data::{
    BlockState, block,
    property::{Axis, Direction, POWERED},
};
use glowberry_protocol::packets::block::BlockPos;

use super::{Behaviour, BlockWorld, Host, holds, waterlog};
use crate::block::{DirectionExt, HORIZONTAL, Support, flags, relative};

pub fn is_rail(state: BlockState) -> bool {
    matches!(
        state.block().name(),
        "minecraft:rail"
            | "minecraft:powered_rail"
            | "minecraft:detector_rail"
            | "minecraft:activator_rail"
    )
}

pub fn rise(state: BlockState) -> Option<Direction> {
    match state.get_str("shape") {
        Some("ascending_north") => Some(Direction::North),
        Some("ascending_south") => Some(Direction::South),
        Some("ascending_west") => Some(Direction::West),
        Some("ascending_east") => Some(Direction::East),
        _ => None,
    }
}

pub fn ends(state: BlockState) -> [Direction; 2] {
    use Direction::{East, North, South, West};
    match state.get_str("shape") {
        Some("east_west" | "ascending_east" | "ascending_west") => [East, West],
        Some("south_east") => [South, East],
        Some("south_west") => [South, West],
        Some("north_west") => [North, West],
        Some("north_east") => [North, East],
        _ => [North, South],
    }
}

fn nearby_rail<W: Host>(
    level: &BlockWorld<'_, W>,
    side: BlockPos,
) -> Option<(BlockPos, BlockState)> {
    [
        side,
        relative(side, Direction::Up),
        relative(side, Direction::Down),
    ]
    .into_iter()
    .find_map(|pos| {
        let state = level.block(pos);
        is_rail(state).then_some((pos, state))
    })
}

fn end_rail<W: Host>(
    level: &BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
    end: Direction,
) -> Option<(BlockPos, BlockState)> {
    let side = relative(pos, end);
    let side = if rise(state) == Some(end) {
        relative(side, Direction::Up)
    } else {
        side
    };
    nearby_rail(level, side)
}

fn links<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, state: BlockState) -> [bool; 4] {
    HORIZONTAL.map(|face| {
        ends(state).contains(&face)
            && end_rail(level, pos, state, face)
                .is_some_and(|(_, other)| ends(other).contains(&face.opposite()))
    })
}

fn accepts<W: Host>(
    level: &BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
    face: Direction,
) -> bool {
    let links = links(level, pos, state);
    links[face_index(face)] || links.into_iter().filter(|has_link| *has_link).count() < 2
}

fn face_index(face: Direction) -> usize {
    HORIZONTAL.into_iter().position(|dir| dir == face).unwrap()
}

fn rail_shape<W: Host>(
    level: &BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
    neighbours: [bool; 4],
    powered: bool,
) -> BlockState {
    let [south, west, north, east] = neighbours;
    let mut shape = match (north || south, east || west) {
        (true, false) => "north_south",
        (false, true) => "east_west",
        _ => state.get_str("shape").unwrap(),
    };
    // Power turns a junction the other way: the corners are tried in the
    // opposite order.
    if state.block() == block::RAIL.block() && powered {
        if north && west {
            shape = "north_west";
        } else if north && east {
            shape = "north_east";
        } else if south && west {
            shape = "south_west";
        } else if south && east {
            shape = "south_east";
        }
    } else if state.block() == block::RAIL.block() {
        if south && east {
            shape = "south_east";
        } else if south && west {
            shape = "south_west";
        } else if north && east {
            shape = "north_east";
        } else if north && west {
            shape = "north_west";
        }
    }
    let above = |face| is_rail(level.block(relative(relative(pos, face), Direction::Up)));
    shape = match shape {
        "north_south" if above(Direction::South) => "ascending_south",
        "north_south" if above(Direction::North) => "ascending_north",
        "east_west" if above(Direction::West) => "ascending_west",
        "east_west" if above(Direction::East) => "ascending_east",
        _ => shape,
    };
    state.with_str("shape", shape).unwrap()
}

fn on_place<W: Host>(
    level: &mut BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
    old: BlockState,
) {
    if state.block() == old.block() {
        return;
    }
    let shape = join(level, pos, state, false, flags::SEND);
    if shape.block() == block::DETECTOR_RAIL.block() {
        detect(level, pos, shape);
    } else if shape.block() != block::RAIL.block() {
        // A straight rail then looks at its power.
        level.notify(pos, shape.block());
    }
}

/// Points the rail at its neighbours and them at it. Returns its new state.
fn join<W: Host>(
    level: &mut BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
    powered: bool,
    flags: u32,
) -> BlockState {
    let candidates = HORIZONTAL.map(|face| {
        nearby_rail(level, relative(pos, face))
            .is_some_and(|(at, other)| accepts(level, at, other, face.opposite()))
    });
    let shape = rail_shape(level, pos, state, candidates, powered);
    level.set_block(pos, shape, flags);
    for end in ends(shape) {
        let Some((at, other)) = end_rail(level, pos, shape, end) else {
            continue;
        };
        let face = end.opposite();
        if accepts(level, at, other, face) {
            let mut links = links(level, at, other);
            links[face_index(face)] = true;
            let new = rail_shape(level, at, other, links, false);
            level.set_block(at, new, flags::DEFAULT);
        }
    }
    shape
}

fn carries_power(state: BlockState) -> bool {
    state.block() == block::POWERED_RAIL.block() || state.block() == block::ACTIVATOR_RAIL.block()
}

/// Whether a lit rail of the same kind passes power to this one from
/// further along the track, `forward` or back. Power runs through eight
/// rails from the one that is powered directly.
fn fed_along<W: Host>(
    level: &BlockWorld<'_, W>,
    mut pos: BlockPos,
    mut state: BlockState,
    forward: bool,
) -> bool {
    use Direction::{East, North, South, West};
    let kind = state.block();
    for _ in 0..8 {
        let along_x = ends(state) == [East, West];
        let step = match (along_x, forward) {
            (false, true) => South,
            (false, false) => North,
            (true, true) => West,
            (true, false) => East,
        };
        // Stepping up a slope finds the next rail one block higher.
        let climbs = rise(state) == Some(step);
        let mut next = relative(pos, step);
        if climbs {
            next = relative(next, Direction::Up);
        }
        let lit = |at: BlockPos| {
            let found = level.block(at);
            (found.block() == kind
                && (ends(found) == [East, West]) == along_x
                && found.get(POWERED) == Some(true))
            .then_some((at, found))
        };
        let Some((at, found)) = lit(next).or_else(|| {
            (!climbs)
                .then(|| lit(relative(next, Direction::Down)))
                .flatten()
        }) else {
            return false;
        };
        if level.is_powered(at) {
            return true;
        }
        (pos, state) = (at, found);
    }
    false
}

/// Powered and activator rails light when powered or fed along the track.
fn update_power<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    let powered = level.is_powered(pos)
        || fed_along(level, pos, state, true)
        || fed_along(level, pos, state, false);
    if state.get(POWERED) == Some(powered) {
        return;
    }
    let Some(lit) = state.with(POWERED, powered) else {
        return;
    };
    level.set_block(pos, lit, flags::DEFAULT);
    level.notify_neighbours(relative(pos, Direction::Down), state.block());
    if level.rules.experimental {
        notify_track(level, pos, state, false);
    }
    if rise(state).is_some() {
        level.notify_neighbours(relative(pos, Direction::Up), state.block());
    }
}

/// A plain rail where three tracks meet turns with power.
fn switch<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    let rails = HORIZONTAL
        .into_iter()
        .filter(|&face| nearby_rail(level, relative(pos, face)).is_some())
        .count();
    if rails == 3 && level.source().data().emits_redstone() {
        let powered = level.is_powered(pos);
        let candidates = HORIZONTAL.map(|face| {
            nearby_rail(level, relative(pos, face))
                .is_some_and(|(at, other)| accepts(level, at, other, face.opposite()))
        });
        if rail_shape(level, pos, state, candidates, powered) != state {
            join(level, pos, state, powered, flags::DEFAULT);
        }
    }
}

pub fn detect<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    let occupied = level.cart_signal(pos).is_some();
    if state.get(POWERED) != Some(occupied) {
        level.set_block(pos, state.with(POWERED, occupied).unwrap(), flags::DEFAULT);
        if level.rules.experimental {
            // Both ends hear from the block at that end, even on an
            // isolated detector. West precedes east on a straight track.
            let mut sides = ends(state);
            if sides[0] == Direction::East {
                sides.reverse();
            }
            for side in sides {
                let mut at = relative(pos, side);
                if rise(state) == Some(side) {
                    at = relative(at, Direction::Up);
                }
                level.notify(at, level.block(at).block());
            }
        } else {
            for end in ends(state) {
                if let Some((at, _)) = end_rail(level, pos, state, end) {
                    level.notify(at, state.block());
                }
            }
        }
        level.notify_neighbours(pos, state.block());
        level.notify_neighbours(relative(pos, Direction::Down), state.block());
    }
    if occupied {
        level.schedule_tick(pos, 20);
    }
    crate::block::redstone::notify_comparators(level, pos);
}

fn notify_track<W: Host>(
    level: &mut BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
    moved: bool,
) {
    if !moved && carries_power(state) {
        level.notify_neighbours(pos, state.block());
        level.notify_neighbours(relative(pos, Direction::Down), state.block());
    }
}

fn output(state: BlockState) -> u8 {
    15 * u8::from(state.block() == block::DETECTOR_RAIL.block() && state.get(POWERED) == Some(true))
}

impl<W: Host> Behaviour<W> {
    pub(crate) const EXPERIMENTAL_RAIL: Self = Behaviour {
        after_replacement: notify_track,
        on_write: |level, pos, state, old| {
            if old.block() == state.block() && state.block() == block::DETECTOR_RAIL.block() {
                if rise(state).is_some() {
                    level.notify_neighbours(relative(pos, Direction::Up), state.block());
                }
                level.notify_neighbours(pos, state.block());
                level.notify_neighbours(relative(pos, Direction::Down), state.block());
            } else {
                on_place(level, pos, state, old);
            }
        },
        ..Self::RAIL
    };
    pub const RAIL: Self = Behaviour {
        power: |_, _, state, _| output(state),
        strong_power: |_, _, state, towards| {
            if towards == Direction::Down {
                output(state)
            } else {
                0
            }
        },
        comparator_output: |level, pos, state, _| {
            if output(state) > 0 {
                level.cart_signal(pos).unwrap_or_default()
            } else {
                0
            }
        },
        scheduled_tick: |level, pos, state| {
            if output(state) > 0 {
                detect(level, pos, state);
            }
        },
        placement: |context, block| {
            let along = if context.look_horizontal().axis() == Axis::X {
                "east_west"
            } else {
                "north_south"
            };
            Some(waterlog(
                context,
                block.default_state().with_str("shape", along).unwrap(),
            ))
        },
        supported: |level, pos, _| holds(level, pos, Direction::Down, Support::Rim),
        on_write: on_place,
        neighbour_changed: |level, pos, state| {
            if !holds(level, pos, Direction::Down, Support::Rim)
                || rise(state).is_some_and(|face| {
                    !level.rules.face_supports(
                        level.block(relative(pos, face)),
                        Direction::Up,
                        Support::Rim,
                    )
                })
            {
                level.remove_unsupported(pos);
            } else if carries_power(state) {
                update_power(level, pos, state);
            } else if state.block() == block::RAIL.block() {
                switch(level, pos, state);
            }
        },
        schedule_neighbour_ticks: super::schedule_water,
        generation: Some(&Self::GENERATION_FIRM),
        ..Behaviour::DEFAULT
    };
}
