//! Layout of the monument's three storeys and the passages between them.
//! The probe's generated rooms and random draws settle the order of the
//! door removals and how the rooms are grouped.

use glowberry_features::random::CarverRandom;

#[derive(Clone, Copy)]
pub(super) enum Side {
    Below,
    Above,
    Back,
    Front,
    Left,
    Right,
}

use Side::{Above, Back, Below, Front, Left, Right};

impl Side {
    const ALL: [Self; 6] = [Below, Above, Back, Front, Left, Right];

    const fn opposite(self) -> Self {
        [Above, Below, Front, Back, Right, Left][self as usize]
    }
}

const ENTRANCE: u8 = 2;
const ABSENT: u8 = u8::MAX;
const OUTSIDE: [u8; 3] = [75, 76, 77];

#[derive(Clone, Copy)]
pub(super) struct Doors(u8);

impl Doors {
    pub fn open(self, side: Side) -> bool {
        self.0 & (1 << side as usize) != 0
    }

    fn set(&mut self, side: Side, open: bool) {
        if open {
            self.0 |= 1 << side as usize;
        } else {
            self.0 &= !(1 << side as usize);
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Cell {
    near: [u8; 6],
    pub doors: Doors,
}

impl Cell {
    const EMPTY: Self = Self {
        near: [ABSENT; 6],
        doors: Doors(0),
    };

    fn next(self, side: Side) -> u8 {
        self.near[side as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Room {
    Entrance,
    Vault,
    HallAlongWidth,
    HallAlongDepth,
    Tall,
    TallHallAlongWidth,
    TallHallAlongDepth,
    Sponge,
    Small(u8),
}

impl Room {
    pub fn cells(self) -> [i32; 3] {
        match self {
            Self::Vault => [2, 2, 2],
            Self::HallAlongWidth => [2, 1, 1],
            Self::HallAlongDepth => [1, 1, 2],
            Self::Tall => [1, 2, 1],
            Self::TallHallAlongWidth => [2, 2, 1],
            Self::TallHallAlongDepth => [1, 2, 2],
            _ => [1, 1, 1],
        }
    }
}

pub(super) struct Layout {
    cells: [Cell; 78],
    rooms: [(u8, Room); 39],
    count: usize,
    pub left_wing: u8,
}

fn position(cell: u8) -> [i32; 3] {
    [
        i32::from(cell % 5),
        i32::from(cell / 25),
        i32::from(cell / 5 % 5),
    ]
}

fn corridor(index: u8, side: Side) -> Option<u8> {
    let [x, y, z] = position(index);
    let next = match side {
        Below if y > 0 => index - 25,
        Above if y < 2 => index + 25,
        Back if z < 4 => index + 5,
        Front if z > 0 => index - 5,
        Left if x > 0 => index - 1,
        Right if x < 4 => index + 1,
        _ => return None,
    };
    matches!(next, 0..=19 | 25..=44 | 51..=53 | 56..=58).then_some(next)
}

impl Layout {
    pub fn new(seed: i64, (x, z): (i32, i32)) -> Self {
        let mut random = CarverRandom::default();
        random.chunk_seed(seed, x, z);
        // The building's facing is the first draw, and is also in the saved record.
        random.below(4);
        let vault = random.below(4) as u8 + 10;
        let mut cells = [Cell::EMPTY; 78];
        let mut order = [0; 46];
        for (slot, at) in (0..20)
            .chain(25..45)
            .chain(51..54)
            .chain(56..59)
            .enumerate()
        {
            order[slot] = at;
            for side in Side::ALL {
                if let Some(other) = corridor(at, side) {
                    cells[at as usize].near[side as usize] = other;
                    cells[at as usize].doors.set(side, true);
                }
            }
        }
        for (at, side, outside) in [
            (25, Front, OUTSIDE[0]),
            (29, Front, OUTSIDE[1]),
            (52, Above, OUTSIDE[2]),
        ] {
            cells[at].near[side as usize] = outside;
            cells[at].doors.set(side, true);
            cells[outside as usize].near[side.opposite() as usize] = at as u8;
        }
        for length in (2..=order.len()).rev() {
            order.swap(length - 1, random.below(length as i32) as usize);
        }
        for at in order {
            let mut closed = 0;
            for _ in 0..5 {
                if closed == 2 {
                    break;
                }
                let side = Side::ALL[random.below(6) as usize];
                if !cells[at as usize].doors.open(side) {
                    continue;
                }
                let other = cells[at as usize].next(side) as usize;
                cells[at as usize].doors.set(side, false);
                cells[other].doors.set(side.opposite(), false);
                if connected(&cells, at) && connected(&cells, other as u8) {
                    closed += 1;
                } else {
                    cells[at as usize].doors.set(side, true);
                    cells[other].doors.set(side.opposite(), true);
                }
            }
        }
        let mut layout = Self {
            cells,
            // Of the 46 cells, the first eight-cell room uses one slot.
            rooms: [(0, Room::Entrance); 39],
            count: 0,
            left_wing: 0,
        };
        let mut occupied =
            (1u128 << ENTRANCE) | (1 << OUTSIDE[0]) | (1 << OUTSIDE[1]) | (1 << OUTSIDE[2]);
        layout.add(&mut occupied, ENTRANCE, Room::Entrance);
        layout.add(&mut occupied, vault, Room::Vault);
        for at in order {
            if occupied & (1 << at) != 0 {
                continue;
            }
            let free = |from: u8, side| {
                let cell = layout.cells[from as usize];
                let next = cell.next(side);
                (cell.doors.open(side) && occupied & (1 << next) == 0).then_some(next)
            };
            let e = free(at, Right);
            let n = free(at, Back);
            let u = free(at, Above);
            let room = if e.is_some_and(|e| free(e, Above).is_some()) && u.is_some() {
                Room::TallHallAlongWidth
            } else if n.is_some_and(|n| free(n, Above).is_some()) && u.is_some() {
                Room::TallHallAlongDepth
            } else if n.is_some() {
                Room::HallAlongDepth
            } else if e.is_some() {
                Room::HallAlongWidth
            } else if u.is_some() {
                Room::Tall
            } else if [Above, Back, Front, Left, Right]
                .into_iter()
                .all(|side| !layout.cells[at as usize].doors.open(side))
            {
                Room::Sponge
            } else {
                Room::Small(random.below(3) as u8)
            };
            layout.add(&mut occupied, at, room);
        }
        layout.left_wing = (random.next_i32() & 1) as u8;
        layout
    }

    fn add(&mut self, occupied: &mut u128, at: u8, room: Room) {
        let [wide, high, deep] = room.cells();
        for y in 0..high {
            for z in 0..deep {
                for x in 0..wide {
                    *occupied |= 1 << (i32::from(at) + x + z * 5 + y * 25);
                }
            }
        }
        self.rooms[self.count] = (at, room);
        self.count += 1;
    }

    pub fn rooms(&self) -> &[(u8, Room)] {
        &self.rooms[..self.count]
    }

    pub fn room_origin(at: u8) -> [i32; 3] {
        let [x, y, z] = position(at);
        [9 + 8 * x, 4 * y, 22 + 8 * z]
    }

    pub fn doors(&self, at: u8) -> Doors {
        self.cells[at as usize].doors
    }

    pub fn has_room_above(&self, at: u8) -> bool {
        self.cells[at as usize].next(Above) != ABSENT
    }

    pub fn upper_storey(at: u8) -> bool {
        at >= 25
    }
}

fn connected(cells: &[Cell; 78], at: u8) -> bool {
    let mut pending = 1u128 << at;
    let mut seen = pending;
    while pending != 0 {
        let at = pending.trailing_zeros() as usize;
        pending &= pending - 1;
        if at == ENTRANCE as usize {
            return true;
        }
        let node = cells[at];
        for side in Side::ALL {
            if node.doors.open(side) {
                let bit = 1u128 << node.next(side);
                pending |= bit & !seen;
                seen |= bit;
            }
        }
    }
    false
}
