//! Families that hang off one neighbour and drop when it goes: torches,
//! signs, banners, heads, buttons, ladders, lanterns and bells.

use glowberry_data::{
    BlockId, BlockState,
    property::{
        ATTACHED, ATTACHMENT, Attachment, Direction, FACE, FACING, Face, HANGING, ROTATION,
    },
    tags,
};
use glowberry_protocol::packets::block::BlockPos;

use super::{Behaviour, has, set, unless, waterlog};
use crate::block::{
    BlockWorld, DirectionExt, Placing, Support, behaviour::NeighbourChange, horizontal_facing,
    relative, shape::face_supports,
};

/// A yaw in sixteenths of a turn, for the `rotation` property, rounded
/// half up as Java rounds a float.
fn sixteenths(degrees: f32) -> u8 {
    let steps = degrees * (16.0f32 / 360.0f32);
    ((f64::from(steps) + 0.5).floor() as i32 & 15) as u8
}

/// A horizontal direction in sixteenths of a turn, counting from south.
fn sixteenths_of_direction(direction: Direction) -> u8 {
    match direction {
        Direction::South => 0,
        Direction::West => 4,
        Direction::North => 8,
        _ => 12,
    }
}

/// The direction a `rotation` points along, if it is a whole quarter. This
/// counts from north, unlike [`sixteenths_of_direction`]: vanilla has the same
/// mismatch, and hanging signs depend on it.
fn direction_of_sixteenths(segment: u8) -> Option<Direction> {
    match segment {
        0 => Some(Direction::North),
        4 => Some(Direction::East),
        8 => Some(Direction::South),
        12 => Some(Direction::West),
        _ => None,
    }
}

fn survives(level: &BlockWorld<'_>, pos: BlockPos, state: BlockState) -> bool {
    (level.rules.behaviour(state).supported)(level, pos, state)
}

/// Air when the block can't survive and the update came from `from`, the
/// neighbour it hangs on.
fn drop_if_unsupported(
    level: &BlockWorld<'_>,
    update: &NeighbourChange,
    from: Direction,
) -> BlockState {
    let keep = update.direction != from || survives(level, update.pos, update.state);
    unless(keep, update.state)
}

/// The first horizontal direction the player looks along whose opposite
/// facing survives: how wall torches, wall signs and the like pick a wall.
fn wall_facing(
    context: &Placing<'_, '_>,
    state: BlockState,
    accept: impl Fn(Direction, BlockState) -> bool,
) -> Option<BlockState> {
    context
        .look_order()
        .into_iter()
        .filter(|direction| direction.is_horizontal())
        .map(|direction| (direction, set(state, FACING, direction.opposite())))
        .find(|&(direction, state)| accept(direction, state))
        .map(|(_, state)| state)
}

/// The face behind a wall-mounted block: the block it hangs on.
fn behind(level: &BlockWorld<'_>, pos: BlockPos, state: BlockState) -> (BlockState, Direction) {
    let facing = state.get(FACING).unwrap_or(Direction::North);
    (level.block(relative(pos, facing.opposite())), facing)
}

/// Torches: stand on the centre of the block below.
pub static TORCH: Behaviour = Behaviour {
    supported: |level, pos, _| {
        let below = level.block(relative(pos, Direction::Down));
        level
            .rules
            .face_supports(below, Direction::Up, Support::Centre)
    },
    reshape: |level, update| drop_if_unsupported(level, &update, Direction::Down),
    ..Behaviour::DEFAULT
};

/// Wall torches of every kind: against a sturdy wall.
pub static WALL_TORCH: Behaviour = Behaviour {
    placement: |context, block| {
        wall_facing(context, block.default_state(), |_, state| {
            survives(context.level, context.pos(), state)
        })
    },
    supported: |level, pos, state| {
        let (behind, facing) = behind(level, pos, state);
        level.rules.face_supports(behind, facing, Support::Full)
    },
    reshape: |level, update| {
        let facing = update.state.get(FACING).unwrap_or(Direction::North);
        drop_if_unsupported(level, &update, facing.opposite())
    },
    ..Behaviour::DEFAULT
};

/// Ladders: on a sturdy wall, and never doubled up on the ladder
/// it was clicked against.
pub static LADDER: Behaviour = Behaviour {
    placement: |context, block| {
        if !context.into_clicked {
            let face = context.face();
            let clicked = context.block(relative(context.pos(), face.opposite()));
            if clicked.block() == block && clicked.get(FACING) == Some(face) {
                return None;
            }
        }
        let state = wall_facing(context, block.default_state(), |_, state| {
            survives(context.level, context.pos(), state)
        })?;
        Some(waterlog(context, state))
    },
    supported: WALL_TORCH.supported,
    reshape: WALL_TORCH.reshape,
    ..Behaviour::DEFAULT
};

/// The direction from a face-attached block to what holds it up.
pub(super) fn holder_direction(state: BlockState) -> Direction {
    match state.get(FACE) {
        Some(Face::Floor) => Direction::Down,
        Some(Face::Ceiling) => Direction::Up,
        _ => state.get(FACING).unwrap_or(Direction::North).opposite(),
    }
}

/// Coral fans on a wall: against a sturdy face, in water or out.
pub static CORAL_WALL_FAN: Behaviour = Behaviour {
    placement: |context, block| {
        let state = wall_facing(context, block.default_state(), |_, state| {
            survives(context.level, context.pos(), state)
        })?;
        Some(waterlog(context, state))
    },
    supported: WALL_TORCH.supported,
    reshape: WALL_TORCH.reshape,
    ..super::coral::PLANT
};

/// Coral and coral fans: on a sturdy top face, in water or out.
pub static CORAL: Behaviour = Behaviour {
    placement: |context, block| Some(waterlog(context, block.default_state())),
    supported: |level, pos, _| {
        let below = level.block(relative(pos, Direction::Down));
        level
            .rules
            .face_supports(below, Direction::Up, Support::Full)
    },
    reshape: |level, update| drop_if_unsupported(level, &update, Direction::Down),
    ..super::coral::PLANT
};

/// Buttons, levers and grindstones: the first
/// direction the player looks along where the block survives.
fn mounted_placement(context: &Placing<'_, '_>, block: BlockId) -> Option<BlockState> {
    let state = block.default_state();
    context
        .look_order()
        .into_iter()
        .map(|direction| match direction {
            Direction::Up | Direction::Down => {
                let face = if direction == Direction::Up {
                    Face::Ceiling
                } else {
                    Face::Floor
                };
                set(set(state, FACE, face), FACING, context.look_horizontal())
            }
            _ => set(set(state, FACE, Face::Wall), FACING, direction.opposite()),
        })
        .find(|&state| survives(context.level, context.pos(), state))
}

/// Buttons and levers: on the floor, the ceiling or a wall, wherever the
/// player looks first and something sturdy holds them.
pub const MOUNTED_BASE: Behaviour = Behaviour {
    placement: mounted_placement,
    supported: |level, pos, state| {
        let towards = holder_direction(state);
        let holder = level.block(relative(pos, towards));
        level
            .rules
            .face_supports(holder, towards.opposite(), Support::Full)
    },
    reshape: |level, update| {
        let towards = holder_direction(update.state);
        drop_if_unsupported(level, &update, towards)
    },
    ..Behaviour::DEFAULT
};

/// Grindstones: placed like a button, but need no support.
pub static GRINDSTONE: Behaviour = Behaviour {
    placement: mounted_placement,
    ..Behaviour::DEFAULT
};

/// Lanterns: hang from the ceiling when the player looks up first.
pub static LANTERN: Behaviour = Behaviour {
    placement: |context, block| {
        let state = context
            .look_order()
            .into_iter()
            .filter(|direction| !direction.is_horizontal())
            .map(|direction| set(block.default_state(), HANGING, direction == Direction::Up))
            .find(|&state| survives(context.level, context.pos(), state))?;
        Some(waterlog(context, state))
    },
    supported: |level, pos, state| {
        let towards = if state.get(HANGING) == Some(true) {
            Direction::Up
        } else {
            Direction::Down
        };
        let holder = level.block(relative(pos, towards));
        level
            .rules
            .face_supports(holder, towards.opposite(), Support::Centre)
    },
    reshape: |level, update| {
        let towards = if update.state.get(HANGING) == Some(true) {
            Direction::Up
        } else {
            Direction::Down
        };
        drop_if_unsupported(level, &update, towards)
    },
    ..Behaviour::DEFAULT
};

/// Standing signs and banners survive on anything solid below.
fn solid_below(level: &BlockWorld<'_>, pos: BlockPos, _: BlockState) -> bool {
    level
        .rules
        .counts_as_solid(level.block(relative(pos, Direction::Down)))
}

/// Wall signs and banners survive on anything solid behind.
fn solid_behind(level: &BlockWorld<'_>, pos: BlockPos, state: BlockState) -> bool {
    level.rules.counts_as_solid(behind(level, pos, state).0)
}

/// Standing signs: turned to face the player in sixteenths.
pub static STANDING_SIGN: Behaviour = Behaviour {
    interact_item: super::usable::sign,
    placement: |context, block| {
        let rotation = sixteenths(context.yaw() + 180.0);
        Some(waterlog(
            context,
            set(block.default_state(), ROTATION, rotation),
        ))
    },
    supported: solid_below,
    reshape: |level, update| drop_if_unsupported(level, &update, Direction::Down),
    ..Behaviour::DEFAULT
};

/// Wall signs: against anything solid.
pub static WALL_SIGN: Behaviour = Behaviour {
    interact_item: super::usable::sign,
    placement: |context, block| {
        let state = wall_facing(context, block.default_state(), |_, state| {
            survives(context.level, context.pos(), state)
        })?;
        Some(waterlog(context, state))
    },
    supported: solid_behind,
    reshape: WALL_TORCH.reshape,
    ..Behaviour::DEFAULT
};

/// Banners: a standing sign without the water.
pub static BANNER: Behaviour = Behaviour {
    placement: |context, block| {
        let rotation = sixteenths(context.yaw() + 180.0);
        Some(set(block.default_state(), ROTATION, rotation))
    },
    supported: solid_below,
    reshape: STANDING_SIGN.reshape,
    ..Behaviour::DEFAULT
};

/// Wall banners: a wall sign without the water.
pub static WALL_BANNER: Behaviour = Behaviour {
    placement: |context, block| {
        wall_facing(context, block.default_state(), |_, state| {
            survives(context.level, context.pos(), state)
        })
    },
    supported: solid_behind,
    reshape: WALL_TORCH.reshape,
    ..Behaviour::DEFAULT
};

/// Heads look the way the player does, and need no support.
pub static SKULL: Behaviour = Behaviour {
    placement: |context, block| {
        let rotation = sixteenths(context.yaw());
        Some(set(block.default_state(), ROTATION, rotation))
    },
    ..Behaviour::DEFAULT
};

/// Wall heads: against the first wall the player looks at that
/// something occupies. It needs no support afterwards.
pub static WALL_SKULL: Behaviour = Behaviour {
    placement: |context, block| {
        wall_facing(context, block.default_state(), |direction, _| {
            let wall = context.block(relative(context.pos(), direction));
            !(context.level.rules.behaviour(wall).replaceable)(context, wall)
        })
    },
    ..Behaviour::DEFAULT
};

/// Hanging signs: hang from the centre of the block above,
/// on chains to its middle unless that block's whole underside holds it.
pub static CEILING_HANGING_SIGN: Behaviour = Behaviour {
    interact_item: super::usable::sign,
    placement: |context, block| {
        let level = context.level;
        let above = level.block(relative(context.pos(), Direction::Up));
        let direction = horizontal_facing(context.yaw());
        let secondary = context.sneaking();
        let full_underside = face_supports(
            above.data().collision.boxes(),
            Direction::Down,
            Support::Full,
        );
        let mut middle = !full_underside || secondary;
        if has(tags::block::ALL_HANGING_SIGNS, above) && !secondary {
            let above_direction = above
                .get(FACING)
                .or_else(|| above.get(ROTATION).and_then(direction_of_sixteenths));
            if above_direction.is_some_and(|d| d.axis() == direction.axis()) {
                middle = false;
            }
        }
        let rotation = if middle {
            sixteenths(context.yaw() + 180.0)
        } else {
            sixteenths_of_direction(direction.opposite())
        };
        let state = set(block.default_state(), ATTACHED, middle);
        Some(waterlog(context, set(state, ROTATION, rotation)))
    },
    supported: |level, pos, _| {
        let above = level.block(relative(pos, Direction::Up));
        level
            .rules
            .face_supports(above, Direction::Down, Support::Centre)
    },
    reshape: |level, update| drop_if_unsupported(level, &update, Direction::Up),
    ..Behaviour::DEFAULT
};

/// What a wall hanging sign's beam can rest on: another in line,
/// or a sturdy face.
fn hanging_sign_holds(
    level: &BlockWorld<'_>,
    state: BlockState,
    pos: BlockPos,
    face: Direction,
) -> bool {
    let holder = level.block(pos);
    if has(tags::block::WALL_HANGING_SIGNS, holder) {
        let facing = state.get(FACING).unwrap_or(Direction::North);
        holder
            .get(FACING)
            .is_some_and(|d| d.axis() == facing.axis())
    } else {
        level.rules.face_supports(holder, face, Support::Full)
    }
}

/// Wall hanging signs: hang from a beam out of a wall to either side.
/// Once placed it never drops.
pub static WALL_HANGING_SIGN: Behaviour = Behaviour {
    interact_item: super::usable::sign,
    placement: |context, block| {
        let level = context.level;
        let pos = context.pos();
        let clicked_axis = context.face().axis();
        let state = context
            .look_order()
            .into_iter()
            .filter(|direction| direction.is_horizontal() && direction.axis() != clicked_axis)
            .map(|direction| set(block.default_state(), FACING, direction.opposite()))
            .find(|&state| {
                let facing = state.get(FACING).unwrap_or(Direction::North);
                let (right, left) = (facing.clockwise(), facing.counter_clockwise());
                hanging_sign_holds(level, state, relative(pos, right), left)
                    || hanging_sign_holds(level, state, relative(pos, left), right)
            })?;
        Some(waterlog(context, state))
    },
    ..Behaviour::DEFAULT
};

/// Towards whatever holds a bell up.
fn bell_holder(bell: BlockState) -> Direction {
    match bell.get(ATTACHMENT) {
        Some(Attachment::Floor) => Direction::Down,
        Some(Attachment::Ceiling) => Direction::Up,
        _ => bell.get(FACING).unwrap_or(Direction::North),
    }
}

/// Whether the neighbour of `pos` towards `side` has a full face back.
fn sturdy_side(level: &BlockWorld<'_>, pos: BlockPos, side: Direction) -> bool {
    let other = level.block(relative(pos, side));
    level
        .rules
        .face_supports(other, side.opposite(), Support::Full)
}

fn bell_holds(level: &BlockWorld<'_>, pos: BlockPos, bell: BlockState) -> bool {
    match bell_holder(bell) {
        // A ceiling bell hangs from a single point.
        Direction::Up => {
            let above = level.block(relative(pos, Direction::Up));
            level
                .rules
                .face_supports(above, Direction::Down, Support::Centre)
        }
        holder => sturdy_side(level, pos, holder),
    }
}

/// Bells stand on floors, hang from ceilings, or swing from one or two
/// walls. Clicking a wall with no room for a wall bell falls back to the
/// floor or ceiling.
pub static BELL: Behaviour = Behaviour {
    block_event: |_, _, _, kind, _| kind == 1,
    placement: |context, block| {
        let level = context.level;
        let pos = context.pos();
        let face = context.face();
        let bell = block.default_state();
        let holds = |bell: BlockState| bell_holds(level, pos, bell).then_some(bell);
        if !face.is_horizontal() {
            let attachment = match face {
                Direction::Down => Attachment::Ceiling,
                _ => Attachment::Floor,
            };
            let bell = set(bell, FACING, context.look_horizontal());
            return holds(set(bell, ATTACHMENT, attachment));
        }
        let both = sturdy_side(level, pos, face) && sturdy_side(level, pos, face.opposite());
        let wall = match both {
            true => Attachment::DoubleWall,
            false => Attachment::SingleWall,
        };
        let bell = set(bell, FACING, face.opposite());
        holds(set(bell, ATTACHMENT, wall)).or_else(|| {
            let fallback = match sturdy_side(level, pos, Direction::Down) {
                true => Attachment::Floor,
                false => Attachment::Ceiling,
            };
            holds(set(bell, ATTACHMENT, fallback))
        })
    },
    supported: bell_holds,
    reshape: |level, change| {
        let bell = change.state;
        let attachment = bell.get(ATTACHMENT);
        let holder = bell_holder(bell);
        let double = attachment == Some(Attachment::DoubleWall);
        if change.direction == holder && !double && !bell_holds(level, change.pos, bell) {
            return glowberry_data::block::AIR;
        }
        let Some(facing) = bell.get(FACING) else {
            return bell;
        };
        if change.direction.axis() != facing.axis() {
            return bell;
        }
        let sturdy = |face| {
            level
                .rules
                .face_supports(change.neighbour, face, Support::Full)
        };
        if double && !sturdy(change.direction.opposite()) {
            // Lost one wall: swing from the other.
            let bell = set(bell, ATTACHMENT, Attachment::SingleWall);
            return set(bell, FACING, change.direction.opposite());
        }
        if attachment == Some(Attachment::SingleWall)
            && change.direction == holder.opposite()
            && sturdy(facing)
        {
            return set(bell, ATTACHMENT, Attachment::DoubleWall);
        }
        bell
    },
    ..Behaviour::DEFAULT
};

#[cfg(test)]
mod tests {
    use super::*;

    /// Sixteen steps, wrapping both ways round.
    #[test]
    fn rotation_segments_round_like_vanilla() {
        assert_eq!(sixteenths(0.0), 0);
        assert_eq!(sixteenths(11.3), 1);
        assert_eq!(sixteenths(11.2), 0);
        assert_eq!(sixteenths(-11.3), 15);
        assert_eq!(sixteenths(180.0), 8);
        assert_eq!(sixteenths(360.0 + 90.0), 4);
    }
}
