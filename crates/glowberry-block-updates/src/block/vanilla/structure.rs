//! Structure and jigsaw blocks as the update engine sees them. The host
//! keeps their data and does the saving, loading and generating.
//!
//! Written against `tools/admin-probe/structure_blocks.py`.

use glowberry_data::property::{Direction, FaceAlignment, ORIENTATION};

use super::{DirectionExt, Host, set};
use crate::block::{Behaviour, Effect};

impl<W: Host> Behaviour<W> {
    pub const STRUCTURE: Self = Behaviour {
        neighbour_changed: |level, pos, _| {
            let Some(was) = level.world().and_then(|world| world.power_latch(pos)) else {
                return;
            };
            let powered = level.is_powered(pos);
            if powered == was {
                return;
            }
            let world = level.world_mut().expect("it has a latch");
            world.set_power_latch(pos, powered);
            if powered {
                level.effects.push(Effect::Structure { pos });
            }
        },
        interact: |_, _, _, actor| actor.operator,
        ..Self::DEFAULT
    };

    pub const JIGSAW: Self = Behaviour {
        placement: |context, block| {
            use Direction::{Down, East, North, South, Up, West};
            use FaceAlignment::*;
            // Against a side it faces away from that side, and on a floor or
            // a ceiling its top is towards the player.
            let alignment = match (context.face(), context.look_horizontal().opposite()) {
                (North, _) => NorthUp,
                (South, _) => SouthUp,
                (West, _) => WestUp,
                (East, _) => EastUp,
                (Up, South) => UpSouth,
                (Up, East) => UpEast,
                (Up, West) => UpWest,
                (Up, _) => UpNorth,
                (Down, South) => DownSouth,
                (Down, East) => DownEast,
                (Down, West) => DownWest,
                (Down, _) => DownNorth,
            };
            Some(set(block.default_state(), ORIENTATION, alignment))
        },
        interact: |_, _, _, actor| actor.operator,
        ..Self::DEFAULT
    };
}

/// The way a jigsaw block faces, towards the piece it joins.
pub fn front(alignment: FaceAlignment) -> Direction {
    use FaceAlignment::*;
    match alignment {
        DownEast | DownNorth | DownSouth | DownWest => Direction::Down,
        UpEast | UpNorth | UpSouth | UpWest => Direction::Up,
        WestUp => Direction::West,
        EastUp => Direction::East,
        NorthUp => Direction::North,
        SouthUp => Direction::South,
    }
}
