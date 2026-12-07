//! Shapes that follow a block's neighbours.
//!
//! Vanilla sets a built piece's fences unjoined and joins them to whatever
//! stands beside them once the chunk is finished. A real vanilla world shows
//! the result; `tools/structure-probe` stops before it.
//!
//! A structure's chest is turned to face away from the walls around it, as
//! the probe's traces of buried treasure beside glass and sand showed.
//!
//! A template tells each block it sets about its neighbours, and
//! [`updated`] is what the block makes of that. The rules are the ones the
//! probe's traces of shipwrecks and ocean ruins showed, block by block:
//! which neighbours a block reads, what it turns into and which ticks it
//! asks for. Sea plants a neighbouring chunk left in the way react too,
//! as traces of ruins set among them showed.

use std::sync::OnceLock;

use patinamc_data::{BlockId, BlockState, block};

use patinamc_terrain::random::Rng;

use crate::World;

const SIDES: [Direction; 4] = [
    Direction::North,
    Direction::East,
    Direction::South,
    Direction::West,
];

/// The order a template tells a block about its neighbours in.
pub const AROUND: [Direction; 6] = [
    Direction::West,
    Direction::East,
    Direction::North,
    Direction::South,
    Direction::Down,
    Direction::Up,
];

/// The blocks whose shape follows their neighbours, and those that ask for
/// a tick whenever a neighbour changes.
struct Reacting {
    stairs: Blocks,
    fences: Blocks,
    doors: Blocks,
    falling: [BlockId; 5],
    /// What turns the water above it into a column of bubbles.
    bubbling: [BlockId; 2],
}

fn reacting() -> &'static Reacting {
    static REACTING: OnceLock<Reacting> = OnceLock::new();
    REACTING.get_or_init(|| Reacting {
        stairs: Blocks::tag("minecraft:stairs"),
        fences: Blocks::tag("minecraft:wooden_fences"),
        doors: Blocks::tag("minecraft:doors"),
        falling: [
            block::SAND,
            block::RED_SAND,
            block::GRAVEL,
            block::SUSPICIOUS_SAND,
            block::SUSPICIOUS_GRAVEL,
        ]
        .map(BlockState::block),
        bubbling: [block::MAGMA_BLOCK, block::SOUL_SAND].map(BlockState::block),
    })
}

fn beside([x, y, z]: [i32; 3], side: Direction) -> [i32; 3] {
    let [dx, dy, dz] = side.offset();
    [x + dx, y + dy, z + dz]
}

/// The side to the left of someone looking along `facing`.
fn left_of(facing: Direction) -> Direction {
    match facing {
        Direction::North => Direction::West,
        Direction::West => Direction::South,
        Direction::South => Direction::East,
        Direction::East => Direction::North,
        upright => upright,
    }
}

fn along_x(direction: Direction) -> bool {
    matches!(direction, Direction::West | Direction::East)
}

/// The shape stairs take from the stairs in front of and behind them: a
/// corner where one of those runs across them, unless the stairs beside
/// them on that corner's far side carry the run straight on.
fn stair_shape(world: &impl World, pos: [i32; 3], stairs: BlockState) -> &'static str {
    let facing = Direction::parse(stairs.get_str("facing").expect("stairs face a way"));
    let half = stairs.get_str("half");
    // The way the stairs on one side face, if they are the same way up.
    let stairs_at = |side: Direction| {
        let [x, y, z] = beside(pos, side);
        let other = world.block(x, y, z);
        (reacting().stairs.contains(other) && other.get_str("half") == half)
            .then(|| Direction::parse(other.get_str("facing").expect("stairs face a way")))
    };
    let corner = |side: Direction, away: bool| {
        let other = stairs_at(side).filter(|&other| along_x(other) != along_x(facing))?;
        let far = if away { other.opposite() } else { other };
        (stairs_at(far) != Some(facing)).then_some(other == left_of(facing))
    };
    match (corner(facing, true), corner(facing.opposite(), false)) {
        (Some(true), _) => "outer_left",
        (Some(false), _) => "outer_right",
        (None, Some(true)) => "inner_left",
        (None, Some(false)) => "inner_right",
        (None, None) => "straight",
    }
}

/// What the block at `pos` becomes once told that its neighbour on `side`
/// is `neighbour`, scheduling the ticks it asks for on the way.
pub fn updated(
    world: &mut impl World,
    pos: [i32; 3],
    state: BlockState,
    side: Direction,
    neighbour: BlockState,
) -> BlockState {
    let reacting = reacting();
    let [x, y, z] = pos;
    let block = state.block();
    let fluid = state.data().fluid;
    let sideways = !matches!(side, Direction::Down | Direction::Up);
    if state.get_str("waterlogged") == Some("true") {
        world.schedule_fluid_tick(x, y, z, fluid.kind());
    }
    let kelp = [block::KELP, block::KELP_PLANT].map(BlockState::block);
    if block == block::TALL_SEAGRASS.block() {
        // Half of a tall seagrass without its other half is gone, and
        // leaves air behind, not water.
        let (other, wanted) = match state.get_str("half") {
            Some("lower") => (Direction::Up, "upper"),
            _ => (Direction::Down, "lower"),
        };
        let whole = neighbour.block() == block && neighbour.get_str("half") == Some(wanted);
        if side == other && !whole {
            return block::AIR;
        }
    } else if block == block::SEAGRASS.block() {
        world.schedule_fluid_tick(x, y, z, fluid.kind());
    } else if kelp.contains(&block) {
        // Kelp that has lost its footing asks for the tick that breaks
        // it. A stem with no kelp above it grows a new tip, whose age the
        // level's own random draws.
        let under = world.block(x, y - 1, z);
        let rooted = kelp.contains(&under.block())
            || (under.block() != block::MAGMA_BLOCK.block()
        if !rooted {
            world.schedule_block_tick(x, y, z, block);
        }
        world.schedule_fluid_tick(x, y, z, fluid.kind());
        if block == block::KELP_PLANT.block()
            && side == Direction::Up
            && !kelp.contains(&neighbour.block())
        {
            let age = world.random().next_int_below(25);
            return block::KELP
                .with_str("age", &age.to_string())
                .expect("kelp has an age");
        }
    } else if block == block::WATER.block() || block == block::LAVA.block() {
        if fluid.is_source() || neighbour.data().fluid.is_source() {
            world.schedule_fluid_tick(x, y, z, fluid.kind());
        }
        if side == Direction::Down && reacting.bubbling.contains(&neighbour.block()) {
            world.schedule_block_tick(x, y, z, block);
        }
    } else if reacting.falling.contains(&block) {
        world.schedule_block_tick(x, y, z, block);
    } else if reacting.stairs.contains(state) {
        if sideways {
            let shape = stair_shape(world, pos, state);
            return state.with_str("shape", shape).expect("stairs have a shape");
        }
    } else if reacting.fences.contains(state) {
        if sideways {
            let value = if joins(neighbour, side.opposite()) {
                "true"
            } else {
                "false"
            };
            return state.with_str(side.name(), value).expect("a fence's side");
        }
    } else if reacting.doors.contains(state) {
        // A door is two halves on something to stand on, and each half
        // takes the other's facing and hinge when told about it.
        let half = state.get_str("half").expect("a door's half");
        let lower = half == "lower";
        let other = matches!(
            (side, lower),
            (Direction::Up, true) | (Direction::Down, false)
        );
        if other {
            let whole = neighbour.block() == block && neighbour.get_str("half") != Some(half);
            return if whole {
                neighbour.with_str("half", half).expect("a door's half")
            } else {
                block::AIR
            };
        }
            return block::AIR;
        }
    }
    state
}

/// Whether a wooden fence joins `other`, which shows it the face `face`.
fn joins(other: BlockState, face: Direction) -> bool {
    static TAGS: OnceLock<[Blocks; 3]> = OnceLock::new();
    let [fences, gates, shulker_boxes] = TAGS.get_or_init(|| {
        [
            "minecraft:wooden_fences",
            "minecraft:fence_gates",
            "minecraft:shulker_boxes",
        ]
        .map(Blocks::tag)
    });
    if fences.contains(other) {
        return true;
    }
    if gates.contains(other) {
        // A gate joins the fences at its ends, not those it opens towards.
        let along = matches!(other.get_str("facing"), Some("north" | "south"));
        return along == matches!(face, Direction::East | Direction::West);
    }
    let never = [
        block::BARRIER,
        block::CARVED_PUMPKIN,
        block::JACK_O_LANTERN,
        block::MELON,
        block::PUMPKIN,
    ]
    .iter()
    .any(|refused| refused.block() == other.block());
}

/// Joins the wooden fence at a position to its four neighbours. Anything
/// else there is left alone.
pub fn join_fence(world: &mut impl World, [x, y, z]: [i32; 3]) {
    static FENCES: OnceLock<Blocks> = OnceLock::new();
    let fence = world.block(x, y, z);
    if !FENCES
        .get_or_init(|| Blocks::tag("minecraft:wooden_fences"))
        .contains(fence)
    {
        return;
    }
    let joined = SIDES.iter().fold(fence, |state, &side| {
        let [dx, _, dz] = side.offset();
        let other = world.block(x + dx, y, z + dz);
        let value = if joins(other, side.opposite()) {
            "true"
        } else {
            "false"
        };
        state.with_str(side.name(), value).unwrap_or(state)
    });
    if joined != fence {
        world.set_block(x, y, z, joined);
    }
}

/// Whether a block is a whole opaque cube, which a chest won't face.
fn walls_in(state: BlockState) -> bool {
    let data = state.data();
        && matches!(data.occlusion.boxes(), [cube] if cube.min == [0.0; 3] && cube.max == [1.0; 3])
}

/// A chest turned for where it stands: away from the one wall beside it,
/// or, with no wall or several, north unless that faces a wall, then south,
/// then west, then east.
pub fn face_chest(world: &impl World, [x, y, z]: [i32; 3], chest: BlockState) -> BlockState {
    let walled = |side: Direction| {
        let [dx, _, dz] = side.offset();
        walls_in(world.block(x + dx, y, z + dz))
    };
    let mut wall = None;
    for side in SIDES {
        if walled(side) {
            if wall.is_some() {
                wall = None;
                break;
            }
            wall = Some(side);
        }
    }
    let facing = match wall {
        Some(side) => side.opposite(),
        None => [Direction::North, Direction::South, Direction::West]
            .into_iter()
            .find(|&side| !walled(side))
            .unwrap_or(Direction::East),
    };
    chest
        .with_str("facing", facing.name())
        .expect("a chest faces sideways")
}
