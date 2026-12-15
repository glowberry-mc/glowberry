//! Block behaviour: what happens when blocks are placed, broken and changed
//! next to each other.
//!
//! Each block id maps to a [`Behaviour`], a table of plain functions shared
//! by a family of blocks, registered once at startup by [`Rules::vanilla`].
//! A mod's blocks register into the same table the same way.

mod behaviour;
pub(crate) mod bubble;
mod interact;
mod level;
mod place;
pub mod redstone;
mod shape;
#[cfg(test)]
mod tests;
mod vanilla;
pub(crate) use vanilla::{bee_growth, composter, copper, gravity, hive, interactions, lectern};

pub use behaviour::{
    Behaviour, InsideAction, InsideEffect, Interact, ItemPlacement, NeighbourChange, Precipitation,
    Rules,
};
pub use interact::{Actor, UseResult, bounding_box, place_on_water, player_break, use_item_on};
pub use level::{BlockWorld, Blocks, Changes, Effect, EntityView, HeldItemChange, flags};
pub use place::Placing;
pub use shape::Support;
pub(crate) use shape::{is_full_block, seals_face};
pub(crate) use vanilla::ice::{crack_ice, upwards_icicle_tip};
pub(crate) use vanilla::redstone::{
    Dispense, advance_moving_block, dispense_slot, dispenser, entered_tripwire, hit_target,
    inventory_signal, is_daylight_detector, is_plate, is_target, is_tripwire, measure_daylight,
    stepped_on, strike_rod,
};
pub use vanilla::{CAULDRON, CauldronExchange, burning_at, portal};
pub(crate) use vanilla::{rails, set_door_open, snow_rests_on, wind_burst};

use glowberry_data::property::{Axis, Direction};
use glowberry_protocol::packets::block::BlockPos;

/// The order vanilla visits neighbours in after a block changes.
pub const NEIGHBOUR_ORDER: [Direction; 6] = [
    Direction::West,
    Direction::East,
    Direction::North,
    Direction::South,
    Direction::Down,
    Direction::Up,
];

/// Horizontal directions by quarter turns of yaw from south, as the
/// protocol numbers them.
pub const HORIZONTAL: [Direction; 4] = [
    Direction::South,
    Direction::West,
    Direction::North,
    Direction::East,
];

/// Geometry on the generated direction enum.
pub trait DirectionExt: Copy {
    fn step(self) -> [i32; 3];
    fn opposite(self) -> Direction;
    fn axis(self) -> Axis;
    fn is_horizontal(self) -> bool;
    /// Clockwise seen from above. Vertical directions stay put.
    fn clockwise(self) -> Direction;
    fn counter_clockwise(self) -> Direction;
}

impl DirectionExt for Direction {
    fn step(self) -> [i32; 3] {
        match self {
            Direction::Down => [0, -1, 0],
            Direction::Up => [0, 1, 0],
            Direction::North => [0, 0, -1],
            Direction::South => [0, 0, 1],
            Direction::West => [-1, 0, 0],
            Direction::East => [1, 0, 0],
        }
    }

    fn opposite(self) -> Direction {
        match self {
            Direction::Down => Direction::Up,
            Direction::Up => Direction::Down,
            Direction::North => Direction::South,
            Direction::South => Direction::North,
            Direction::West => Direction::East,
            Direction::East => Direction::West,
        }
    }

    fn axis(self) -> Axis {
        match self {
            Direction::West | Direction::East => Axis::X,
            Direction::Down | Direction::Up => Axis::Y,
            Direction::North | Direction::South => Axis::Z,
        }
    }

    fn is_horizontal(self) -> bool {
        self.axis() != Axis::Y
    }

    fn clockwise(self) -> Direction {
        match self {
            Direction::North => Direction::East,
            Direction::East => Direction::South,
            Direction::South => Direction::West,
            Direction::West => Direction::North,
            vertical => vertical,
        }
    }

    fn counter_clockwise(self) -> Direction {
        match self {
            Direction::North => Direction::West,
            Direction::West => Direction::South,
            Direction::South => Direction::East,
            Direction::East => Direction::North,
            vertical => vertical,
        }
    }
}

pub fn relative(pos: BlockPos, direction: Direction) -> BlockPos {
    let [dx, dy, dz] = direction.step();
    BlockPos::new(pos.x + dx, pos.y + dy, pos.z + dz)
}

/// Table steps per radian in vanilla's 65,536 step sine table, exactly as
/// vanilla writes it.
const STEPS_PER_RADIAN: f64 = 10430.378350470453;

/// Sine from vanilla's lookup table, given a step offset (a quarter turn
/// makes a cosine). Which way a player "looks" at a boundary depends on the
/// table's rounding, so `f32::sin` won't do.
fn table_trig(radians: f64, offset: f64) -> f32 {
    let step = (radians * STEPS_PER_RADIAN + offset) as i64 & 0xFFFF;
    (step as f64 / STEPS_PER_RADIAN).sin() as f32
}

pub(crate) fn table_sin(radians: f64) -> f32 {
    table_trig(radians, 0.0)
}

pub(crate) fn table_cos(radians: f64) -> f32 {
    table_trig(radians, 16384.0)
}

/// The horizontal direction a player with this yaw faces.
pub fn horizontal_facing(yaw: f32) -> Direction {
    let quarter = (f64::from(yaw) / 90.0 + 0.5).floor() as i32 & 3;
    HORIZONTAL[quarter as usize]
}

/// All six directions, the one the player looks most directly along first
/// and its opposite last.
pub fn nearest_directions(yaw: f32, pitch: f32) -> [Direction; 6] {
    // Degrees to radians in float, with the factor rounded from double.
    let radians = |degrees: f32| f64::from(degrees * (std::f64::consts::PI / 180.0) as f32);
    let (yaw, pitch) = (radians(-yaw), radians(pitch));
    // The look vector, as table trig gives it: x and z before the pitch
    // shortens them, and the vertical part.
    let (east, south, up) = (table_sin(yaw), table_cos(yaw), -table_sin(pitch));
    let flat = table_cos(pitch);
    let pick = |value: f32, positive, negative| if value > 0.0 { positive } else { negative };
    let x = (pick(east, Direction::East, Direction::West), east.abs());
    let z = (pick(south, Direction::South, Direction::North), south.abs());
    let y = (pick(up, Direction::Up, Direction::Down), up.abs());

    // Rank the two horizontals by yaw alone (z wins a tie), then slot the
    // vertical in by comparing it with each after the pitch shortens them.
    let (first, second) = if x.1 > z.1 { (x, z) } else { (z, x) };
    let [a, b, c] = if y.1 > first.1 * flat {
        [y.0, first.0, second.0]
    } else if second.1 * flat > y.1 {
        [first.0, second.0, y.0]
    } else {
        [first.0, y.0, second.0]
    };
    [a, b, c, c.opposite(), b.opposite(), a.opposite()]
}

/// The day timeline switches both eyeblossoms and creaking hearts together.
pub(crate) fn night_active(time: i64) -> bool {
    (12_600..23_401).contains(&time.rem_euclid(24_000))
}
