//! Room and corridor plans on an eleven by eleven grid. The first two
//! floors share their footprint. The third floor starts at a staircase
//! and can only extend over the footprint below it.

use glowberry_features::random::CarverRandom;

pub(super) type Cell = [i32; 2];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Direction {
    South,
    West,
    North,
    East,
}

use Direction::{East, North, South, West};

impl Direction {
    const DRAWN: [Self; 4] = [South, West, North, East];
    pub const COMPASS: [Self; 4] = [North, East, South, West];

    pub fn step(self, [x, z]: Cell) -> Cell {
        match self {
            South => [x, z + 1],
            West => [x - 1, z],
            North => [x, z - 1],
            East => [x + 1, z],
        }
    }

    pub fn turn(self, turns: usize) -> Self {
        Self::DRAWN[(self as usize + turns) % 4]
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Bay {
    Blank,
    Corridor,
    Room,
    Landing,
    Outside,
}

impl Bay {
    pub fn inside(self) -> bool {
        matches!(self, Self::Corridor | Self::Room | Self::Landing)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Door {
    #[default]
    None,
    Corridor,
    Hidden,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Size {
    #[default]
    Single,
    Long,
    Square,
}

/// Cells belonging to the same room share a group number. Only the cell
/// with the doorway, or one corner of a hidden room, places its template.
#[derive(Clone, Copy, Default)]
pub(super) struct Room {
    pub group: u8,
    pub size: Size,
    pub door: Door,
    pub stairs: bool,
    pub carpet: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Grid<T> {
    rows: [[T; 11]; 11],
    outside: T,
}

impl<T: Copy> Grid<T> {
    fn new(value: T, outside: T) -> Self {
        Self {
            rows: [[value; 11]; 11],
            outside,
        }
    }

    pub fn get(&self, [x, z]: Cell) -> T {
        self.rows
            .get(z as usize)
            .and_then(|row| row.get(x as usize))
            .copied()
            .unwrap_or(self.outside)
    }

    fn set(&mut self, [x, z]: Cell, value: T) {
        if let Some(row) = self.rows.get_mut(z as usize)
            && let Some(cell) = row.get_mut(x as usize)
        {
            *cell = value;
        }
    }
}

pub(super) fn cells() -> impl Iterator<Item = Cell> {
    (0..11).flat_map(|z| (0..11).map(move |x| [x, z]))
}

pub(super) struct Plan {
    pub below: Grid<Bay>,
    pub top: Grid<Bay>,
    pub rooms: [Grid<Room>; 3],
}

impl Plan {
    pub fn draw(random: &mut CarverRandom) -> Self {
        let below = lower_floors(random);
        let mut ground = divide(&below, random);
        let mut middle = divide(&below, random);
        for z in [4, 5] {
            for floor in [&mut ground, &mut middle] {
                floor.set(
                    [8, z],
                    Room {
                        carpet: true,
                        ..Room::default()
                    },
                );
            }
        }
        let (top, stairwell) = upper_floor(&below, &mut middle, random);
        let mut upper = divide(&top, random);
        if let Some(landing) = stairwell {
            upper.set(
                landing,
                Room {
                    carpet: true,
                    ..Room::default()
                },
            );
        }
        Self {
            below,
            top,
            rooms: [ground, middle, upper],
        }
    }
}

fn lower_floors(random: &mut CarverRandom) -> Grid<Bay> {
    let mut grid = Grid::new(Bay::Blank, Bay::Outside);
    for [x, z] in cells() {
        if !matches!(z, 2..=8) || x >= 9 && z <= 7 {
            grid.set([x, z], Bay::Outside);
        }
    }
    for z in [4, 5] {
        grid.set([7, z], Bay::Landing);
        grid.set([8, z], Bay::Landing);
        grid.set([6, z], Bay::Room);
    }
    for z in [2, 3, 6, 7] {
        grid.set([8, z], Bay::Corridor);
    }
    for z in [3, 6] {
        grid.set([6, z], Bay::Corridor);
    }
    for (cell, length) in [([7, 2], 6), ([7, 7], 6), ([5, 3], 3), ([5, 6], 3)] {
        corridor(&mut grid, cell, West, length, random);
    }
    fill_edges(&mut grid);
    grid
}

fn set_if_blank(grid: &mut Grid<Bay>, pos: Cell, value: Bay) {
    if grid.get(pos) == Bay::Blank {
        grid.set(pos, value);
    }
}

fn corridor(
    grid: &mut Grid<Bay>,
    start: Cell,
    heading: Direction,
    length: u8,
    random: &mut CarverRandom,
) {
    if length == 0 {
        return;
    }
    let ahead = heading.step(start);
    grid.set(start, Bay::Corridor);
    set_if_blank(grid, ahead, Bay::Corridor);

    for _ in 0..8 {
        let turn = Direction::DRAWN[random.below(4) as usize];
        if turn == heading.turn(2) || turn == East && random.next_bool() {
            continue;
        }
        let branch = turn.step(ahead);
        if grid.get(branch) == Bay::Blank && grid.get(turn.step(branch)) == Bay::Blank {
            corridor(grid, branch, turn, length - 1, random);
            break;
        }
    }

    for side in [heading.turn(1), heading.turn(3)] {
        let edge = side.step(start);
        for room in [edge, side.step(edge), side.step(ahead)] {
            set_if_blank(grid, room, Bay::Room);
        }
    }
    set_if_blank(grid, heading.step(ahead), Bay::Room);
}

fn fill_edges(grid: &mut Grid<Bay>) {
    loop {
        let mut changed = false;
        for [x, z] in cells() {
            if grid.get([x, z]) != Bay::Blank {
                continue;
            }
            let sides = Direction::COMPASS
                .into_iter()
                .filter(|side| grid.get(side.step([x, z])).inside())
                .count();
            let corners = [[-1, -1], [-1, 1], [1, -1], [1, 1]]
                .into_iter()
                .filter(|[dx, dz]| grid.get([x + dx, z + dz]).inside())
                .count();
            if sides >= 3 || sides == 2 && corners <= 1 {
                grid.set([x, z], Bay::Room);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
}

fn divide(grid: &Grid<Bay>, random: &mut CarverRandom) -> Grid<Room> {
    let mut order = [[0; 2]; 121];
    let mut count = 0;
    for cell in cells().filter(|&p| grid.get(p) == Bay::Room) {
        order[count] = cell;
        count += 1;
    }
    for last in (1..count).rev() {
        order.swap(last, random.below(last as i32 + 1) as usize);
    }

    let mut rooms = Grid::new(Room::default(), Room::default());
    let mut group = 0;
    for &[x, z] in &order[..count] {
        if rooms.get([x, z]).group != 0 {
            continue;
        }
        let free = |cell| grid.get(cell) == Bay::Room && rooms.get(cell).group == 0;
        let square = [[1, 1], [-1, 1], [-1, -1]]
            .into_iter()
            .find(|[dx, dz]| free([x + dx, z]) && free([x, z + dz]) && free([x + dx, z + dz]));
        let ([end_x, end_z], size) = if let Some([dx, dz]) = square {
            ([x + dx, z + dz], Size::Square)
        } else if let Some(other) = [East, South, West, North]
            .into_iter()
            .map(|d| d.step([x, z]))
            .find(|&p| free(p))
        {
            (other, Size::Long)
        } else {
            ([x, z], Size::Single)
        };
        let [left, right] = [x.min(end_x), x.max(end_x)];
        let [front, back] = [z.min(end_z), z.max(end_z)];
        let (near_x, far_x) = if random.next_bool() {
            (left, right)
        } else {
            (right, left)
        };
        let (near_z, far_z) = if random.next_bool() {
            (front, back)
        } else {
            (back, front)
        };
        let access = [
            [near_x, near_z],
            [far_x, far_z],
            [far_x, near_z],
            [near_x, far_z],
        ]
        .into_iter()
        .find(|&cell| {
            Direction::COMPASS
                .into_iter()
                .any(|d| grid.get(d.step(cell)) == Bay::Corridor)
        });
        let entry = access.unwrap_or([left, front]);
        group += 1;
        for x in left..=right {
            for z in front..=back {
                let door = if [x, z] != entry {
                    Door::None
                } else if access.is_some() {
                    Door::Corridor
                } else {
                    Door::Hidden
                };
                rooms.set(
                    [x, z],
                    Room {
                        group,
                        size,
                        door,
                        ..Room::default()
                    },
                );
            }
        }
    }
    rooms
}

fn upper_floor(
    below: &Grid<Bay>,
    middle: &mut Grid<Room>,
    random: &mut CarverRandom,
) -> (Grid<Bay>, Option<Cell>) {
    let empty = Grid::new(Bay::Outside, Bay::Outside);
    let eligible = |cell| {
        let room = middle.get(cell);
        room.size == Size::Long && room.door == Door::Corridor
    };
    let count = cells().filter(|&p| eligible(p)).count();
    if count == 0 {
        return (empty, None);
    }
    let at = cells()
        .filter(|&p| eligible(p))
        .nth(random.below(count as i32) as usize)
        .unwrap();
    let mut stair = middle.get(at);
    let landing = Direction::COMPASS
        .into_iter()
        .map(|dir| dir.step(at))
        .find(|&cell| middle.get(cell).group == stair.group)
        .expect("a long room occupies two cells");
    let mut grid = empty;
    for cell in cells().filter(|&p| below.get(p).inside()) {
        grid.set(cell, Bay::Blank);
    }
    grid.set(at, Bay::Landing);
    grid.set(landing, Bay::Landing);
    let exit = |d: Direction| grid.get(d.step(landing)) == Bay::Blank;
    let count = Direction::COMPASS.into_iter().filter(|&d| exit(d)).count();
    if count == 0 {
        return (empty, None);
    }
    let dir = Direction::COMPASS
        .into_iter()
        .filter(|&d| exit(d))
        .nth(random.below(count as i32) as usize)
        .unwrap();
    stair.stairs = true;
    middle.set(at, stair);
    corridor(&mut grid, dir.step(landing), dir, 4, random);
    fill_edges(&mut grid);
    (grid, Some(landing))
}
