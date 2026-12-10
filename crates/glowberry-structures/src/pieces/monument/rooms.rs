//! Monument rooms sit on an eight-block grid. Floors, ceilings and the
//! openings on each storey follow the layout. The room shapes supply the
//! masonry between those openings.

use glowberry_data::block;
use glowberry_features::random::FeatureRandom;

use super::{
    B, D, L, P, SeaFrame,
    layout::{Doors, Layout, Room, Side},
};
use crate::World;
use Side::{Above, Back, Below, Front, Left, Right};

const SIDES: [Side; 4] = [Front, Back, Left, Right];

pub(super) fn build(
    site: &mut SeaFrame<'_, impl World>,
    random: &mut FeatureRandom,
    layout: &Layout,
    at: u8,
    room: Room,
) {
    let [wide, high, deep] = room.cells();
    let xmax = 8 * wide - 1;
    let zmax = 8 * deep - 1;
    let doors = layout.doors(at);
    if room == Room::Entrance {
        entry(site, doors);
        return;
    }
    if room == Room::Vault {
        vault(site);
        return;
    }

    for z in 0..deep {
        for x in 0..wide {
            let cell = at + (5 * z + x) as u8;
            if Layout::upper_storey(cell) {
                floor(site, 8 * x, 8 * z, layout.doors(cell).open(Below));
            }
            if !layout.has_room_above(cell + 25 * (high - 1) as u8) {
                let y = 4 * high;
                let from = [
                    if x == 0 { 1 } else { 8 * x },
                    y,
                    if z == 0 { 1 } else { 8 * z },
                ];
                let to = [(x * 8 + 7).min(xmax - 1), y, (z * 8 + 7).min(zmax - 1)];
                site.write(from, to, |world, [x, y, z]| {
                    (world.block(x, y, z) == block::WATER).then_some(P)
                });
            }
        }
    }

    match room {
        Room::Small(style) => small(site, random, doors, style),
        Room::Sponge => sponges(site, random),
        Room::Tall => tall(site, doors, layout.doors(at + 25)),
        Room::HallAlongWidth
        | Room::HallAlongDepth
        | Room::TallHallAlongWidth
        | Room::TallHallAlongDepth => {
            for y in 1..4 * high {
                site.rim([0, y, 0], [xmax, y, zmax], if y % 4 == 2 { P } else { B });
            }
            match room {
                Room::HallAlongWidth => wide_hall(site),
                Room::HallAlongDepth => deep_hall(site),
                Room::TallHallAlongWidth => tall_wide_hall(site),
                Room::TallHallAlongDepth => tall_deep_hall(site, layout, at),
                _ => unreachable!(),
            }
            for y in 0..high {
                for z in 0..deep {
                    for x in 0..wide {
                        let room = layout.doors(at + (x + 5 * z + 25 * y) as u8);
                        for (side, outer) in [
                            (Front, z == 0),
                            (Back, z + 1 == deep),
                            (Left, x == 0),
                            (Right, x + 1 == wide),
                        ] {
                            if outer && room.open(side) {
                                doorway(site, [8 * x, 4 * y, 8 * z], side);
                            }
                        }
                    }
                }
            }
        }
        _ => unreachable!(),
    }
}

fn floor(site: &mut SeaFrame<'_, impl World>, x: i32, z: i32, opening: bool) {
    if !opening {
        site.fill([x, 0, z], [x + 7, 0, z + 7], P);
        return;
    }
    for (lo, hi) in [(0, 2), (5, 7)] {
        site.fill([x + lo, 0, z], [x + hi, 0, z + 7], P);
        site.fill([x + 3, 0, z + lo], [x + 4, 0, z + hi], P);
    }
    for side in [2, 5] {
        site.fill([x + side, 0, z + 3], [x + side, 0, z + 4], B);
        site.fill([x + 3, 0, z + side], [x + 4, 0, z + side], B);
    }
}

fn face_position(side: Side, across: i32, y: i32, inside: i32) -> [i32; 3] {
    match side {
        Front => [across, y, inside],
        Back => [across, y, 7 - inside],
        Left => [inside, y, across],
        Right => [7 - inside, y, across],
        Above | Below => unreachable!(),
    }
}

fn doorway(site: &mut SeaFrame<'_, impl World>, origin: [i32; 3], side: Side) {
    let offset = |pos: [i32; 3]| std::array::from_fn(|i| origin[i] + pos[i]);
    let bounds = crate::Bounds::spanning(
        offset(face_position(side, 3, 1, 0)),
        offset(face_position(side, 4, 2, 0)),
    );
    site.flood(bounds.min, bounds.max);
}

fn entry(site: &mut SeaFrame<'_, impl World>, doors: Doors) {
    for y in 1..=3 {
        for (lo, hi) in [(0, y - 1), (8 - y, 7)] {
            site.fill([lo, y, 0], [hi, y, 7], B);
        }
        for z in [0, 7] {
            site.fill([0, y, z], [2, y, z], B);
            site.fill([5, y, z], [7, y, z], B);
        }
    }
    site.fill([3, 1, 7], [4, 3, 7], B);
    if doors.open(Back) {
        doorway(site, [0; 3], Back);
    }
    for (side, left) in [(Left, 0), (Right, 6)] {
        if doors.open(side) {
            site.flood([left, 1, 3], [left + 1, 2, 4]);
        }
    }
}

fn vault(site: &mut SeaFrame<'_, impl World>) {
    site.write([1, 8, 0], [14, 8, 14], |world, [x, y, z]| {
        (world.block(x, y, z) == block::WATER).then_some(P)
    });
    for y in 1..=7 {
        let t = if matches!(y, 2 | 6) { P } else { B };
        site.fill([0, y, 15], [15, y, 15], t);
        for x in [0, 15] {
            for (lo, hi) in [(0, 1), (6, 9), (14, 14)] {
                site.fill([x, y, lo], [x, y, hi], t);
            }
        }
        for (lo, hi) in [(1, 1), (6, 9), (14, 14)] {
            site.fill([lo, y, 0], [hi, y, 0], t);
        }
    }
    site.rim([0, 7, 0], [15, 7, 15], B);
    for a in [5, 10] {
        for b in [5, 10] {
            site.fill([a, 2, b], [a, 7, b], B);
            site.set([a, 1, if b == 5 { 6 } else { 9 }], B);
            site.set([a, 2, if b == 5 { 6 } else { 9 }], B);
            site.set([if a == 5 { 6 } else { 9 }, 1, b], B);
            site.set([if a == 5 { 6 } else { 9 }, 2, b], B);
        }
        for (lo, hi) in [(1, 6), (9, 14)] {
            site.fill([a, 7, lo], [a, 7, hi], B);
        }
        site.fill([1, 7, a], [6, 7, a], B);
        site.fill([9, 7, a], [14, 7, a], B);
    }
    for x in [2, 13] {
        for z in [2, 13] {
            site.set([x, 1, z], B);
            site.set([if x == 2 { 3 } else { 12 }, 1, z], B);
            site.set([x, 1, if z == 2 { 3 } else { 12 }], B);
        }
    }
    site.fill([6, 3, 6], [9, 6, 9], D);
    site.fill([7, 4, 7], [8, 5, 8], block::GOLD_BLOCK);
    for y in [3, 6] {
        for x in [6, 9] {
            for z in [6, 9] {
                site.set([x, y, z], L);
            }
        }
    }
}

fn small(site: &mut SeaFrame<'_, impl World>, random: &mut FeatureRandom, doors: Doors, style: u8) {
    let centre = style != 0
        && random.next_bool()
        && !doors.open(Below)
        && !doors.open(Above)
        && SIDES.into_iter().filter(|&side| doors.open(side)).count() > 1;
    match style {
        0 => {
            for x in [0, 5] {
                for z in [0, 5] {
                    for y in [1, 3] {
                        site.fill([x, y, z], [x + 2, y, z + 2], B);
                    }
                }
            }
            for x in [1, 6] {
                for z in [1, 6] {
                    site.set([x, 2, z], L);
                }
            }
            for side in SIDES {
                let open = doors.open(side);
                for across in 0..=7 {
                    if (3..=4).contains(&across) {
                        site.set(face_position(side, across, 3, 0), B);
                    }
                    if !open || !(3..=4).contains(&across) {
                        site.set(face_position(side, across, 2, 0), P);
                    }
                    if !open && (3..=4).contains(&across) {
                        site.set(face_position(side, across, 1, 0), B);
                        for y in [1, 3] {
                            site.set(face_position(side, across, y, 1), B);
                        }
                    }
                }
            }
        }
        1 => {
            for x in [2, 5] {
                for z in [2, 5] {
                    site.fill([x, 1, z], [x, 3, z], B);
                    site.set([x, 2, z], L);
                }
            }
            for y in 1..=3 {
                for side in SIDES {
                    let open = doors.open(side);
                    for across in 0..=7 {
                        if !open || !(2..=5).contains(&across) {
                            let t = if y != 2 || matches!(across, 0 | 7) {
                                B
                            } else {
                                P
                            };
                            site.set(face_position(side, across, y, 0), t);
                        }
                    }
                }
            }
        }
        _ => dark_room(site, doors),
    }
    if centre {
        site.fill([3, 1, 3], [4, 3, 4], B);
        site.fill([3, 2, 3], [4, 2, 4], P);
    }
}

fn dark_room(site: &mut SeaFrame<'_, impl World>, doors: Doors) {
    dark_walls(site);
    for side in SIDES {
        if doors.open(side) {
            doorway(site, [0; 3], side);
        }
    }
}

fn dark_walls(site: &mut SeaFrame<'_, impl World>) {
    for y in 1..=3 {
        site.rim([0, y, 0], [7, y, 7], if y == 2 { D } else { B });
    }
    for side in SIDES {
        for across in 3..=4 {
            site.set(face_position(side, across, 1, 0), D);
        }
    }
}

fn sponges(site: &mut SeaFrame<'_, impl World>, random: &mut FeatureRandom) {
    for x in 1..=6 {
        for z in 1..=6 {
            if random.below(3) != 0 {
                let bottom = if random.below(4) == 0 { 2 } else { 3 };
                site.fill([x, bottom, z], [x, 3, z], block::WET_SPONGE);
            }
        }
    }
    dark_walls(site);
}

fn wide_hall(site: &mut SeaFrame<'_, impl World>) {
    for y in [1, 3] {
        site.fill([5, y, 1], [10, y, 4], B);
    }
    site.fill([6, 2, 1], [9, 2, 3], P);
    for x in [6, 9] {
        site.set([x, 2, 3], L);
    }
}

fn deep_hall(site: &mut SeaFrame<'_, impl World>) {
    for y in [1, 3] {
        for x in [1, 6] {
            for z in [1, 2, 13, 14] {
                site.set([x, y, z], B);
            }
        }
    }
    for x in [2, 5] {
        for (front, back) in [(5, 6), (10, 9)] {
            site.set([x, 1, back], B);
            site.set([x, 2, front], L);
            site.set([x, 3, front], B);
            site.set([x, 3, back], B);
        }
    }
    site.rim([2, 2, 6], [5, 2, 9], B);
}

fn tall(site: &mut SeaFrame<'_, impl World>, lower: Doors, upper: Doors) {
    site.rim([0, 4, 0], [7, 4, 7], B);
    for x in [2, 5] {
        for z in [2, 5] {
            site.set([x, 4, if z == 2 { 1 } else { 6 }], B);
            site.set([x, 4, z], B);
            site.set([if x == 2 { 1 } else { 6 }, 4, z], B);
        }
    }
    for (base, doors) in [(0, lower), (4, upper)] {
        for side in SIDES {
            for y in 1..=3 {
                let (a, b) = if doors.open(side) { (2, 5) } else { (0, 7) };
                for x in a..=b {
                    if !doors.open(side) || x == 2 || x == 5 || y == 3 {
                        let state = if !doors.open(side) && y == 2 { P } else { B };
                        site.set(face_position(side, x, base + y, 0), state);
                    }
                }
            }
        }
    }
}

fn tall_wide_hall(site: &mut SeaFrame<'_, impl World>) {
    for x in [2, 5, 10, 13] {
        for z in 3..=4 {
            let end = if matches!(x, 2 | 13) { 7 } else { 4 };
            site.fill([x, 1, z], [x, end, z], B);
        }
    }
    for x in [3, 4, 11, 12] {
        for z in [2, 5] {
            site.fill([x, 1, z], [x, 7, z], B);
        }
    }
    for (lo, hi, light) in [(5, 6, 5), (9, 10, 10)] {
        for z in [2, 5] {
            site.set([light, 5, z], B);
            site.fill([lo, 6, z], [hi, 6, z], B);
            site.set([light, 4, z], L);
        }
        site.fill([lo, 4, 3], [hi, 4, 4], B);
    }
    site.fill([5, 7, 2], [10, 7, 5], B);
}

fn tall_deep_hall(site: &mut SeaFrame<'_, impl World>, layout: &Layout, at: u8) {
    for y in 1..=7 {
        site.fill([3, y, 7], [4, y, 8], if y % 4 == 2 { L } else { D });
    }
    for (z, doors) in [(0, layout.doors(at + 25)), (8, layout.doors(at + 30))] {
        for (side, edge, post, inner) in [(Left, 0, 1, 2), (Right, 7, 6, 5)] {
            if doors.open(side) {
                for end in [z + 2, z + 5] {
                    site.fill([post, 1, end], [post, 3, end], B);
                }
                site.fill([inner.min(edge), 4, z + 2], [inner.max(edge), 4, z + 5], B);
            }
        }
    }
}

pub(super) fn wing(site: &mut SeaFrame<'_, impl World>, style: u8) {
    if style == 0 {
        site.fill([6, 0, 6], [16, 0, 20], B);
        site.fill([9, 0, 5], [13, 0, 5], B);
        for z in [4, 18] {
            for x in [4, 18] {
                site.fill([x, 0, z], [x, 2, z], B);
                site.set([x, 1, z], L);
            }
        }
        for (a, b, lamp) in [(6, 9, 8), (13, 16, 14)] {
            site.fill([a, 1, 6], [b, 2, 6], B);
            site.fill([a, 1, 7], [b, 1, 7], B);
            site.fill([a, 3, 6], [b, 3, 6], B);
            site.set([lamp, 3, 6], L);
        }
        for (edge, inner) in [(6, 7), (16, 15)] {
            site.fill([edge, 1, 7], [edge, 3, 20], B);
            site.fill([inner, 1, 8], [inner, 1, 17], B);
            site.fill([edge.min(inner), 0, 21], [edge.max(inner), 4, 21], B);
            for z in [9, 12, 15, 18] {
                site.set([edge, 3, z], L);
            }
        }
        site.fill([6, 1, 18], [16, 1, 20], B);
        site.fill([9, 2, 19], [13, 2, 20], B);
        site.fill([10, 3, 20], [12, 3, 20], B);
        site.fill([10, 0, 7], [12, 0, 7], D);
        for z in 10..=12 {
            for x in [8, 14] {
                site.set([x, 0, z], D);
            }
        }
        for x in [10, 12] {
            for z in [10, 12] {
                site.set([x, 0, z], L);
            }
        }
        for x in [9, 13] {
            site.set([x, 7, 20], B);
        }
        guardian(site, [11, 2, 16]);
    } else {
        site.fill([7, 3, 7], [15, 3, 14], B);
        for x in [8, 14] {
            site.fill([x, 3, 8], [x, 3, 13], D);
            for z in [7, 14] {
                site.fill([x, 0, z], [x, 2, z], B);
            }
        }
        for x in [10, 12] {
            for z in [10, 12] {
                site.fill([x, 0, z], [x, 6, z], B);
                for y in [0, 4] {
                    site.set([x, y, z], L);
                }
            }
        }
        site.fill([9, 3, 18], [13, 3, 20], B);
        for x in [9, 13] {
            site.fill([x, 0, 18], [x, 2, 18], B);
            site.fill([x, 4, 20], [x, 6, 20], B);
            site.set([x, 5, 20], L);
        }
        guardian(site, [11, 5, 13]);
    }
}

pub(super) fn penthouse(site: &mut SeaFrame<'_, impl World>) {
    site.fill([0, -1, 0], [13, -1, 1], P);
    for (lo, hi) in [(0, 1), (12, 13)] {
        site.fill([lo, -1, 2], [hi, -1, 11], P);
    }
    site.fill([2, -1, 12], [11, -1, 13], P);
    site.fill([2, -1, 2], [11, -1, 11], B);
    site.fill([6, -1, 7], [7, -1, 8], D);
    site.flood([6, -1, 3], [7, -1, 4]);
    site.rim([0, 0, 0], [13, 0, 13], B);
    for a in [2, 5, 8, 11] {
        site.set([a, 0, 0], L);
        site.set([0, 0, a], L);
        site.set([13, 0, a], L);
    }
    for (lo, hi, pillar) in [(2, 4, 3), (9, 11, 10)] {
        site.fill([lo, 0, 3], [hi, 0, 8], B);
        site.fill([pillar, 0, 3], [pillar, 0, 7], D);
        for z in [2, 5, 8] {
            site.fill([pillar, 0, z], [pillar, 2, z], B);
        }
    }
    site.fill([5, 0, 8], [5, 0, 8], B);
    site.fill([8, 0, 8], [8, 0, 8], B);
    site.fill([2, 0, 9], [11, 0, 9], B);
    site.fill([3, 0, 10], [10, 0, 10], B);
    site.fill([6, 0, 10], [7, 0, 10], D);
    site.fill([4, 0, 11], [9, 0, 11], B);
    for x in [5, 8] {
        site.fill([x, 1, 10], [x, 2, 10], B);
    }
    guardian(site, [6, 1, 6]);
}

fn guardian(site: &mut SeaFrame<'_, impl World>, pos: [i32; 3]) {
    let pos = site.at(pos);
    if site.clip.contains(pos) {
        crate::spawn::elder_guardian(site.world, pos);
    }
}
