//! The two ends of a rail determine its neighbours, including over steps.

use patinamc_data::{
    BlockState, block,
    property::{Axis, Direction},
};
use patinamc_protocol::packets::block::BlockPos;

use super::{Behaviour, BlockWorld, plants::holds, waterlog};
use crate::block::{DirectionExt, HORIZONTAL, Support, flags, relative};

fn is_rail(state: BlockState) -> bool {
    matches!(
        state.block().name(),
        "minecraft:rail"
            | "minecraft:powered_rail"
            | "minecraft:detector_rail"
            | "minecraft:activator_rail"
    )
}

fn rise(state: BlockState) -> Option<Direction> {
    match state.get_str("shape") {
        Some("ascending_north") => Some(Direction::North),
        Some("ascending_south") => Some(Direction::South),
        Some("ascending_west") => Some(Direction::West),
        Some("ascending_east") => Some(Direction::East),
        _ => None,
    }
}

fn ends(state: BlockState) -> [Direction; 2] {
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

fn nearby_rail(level: &BlockWorld<'_>, side: BlockPos) -> Option<(BlockPos, BlockState)> {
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

fn end_rail(
    level: &BlockWorld<'_>,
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

fn links(level: &BlockWorld<'_>, pos: BlockPos, state: BlockState) -> [bool; 4] {
    HORIZONTAL.map(|face| {
        ends(state).contains(&face)
            && end_rail(level, pos, state, face)
                .is_some_and(|(_, other)| ends(other).contains(&face.opposite()))
    })
}

fn accepts(level: &BlockWorld<'_>, pos: BlockPos, state: BlockState, face: Direction) -> bool {
    let links = links(level, pos, state);
    links[face_index(face)] || links.into_iter().filter(|has_link| *has_link).count() < 2
}

fn face_index(face: Direction) -> usize {
    HORIZONTAL.into_iter().position(|dir| dir == face).unwrap()
}

fn rail_shape(
    level: &BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    neighbours: [bool; 4],
) -> BlockState {
    let [south, west, north, east] = neighbours;
    let mut shape = match (north || south, east || west) {
        (true, false) => "north_south",
        (false, true) => "east_west",
        _ => state.get_str("shape").unwrap(),
    };
    // The last matching corner wins on an unpowered junction.
    if state.block() == block::RAIL.block() {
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

fn on_place(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState, old: BlockState) {
    if state.block() == old.block() {
        return;
    }
    let candidates = HORIZONTAL.map(|face| {
        nearby_rail(level, relative(pos, face))
            .is_some_and(|(at, other)| accepts(level, at, other, face.opposite()))
    });
    let shape = rail_shape(level, pos, state, candidates);
    level.set_block(pos, shape, flags::SEND);
    for end in ends(shape) {
        let Some((at, other)) = end_rail(level, pos, shape, end) else {
            continue;
        };
        let face = end.opposite();
        if accepts(level, at, other, face) {
            let mut links = links(level, at, other);
            links[face_index(face)] = true;
            let new = rail_shape(level, at, other, links);
            level.set_block(at, new, flags::DEFAULT);
        }
    }
}

pub static RAIL: Behaviour = Behaviour {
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
        }
    },
    schedule_neighbour_ticks: super::plants::schedule_water,
    generation: Some(&super::simple::GENERATION_FIRM),
    ..Behaviour::DEFAULT
};
