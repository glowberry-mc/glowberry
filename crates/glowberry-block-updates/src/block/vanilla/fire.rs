//! Fire's age and shape are block properties. The only outstanding work
//! is the next scheduled tick, even on an eternal substrate.

use crate::block::Host;
use glowberry_data::{
    BlockState, block,
    property::{AGE, Direction},
    tags,
};
use glowberry_protocol::packets::block::BlockPos;

use super::{
    Behaviour, BlockWorld,
    frame::light_frame,
    has,
    plants::{face_name, holds, reshape_unsupported},
    set,
};
use crate::block::{NEIGHBOUR_ORDER, NeighbourChange, Support, flags, relative};

const SOUL_BASE: glowberry_data::TagKey = tags::block::SOUL_FIRE_BASE_BLOCKS;

pub fn flammable(state: BlockState) -> bool {
    state.fire_properties().encouragement != 0
}

pub fn supported<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, _: BlockState) -> bool {
    holds(level, pos, Direction::Down, Support::Full)
        || NEIGHBOUR_ORDER
            .into_iter()
            .any(|face| flammable(level.block(relative(pos, face))))
}

fn reshape<W: Host>(level: &BlockWorld<'_, W>, change: NeighbourChange) -> BlockState {
    if !supported(level, change.pos, change.state) {
        return block::AIR;
    }
    let base = level.block(relative(change.pos, Direction::Down));
    if has(SOUL_BASE, base) {
        return block::SOUL_FIRE;
    }
    let state = set(block::FIRE, AGE, change.state.get(AGE).unwrap());
    if flammable(base) || holds(level, change.pos, Direction::Down, Support::Full) {
        return state;
    }
    NEIGHBOUR_ORDER
        .into_iter()
        .filter(|&face| face != Direction::Down)
        .fold(state, |state, face| {
            let value = flammable(level.block(relative(change.pos, face)));
            state
                .with_str(face_name(face), if value { "true" } else { "false" })
                .unwrap()
        })
}

/// The fire that would burn at `pos`, shaped to what is around it, or
/// `None` if nothing there holds a fire.
pub fn burning_at<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos) -> Option<BlockState> {
    let fire = reshape(
        level,
        NeighbourChange {
            pos,
            state: block::FIRE,
            direction: Direction::Down,
            neighbour: level.block(relative(pos, Direction::Down)),
        },
    );
    (!fire.data().is_air()).then_some(fire)
}

fn roll<W: Host>(level: &mut BlockWorld<'_, W>, bound: i32) -> i32 {
    level
        .block_random()
        .map_or(0, |random| W::block_roll(random, bound))
}

pub fn schedule<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos) {
    let delay = 30 + roll(level, 10) as u32;
    level.schedule_tick_as(pos, block::FIRE.block(), delay, 0);
}

impl<W: Host> Behaviour<W> {
    pub const FIRE: Self = Behaviour {
        interior_effect: Some(|_| {
            Some(crate::block::InsideEffect::damage(
                glowberry_data::DamageKind::InFire,
                1.,
            ))
        }),
        supported,
        reshape,
        on_write: |level, pos, state, old| {
            if old.block() != state.block() && light_frame(level, pos) {
                return;
            }
            if !supported(level, pos, state) {
                level.set_block(pos, block::AIR, flags::DEFAULT);
            }
            // An age or shape write also draws a delay. The queue keeps
            // the original deadline when one is already pending.
            schedule(level, pos);
        },
        scheduled_tick: |level, pos, _| schedule(level, pos),
        ..Behaviour::LIVE
    };

    pub const SOUL_FIRE: Self = Behaviour {
        interior_effect: Some(|_| {
            Some(crate::block::InsideEffect::damage(
                glowberry_data::DamageKind::InFire,
                2.,
            ))
        }),
        supported: |level, pos, _| has(SOUL_BASE, level.block(relative(pos, Direction::Down))),
        reshape: reshape_unsupported,
        on_write: |level, pos, state, old| {
            let lit = old.block() != state.block() && light_frame(level, pos);
            if !lit && !(Behaviour::<W>::SOUL_FIRE.supported)(level, pos, state) {
                level.set_block(pos, block::AIR, flags::DEFAULT);
            }
        },
        ..Behaviour::LIVE
    };
}
