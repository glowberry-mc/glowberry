//! Converts the floor plan to ordered template pieces.

mod rooms;

use glowberry_features::random::CarverRandom;

use super::plan::{Bay, Cell, Direction, Grid, Plan, cells};
use crate::{
    start::{Piece, PieceKind, Placed},
    template,
    transform::{Mirror, Rotation},
};
use Direction::{East, North, South, West};
use Mirror::None as Unflipped;
use Rotation::{Half, None as Unturned, Quarter, ThreeQuarters};

pub(in crate::pieces) fn build(
    origin: [i32; 3],
    rotation: Rotation,
    random: &mut CarverRandom,
) -> Vec<Piece> {
    let plan = Plan::draw(random);
    let mut building = Building {
        pieces: Vec::new(),
        origin,
        rotation,
        key: String::with_capacity(32),
    };
    building.add("entrance", [-9, 0, 0], Unturned, Unflipped);
    for (name, y) in [("wall_flat", 0), ("wall_window", 8)] {
        building.walls(&plan.below, name, y, [8, 6], [8, 4]);
    }
    let upper_front = (0..11).find_map(|z| {
        (0..11)
            .rev()
            .find(|&x| plan.top.get([x, z]).inside())
            .map(|x| [x, z])
    });
    if let Some(cell) = upper_front {
        building.walls(&plan.top, "wall_window", 19, cell, cell);
    }
    building.roof(&plan.below, Some(&plan.top), 16);
    building.roof(&plan.top, None, 27);
    for (floor, grid) in [&plan.below, &plan.below, &plan.top]
        .into_iter()
        .enumerate()
    {
        rooms::furnish(&mut building, grid, &plan.rooms[floor], floor, random);
    }
    building.pieces
}

fn tile([x, z]: Cell, y: i32) -> [i32; 3] {
    [(x - 8) * 8, y, (z - 4) * 8]
}

struct Building {
    pieces: Vec<Piece>,
    origin: [i32; 3],
    rotation: Rotation,
    key: String,
}

impl Building {
    fn add(&mut self, name: &str, [x, y, z]: [i32; 3], rotation: Rotation, mirror: Mirror) {
        self.key.clear();
        self.key.push_str("minecraft:woodland_mansion/");
        self.key.push_str(name);
        let template = template::known(&self.key);
        let [ox, oy, oz] = self.origin;
        let [x, z] = self.rotation.turn([x, z], [0; 2]);
        let origin = [ox + x, oy + y, oz + z];
        let rotation = Rotation::ALL[(self.rotation as usize + rotation as usize) % 4];
        self.pieces.push(Piece {
            bounds: template
                .get()
                .bounds_flipped(origin, mirror, rotation, [0; 2]),
            kind: PieceKind::Mansion {
                placed: Placed {
                    template,
                    rotation,
                    origin,
                },
                mirror,
            },
        });
    }

    fn at(&mut self, name: &str, cell: Cell, y: i32, [ox, oz]: Cell, rotation: Rotation) {
        let [x, y, z] = tile(cell, y);
        self.add(name, [x + ox, y, z + oz], rotation, Unflipped);
    }

    /// Walks the outside with the building to the right. The lower walls
    /// leave an opening for the entrance. The third storey closes its loop.
    fn walls(&mut self, grid: &Grid<Bay>, name: &str, y: i32, start: Cell, end: Cell) {
        let (mut cell, mut heading) = (start, South);
        loop {
            let (offset, rotation) = match heading {
                South => ([7, 0], Unturned),
                West => ([6, 7], Quarter),
                North => ([-1, 6], Half),
                East => ([0, -1], ThreeQuarters),
            };
            self.at(name, cell, y, offset, rotation);
            let ahead = heading.step(cell);
            let inside = heading.turn(3).step(ahead);
            if !grid.get(ahead).inside() {
                let [dx, dz] = rotation.turn([-7, 7], [0; 2]);
                self.at(
                    "wall_corner",
                    cell,
                    y,
                    [offset[0] + dx, offset[1] + dz],
                    rotation,
                );
                heading = heading.turn(1);
            } else if grid.get(inside).inside() {
                cell = inside;
                heading = heading.turn(3);
            } else {
                cell = ahead;
            }
            if cell == end && heading == South {
                break;
            }
        }
    }

    fn roof(&mut self, grid: &Grid<Bay>, above: Option<&Grid<Bay>>, y: i32) {
        let inside = |cell| grid.get(cell).inside();
        let covered = |cell| above.is_some_and(|floor| floor.get(cell).inside());
        let uncovered = |cell| inside(cell) && !covered(cell);
        for cell in cells().filter(|&cell| uncovered(cell)) {
            self.at("roof", cell, y + 3, [0, 0], Unturned);
            for (side, offset, rotation) in [
                (East, [6, 0], Unturned),
                (West, [0, 7], Half),
                (North, [-1, 0], ThreeQuarters),
                (South, [6, 6], Quarter),
            ] {
                if !inside(side.step(cell)) {
                    self.at("roof_front", cell, y, offset, rotation);
                }
            }
        }
        for cell in cells().filter(|&cell| inside(cell) && covered(cell)) {
            for (side, offset, rotation) in [
                (East, [7, 0], Unturned),
                (West, [-1, 6], Half),
                (North, [0, -1], ThreeQuarters),
                (South, [6, 7], Quarter),
            ] {
                if !inside(side.step(cell)) {
                    self.at("small_wall", cell, y, offset, rotation);
                }
            }
            for (side, end, offset, rotation) in [
                (East, South, [8, 7], Quarter),
                (East, North, [7, -2], Unturned),
                (West, South, [-1, 8], Half),
                (West, North, [-2, -1], ThreeQuarters),
            ] {
                if !inside(side.step(cell)) && !inside(end.step(cell)) {
                    self.at("small_wall_corner", cell, y, offset, rotation);
                }
            }
        }
        for cell in cells().filter(|&cell| uncovered(cell)) {
            for (side, end, outer, inner) in [
                (East, South, ([6, 6], Unturned), ([6, 5], Unturned)),
                (East, North, ([6, 0], ThreeQuarters), ([9, -2], Quarter)),
                (West, South, ([0, 6], Quarter), ([-3, 8], ThreeQuarters)),
                (West, North, ([0, 0], Half), ([0, 1], Half)),
            ] {
                if inside(side.step(cell)) {
                    continue;
                }
                let corner = end.step(cell);
                if !inside(corner) {
                    self.at("roof_corner", cell, y, outer.0, outer.1);
                } else if inside(side.step(corner)) {
                    self.at("roof_inner_corner", cell, y, inner.0, inner.1);
                }
            }
        }
    }
}
