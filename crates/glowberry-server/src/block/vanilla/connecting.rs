//! Families whose shape follows their neighbours: stairs, fences, panes,
//! walls, fence gates and chests.

use glowberry_data::{
    BlockState, Property,
    property::{
        BlockHalf, CHEST_TYPE, ChestHalf, Direction, FACING, FENCE_EAST, FENCE_NORTH, FENCE_SOUTH,
        FENCE_WEST, HALF, IN_WALL, OPEN, SHAPE, StairCorner, UP, WALL_EAST, WALL_NORTH, WALL_SOUTH,
        WALL_WEST, WallHeight,
    },
    tags,
};
use glowberry_protocol::packets::block::BlockPos;

use super::{Behaviour, has, redstone, set, simple::upper_half, waterlog};
use crate::block::{
    BlockWorld, DirectionExt, NeighbourChange, Placing, Support, horizontal_facing,
    level::flags,
    relative,
    shape::{bottom_face, covers},
};

/// The four sides, in the order the side properties are listed.
const SIDES: [Direction; 4] = [
    Direction::North,
    Direction::East,
    Direction::South,
    Direction::West,
];

fn side_index(direction: Direction) -> Option<usize> {
    SIDES.iter().position(|&side| side == direction)
}

fn open_side(direction: Direction) -> Property<bool> {
    [FENCE_NORTH, FENCE_EAST, FENCE_SOUTH, FENCE_WEST][side_index(direction).unwrap_or(3)]
}

fn wall_side(direction: Direction) -> Property<WallHeight> {
    [WALL_NORTH, WALL_EAST, WALL_SOUTH, WALL_WEST][side_index(direction).unwrap_or(3)]
}

/// Whether the face of `neighbour` that looks back (`face`) is sturdy enough
/// to join. Leaves, pumpkins, melons, barriers and shulker boxes never are.
fn sturdy_towards(level: &BlockWorld<'_>, neighbour: BlockState, face: Direction) -> bool {
    let vanilla = &level.rules.vanilla;
    let refuses = neighbour.data().is_leaves()
        || vanilla.connection_exceptions.contains(&neighbour.block())
        || has(tags::block::SHULKER_BOXES, neighbour);
    !refuses && level.rules.face_supports(neighbour, face, Support::Full)
}

/// Whether a fence gate lies across `direction`, so its posts meet whatever
/// is there.
fn gate_across(level: &BlockWorld<'_>, gate: BlockState, direction: Direction) -> bool {
    level.rules.is(gate, &FENCE_GATE)
        && gate.get(FACING).map(DirectionExt::axis) == Some(direction.clockwise().axis())
}

/// Decides whether a block joins the neighbour on one side: the block, the
/// neighbour, and the neighbour's face that looks back.
type Joins = fn(&BlockWorld<'_>, BlockState, BlockState, Direction) -> bool;

/// Fences of a kind join each other (wooden with wooden, nether brick with
/// nether brick), gates across their path and sturdy faces.
fn fence_joins(
    level: &BlockWorld<'_>,
    fence: BlockState,
    other: BlockState,
    face: Direction,
) -> bool {
    let wooden = |state| has(tags::block::WOODEN_FENCES, state);
    let same_kind = has(tags::block::FENCES, other) && wooden(other) == wooden(fence);
    same_kind || gate_across(level, other, face) || sturdy_towards(level, other, face)
}

/// Panes and bars join each other, walls and sturdy faces.
fn pane_joins(level: &BlockWorld<'_>, _: BlockState, other: BlockState, face: Direction) -> bool {
    level.rules.is(other, &PANE)
        || has(tags::block::WALLS, other)
        || sturdy_towards(level, other, face)
}

/// A fence or pane placed at `pos`, every side worked out.
fn place_joined(context: &Placing<'_, '_>, state: BlockState, joins: Joins) -> BlockState {
    let level = context.level;
    let pos = context.pos();
    let state = SIDES.into_iter().fold(state, |state, side| {
        let other = level.block(relative(pos, side));
        set(
            state,
            open_side(side),
            joins(level, state, other, side.opposite()),
        )
    });
    waterlog(context, state)
}

/// A fence or pane redoes the side a neighbour changed on.
fn rejoin(level: &BlockWorld<'_>, change: NeighbourChange, joins: Joins) -> BlockState {
    if !change.direction.is_horizontal() {
        return change.state;
    }
    let joined = joins(
        level,
        change.state,
        change.neighbour,
        change.direction.opposite(),
    );
    set(change.state, open_side(change.direction), joined)
}

pub static FENCE: Behaviour = Behaviour {
    placement: |context, block| Some(place_joined(context, block.default_state(), fence_joins)),
    reshape: |level, change| rejoin(level, change, fence_joins),
    ..Behaviour::DEFAULT
};

/// Glass panes and metal bars.
pub static PANE: Behaviour = Behaviour {
    placement: |context, block| Some(place_joined(context, block.default_state(), pane_joins)),
    reshape: |level, change| rejoin(level, change, pane_joins),
    ..Behaviour::DEFAULT
};

/// Walls join other walls, panes, gates across their path and sturdy faces.
fn wall_joins(level: &BlockWorld<'_>, other: BlockState, face: Direction) -> bool {
    has(tags::block::WALLS, other)
        || level.rules.is(other, &PANE)
        || gate_across(level, other, face)
        || sturdy_towards(level, other, face)
}

/// The part of a wall's top, per side, that the block above must cover for
/// that side to grow tall, as x and z rectangles in sixteenths.
fn tall_test(direction: Direction) -> [f64; 4] {
    match direction {
        Direction::North => [7.0, 0.0, 9.0, 9.0],
        Direction::East => [7.0, 7.0, 16.0, 9.0],
        Direction::South => [7.0, 7.0, 9.0, 16.0],
        _ => [0.0, 7.0, 9.0, 9.0],
    }
}

/// The middle of a wall's top, which the block above must cover to keep a post.
const POST_TEST: [f64; 4] = [7.0, 7.0, 9.0, 9.0];

/// A wall's sides and post, given which sides join and the block above.
fn shape_wall(
    level: &BlockWorld<'_>,
    wall: BlockState,
    above: BlockState,
    joined: [bool; 4],
) -> BlockState {
    let underside = bottom_face(above.data().collision.boxes());
    let covered = |test: [f64; 4]| covers(&underside, &[test]);
    let heights: [WallHeight; 4] = std::array::from_fn(|i| match joined[i] {
        false => WallHeight::None,
        true if covered(tall_test(SIDES[i])) => WallHeight::Tall,
        true => WallHeight::Low,
    });
    let post = wall_post(level, above, heights, || covered(POST_TEST));
    let wall = SIDES
        .into_iter()
        .zip(heights)
        .fold(wall, |wall, (side, height)| {
            set(wall, wall_side(side), height)
        });
    set(wall, UP, post)
}

/// Posts observed by tools/block-probe for all 16 joined-side masks in N/E/S/W
/// order. An open top leaves a post everywhere except on the two lines and the cross.
const EXPOSED_POSTS: u16 = !(1 << 0b0101 | 1 << 0b1010 | 1 << 0b1111);

fn wall_post(
    level: &BlockWorld<'_>,
    above: BlockState,
    heights: [WallHeight; 4],
    centre_covered: impl FnOnce() -> bool,
) -> bool {
    let mask = |includes: fn(WallHeight) -> bool| {
        heights
            .into_iter()
            .enumerate()
            .fold(0_u8, |bits, (i, side)| {
                bits | (u8::from(includes(side)) << i)
            })
    };
    let joined = mask(|side| side != WallHeight::None);
    let tall = mask(|side| side == WallHeight::Tall);

    let exposed_post = EXPOSED_POSTS & (1 << joined) != 0;
    let stacked_post = level.rules.is(above, &WALL) && above.get(UP) == Some(true);
    // Opposite tall arms are two bits apart. Together they fill the centre
    // without a separate post, even under a block that usually adds one.
    let centre_available = tall & (tall >> 2) == 0;
    exposed_post
        || stacked_post
        || (centre_available && (has(tags::block::WALL_POST_OVERRIDE, above) || centre_covered()))
}

fn wall_joined(wall: BlockState) -> [bool; 4] {
    SIDES.map(|side| {
        wall.get(wall_side(side))
            .is_some_and(|height| height != WallHeight::None)
    })
}

/// Low or tall sides, and a post where the wall ends or turns.
pub static WALL: Behaviour = Behaviour {
    placement: |context, block| {
        let level = context.level;
        let pos = context.pos();
        let joined = SIDES.map(|side| {
            let other = level.block(relative(pos, side));
            wall_joins(level, other, side.opposite())
        });
        let above = level.block(relative(pos, Direction::Up));
        let wall = waterlog(context, block.default_state());
        Some(shape_wall(level, wall, above, joined))
    },
    reshape: |level, change| {
        let mut joined = wall_joined(change.state);
        let above = match change.direction {
            Direction::Down => return change.state,
            Direction::Up => change.neighbour,
            side => {
                if let Some(i) = side_index(side) {
                    joined[i] = wall_joins(level, change.neighbour, side.opposite());
                }
                level.block(relative(change.pos, Direction::Up))
            }
        };
        shape_wall(level, change.state, above, joined)
    },
    ..Behaviour::DEFAULT
};

/// Whether a gate at `pos` facing `facing` sits between walls, which lowers it.
fn gate_in_wall(level: &BlockWorld<'_>, pos: BlockPos, facing: Direction) -> bool {
    let post = facing.clockwise();
    [post, post.opposite()]
        .into_iter()
        .any(|side| has(tags::block::WALLS, level.block(relative(pos, side))))
}

/// Fence gates face the player and drop lower between walls. Power opens
/// them.
pub static FENCE_GATE: Behaviour = Behaviour {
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
            has(walls, change.neighbour) || has(walls, far),
        )
    },
    ..Behaviour::DEFAULT
};

/// The corner a stair makes with its neighbours. A stair behind, turned
/// sideways, makes an outer corner; one in front makes an inner corner.
/// Neither does if the stair on the open side carries the line on, and the
/// one behind wins if both could.
fn stair_corner(level: &BlockWorld<'_>, stair: BlockState, pos: BlockPos) -> StairCorner {
    let (Some(facing), Some(half)) = (stair.get(FACING), stair.get(HALF)) else {
        return StairCorner::Straight;
    };
    // The facing of a stair at `at` with the same half, if there is one.
    let stair_at = |at: BlockPos| {
        let other = level.block(at);
        (level.rules.is(other, &STAIRS) && other.get(HALF) == Some(half))
            .then(|| other.get(FACING))
            .flatten()
    };
    let left = facing.counter_clockwise();
    for (towards, outer) in [(facing, true), (facing.opposite(), false)] {
        let Some(turned) = stair_at(relative(pos, towards)) else {
            continue;
        };
        if turned.axis() == facing.axis() {
            continue;
        }
        let open_side = if outer { turned.opposite() } else { turned };
        if stair_at(relative(pos, open_side)) == Some(facing) {
            continue;
        }
        return match (outer, turned == left) {
            (true, true) => StairCorner::OuterLeft,
            (true, false) => StairCorner::OuterRight,
            (false, true) => StairCorner::InnerLeft,
            (false, false) => StairCorner::InnerRight,
        };
    }
    StairCorner::Straight
}

/// Stairs face away from the player, go upside down when placed high, and
/// turn corners with their neighbours.
pub static STAIRS: Behaviour = Behaviour {
    placement: |context, block| {
        let half = if upper_half(context) {
            BlockHalf::Top
        } else {
            BlockHalf::Bottom
        };
        let stair = set(block.default_state(), FACING, context.look_horizontal());
        let stair = waterlog(context, set(stair, HALF, half));
        Some(set(
            stair,
            SHAPE,
            stair_corner(context.level, stair, context.pos()),
        ))
    },
    reshape: |level, change| match change.direction.is_horizontal() {
        true => set(
            change.state,
            SHAPE,
            stair_corner(level, change.state, change.pos),
        ),
        false => change.state,
    },
    ..Behaviour::DEFAULT
};

/// Whether `other` can pair with `chest`: the same block, or any two copper
/// chests whatever their weathering.
fn chests_pair(chest: BlockState, other: BlockState) -> bool {
    let copper = tags::block::COPPER_CHESTS;
    match has(copper, chest) {
        true => has(copper, other) && other.get(CHEST_TYPE).is_some(),
        false => other.block() == chest.block(),
    }
}

/// The side a paired chest's other half is on.
fn other_half(chest: BlockState) -> Option<Direction> {
    let facing = chest.get(FACING)?;
    match chest.get(CHEST_TYPE)? {
        ChestHalf::Single => None,
        ChestHalf::Left => Some(facing.clockwise()),
        ChestHalf::Right => Some(facing.counter_clockwise()),
    }
}

/// Chests face the player and pair with a lone chest beside them facing
/// the same way. Sneaking pairs only with the chest clicked, taking its
/// facing.
pub static CHEST: Behaviour = Behaviour {
    scheduled_tick: recheck_lid,
    block_event: |_, _, _, kind, _| kind == 1,
    placement: |context, block| {
        let pos = context.pos();
        let chest = block.default_state();
        // The facing of an unpaired chest on `side`, if it would pair.
        let lone = |side: Direction| {
            let other = context.block(relative(pos, side));
            let single = other.get(CHEST_TYPE) == Some(ChestHalf::Single);
            (single && chests_pair(chest, other))
                .then(|| other.get(FACING))
                .flatten()
        };
        let face = context.face();
        let mut facing = context.look_horizontal().opposite();
        let mut kind = ChestHalf::Single;
        if context.sneaking() {
            let towards = face.opposite();
            if let Some(clicked) =
                lone(towards).filter(|f| face.is_horizontal() && f.axis() != face.axis())
            {
                facing = clicked;
                kind = match clicked.counter_clockwise() == towards {
                    true => ChestHalf::Right,
                    false => ChestHalf::Left,
                };
            }
        } else if lone(facing.clockwise()) == Some(facing) {
            kind = ChestHalf::Left;
        } else if lone(facing.counter_clockwise()) == Some(facing) {
            kind = ChestHalf::Right;
        }
        let mut chest = set(set(chest, FACING, facing), CHEST_TYPE, kind);
        // Placing a pair takes the younger stage and keeps wax only
        // when both halves were waxed.
        if let Some(side) = other_half(chest)
            && let Some(a) = chest.copper_finish()
            && let Some(b) = context.block(relative(pos, side)).copper_finish()
        {
            chest = chest
                .with_copper_finish((a % 4).min(b % 4) + (a & b & 4))
                .unwrap();
        }
        Some(waterlog(context, chest))
    },
    reshape: |_, change| {
        let state = change.state;
        let neighbour = change.neighbour;
        if change.direction.is_horizontal() && chests_pair(state, neighbour) {
            // A lone chest takes the other half of a pair reaching for it.
            let reaching = other_half(neighbour) == Some(change.direction.opposite());
            let lone = state.get(CHEST_TYPE) == Some(ChestHalf::Single);
            let kind = match neighbour.get(CHEST_TYPE) {
                Some(ChestHalf::Left) => ChestHalf::Right,
                _ => ChestHalf::Left,
            };
            let joined = if lone && reaching && state.get(FACING) == neighbour.get(FACING) {
                set(state, CHEST_TYPE, kind)
            } else {
                state
            };
            // Both halves share a finish. The half receiving the update
            // keeps its own facing, water and inventory.
            if other_half(joined) == Some(change.direction)
                && let Some(finish) = neighbour.copper_finish()
            {
                return joined.with_copper_finish(finish).unwrap();
            }
            joined
        } else if other_half(state) == Some(change.direction) {
            set(state, CHEST_TYPE, ChestHalf::Single)
        } else {
            state
        }
    },
    ..Behaviour::DEFAULT
};

/// While open, repeat the lid event for clients that just came into range.
fn recheck_lid(level: &mut BlockWorld<'_>, pos: BlockPos, _: BlockState) {
    let count = level
        .world()
        .map_or(0, |world| world.open_inventories.viewers(pos));
    level.queue_block_event(pos, 1, count.min(255) as u8);
    if count > 0 {
        level.schedule_tick(pos, 5);
    }
}

pub static ENDER_CHEST: Behaviour = Behaviour {
    scheduled_tick: recheck_lid,
    block_event: CHEST.block_event,
    ..super::HORIZONTAL_AWAY
};

pub static SHULKER_BOX: Behaviour = Behaviour {
    block_event: CHEST.block_event,
    ..super::CLICKED_FACE
};
