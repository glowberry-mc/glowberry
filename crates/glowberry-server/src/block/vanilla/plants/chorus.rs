//! The age belongs to a branch. Its flower carries it upwards until the next fork.

use glowberry_data::{
    BlockState, block,
    property::{AGE, Direction},
};
use glowberry_features::random::FeatureRandom;
use glowberry_protocol::packets::block::BlockPos;

use super::{
    Behaviour, BlockWorld, HORIZONTAL, LIVE, NEIGHBOUR_ORDER, below, break_unsupported, face_name,
    flags, has, offset, relative, schedule_unsupported, set, survives,
};
use crate::world::chunk::ChunkPos;

pub(super) static FLOWER: Behaviour = Behaviour {
    random_tick: |level, pos, state, rng| grow(level, pos, state, rng.next_u64() as i64),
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
    ..LIVE
};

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

pub(super) static PLANT: Behaviour = Behaviour {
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
    ..LIVE
};

fn stem(level: &BlockWorld<'_>, pos: BlockPos) -> BlockState {
    NEIGHBOUR_ORDER
        .into_iter()
        .fold(block::CHORUS_PLANT, |state, face| {
            chorus_face(state, face, level.block(relative(pos, face)))
        })
}

fn room(level: &BlockWorld<'_>, pos: BlockPos, parent: BlockPos) -> bool {
    HORIZONTAL.into_iter().all(|side| {
        let near = relative(pos, side);
        near == parent || level.block(near).data().is_air()
    })
}

fn bloom(level: &mut BlockWorld<'_>, pos: BlockPos, age: u8) {
    level.set_block(pos, set(block::CHORUS_FLOWER, AGE, age), flags::DEFAULT);
    level.level_event(None, if age == 5 { 1034 } else { 1033 }, pos, 0);
}

pub(super) fn grow(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState, seed: i64) {
    let age = state.get(AGE).unwrap();
    let top = relative(pos, Direction::Up);
    if age == 5 || top.y > level.max_y() || !level.block(top).data().is_air() {
        return;
    }

    // A side branch checks one block beyond its tip. Wait for the whole
    // area before placing any branches or deciding the flower is dead.
    if let Some(world) = level.world() {
        let min = ChunkPos::of_block(offset(pos, -2, 0, -2));
        let max = ChunkPos::of_block(offset(pos, 2, 0, 2));
        for x in min.x..=max.x {
            for z in min.z..=max.z {
                if world.loaded(ChunkPos { x, z }).is_none() {
                    return;
                }
            }
        }
    }

    // Only the first four segments can see the soil. Rooted shoots
    // get a higher ceiling and one extra attempt at a side branch.
    let mut height = 0;
    let mut base = below(level, pos);
    while height < 5 && base.block() == block::CHORUS_PLANT.block() {
        height += 1;
        base = level.block(offset(pos, 0, -height - 1, 0));
    }
    let rooted = (1..5).contains(&height) && tag!(SUPPORTS_CHORUS_PLANT, base);
    let mut random = FeatureRandom::new(seed);
    let upwards = match height {
        0 => base.data().is_air() || tag!(SUPPORTS_CHORUS_FLOWER, base),
        1 => true,
        _ => height <= random.below(4 + i32::from(rooted)),
    };
    if upwards && room(level, top, pos) && level.block(offset(pos, 0, 2, 0)).data().is_air() {
        level.set_block(pos, stem(level, pos), flags::DEFAULT);
        bloom(level, top, age);
        return;
    }

    let mut branched = false;
    if age < 4 {
        for _ in 0..random.below(4) + i32::from(rooted) {
            let face = super::COMPASS[random.below(4) as usize];
            let at = relative(pos, face);
            if level.block(at).data().is_air()
                && below(level, at).data().is_air()
                && room(level, at, pos)
            {
                bloom(level, at, age + 1);
                branched = true;
            }
        }
    }
    if branched {
        level.set_block(pos, stem(level, pos), flags::DEFAULT);
    } else {
        bloom(level, pos, 5);
    }
}
