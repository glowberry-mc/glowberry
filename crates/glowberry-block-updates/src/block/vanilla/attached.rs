//! Families that hang off one neighbour and drop when it goes: torches,
//! signs, banners, heads, buttons, ladders, lanterns and bells.

use crate::block::Host;
use glowberry_data::{
    BlockState,
    property::{ATTACHED, ATTACHMENT, Attachment, Direction, FACING, HANGING, POWERED, ROTATION},
    tags,
};
use glowberry_protocol::packets::block::BlockPos;

use super::{Behaviour, has, set, waterlog};
use crate::block::{
    BlockWorld, DirectionExt, Support, horizontal_facing, relative, shape::face_supports,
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

use crate::block::vanilla::{
    behind, drop_if_unsupported, mounted_placement, survives, wall_facing,
};

/// Ladders: on a sturdy wall, and never doubled up on the ladder
/// it was clicked against.
impl<W: Host> Behaviour<W> {
    pub const LADDER: Self = Behaviour {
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
        supported: Behaviour::<W>::WALL_TORCH.supported,
        reshape: Behaviour::<W>::WALL_TORCH.reshape,
        ..Behaviour::DEFAULT
    };
}

/// Coral fans on a wall: against a sturdy face, in water or out.
impl<W: Host> Behaviour<W> {
    pub const CORAL_WALL_FAN: Self = Behaviour {
        placement: |context, block| {
            let state = wall_facing(context, block.default_state(), |_, state| {
                survives(context.level, context.pos(), state)
            })?;
            Some(waterlog(context, state))
        },
        supported: Behaviour::<W>::WALL_TORCH.supported,
        reshape: Behaviour::<W>::WALL_TORCH.reshape,
        ..Behaviour::CORAL_PLANT
    };
}

/// Coral and coral fans: on a sturdy top face, in water or out.
impl<W: Host> Behaviour<W> {
    pub const CORAL: Self = Behaviour {
        placement: |context, block| Some(waterlog(context, block.default_state())),
        supported: |level, pos, _| {
            let below = level.block(relative(pos, Direction::Down));
            level
                .rules
                .face_supports(below, Direction::Up, Support::Full)
        },
        reshape: |level, update| drop_if_unsupported(level, &update, Direction::Down),
        ..Behaviour::CORAL_PLANT
    };
}

/// Grindstones: placed like a button, but need no support.
impl<W: Host> Behaviour<W> {
    pub const GRINDSTONE: Self = Behaviour {
        placement: mounted_placement,
        ..Behaviour::DEFAULT
    };
}

/// Lanterns: hang from the ceiling when the player looks up first.
impl<W: Host> Behaviour<W> {
    pub const LANTERN: Self = Behaviour {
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
}

/// Standing signs and banners survive on anything solid below.
fn solid_below<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, _: BlockState) -> bool {
    level
        .rules
        .counts_as_solid(level.block(relative(pos, Direction::Down)))
}

/// Wall signs and banners survive on anything solid behind.
fn solid_behind<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, state: BlockState) -> bool {
    level.rules.counts_as_solid(behind(level, pos, state).0)
}

/// Standing signs: turned to face the player in sixteenths.
impl<W: Host> Behaviour<W> {
    pub const STANDING_SIGN: Self = Behaviour {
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
}

/// Wall signs: against anything solid.
impl<W: Host> Behaviour<W> {
    pub const WALL_SIGN: Self = Behaviour {
        placement: |context, block| {
            let state = wall_facing(context, block.default_state(), |_, state| {
                survives(context.level, context.pos(), state)
            })?;
            Some(waterlog(context, state))
        },
        supported: solid_behind,
        reshape: Behaviour::<W>::WALL_TORCH.reshape,
        ..Behaviour::DEFAULT
    };
}

/// Banners: a standing sign without the water.
impl<W: Host> Behaviour<W> {
    pub const BANNER: Self = Behaviour {
        placement: |context, block| {
            let rotation = sixteenths(context.yaw() + 180.0);
            Some(set(block.default_state(), ROTATION, rotation))
        },
        supported: solid_below,
        reshape: Behaviour::<W>::STANDING_SIGN.reshape,
        ..Behaviour::DEFAULT
    };
}

/// Wall banners: a wall sign without the water.
impl<W: Host> Behaviour<W> {
    pub const WALL_BANNER: Self = Behaviour {
        placement: |context, block| {
            wall_facing(context, block.default_state(), |_, state| {
                survives(context.level, context.pos(), state)
            })
        },
        supported: solid_behind,
        reshape: Behaviour::<W>::WALL_TORCH.reshape,
        ..Behaviour::DEFAULT
    };
}

/// Power makes the dragon's and the piglin's heads move, though every head
/// keeps it.
fn power_head<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    let powered = level.is_powered(pos);
    if state.get(POWERED) != Some(powered) {
        level.set_block(pos, set(state, POWERED, powered), super::flags::SEND);
    }
}

/// Heads look the way the player does, and need no support.
impl<W: Host> Behaviour<W> {
    pub const SKULL: Self = Behaviour {
        placement: |context, block| {
            let rotation = sixteenths(context.yaw());
            let state = set(block.default_state(), ROTATION, rotation);
            Some(set(state, POWERED, context.level.is_powered(context.pos())))
        },
        neighbour_changed: power_head,
        ..Behaviour::DEFAULT
    };
}

/// Wall heads: against the first wall the player looks at that
/// something occupies. It needs no support afterwards.
impl<W: Host> Behaviour<W> {
    pub const WALL_SKULL: Self = Behaviour {
        placement: |context, block| {
            wall_facing(context, block.default_state(), |direction, _| {
                let wall = context.block(relative(context.pos(), direction));
                !(context.level.rules.behaviour(wall).replaceable)(context, wall)
            })
            .map(|state| set(state, POWERED, context.level.is_powered(context.pos())))
        },
        neighbour_changed: power_head,
        ..Behaviour::DEFAULT
    };
}

/// Hanging signs: hang from the centre of the block above,
/// on chains to its middle unless that block's whole underside holds it.
impl<W: Host> Behaviour<W> {
    pub const CEILING_HANGING_SIGN: Self = Behaviour {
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
}

/// What a wall hanging sign's beam can rest on: another in line,
/// or a sturdy face.
fn hanging_sign_holds<W: Host>(
    level: &BlockWorld<'_, W>,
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
impl<W: Host> Behaviour<W> {
    pub const WALL_HANGING_SIGN: Self = Behaviour {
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
}

/// Towards whatever holds a bell up.
fn bell_holder(bell: BlockState) -> Direction {
    match bell.get(ATTACHMENT) {
        Some(Attachment::Floor) => Direction::Down,
        Some(Attachment::Ceiling) => Direction::Up,
        _ => bell.get(FACING).unwrap_or(Direction::North),
    }
}

/// Whether the neighbour of `pos` towards `side` has a full face back.
fn sturdy_side<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, side: Direction) -> bool {
    let other = level.block(relative(pos, side));
    level
        .rules
        .face_supports(other, side.opposite(), Support::Full)
}

fn bell_holds<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, bell: BlockState) -> bool {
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

/// Queues the swing and the sound of a bell nobody knocked on. The caller
/// sends the event, since it knows who answers for it.
pub fn ring_bell<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    let facing = state.get(FACING).unwrap_or(Direction::North);
    level.queue_block_event(pos, 1, super::direction_id(facing));
    level.play_sound(None, pos, "minecraft:block.bell.use", 2.0, 1.0);
}

/// Swings the bell for a knock on `face`, at that height in its block, unless
/// it lands on the frame or on a side it can't swing towards.
fn strike_bell<W: Host>(
    level: &mut BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
    face: Direction,
    height: f64,
) -> bool {
    if !face.is_horizontal() || height >= 0.8125 {
        return false;
    }
    let parallel = state.get(FACING).unwrap_or(Direction::North).axis() == face.axis();
    let rings = match state.get(ATTACHMENT) {
        Some(Attachment::Floor) => parallel,
        Some(Attachment::Ceiling) => true,
        _ => !parallel,
    };
    if rings {
        level.queue_block_event(pos, 1, super::direction_id(face));
        level.play_sound(None, pos, "minecraft:block.bell.use", 2.0, 1.0);
    }
    rings
}

/// Bells stand on floors, hang from ceilings, or swing from one or two
/// walls. Clicking a wall with no room for a wall bell falls back to the
/// floor or ceiling.
impl<W: Host> Behaviour<W> {
    pub const BELL: Self = Behaviour {
        interact_item: |level, hit, state, actor, hand, _| {
            let rings = hand == glowberry_protocol::packets::block::Hand::Main
                && strike_bell(level, hit.pos, state, hit.face, f64::from(hit.cursor[1]));
            if rings {
                level.emit_game_event(hit.pos, glowberry_data::game_event::BLOCK_CHANGE, state);
                actor.award(level, glowberry_data::custom_stat::BELL_RING);
            }
            rings
        },
        projectile_hit: Some(|level, pos, state, hit| {
            if strike_bell(level, pos, state, hit.face, hit.point[1] - f64::from(pos.y)) {
                let event = glowberry_data::game_event::BLOCK_CHANGE;
                match hit.shooter {
                    Some(entity_id) => level.effects.push(crate::block::Effect::CausedEvent {
                        entity_id,
                        pos,
                        event,
                    }),
                    None => level.emit_machine_event(pos, event),
                }
            }
        }),
        block_event: |_, _, _, kind, _| kind == 1,
        neighbour_changed: |level, pos, state| {
            let powered = level.is_powered(pos);
            if state.get(POWERED) != Some(powered) {
                if powered {
                    ring_bell(level, pos, state);
                    level.emit_machine_event(pos, glowberry_data::game_event::BLOCK_CHANGE);
                }
                level.set_block(pos, set(state, POWERED, powered), super::flags::DEFAULT);
            }
        },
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
}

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
