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
//! as traces of ruins set among them showed. Ruined portals added iron
//! bars, which lose the sides their aged neighbours no longer hold, and
//! walls, whose arms and posts follow what stands beside and over them:
//! dumps of one portal's walls among sand, slabs, stairs, bars and gates
//! showed how.

use std::sync::OnceLock;

use glowberry_data::{BlockId, BlockState, block};
use glowberry_features::block::{Blocks, Direction, fence_side, supports_on};

use glowberry_terrain::random::Rng;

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
    walls: Blocks,
    leaves: Blocks,
    logs: Blocks,
    doors: Blocks,
    vegetation_support: Blocks,
    falling: [BlockId; 8],
    /// What turns the water above it into a column of bubbles.
    bubbling: [BlockId; 2],
}

fn reacting() -> &'static Reacting {
    static REACTING: OnceLock<Reacting> = OnceLock::new();
    REACTING.get_or_init(|| Reacting {
        stairs: Blocks::tag("minecraft:stairs"),
        fences: Blocks::tag("minecraft:wooden_fences"),
        walls: Blocks::tag("minecraft:walls"),
        leaves: Blocks::tag("minecraft:leaves"),
        logs: Blocks::tag("minecraft:logs"),
        doors: Blocks::tag("minecraft:doors"),
        vegetation_support: Blocks::tag("minecraft:supports_vegetation"),
        falling: [
            block::SAND,
            block::RED_SAND,
            block::GRAVEL,
            block::SUSPICIOUS_SAND,
            block::SUSPICIOUS_GRAVEL,
            block::ANVIL,
            block::CHIPPED_ANVIL,
            block::DAMAGED_ANVIL,
        ]
        .map(BlockState::block),
        bubbling: [block::MAGMA_BLOCK, block::SOUL_SAND].map(BlockState::block),
    })
}

/// Dry walls can refresh after the vegetation around them has been placed.
pub(crate) fn dry_wall(state: BlockState) -> bool {
    state.data().fluid.is_empty() && reacting().walls.contains(state)
}

/// Leaves grown by a later decoration step can cover a template's wall.
pub fn wall_under_foliage(state: BlockState, above: impl FnOnce() -> BlockState) -> bool {
    dry_wall(state) && reacting().leaves.contains(above())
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
    if block == block::LADDER.block() {
        let facing = Direction::parse(state.get_str("facing").expect("a ladder faces out"));
        if side == facing.opposite() && !supports_on(neighbour, facing) {
            return block::AIR;
        }
    } else if sideways && glowberry_data::tags::block::BANNERS.contains(block.0) {
        // A city banner on a chunk edge may arrive before its support.
        if state.get_str("facing") == Some(side.opposite().name())
            && !glowberry_features::block::is_solid(neighbour)
        {
            return block::AIR;
        }
    } else if block == block::WHEAT.block() {
        if world.light_level(pos) < 8 || world.block(x, y - 1, z).block() != block::FARMLAND.block()
        {
            return block::AIR;
        }
    } else if block == block::BROWN_MUSHROOM.block() || block == block::RED_MUSHROOM.block() {
        if !glowberry_features::survives(state, world, pos) {
            return block::AIR;
        }
    } else if block == block::CHEST.block() || block == block::TRAPPED_CHEST.block() {
        if sideways {
            return chest_side(state, side, neighbour);
        }
    } else if block == block::TALL_GRASS.block() || block == block::TALL_SEAGRASS.block() {
        // A template can overwrite one half of a plant across its boundary.
        let (other, wanted) = match state.get_str("half") {
            Some("lower") => (Direction::Up, "upper"),
            _ => (Direction::Down, "lower"),
        };
        let whole = neighbour.block() == block && neighbour.get_str("half") == Some(wanted);
        if side == other && !whole {
            return block::AIR;
        }
        if block == block::TALL_GRASS.block()
            && other == Direction::Up
            && side == Direction::Down
            && !reacting.vegetation_support.contains(neighbour)
        {
            return block::AIR;
        }
    } else if block == block::SHORT_GRASS.block() {
        let below = if side == Direction::Down {
            neighbour
        } else {
            world.block(x, y - 1, z)
        };
        if !reacting.vegetation_support.contains(below) {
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
            || (under.block() != block::MAGMA_BLOCK.block() && supports_on(under, Direction::Up));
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
        // Only water bubbles: lava over magma asks for nothing more.
        if block == block::WATER.block()
            && side == Direction::Down
            && reacting.bubbling.contains(&neighbour.block())
        {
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
        return fence_side(state, side, || neighbour).unwrap_or(state);
    } else if is_pane(state) {
        if sideways {
            let face = side.opposite();
            let joined =
                is_pane(neighbour) || reacting.walls.contains(neighbour) || holds(neighbour, face);
            let value = if joined { "true" } else { "false" };
            return state.with_str(side.name(), value).expect("a pane's side");
        }
    } else if reacting.walls.contains(state) {
        if side != Direction::Down {
            return wall(world, pos, state, side, neighbour);
        }
    } else if gate_ends(state, side) == Some(true) {
        // A gate sits lower between walls.
        let other = beside(pos, side.opposite());
        let walled = reacting.walls.contains(neighbour)
            || reacting
                .walls
                .contains(world.block(other[0], other[1], other[2]));
        let value = if walled { "true" } else { "false" };
        return state.with_str("in_wall", value).expect("a gate in a wall");
    } else if reacting.leaves.contains(state) {
        // Leaves check how far they are from a log once a neighbour
        // changes, unless that neighbour is the log they hang on.
        let hung = reacting.logs.contains(neighbour) && state.get_str("distance") == Some("1");
        if !hung {
            world.schedule_block_tick(x, y, z, block);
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
        if lower && side == Direction::Down && !supports_on(neighbour, Direction::Up) {
            return block::AIR;
        }
    }
    state
}

/// A chest splits when the half it expects on one side is missing. A
/// single chest can pair with a newly placed half pointing back at it.
fn chest_side(state: BlockState, side: Direction, neighbour: BlockState) -> BlockState {
    let facing = state.get_str("facing").expect("a chest faces sideways");
    let facing_side = Direction::parse(facing);
    let connected = |kind| match kind {
        Some("left") => Some(left_of(facing_side).opposite()),
        Some("right") => Some(left_of(facing_side)),
        _ => None,
    };
    let same = neighbour.block() == state.block() && neighbour.get_str("facing") == Some(facing);
    let kind = state.get_str("type");
    if same && kind == Some("single") {
        let other = neighbour.get_str("type");
        if connected(other) == Some(side.opposite()) {
            return state
                .with_str(
                    "type",
                    if other == Some("left") {
                        "right"
                    } else {
                        "left"
                    },
                )
                .expect("a chest can be paired");
        }
    } else if !same && connected(kind) == Some(side) {
        return state
            .with_str("type", "single")
            .expect("a chest can be single");
    }
    state
}

/// For a fence gate, whether `face` is one of its ends: a gate joins the
/// fences and walls there, not those it opens towards.
fn gate_ends(other: BlockState, face: Direction) -> Option<bool> {
    static GATES: OnceLock<Blocks> = OnceLock::new();
    GATES
        .get_or_init(|| Blocks::tag("minecraft:fence_gates"))
        .contains(other)
        .then(|| {
            let along = matches!(other.get_str("facing"), Some("north" | "south"));
            along == along_x(face)
        })
}

/// Whether the underside of `above` covers a patch of the block below it,
/// given in sixteenths as its west, east, north and south edges.
fn covers_patch(above: BlockState, [west, east, north, south]: [usize; 4]) -> bool {
    let mut covered = [0_u16; 16];
    for shape in above.data().collision.boxes() {
        if shape.min[1] > 0.0 {
            continue;
        }
        let cells = |low: f64, high: f64| {
            let low = (low * 16.0).round().max(0.0) as usize;
            low..(high * 16.0).round().min(16.0) as usize
        };
        for row in &mut covered[cells(shape.min[0], shape.max[0])] {
            for cell in cells(shape.min[2], shape.max[2]) {
                *row |= 1 << cell;
            }
        }
    }
    (west..east).all(|x| (north..south).all(|z| covered[x] >> z & 1 == 1))
}

/// A wall told about its neighbour on `side`. An arm reaches for a wall,
/// a pane, the end of a gate or a whole face, and stands tall under
/// anything that covers it. The post stays where the arms don't run
/// straight through, and under another post or anything standing on it.
fn wall(
    world: &impl World,
    [x, y, z]: [i32; 3],
    state: BlockState,
    side: Direction,
    neighbour: BlockState,
) -> BlockState {
    static OVER: OnceLock<Blocks> = OnceLock::new();
    let walls = &reacting().walls;
    let above = if side == Direction::Up {
        neighbour
    } else {
        world.block(x, y + 1, z)
    };
    let mut wall = state;
    let arms = SIDES.map(|arm| {
        let joined = if arm == side {
            let face = side.opposite();
            walls.contains(neighbour)
                || is_pane(neighbour)
                || gate_ends(neighbour, face).unwrap_or_else(|| holds(neighbour, face))
        } else {
            state.get_str(arm.name()) != Some("none")
        };
        // The strip of the wall's top an arm runs along.
        let strip = match arm {
            Direction::North => [7, 9, 0, 9],
            Direction::East => [7, 16, 7, 9],
            Direction::South => [7, 9, 7, 16],
            _ => [0, 9, 7, 9],
        };
        let height = match joined {
            false => "none",
            true if covers_patch(above, strip) => "tall",
            true => "low",
        };
        wall = wall.with_str(arm.name(), height).expect("a wall's arm");
        height
    });
    let [north, east, south, west] = arms;
    let through = |one: &str, other: &str| (one == "none") == (other == "none");
    let tall = |one: &str, other: &str| one == "tall" && other == "tall";
    let post_above = walls.contains(above) && above.get_str("up") == Some("true");
    let uneven_arms = arms == ["none"; 4] || !through(north, south) || !through(east, west);
    let post = if post_above || uneven_arms {
        true
    } else if tall(north, south) || tall(east, west) {
        false
    } else {
        OVER.get_or_init(|| Blocks::tag("minecraft:wall_post_override"))
            .contains(above)
            || covers_patch(above, [7, 9, 7, 9])
    };
    let post = if post { "true" } else { "false" };
    wall.with_str("up", post).expect("a wall's post")
}

/// Whether `other` shows a whole face a fence or a pane can join, which a
/// few whole blocks never do.
fn holds(other: BlockState, face: Direction) -> bool {
    let never = [
        block::BARRIER,
        block::CARVED_PUMPKIN,
        block::JACK_O_LANTERN,
        block::MELON,
        block::PUMPKIN,
    ]
    .iter()
    .any(|refused| refused.block() == other.block());
    !never && supports_on(other, face)
}

/// Iron bars and glass panes, which join each other, walls and whole
/// faces, as traces of ruined portals showed for the bars.
fn is_pane(state: BlockState) -> bool {
    let name = state.block().name();
    name == "minecraft:iron_bars" || name.ends_with("glass_pane")
}

/// Whether a block is a whole opaque cube, which a chest won't face.
fn walls_in(state: BlockState) -> bool {
    let data = state.data();
    data.has_occlusion()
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
