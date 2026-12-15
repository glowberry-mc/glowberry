//! Plants that cling to faces or hang from a ceiling.

use crate::block::Host;
use glowberry_data::{
    BlockId, BlockState, block,
    property::{Direction, TIP},
};

use glowberry_protocol::packets::block::BlockPos;

use super::{
    Behaviour, BlockWorld, Placing, below, break_unsupported, face_name, schedule_unsupported,
    schedule_water, set, unless, waterlog,
};
use crate::block::{DirectionExt, NEIGHBOUR_ORDER, Support, relative};

pub fn has_face(state: BlockState, face: Direction) -> bool {
    state.get_str(face_name(face)) == Some("true")
}

pub fn any_faces(state: BlockState) -> bool {
    NEIGHBOUR_ORDER
        .into_iter()
        .any(|face| has_face(state, face))
}

pub fn wall_attaches<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, face: Direction) -> bool {
    face_attaches(level, level.block(relative(pos, face)), face.opposite())
}

fn face_attaches<W: Host>(level: &BlockWorld<'_, W>, state: BlockState, face: Direction) -> bool {
    level.rules.face_supports(state, face, Support::Full)
        || crate::block::shape::face_supports(state.data().collision.boxes(), face, Support::Full)
}

fn vine_attaches<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, face: Direction) -> bool {
    if face == Direction::Down {
        return false;
    }
    let above = level.block(relative(pos, Direction::Up));
    wall_attaches(level, pos, face)
        || face.is_horizontal() && above.block() == block::VINE.block() && has_face(above, face)
}

fn vine_supported_face<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, face: Direction) -> bool {
    // Vanilla checks the top face of the block above for an existing upward vine face.
    if face == Direction::Up {
        face_attaches(
            level,
            level.block(relative(pos, Direction::Up)),
            Direction::Up,
        )
    } else {
        vine_attaches(level, pos, face)
    }
}

fn add_face<W: Host>(
    context: &Placing<'_, '_, W>,
    block: BlockId,
    attaches: fn(&BlockWorld<'_, W>, BlockPos, Direction) -> bool,
) -> Option<BlockState> {
    let pos = context.pos();
    let current = context.block(pos);
    let state = if current.block() == block {
        current
    } else {
        waterlog(context, block.default_state())
    };
    context.look_order().into_iter().find_map(|face| {
        (!has_face(state, face) && attaches(context.level, pos, face))
            .then(|| state.with_str(face_name(face), "true"))
            .flatten()
    })
}

fn has_vacant_face(state: BlockState) -> bool {
    NEIGHBOUR_ORDER
        .into_iter()
        .any(|face| state.get_str(face_name(face)) == Some("false"))
}

impl<W: Host> Behaviour<W> {
    pub const VINE: Self = Behaviour {
        placement: |context, block| add_face(context, block, vine_attaches),
        replaceable: |_, state| has_vacant_face(state),
        supported: |level, pos, state| {
            NEIGHBOUR_ORDER
                .into_iter()
                .any(|face| has_face(state, face) && vine_supported_face(level, pos, face))
        },
        reshape: |level, change| {
            if change.direction == Direction::Down {
                return change.state;
            }
            let state = NEIGHBOUR_ORDER
                .into_iter()
                .fold(change.state, |state, face| {
                    if has_face(state, face) && !vine_supported_face(level, change.pos, face) {
                        state.with_str(face_name(face), "false").unwrap()
                    } else {
                        state
                    }
                });
            unless(any_faces(state), state)
        },
        ..Behaviour::DEFAULT
    };
}

impl<W: Host> Behaviour<W> {
    pub const MULTIFACE: Self = Behaviour {
        placement: |context, block| add_face(context, block, wall_attaches),
        replaceable: |context, state| {
            context.item.item() != state.block().as_item() || has_vacant_face(state)
        },
        supported: |level, pos, state| {
            any_faces(state)
                && NEIGHBOUR_ORDER
                    .into_iter()
                    .all(|face| !has_face(state, face) || wall_attaches(level, pos, face))
        },
        reshape: |level, change| {
            let mut state = change.state;
            if has_face(state, change.direction)
                && !wall_attaches(level, change.pos, change.direction)
            {
                state = state
                    .with_str(face_name(change.direction), "false")
                    .unwrap();
            }
            unless(any_faces(state), state)
        },
        schedule_neighbour_ticks: schedule_water,
        ..Behaviour::LIVE
    };
}

impl<W: Host> Behaviour<W> {
    pub const GLOW_LICHEN: Self = Self::MULTIFACE;
}

impl<W: Host> Behaviour<W> {
    pub const HANGING_MOSS: Self = Behaviour {
        supported: |level, pos, state| {
            level.block(relative(pos, Direction::Up)).block() == state.block()
                || wall_attaches(level, pos, Direction::Up)
        },
        reshape: |level, change| {
            set(
                change.state,
                TIP,
                below(level, change.pos).block() != change.state.block(),
            )
        },
        schedule_neighbour_ticks: schedule_unsupported,
        scheduled_tick: break_unsupported,
        ..Behaviour::LIVE
    };
}
