//! Builds fortress pieces in their own coordinates, facing south. Each
//! was read off a `tools/structure-probe place` trace of that piece alone
//! over air, lava and solid netherrack: none of them looks at the world
//! beyond the columns that carry it down to the ground and the walls a
//! chest turns away from.

use glowberry_data::{BlockState, block};
use glowberry_features::random::{CarverRandom, FeatureRandom};

use crate::{
    World,
    start::{Bounds, Built},
};

use super::{
    super::built::{Frame, with},
    FortPiece, Part,
};

const AIR: BlockState = block::AIR;
const BRICKS: BlockState = block::NETHER_BRICKS;

/// Where a blaze platform's spawner stands.
pub(super) const SPAWNER: [i32; 3] = [3, 5, 5];

/// Where a turn's chest stands, in its inner corner.
pub(super) const fn turn_chest(right: bool) -> [i32; 3] {
    if right { [1, 2, 3] } else { [3, 2, 3] }
}

pub(in crate::pieces) fn place(
    piece: &mut FortPiece,
    world: &mut impl World,
    random: &mut FeatureRandom,
    clip: &Bounds,
    bounds: Bounds,
) {
    let mut size = bounds.size();
    if piece.face.sideways() {
        size.swap(0, 2);
    }
    let built = Built {
        facing: piece.face,
        size,
        ground: None,
    };
    let frame = &mut Frame::new(world, clip, bounds, &built);
    match &mut piece.part {
        Part::Crossing => crossing(frame),
        Part::Bridge => bridge(frame),
        Part::BrokenBridge(seed) => broken_bridge(frame, *seed),
        Part::Junction => junction(frame),
        Part::Stairwell => stairwell(frame),
        Part::BlazePlatform { spawner } => blaze_platform(frame, spawner),
        Part::Gatehouse => gatehouse(frame),
        Part::Corridor => corridor(frame),
        Part::Crossroads => crossroads(frame),
        Part::Turn { right, chest } => turn(frame, random, *right, chest),
        Part::Steps => steps(frame),
        Part::Balcony => balcony(frame),
        Part::WartRoom => wart_room(frame),
    }
}

/// A fence joined on the given sides. Vanilla sets them joined, and
/// joins them again to what stands beside them once the chunk is done.
fn fence(sides: &[&str]) -> BlockState {
    sides.iter().fold(block::NETHER_BRICK_FENCE, |state, side| {
        with(state, side, "true")
    })
}

fn stairs(facing: &str) -> BlockState {
    with(block::NETHER_BRICK_STAIRS, "facing", facing)
}

/// Carries every column of a rectangle down to the ground.
fn piers(frame: &mut Frame<'_, impl World>, xs: &[i32], zs: &[i32]) {
    for &x in xs {
        for &z in zs {
            frame.support([x, -1, z], BRICKS);
        }
    }
}

const ENDS: [i32; 6] = [0, 1, 2, 16, 17, 18];

/// A span between two piers, its deck three blocks up and the arch under
/// it thinning towards the middle.
fn bridge(frame: &mut Frame<'_, impl World>) {
    frame.fill([0, 3, 0], [4, 4, 18], BRICKS);
    frame.fill([1, 5, 0], [3, 7, 18], AIR);
    frame.fill([0, 2, 0], [4, 2, 5], BRICKS);
    frame.fill([0, 2, 13], [4, 2, 18], BRICKS);
    frame.fill([0, 0, 0], [4, 1, 3], BRICKS);
    frame.fill([0, 0, 15], [4, 1, 18], BRICKS);
    for x in [0, 4] {
        frame.fill([x, 5, 0], [x, 5, 18], BRICKS);
    }
    piers(frame, &[0, 1, 2, 3, 4], &ENDS);
    // Railings hang down the outside of each pier.
    for (x, inward) in [(0, "east"), (4, "west")] {
        let rail = fence(&[inward, "north", "south"]);
        for (bottom, z) in [(1, 1), (3, 4), (3, 14), (1, 17)] {
            frame.fill([x, bottom, z], [x, 4, z], rail);
        }
    }
}

fn crossing(frame: &mut Frame<'_, impl World>) {
    frame.fill([7, 3, 0], [11, 4, 18], BRICKS);
    frame.fill([0, 3, 7], [18, 4, 11], BRICKS);
    frame.fill([8, 5, 0], [10, 7, 18], AIR);
    frame.fill([0, 5, 8], [18, 7, 10], AIR);
    // The parapets stop at the crossing itself.
    for side in [7, 11] {
        for [from, to] in [[0, 7], [11, 18]] {
            frame.fill([side, 5, from], [side, 5, to], BRICKS);
            frame.fill([from, 5, side], [to, 5, side], BRICKS);
        }
    }
    frame.fill([7, 2, 0], [11, 2, 5], BRICKS);
    frame.fill([7, 2, 13], [11, 2, 18], BRICKS);
    frame.fill([7, 0, 0], [11, 1, 3], BRICKS);
    frame.fill([7, 0, 15], [11, 1, 18], BRICKS);
    frame.fill([0, 2, 7], [5, 2, 11], BRICKS);
    frame.fill([13, 2, 7], [18, 2, 11], BRICKS);
    frame.fill([0, 0, 7], [3, 1, 11], BRICKS);
    frame.fill([15, 0, 7], [18, 1, 11], BRICKS);
    piers(frame, &[7, 8, 9, 10, 11], &ENDS);
    piers(frame, &ENDS, &[7, 8, 9, 10, 11]);
}

/// The broken end of a bridge: every row of its deck, parapets, arch and
/// pier reaches a length of its own, drawn from the piece's saved seed.
fn broken_bridge(frame: &mut Frame<'_, impl World>, seed: i32) {
    let mut random = CarverRandom::new(i64::from(seed));
    let mut row = |frame: &mut Frame<'_, _>, x: i32, y: i32, longest: i32| {
        frame.fill([x, y, 0], [x, y, random.below(longest)], BRICKS);
    };
    for x in 0..=4 {
        for y in 3..=4 {
            row(frame, x, y, 8);
        }
    }
    row(frame, 0, 5, 8);
    row(frame, 4, 5, 8);
    for x in 0..=4 {
        row(frame, x, 2, 5);
    }
    for x in 0..=4 {
        for y in 0..=1 {
            row(frame, x, y, 3);
        }
    }
}

/// A floor two bricks thick with open air over it.
fn floor(frame: &mut Frame<'_, impl World>, [wide, high, long]: [i32; 3]) {
    frame.fill([0, 0, 0], [wide, 1, long], BRICKS);
    frame.fill([0, 2, 0], [wide, high, long], AIR);
}

fn junction(frame: &mut Frame<'_, impl World>) {
    floor(frame, [6, 7, 6]);
    for x in [0, 5] {
        for z in [0, 6] {
            frame.fill([x, 2, z], [x + 1, 6, z], BRICKS);
            frame.fill([z, 2, x], [z, 6, x + 1], BRICKS);
        }
    }
    // A lintel over each opening, with a fence hung under it.
    for side in [0, 6] {
        frame.fill([2, 6, side], [4, 6, side], BRICKS);
        frame.fill([2, 5, side], [4, 5, side], fence(&["east", "west"]));
        frame.fill([side, 6, 2], [side, 6, 4], BRICKS);
        frame.fill([side, 5, 2], [side, 5, 4], fence(&["north", "south"]));
    }
    piers(frame, &[0, 1, 2, 3, 4, 5, 6], &[0, 1, 2, 3, 4, 5, 6]);
}

fn stairwell(frame: &mut Frame<'_, impl World>) {
    floor(frame, [6, 10, 6]);
    frame.fill([0, 2, 0], [1, 8, 0], BRICKS);
    frame.fill([5, 2, 0], [6, 8, 0], BRICKS);
    frame.fill([0, 2, 1], [0, 8, 6], BRICKS);
    frame.fill([6, 2, 1], [6, 8, 6], BRICKS);
    frame.fill([1, 2, 6], [5, 8, 6], BRICKS);
    let window = fence(&["north", "south"]);
    frame.fill([0, 3, 2], [0, 5, 4], window);
    frame.fill([6, 3, 2], [6, 5, 2], window);
    frame.fill([6, 3, 4], [6, 5, 4], window);
    // The flight climbs along the back wall to a landing.
    for step in 0..5 {
        frame.fill([5 - step, 2, 5], [5 - step, 2 + step, 5], BRICKS);
    }
    frame.fill([1, 7, 1], [5, 7, 4], BRICKS);
    frame.fill([6, 8, 2], [6, 8, 4], AIR);
    frame.fill([2, 6, 0], [4, 8, 0], BRICKS);
    frame.fill([2, 5, 0], [4, 5, 0], fence(&["east", "west"]));
    piers(frame, &[0, 1, 2, 3, 4, 5, 6], &[0, 1, 2, 3, 4, 5, 6]);
}

fn blaze_platform(frame: &mut Frame<'_, impl World>, spawner: &mut bool) {
    frame.fill([0, 2, 0], [6, 7, 7], AIR);
    frame.fill([1, 0, 0], [5, 1, 7], BRICKS);
    for step in 0..3 {
        frame.fill([1, 2 + step, 1 + step], [5, 2 + step, 7], BRICKS);
    }
    for x in [1, 5] {
        frame.fill([x, 2, 0], [x, 4, 2], BRICKS);
        frame.fill([x, 5, 2], [x, 5, 3], BRICKS);
    }
    frame.fill([0, 5, 3], [0, 5, 8], BRICKS);
    frame.fill([6, 5, 3], [6, 5, 8], BRICKS);
    frame.fill([1, 5, 8], [5, 5, 8], BRICKS);
    // The railing round the platform, stepped up behind the spawner.
    frame.set([1, 6, 3], fence(&["west"]));
    frame.set([5, 6, 3], fence(&["east"]));
    frame.set([0, 6, 3], fence(&["east", "south"]));
    frame.set([6, 6, 3], fence(&["west", "south"]));
    frame.fill([0, 6, 4], [0, 6, 7], fence(&["north", "south"]));
    frame.fill([6, 6, 4], [6, 6, 7], fence(&["north", "south"]));
    frame.set([0, 6, 8], fence(&["east", "north"]));
    frame.set([6, 6, 8], fence(&["west", "north"]));
    for (y, from, to) in [(6, 1, 5), (7, 1, 5), (8, 2, 4)] {
        frame.fill([from, y, 8], [to, y, 8], fence(&["east", "west"]));
    }
    for (y, from, to) in [(7, 1, 5), (8, 2, 4)] {
        frame.set([from, y, 8], fence(&["east"]));
        frame.set([to, y, 8], fence(&["west"]));
    }
    if !*spawner && frame.holds(SPAWNER) {
        *spawner = true;
        frame.spawner(SPAWNER, "minecraft:blaze");
    }
    piers(frame, &[0, 1, 2, 3, 4, 5, 6], &[0, 1, 2, 3, 4, 5, 6]);
}

/// The walls, roof and battlements the gatehouse and the wart room share.
fn hall(frame: &mut Frame<'_, impl World>) {
    frame.fill([0, 3, 0], [12, 4, 12], BRICKS);
    frame.fill([0, 5, 0], [12, 13, 12], AIR);
    frame.fill([0, 5, 0], [1, 12, 12], BRICKS);
    frame.fill([11, 5, 0], [12, 12, 12], BRICKS);
    for [from, to] in [[11, 12], [0, 1]] {
        frame.fill([2, 5, from], [4, 12, to], BRICKS);
        frame.fill([8, 5, from], [10, 12, to], BRICKS);
        frame.fill([5, 9, from], [7, 12, to], BRICKS);
    }
    frame.fill([2, 11, 2], [10, 12, 10], BRICKS);
}

/// The battlements and windows, then the arches the hall stands on.
fn hall_trim(frame: &mut Frame<'_, impl World>) {
    let (across, along) = (fence(&["east", "west"]), fence(&["north", "south"]));
    for i in (1..=11).step_by(2) {
        for edge in [0, 12] {
            frame.fill([i, 10, edge], [i, 11, edge], across);
            frame.fill([edge, 10, i], [edge, 11, i], along);
            frame.set([i, 13, edge], BRICKS);
            frame.set([edge, 13, i], BRICKS);
            if i != 11 {
                frame.set([i + 1, 13, edge], across);
                frame.set([edge, 13, i + 1], along);
            }
        }
    }
    frame.set([0, 13, 0], fence(&["east", "south"]));
    frame.set([0, 13, 12], fence(&["east", "north"]));
    frame.set([12, 13, 12], fence(&["west", "north"]));
    frame.set([12, 13, 0], fence(&["west", "south"]));
    for z in [3, 5, 7, 9] {
        frame.fill([1, 7, z], [1, 8, z], fence(&["west", "north", "south"]));
        frame.fill([11, 7, z], [11, 8, z], fence(&["east", "north", "south"]));
    }
}

fn hall_base(frame: &mut Frame<'_, impl World>) {
    frame.fill([4, 2, 0], [8, 2, 12], BRICKS);
    frame.fill([0, 2, 4], [12, 2, 8], BRICKS);
    frame.fill([4, 0, 0], [8, 1, 3], BRICKS);
    frame.fill([4, 0, 9], [8, 1, 12], BRICKS);
    frame.fill([0, 0, 4], [3, 1, 8], BRICKS);
    frame.fill([9, 0, 4], [12, 1, 8], BRICKS);
    let ends = [0, 1, 2, 10, 11, 12];
    piers(frame, &[4, 5, 6, 7, 8], &ends);
    piers(frame, &ends, &[4, 5, 6, 7, 8]);
}

fn gatehouse(frame: &mut Frame<'_, impl World>) {
    hall(frame);
    frame.fill([5, 8, 0], [7, 8, 0], fence(&[]));
    hall_trim(frame);
    hall_base(frame);
    // The well in the middle, whose lava flows once the chunk ticks.
    frame.fill([5, 5, 5], [7, 5, 7], BRICKS);
    frame.fill([6, 1, 6], [6, 4, 6], AIR);
    frame.set([6, 0, 6], BRICKS);
    let source = [6, 5, 6];
    frame.set(source, block::LAVA);
    if frame.holds(source) {
        let [x, y, z] = frame.at(source);
        let lava = block::LAVA.data().fluid.kind();
        frame.world.schedule_fluid_tick(x, y, z, lava);
    }
}

fn wart_room(frame: &mut Frame<'_, impl World>) {
    hall(frame);
    hall_trim(frame);
    // A stair climbs from the floor through the roof at the far end.
    for step in 0..8 {
        let (y, z) = (5 + step, 4 + step);
        frame.fill([5, y, z], [7, y, z], stairs("south"));
        if (1..7).contains(&step) {
            let under = if step < 5 { 5 } else { 8 };
            frame.fill([5, under, z], [7, y - 1, z], BRICKS);
            frame.fill([5, y + 1, z], [7, y + 4, z], AIR);
        }
    }
    frame.fill([5, 6, 7], [5, 7, 7], fence(&["east", "north", "south"]));
    frame.fill([7, 6, 7], [7, 7, 7], fence(&["west", "north", "south"]));
    frame.fill([5, 13, 12], [7, 13, 12], AIR);
    // Two beds of soul sand with their wart, each with a brick kerb.
    for [x, edge] in [[2, 2], [9, 10]] {
        frame.fill([x, 5, 2], [x + 1, 5, 3], BRICKS);
        frame.fill([x, 5, 9], [x + 1, 5, 10], BRICKS);
        frame.fill([edge, 5, 4], [edge, 5, 8], BRICKS);
    }
    for (x, facing) in [(4, "west"), (8, "east")] {
        frame.fill([x, 5, 2], [x, 5, 3], stairs(facing));
        frame.fill([x, 5, 9], [x, 5, 10], stairs(facing));
    }
    for x in [3, 8] {
        frame.fill([x, 4, 4], [x + 1, 4, 8], block::SOUL_SAND);
        frame.fill([x, 5, 4], [x + 1, 5, 8], block::NETHER_WART);
    }
    hall_base(frame);
}

const WHOLE: [i32; 5] = [0, 1, 2, 3, 4];

/// A corridor's floor, the air inside it and, last, its roof and piers.
fn passage<W: World>(frame: &mut Frame<'_, W>, walls: impl FnOnce(&mut Frame<'_, W>)) {
    floor(frame, [4, 5, 4]);
    walls(frame);
    frame.fill([0, 6, 0], [4, 6, 4], BRICKS);
    piers(frame, &WHOLE, &WHOLE);
}

/// A side wall along z with its two windows.
fn side_wall(frame: &mut Frame<'_, impl World>, x: i32) {
    frame.fill([x, 2, 0], [x, 5, 4], BRICKS);
    for z in [1, 3] {
        frame.fill([x, 3, z], [x, 4, z], fence(&["north", "south"]));
    }
}

fn corridor(frame: &mut Frame<'_, impl World>) {
    passage(frame, |frame| {
        side_wall(frame, 0);
        side_wall(frame, 4);
    });
}

fn crossroads(frame: &mut Frame<'_, impl World>) {
    passage(frame, |frame| {
        for [x, z] in [[0, 0], [4, 0], [0, 4], [4, 4]] {
            frame.fill([x, 2, z], [x, 5, z], BRICKS);
        }
    });
}

fn turn(
    frame: &mut Frame<'_, impl World>,
    random: &mut FeatureRandom,
    right: bool,
    chest: &mut bool,
) {
    passage(frame, |frame| {
        // The wall on the outside of the turn and the one across its end.
        let (outside, inside) = if right { (0, 4) } else { (4, 0) };
        side_wall(frame, outside);
        frame.fill([inside, 2, 0], [inside, 5, 0], BRICKS);
        let end = if right { [1, 4] } else { [0, 3] };
        frame.fill([end[0], 2, 4], [end[1], 5, 4], BRICKS);
        for x in [1, 3] {
            frame.fill([x, 3, 4], [x, 4, 4], fence(&["east", "west"]));
        }
        let spot = turn_chest(right);
        if *chest && frame.holds(spot) {
            *chest = false;
            frame.chest(random, spot, "minecraft:chests/nether_bridge");
        }
    });
}

/// A roofed flight down from the entry, one slice of the corridor to
/// each step, which levels out over the last three.
fn steps(frame: &mut Frame<'_, impl World>) {
    for z in 0..10 {
        let tread = (7 - z).max(1);
        let roof = (tread + 5).max(14 - z).min(13);
        frame.fill([0, 0, z], [4, tread, z], BRICKS);
        frame.fill([1, tread + 1, z], [3, roof - 1, z], AIR);
        if z <= 6 {
            frame.fill([1, tread + 1, z], [3, tread + 1, z], stairs("north"));
        }
        frame.fill([0, roof, z], [4, roof, z], BRICKS);
        for x in [0, 4] {
            frame.fill([x, tread + 1, z], [x, roof - 1, z], BRICKS);
            if z % 2 == 0 {
                let window = fence(&["north", "south"]);
                frame.fill([x, tread + 2, z], [x, tread + 3, z], window);
            }
        }
        piers(frame, &WHOLE, &[z]);
    }
}

fn balcony(frame: &mut Frame<'_, impl World>) {
    floor(frame, [8, 5, 8]);
    frame.fill([0, 6, 0], [8, 6, 5], BRICKS);
    let across = fence(&["east", "west"]);
    for [from, window] in [[0, 1], [6, 7]] {
        frame.fill([from, 2, 0], [from + 2, 5, 0], BRICKS);
        frame.fill([window, 3, 0], [window, 4, 0], across);
    }
    frame.fill([0, 2, 4], [8, 2, 8], BRICKS);
    frame.fill([1, 1, 4], [2, 2, 4], AIR);
    frame.fill([6, 1, 4], [7, 2, 4], AIR);
    // The railing round the open end.
    frame.fill([1, 3, 8], [7, 3, 8], across);
    frame.set([0, 3, 8], fence(&["east", "north"]));
    frame.set([8, 3, 8], fence(&["west", "north"]));
    for x in [0, 8] {
        frame.fill([x, 3, 6], [x, 3, 7], fence(&["north", "south"]));
        frame.fill([x, 3, 4], [x, 5, 5], BRICKS);
    }
    for [from, window] in [[1, 1], [6, 7]] {
        frame.fill([from, 3, 5], [from + 1, 5, 5], BRICKS);
        frame.fill([window, 4, 5], [window, 5, 5], across);
    }
    piers(frame, &[0, 1, 2, 3, 4, 5, 6, 7, 8], &[0, 1, 2, 3, 4, 5]);
}
