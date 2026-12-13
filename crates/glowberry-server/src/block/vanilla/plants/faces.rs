//! Plants that cling to faces or hang from a ceiling.

use glowberry_data::{
    BlockId, BlockState, block,
    property::{Direction, TIP, WATERLOGGED},
};
use glowberry_features::random::FeatureRandom;
use glowberry_protocol::packets::block::{BlockPos, DIRECTIONS_3D};

use super::{
    Behaviour, BlockWorld, LIVE, Placing, below, break_unsupported, crowded, face_name, flags,
    schedule_unsupported, schedule_water, set, surface::shuffled, unless, waterlog,
};
use crate::block::{DirectionExt, NEIGHBOUR_ORDER, Support, relative};

fn has_face(state: BlockState, face: Direction) -> bool {
    state.get_str(face_name(face)) == Some("true")
}

fn any_faces(state: BlockState) -> bool {
    NEIGHBOUR_ORDER
        .into_iter()
        .any(|face| has_face(state, face))
}

pub(super) fn wall_attaches(level: &BlockWorld<'_>, pos: BlockPos, face: Direction) -> bool {
    face_attaches(level, level.block(relative(pos, face)), face.opposite())
}

fn face_attaches(level: &BlockWorld<'_>, state: BlockState, face: Direction) -> bool {
    level.rules.face_supports(state, face, Support::Full)
        || crate::block::shape::face_supports(state.data().collision.boxes(), face, Support::Full)
}

fn vine_attaches(level: &BlockWorld<'_>, pos: BlockPos, face: Direction) -> bool {
    if face == Direction::Down {
        return false;
    }
    let above = level.block(relative(pos, Direction::Up));
    wall_attaches(level, pos, face)
        || face.is_horizontal() && above.block() == block::VINE.block() && has_face(above, face)
}

fn vine_supported_face(level: &BlockWorld<'_>, pos: BlockPos, face: Direction) -> bool {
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

fn add_face(
    context: &Placing<'_, '_>,
    block: BlockId,
    attaches: fn(&BlockWorld<'_>, BlockPos, Direction) -> bool,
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
    for face in [
        Direction::North,
        Direction::East,
        Direction::South,
        Direction::West,
    ] {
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

static VINE: Behaviour = Behaviour {
    random_tick: |level, pos, state, rng| {
        let allowed = level
            .world()
            .is_none_or(|world| world.game_rules().get_bool("minecraft:spread_vines", true));
        spread(level, pos, state, rng.next_u64() as i64, allowed);
    },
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

static MULTIFACE: Behaviour = Behaviour {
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
        if has_face(state, change.direction) && !wall_attaches(level, change.pos, change.direction)
        {
            state = state
                .with_str(face_name(change.direction), "false")
                .unwrap();
        }
        unless(any_faces(state), state)
    },
    schedule_neighbour_ticks: schedule_water,
    ..LIVE
};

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

static GLOW_LICHEN: Behaviour = Behaviour {
    use_item: super::feed_plant,
    ..MULTIFACE
};

static HANGING_MOSS: Behaviour = Behaviour {
    use_item: super::feed_plant,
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
    ..LIVE
};

pub(super) fn family(name: &str) -> Option<&'static Behaviour> {
    Some(match name {
        "vine" => &VINE,
        "glow_lichen" => &GLOW_LICHEN,
        "sculk_vein" | "resin_clump" => &MULTIFACE,
        "pale_hanging_moss" => &HANGING_MOSS,
        _ => return None,
    })
}
