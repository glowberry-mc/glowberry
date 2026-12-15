//! Plants that cling to faces or hang from a ceiling.

use glowberry_data::{
    BlockState, block,
    property::{Direction, WATERLOGGED},
};
use glowberry_features::random::FeatureRandom;
use glowberry_protocol::packets::block::{BlockPos, DIRECTIONS_3D};

use super::{Behaviour, BlockWorld, crowded, face_name, flags, set, surface::shuffled};
use crate::block::{DirectionExt, relative};
fn attach(state: BlockState, face: Direction) -> BlockState {
    state.with_str(face_name(face), "true").unwrap()
}

pub(super) fn spread(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    vine: BlockState,
    seed: i64,
    allowed: bool,
) {
    let mut random = FeatureRandom::new(seed);
    if !allowed || random.below(4) != 0 {
        return;
    }
    let dir = DIRECTIONS_3D[random.below(6) as usize];
    let next = relative(pos, dir);
    if dir.is_horizontal() && !has_face(vine, dir) {
        if crowded(level, pos, vine.block()) {
            return;
        }
        if !level.block(next).data().is_air() {
            if wall_attaches(level, pos, dir) {
                level.set_block(pos, attach(vine, dir), flags::SEND);
            }
            return;
        }
        let sides = [dir.clockwise(), dir.counter_clockwise()];
        // Stay on the same wall if possible, otherwise wrap around its end.
        for face in sides {
            if has_face(vine, face) && wall_attaches(level, next, face) {
                level.set_block(next, attach(block::VINE, face), flags::SEND);
                return;
            }
        }
        for face in sides {
            let corner = relative(next, face);
            if has_face(vine, face)
                && level.block(corner).data().is_air()
                && wall_attaches(level, corner, dir.opposite())
            {
                level.set_block(corner, attach(block::VINE, dir.opposite()), flags::SEND);
                return;
            }
        }
        if random.next_f32() < 0.05 && wall_attaches(level, next, Direction::Up) {
            level.set_block(next, attach(block::VINE, Direction::Up), flags::SEND);
        }
        return;
    }
    let up = dir == Direction::Up && next.y <= level.max_y();
    if up && wall_attaches(level, pos, dir) {
        level.set_block(pos, attach(vine, dir), flags::SEND);
        return;
    }
    let climb = up && level.block(next).data().is_air();
    let at = if climb {
        if crowded(level, pos, vine.block()) {
            return;
        }
        next
    } else {
        relative(pos, Direction::Down)
    };
    let old = level.block(at);
    let mut grown = if old.data().is_air() {
        block::VINE
    } else if old.block() == block::VINE.block() {
        old
    } else {
        return;
    };
    // A descending curtain can inherit faces from the vine above. Each
    // climbing face needs support at the new height.
    for face in super::COMPASS {
        if random.next_bool() != climb
            && has_face(vine, face)
            && (!climb || wall_attaches(level, at, face))
        {
            grown = attach(grown, face);
        }
    }
    if grown != old && any_faces(grown) {
        level.set_block(at, grown, flags::SEND);
    }
}

pub(super) fn grow_lichen(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    lichen: BlockState,
    random: &mut FeatureRandom,
) -> bool {
    for face in shuffled(DIRECTIONS_3D, random) {
        if !has_face(lichen, face) {
            continue;
        }
        for side in shuffled(DIRECTIONS_3D, random) {
            if face.axis() == side.axis() || has_face(lichen, side) {
                continue;
            }
            // Turn an inside corner, continue along the same surface or
            // wrap around the exposed edge of the supporting block.
            let next = relative(pos, side);
            for (at, towards) in [
                (pos, side),
                (next, face),
                (relative(next, face), side.opposite()),
            ] {
                let old = level.block(at);
                let patch = if old.block() == lichen.block() {
                    old
                } else if old == block::WATER {
                    set(block::GLOW_LICHEN, WATERLOGGED, true)
                } else if old.data().is_air() && old != block::VOID_AIR {
                    block::GLOW_LICHEN
                } else {
                    continue;
                };
                if !has_face(patch, towards) && wall_attaches(level, at, towards) {
                    return level.set_block(at, attach(patch, towards), flags::SEND);
                }
            }
        }
    }
    false
}

pub(super) use glowberry_block_updates::block::vanilla::plants::faces::{
    any_faces, has_face, wall_attaches,
};

pub(in crate::block::vanilla) static VINE: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Vine,
    random_tick: |level, pos, state, rng| {
        let allowed = level
            .world()
            .is_none_or(|world| world.game_rules().get_bool("minecraft:spread_vines", true));
        spread(level, pos, state, rng.next_u64() as i64, allowed);
    },
    ..Behaviour::VINE
};
pub(in crate::block::vanilla) static GLOW_LICHEN: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::GlowLichen,
    use_item: super::feed_plant,
    ..Behaviour::GLOW_LICHEN
};
pub(in crate::block::vanilla) static HANGING_MOSS: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::HangingMoss,
    use_item: super::feed_plant,
    ..Behaviour::HANGING_MOSS
};
