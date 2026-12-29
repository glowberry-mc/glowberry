//! A neighbour walk carries a perpendicular pair of directions. Experimental
//! dust lies flat even when the incoming walk started on a wall.
use super::{DirectionExt, redstone::POWER_ORDER};
use glowberry_data::property::Direction::{self, *};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub up: Direction,
    pub front: Direction,
}

/// Inputs whose orientation is chosen at random, as opposed to inherited.
#[derive(Clone, Copy, Debug)]
pub enum Start {
    Around(Option<Direction>),
    Wire,
    Output(Direction),
}

impl Frame {
    const FRONTS: [[Direction; 4]; 3] = [
        [South, North, East, West],
        [East, West, Up, Down],
        [South, North, Up, Down],
    ];

    pub fn from_roll(roll: u8) -> Self {
        Self {
            up: POWER_ORDER[usize::from(roll / 4)],
            front: Self::FRONTS[usize::from(roll / 8)][usize::from(roll % 4)],
        }
    }

    pub fn index(self) -> u8 {
        let axis = POWER_ORDER.iter().position(|&d| d == self.up).unwrap();
        let slot = Self::FRONTS[axis / 2]
            .iter()
            .position(|&d| d == self.front)
            .unwrap();
        (axis * 8 + slot * 2) as u8
    }

    pub fn turn(self, front: Direction) -> Self {
        let up = if front == self.up {
            self.front.opposite()
        } else if front == self.up.opposite() {
            self.front
        } else {
            self.up
        };
        Self { up, front }
    }

    pub fn flat(self) -> Self {
        let front = match self.front {
            Down => self.up,
            Up => self.up.opposite(),
            other => other,
        };
        Self { up: Up, front }
    }

    pub(crate) fn horizontal(self) -> [Direction; 4] {
        let d = self.front;
        [d.opposite(), d, d.counter_clockwise(), d.clockwise()]
    }
}
