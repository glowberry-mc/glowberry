//! The age belongs to a branch. Its flower carries it upwards until the next fork.

use crate::block::Host;
use glowberry_data::{BlockState, block, property::Direction};

use glowberry_protocol::packets::block::BlockPos;

use super::{
    Behaviour, BlockWorld, HORIZONTAL, NEIGHBOUR_ORDER, below, break_unsupported, face_name, has,
    relative, schedule_unsupported, survives,
};

impl<W: Host> Behaviour<W> {
    pub const CHORUS_FLOWER: Self = Behaviour {
        supported: |level, pos, _| {
            let base = below(level, pos);
            if base.block() == block::CHORUS_PLANT.block() || tag!(SUPPORTS_CHORUS_FLOWER, base) {
                return true;
            }
            if !base.data().is_air() {
                return false;
            }
            let mut branches = 0;
            for face in HORIZONTAL {
                let side = level.block(relative(pos, face));
                if side.block() == block::CHORUS_PLANT.block() {
                    branches += 1;
                } else if !side.data().is_air() {
                    return false;
                }
            }
            branches == 1
        },
        schedule_neighbour_ticks: |level, change| {
            if change.direction != Direction::Up {
                schedule_unsupported(level, change);
            }
        },
        scheduled_tick: break_unsupported,
        ..Behaviour::LIVE
    };
}

fn chorus_base(base: BlockState) -> bool {
    base.block() == block::CHORUS_PLANT.block() || tag!(SUPPORTS_CHORUS_PLANT, base)
}

fn chorus_face(state: BlockState, face: Direction, neighbour: BlockState) -> BlockState {
    let connected = matches!(
        neighbour.block().name(),
        "minecraft:chorus_plant" | "minecraft:chorus_flower"
    ) || face == Direction::Down && chorus_base(neighbour);
    state
        .with_str(face_name(face), if connected { "true" } else { "false" })
        .unwrap()
}

impl<W: Host> Behaviour<W> {
    pub const CHORUS_PLANT: Self = Behaviour {
        placement: |context, _| Some(stem(context.level, context.pos())),
        supported: |level, pos, state| {
            let base = below(level, pos);
            let obstructed =
                !base.data().is_air() && !level.block(relative(pos, Direction::Up)).data().is_air();
            for face in HORIZONTAL {
                let side = relative(pos, face);
                if level.block(side).block() == state.block() {
                    if obstructed {
                        return false;
                    }
                    if chorus_base(below(level, side)) {
                        return true;
                    }
                }
            }
            chorus_base(base)
        },
        reshape: |level, change| {
            if survives(level, change.pos, change.state) {
                chorus_face(change.state, change.direction, change.neighbour)
            } else {
                change.state
            }
        },
        schedule_neighbour_ticks: schedule_unsupported,
        scheduled_tick: break_unsupported,
        ..Behaviour::LIVE
    };
}

pub fn stem<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos) -> BlockState {
    NEIGHBOUR_ORDER
        .into_iter()
        .fold(block::CHORUS_PLANT, |state, face| {
            chorus_face(state, face, level.block(relative(pos, face)))
        })
}
