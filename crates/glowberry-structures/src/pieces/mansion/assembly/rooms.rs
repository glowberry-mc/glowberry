//! Fits doors, partitions and room templates into each floor.

use glowberry_features::random::CarverRandom;

use super::{
    Building, Cell, Direction, East, Half, North, Quarter, South, ThreeQuarters, Unflipped,
    Unturned, West, tile,
};
use crate::pieces::mansion::plan::{Bay, Door, Grid, Room, Size, cells};
use crate::transform::{Mirror, Rotation};

use Mirror::{FrontBack, LeftRight};

pub(super) fn furnish(
    building: &mut Building,
    floor: &Grid<Bay>,
    rooms: &Grid<Room>,
    storey: usize,
    random: &mut CarverRandom,
) {
    let y = [0, 8, 19][storey];
    let upper = storey != 0;
    for cell in cells().filter(|&p| floor.get(p) == Bay::Corridor) {
        building.at("corridor_floor", cell, y, [0; 2], Unturned);
        for (side, name, offset, lift) in [
            (North, "carpet_north", [1, 0], 1),
            (East, "carpet_east", [5, 1], 1),
            (
                South,
                if upper {
                    "carpet_south_2"
                } else {
                    "carpet_south_1"
                },
                [-1, 5],
                0,
            ),
            (
                West,
                if upper {
                    "carpet_west_2"
                } else {
                    "carpet_west_1"
                },
                [-1, -1],
                0,
            ),
        ] {
            let near = side.step(cell);
            if floor.get(near) == Bay::Corridor || rooms.get(near).carpet {
                building.at(name, cell, y + lift, offset, Unturned);
            }
        }
    }

    let wall = if upper {
        "indoors_wall_2"
    } else {
        "indoors_wall_1"
    };
    let door = if upper {
        "indoors_door_2"
    } else {
        "indoors_door_1"
    };
    for cell in cells()
        .filter(|&p| floor.get(p) == Bay::Room || (storey == 2 && floor.get(p) == Bay::Landing))
    {
        let room = rooms.get(cell);
        let entrance = if room.door == Door::Corridor {
            let connects = |d: Direction| floor.get(d.step(cell)) == Bay::Corridor;
            let choices = Direction::COMPASS.into_iter().filter(|&d| connects(d));
            let index = random.below(choices.clone().count() as i32) as usize;
            choices.into_iter().nth(index)
        } else {
            None
        };
        for (side, offset, rotation) in [
            (West, [-1, 0], Unturned),
            (East, [7, 0], Unturned),
            (South, [6, 7], Quarter),
            (North, [6, -1], Quarter),
        ] {
            let near = side.step(cell);
            let partition = if matches!(side, West | South) {
                floor.get(near).inside() && rooms.get(near).group != room.group
            } else {
                floor.get(near) == Bay::Corridor && !(storey == 2 && room.carpet)
            };
            if partition {
                building.at(
                    if entrance == Some(side) { door } else { wall },
                    cell,
                    y,
                    offset,
                    rotation,
                );
            }
        }
        if room.door == Door::None {
            continue;
        }
        let same = |d: Direction| rooms.get(d.step(cell)).group == room.group;
        let chosen = match room.size {
            Size::Single => single(entrance, upper, random),
            Size::Long => {
                let length = Direction::COMPASS
                    .into_iter()
                    .find(|&d| same(d))
                    .expect("a long room has a second cell");
                long(entrance, length, upper, room.stairs, random)
            }
            Size::Square => square(entrance, same, upper, random),
        };
        let [x, y, z] = tile(cell, y);
        building.add(
            chosen.name,
            [x + chosen.offset[0], y, z + chosen.offset[1]],
            chosen.rotation,
            chosen.mirror,
        );
    }
}

struct Furnishing {
    name: &'static str,
    offset: Cell,
    rotation: Rotation,
    mirror: Mirror,
}

fn choose(random: &mut CarverRandom, names: &[&'static str]) -> &'static str {
    names[random.below(names.len() as i32) as usize]
}

fn single(door: Option<Direction>, upper: bool, random: &mut CarverRandom) -> Furnishing {
    let name = if upper {
        choose(random, &["1x1_b1", "1x1_b2", "1x1_b3", "1x1_b4", "1x1_b5"])
    } else {
        choose(random, &["1x1_a1", "1x1_a2", "1x1_a3", "1x1_a4", "1x1_a5"])
    };
    let (offset, rotation) = match door {
        Some(South) => ([6, 0], Quarter),
        Some(West) => ([6, 6], Half),
        Some(North) => ([0, 6], ThreeQuarters),
        Some(East) | None => ([0, 0], Unturned),
    };
    let name = if door.is_none() {
        choose(random, &["1x1_as1", "1x1_as2", "1x1_as3", "1x1_as4"])
    } else {
        name
    };
    Furnishing {
        name,
        offset,
        rotation,
        mirror: Unflipped,
    }
}

fn long(
    door: Option<Direction>,
    length: Direction,
    upper: bool,
    stairs: bool,
    random: &mut CarverRandom,
) -> Furnishing {
    let Some(door) = door else {
        let name = if upper {
            choose(random, &["1x2_se1"])
        } else {
            choose(random, &["1x2_s1", "1x2_s2"])
        };
        let (offset, rotation) = if length == South {
            ([0, 0], Unturned)
        } else {
            ([14, 0], Quarter)
        };
        return Furnishing {
            name,
            offset,
            rotation,
            mirror: Unflipped,
        };
    };
    let end = door.turn(2) == length;
    let name = match (upper, end, stairs) {
        (false, false, _) => choose(
            random,
            &[
                "1x2_a1", "1x2_a2", "1x2_a3", "1x2_a4", "1x2_a5", "1x2_a6", "1x2_a7", "1x2_a8",
                "1x2_a9",
            ],
        ),
        (false, true, _) => choose(random, &["1x2_b1", "1x2_b2", "1x2_b3", "1x2_b4", "1x2_b5"]),
        (true, false, true) => "1x2_c_stairs",
        (true, true, true) => "1x2_d_stairs",
        (true, false, false) => choose(random, &["1x2_c1", "1x2_c2", "1x2_c3", "1x2_c4"]),
        (true, true, false) => choose(random, &["1x2_d1", "1x2_d2", "1x2_d3", "1x2_d4", "1x2_d5"]),
    };
    let (offset, rotation, mirror) = match (door, length) {
        (South, West) => ([6, 0], Quarter, Unflipped),
        (South, North) => ([0, -8], Unturned, Unflipped),
        (South, East) => ([0, 0], Quarter, LeftRight),
        (West, South) => ([6, 0], Unturned, FrontBack),
        (West, North) => ([6, 6], Half, Unflipped),
        (West, East) => ([14, 0], Quarter, Unflipped),
        (North, South) => ([6, 14], Half, Unflipped),
        (North, West) => ([6, 6], Quarter, FrontBack),
        (North, East) => ([0, 6], ThreeQuarters, Unflipped),
        (East, South) => ([0, 0], Unturned, Unflipped),
        (East, West) => ([-8, 6], ThreeQuarters, Unflipped),
        (East, North) => ([0, 6], Unturned, LeftRight),
        _ => unreachable!("the door faces out of the room"),
    };
    Furnishing {
        name,
        offset,
        rotation,
        mirror,
    }
}

fn square(
    door: Option<Direction>,
    same: impl Fn(Direction) -> bool,
    upper: bool,
    random: &mut CarverRandom,
) -> Furnishing {
    let Some(door) = door else {
        return Furnishing {
            name: "2x2_s1",
            offset: [0, 0],
            rotation: Unturned,
            mirror: Unflipped,
        };
    };
    let name = if upper {
        choose(random, &["2x2_b1", "2x2_b2", "2x2_b3", "2x2_b4", "2x2_b5"])
    } else {
        choose(random, &["2x2_a1", "2x2_a2", "2x2_a3", "2x2_a4"])
    };
    let (offset, rotation, mirror) = match (door, same(door.turn(1))) {
        (South, true) => ([6, -8], Quarter, Unflipped),
        (South, false) => ([0, -8], Quarter, LeftRight),
        (West, true) => ([14, 6], Half, Unflipped),
        (West, false) => ([14, 0], Unturned, FrontBack),
        (North, true) => ([0, 14], ThreeQuarters, Unflipped),
        (North, false) => ([6, 14], ThreeQuarters, LeftRight),
        (East, true) => ([-8, 0], Unturned, Unflipped),
        (East, false) => ([-8, 6], Unturned, LeftRight),
    };
    Furnishing {
        name,
        offset,
        rotation,
        mirror,
    }
}
