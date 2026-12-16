//! Player placement and shape updates for openable blocks.
use super::{
    self as redstone,
    super::{set, unless, waterlog},
};
use crate::block::{
    Actor, Behaviour, BlockWorld, DirectionExt, Host, Placing, Support, flags, horizontal_facing,
    relative, shape::is_full_block,
};
use glowberry_data::{
    BlockState, block,
    property::{
        BlockHalf, DOUBLE_BLOCK_HALF, Direction, FACING, HALF, HINGE, Hinge, IN_WALL, OPEN,
        TallHalf,
    },
    tags,
};
use glowberry_protocol::packets::block::{BlockPos, LevelEvent};
use std::cmp::Ordering;
pub fn half(state: BlockState) -> TallHalf {
    state.get(DOUBLE_BLOCK_HALF).unwrap_or(TallHalf::Lower)
}

/// Room for an upper half: below the build limit, with a replaceable block above.
pub fn room_above<W: Host>(context: &Placing<'_, '_, W>) -> bool {
    let pos = context.pos();
    let above = context.block(relative(pos, Direction::Up));
    pos.y < context.level.max_y()
        && (context.level.rules.behaviour(above).replaceable)(context, above)
}

/// Remove a paired part before the clicked block so normal neighbour updates
/// can take care of anything it held up.
pub fn remove_companion<W: Host>(
    level: &mut BlockWorld<'_, W>,
    pos: BlockPos,
    clicked: BlockState,
    expected_part: impl FnOnce(BlockState) -> bool,
    actor: &Actor<'_>,
) {
    let companion = level.block(pos);
    if companion.block() != clicked.block() || !expected_part(companion) {
        return;
    }
    let remains = level.fluid_left_behind(companion);
    level.set_block(pos, remains, flags::DEFAULT | flags::NO_DROPS);
    level.level_event(
        Some(actor.entity_id),
        LevelEvent::DESTROY_BLOCK,
        pos,
        i32::from(companion.id()),
    );
}

/// Clears the lower half when the upper half is broken without drops, so the
/// lower one can't drop on its own. Otherwise the neighbour update breaks it
/// and its loot drops as usual.
pub fn break_lower_without_drops<W: Host>(
    level: &mut BlockWorld<'_, W>,
    pos: BlockPos,
    clicked: BlockState,
    actor: &Actor<'_>,
    no_drops: bool,
) {
    if no_drops && half(clicked) == TallHalf::Upper {
        remove_companion(
            level,
            relative(pos, Direction::Down),
            clicked,
            |part| half(part) == TallHalf::Lower,
            actor,
        );
    }
}

/// Whether the held item gets drops from `state`, as survival digging checks.
fn harvests(actor: &Actor<'_>, state: BlockState) -> bool {
    !state.data().needs_harvest_tool()
        || (!actor.main_hand.is_empty()
            && actor
                .main_hand
                .item()
                .tool()
                .is_some_and(|tool| tool.can_harvest(state.block())))
}

/// Which side a new door hangs on: the side with more wall, else away from
/// a door beside it (so the two make a pair), else the side of the door the
/// player clicked nearer.
fn hinge<W: Host>(context: &Placing<'_, '_, W>) -> Hinge {
    let level = context.level;
    let pos = context.pos();
    let facing = context.look_horizontal();
    let (left, right) = (facing.counter_clockwise(), facing.clockwise());
    let walls_on = |side| {
        [pos, relative(pos, Direction::Up)]
            .into_iter()
            .filter(|&at| is_full_block(level.block(relative(at, side)).data().collision.boxes()))
            .count()
    };
    let lower_door_on = |side| {
        let state = level.block(relative(pos, side));
        level.rules.is_door(state) && half(state) == TallHalf::Lower
    };
    let walls = walls_on(right).cmp(&walls_on(left));
    let doors = (lower_door_on(left), lower_door_on(right));
    match (walls, doors) {
        (Ordering::Greater, _) | (_, (true, false)) => Hinge::Right,
        (Ordering::Less, _) | (_, (false, true)) => Hinge::Left,
        _ => {
            // How far the click lands towards the player's left, from the middle.
            let [x, _, z] = context.hit.location();
            let [left_x, _, left_z] = left.step();
            let offset = (x - f64::from(pos.x) - 0.5) * f64::from(left_x)
                + (z - f64::from(pos.z) - 0.5) * f64::from(left_z);
            if offset >= 0.0 {
                Hinge::Left
            } else {
                Hinge::Right
            }
        }
    }
}

impl<W: Host> Behaviour<W> {
    /// Doors: a lower half on something sturdy, and an upper half that
    /// mirrors it. Power at either half opens both.
    pub const DOOR: Self = Behaviour {
        interact: toggle_open,
        neighbour_changed: redstone::door_changed,
        placement: |context, block| {
            if !room_above(context) {
                return None;
            }
            let state = set(block.default_state(), FACING, context.look_horizontal());
            let state = set(
                set(state, HINGE, hinge(context)),
                DOUBLE_BLOCK_HALF,
                TallHalf::Lower,
            );
            let powered = redstone::door_powered(context.level, context.pos(), state);
            Some(redstone::placed(state, powered))
        },
        supported: |level, pos, state| {
            let below = level.block(relative(pos, Direction::Down));
            match half(state) {
                TallHalf::Lower => level
                    .rules
                    .face_supports(below, Direction::Up, Support::Full),
                TallHalf::Upper => below.block() == state.block(),
            }
        },
        reshape: |level, update| {
            let lower = half(update.state) == TallHalf::Lower;
            let towards_other_half = update.direction
                == if lower {
                    Direction::Up
                } else {
                    Direction::Down
                };
            if towards_other_half {
                let other = update.neighbour;
                return if level.rules.is_door(other) && half(other) != half(update.state) {
                    set(other, DOUBLE_BLOCK_HALF, half(update.state))
                } else {
                    block::AIR
                };
            }
            let survives = !(lower && update.direction == Direction::Down)
                || (Self::DOOR.supported)(level, update.pos, update.state);
            unless(survives, update.state)
        },
        after_place: |level, pos, state| {
            let upper = set(state, DOUBLE_BLOCK_HALF, TallHalf::Upper);
            level.set_block(relative(pos, Direction::Up), upper, flags::DEFAULT);
        },
        // No vanilla door needs a tool, but one that does drops nothing from
        // either half when broken without it.
        before_break: |level, pos, state, actor| {
            let no_drops = actor.creative || !harvests(actor, state);
            break_lower_without_drops(level, pos, state, actor, no_drops);
        },
        ..Behaviour::DEFAULT
    };
}
/// Whether a gate at `pos` facing `facing` sits between walls, which lowers it.
fn gate_in_wall<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, facing: Direction) -> bool {
    let post = facing.clockwise();
    [post, post.opposite()]
        .into_iter()
        .any(|side| tags::block::WALLS.contains(level.block(relative(pos, side)).block().0))
}

impl<W: Host> Behaviour<W> {
    /// Fence gates face the player and drop lower between walls. Power opens
    /// them.
    pub const FENCE_GATE: Self = Behaviour {
        neighbour_changed: redstone::gate_changed,
        // Opens away from the player, swinging round if it faced them.
        interact: |level, pos, gate, actor| {
            let open = gate.get(OPEN) == Some(true);
            let facing = horizontal_facing(actor.yaw);
            let gate = match gate.get(FACING) {
                Some(current) if !open && current == facing.opposite() => set(gate, FACING, facing),
                _ => gate,
            };
            level.set_block(pos, set(gate, OPEN, !open), flags::SEND);
            level.emit_game_event(pos, super::openable::swing_event(!open), gate);
            let sound = redstone::swing_sound(gate, "fence_gate", !open);
            level.play_sound(Some(actor.entity_id), pos, &sound, 1.0, 1.0);
            true
        },
        placement: |context, block| {
            let facing = context.look_horizontal();
            let state = set(block.default_state(), FACING, facing);
            let powered = context.level.is_powered(context.pos());
            Some(set(
                redstone::placed(state, powered),
                IN_WALL,
                gate_in_wall(context.level, context.pos(), facing),
            ))
        },
        reshape: |level, change| {
            let facing = change.state.get(FACING).unwrap_or(Direction::North);
            if change.direction.axis() != facing.clockwise().axis() {
                return change.state;
            }
            // The side that changed is read from the change, not the world.
            let walls = tags::block::WALLS;
            let far = level.block(relative(change.pos, change.direction.opposite()));
            set(
                change.state,
                IN_WALL,
                walls.contains(change.neighbour.block().0) || walls.contains(far.block().0),
            )
        },
        ..Behaviour::DEFAULT
    };

    pub const TRAPDOOR: Self = Behaviour {
        interact: toggle_open,
        neighbour_changed: redstone::trapdoor_changed,
        placement: |context, block| {
            let face = context.face();
            let state = block.default_state();
            let state = if !context.into_clicked && face.is_horizontal() {
                let half = if context.click_height() > 0.5 {
                    BlockHalf::Top
                } else {
                    BlockHalf::Bottom
                };
                set(set(state, FACING, face), HALF, half)
            } else {
                let half = if face == Direction::Up {
                    BlockHalf::Bottom
                } else {
                    BlockHalf::Top
                };
                let facing = context.look_horizontal().opposite();
                set(set(state, FACING, facing), HALF, half)
            };
            let powered = context.level.is_powered(context.pos());
            Some(waterlog(context, redstone::placed(state, powered)))
        },
        ..Behaviour::DEFAULT
    };
}
pub fn toggle_open<W: Host>(
    level: &mut BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
    actor: &Actor<'_>,
) -> bool {
    let Some(open) = state.get(OPEN).filter(|_| opens_by_hand(state)) else {
        return false;
    };
    // The other half of a door follows through its shape update.
    level.set_block(pos, set(state, OPEN, !open), flags::SEND);
    let kind = if state.block().name().ends_with("_trapdoor") {
        "trapdoor"
    } else {
        "door"
    };
    // The player who swung it hears their own client's sound.
    level.emit_game_event(pos, super::openable::swing_event(!open), state);
    let sound = redstone::swing_sound(state, kind, !open);
    level.play_sound(Some(actor.entity_id), pos, &sound, 1.0, 1.0);
    true
}

/// Iron doors and trapdoors only answer to redstone.
pub fn opens_by_hand(state: BlockState) -> bool {
    !state.block().name().starts_with("minecraft:iron_")
}
