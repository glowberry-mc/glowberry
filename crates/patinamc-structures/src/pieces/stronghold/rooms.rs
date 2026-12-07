//! Builds stronghold rooms in their own coordinates, facing south.

use patinamc_data::{BlockState, block};
use patinamc_features::random::FeatureRandom;
use patinamc_nbt::{Compound, Tag};

use crate::{
    World, shape,
    start::{Bounds, Built, Facing},
};

use super::{
    super::built::{Frame, with},
    Door, HoldPiece, Room,
};

const AIR: BlockState = block::CAVE_AIR;
const BRICKS: BlockState = block::STONE_BRICKS;
const SLAB: BlockState = block::SMOOTH_STONE_SLAB;
pub(super) const CORRIDOR_CHEST: [i32; 3] = [3, 2, 3];
pub(super) const SILVERFISH_SPAWNER: [i32; 3] = [5, 3, 6];

pub(in crate::pieces) fn place(
    piece: &mut HoldPiece,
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
    let mut frame = Frame::new(world, clip, bounds, &built);
    if let Room::Passage(length) = piece.room {
        // Both ends of a filler passage are open.
        for z in 0..i32::from(length) {
            frame.hollow([0, 0, z], [4, 4, z], BRICKS, AIR);
            frame.fill([1, 1, z], [3, 3, z], AIR);
        }
        return;
    }
    masonry(
        &mut frame,
        random,
        [0; 3],
        size.map(|edge| edge - 1),
        !matches!(piece.room, Room::Portal { .. }),
    );
    let (entry, door) = match piece.room {
        Room::Entrance | Room::Spiral | Room::Stairway => ([2, 7, 0], piece.door),
        Room::Crossroads(_) | Room::Library { .. } => ([5, 1, 0], piece.door),
        Room::Portal { .. } => ([5, 1, 0], Door::Grate),
        Room::Gallery(_) => ([5, 3, 0], piece.door),
        _ => ([2, 1, 0], piece.door),
    };
    doorway(&mut frame, entry, door);
    match &mut piece.room {
        Room::Entrance | Room::Spiral => spiral(&mut frame),
        Room::Stairway => stairway(&mut frame),
        Room::LeftTurn | Room::RightTurn => {
            let mirrored = matches!(piece.face, Facing::North | Facing::East);
            let right = (piece.room == Room::RightTurn) ^ !mirrored;
            let x = if right { 4 } else { 0 };
            frame.fill([x, 1, 1], [x, 3, 3], AIR);
        }
        Room::Hall { left, right } => hall(&mut frame, random, *left, *right),
        Room::Prison => prison(&mut frame, random),
        Room::Crossroads(centre) => crossroads(&mut frame, random, *centre),
        Room::Gallery(exits) => gallery(&mut frame, random, *exits),
        Room::LootHall { filled } => loot_hall(&mut frame, random, filled),
        Room::Library { tall } => library(&mut frame, random, *tall),
        Room::Portal { spawned } => portal(&mut frame, random, spawned),
        Room::Passage(_) => unreachable!("passages have no doorway"),
    }
}

/// Regular rooms leave natural cave openings alone. The portal room is sealed,
/// and internal platforms choose bricks even where the room has just carved air.
fn masonry(
    frame: &mut Frame<'_, impl World>,
    random: &mut FeatureRandom,
    from: [i32; 3],
    to: [i32; 3],
    existing_only: bool,
) {
    for y in from[1]..=to[1] {
        for x in from[0]..=to[0] {
            for z in from[2]..=to[2] {
                let spot = [x, y, z];
                if existing_only && (!frame.holds(spot) || frame.get(spot).data().is_air()) {
                    continue;
                }
                let edge = (0..3).any(|axis| spot[axis] == from[axis] || spot[axis] == to[axis]);
                let state = if edge {
                    let roll = random.next_f32();
                    if roll < 0.2 {
                        block::CRACKED_STONE_BRICKS
                    } else if roll < 0.5 {
                        block::MOSSY_STONE_BRICKS
                    } else if roll < 0.55 {
                        block::INFESTED_STONE_BRICKS
                    } else {
                        BRICKS
                    }
                } else {
                    AIR
                };
                frame.set(spot, state);
            }
        }
    }
}

fn facing(state: BlockState, side: &str) -> BlockState {
    with(state, "facing", side)
}

fn connected(base: BlockState, sides: &[&str]) -> BlockState {
    sides
        .iter()
        .fold(base, |state, side| with(state, side, "true"))
}

fn door_panels(
    frame: &mut Frame<'_, impl World>,
    [x, y, z]: [i32; 3],
    base: BlockState,
    side: &str,
) {
    let lower = with(facing(base, side), "hinge", "right");
    frame.set([x, y, z], lower);
    frame.set([x, y + 1, z], with(lower, "half", "upper"));
}

fn doorway(frame: &mut Frame<'_, impl World>, [x, y, z]: [i32; 3], door: Door) {
    match door {
        Door::Opening => frame.fill([x - 1, y, z], [x + 1, y + 2, z], AIR),
        Door::Grate => {
            let bars = block::IRON_BARS;
            frame.fill([x, y, z], [x, y + 1, z], AIR);
            frame.fill([x - 1, y, z], [x - 1, y + 1, z], connected(bars, &["west"]));
            frame.fill(
                [x - 1, y + 2, z],
                [x + 1, y + 2, z],
                connected(bars, &["east", "west"]),
            );
            frame.fill([x + 1, y, z], [x + 1, y + 1, z], connected(bars, &["east"]));
        }
        Door::Oak | Door::Iron => {
            frame.fill([x - 1, y, z], [x - 1, y + 2, z], BRICKS);
            frame.fill([x + 1, y, z], [x + 1, y + 2, z], BRICKS);
            frame.set([x, y + 2, z], BRICKS);
            if door == Door::Iron {
                door_panels(frame, [x, y, z], block::IRON_DOOR, "south");
                let button = with(block::STONE_BUTTON, "face", "wall");
                frame.set([x + 1, y + 1, z + 1], facing(button, "south"));
                frame.set([x + 1, y + 1, z - 1], facing(button, "north"));
            } else {
                door_panels(frame, [x, y, z], block::OAK_DOOR, "south");
            }
        }
    }
}

fn spiral(frame: &mut Frame<'_, impl World>) {
    frame.fill([1, 1, 4], [3, 3, 4], AIR);
    for [x, y, z] in [
        [2, 6, 1],
        [1, 5, 1],
        [1, 5, 2],
        [1, 4, 3],
        [2, 4, 3],
        [3, 3, 3],
        [3, 3, 2],
        [3, 2, 1],
        [2, 2, 1],
        [1, 1, 1],
        [1, 1, 2],
    ] {
        frame.set([x, y, z], BRICKS);
    }
    for spot in [
        [1, 6, 1],
        [1, 5, 3],
        [3, 4, 3],
        [3, 3, 1],
        [1, 2, 1],
        [1, 1, 3],
    ] {
        frame.set(spot, SLAB);
    }
}

fn stairway(frame: &mut Frame<'_, impl World>) {
    frame.fill([1, 1, 7], [3, 3, 7], AIR);
    for z in 1..=6 {
        let y = 7 - z;
        frame.fill(
            [1, y, z],
            [3, y, z],
            facing(block::COBBLESTONE_STAIRS, "north"),
        );
        if y > 1 {
            frame.fill([1, y - 1, z], [3, y - 1, z], BRICKS);
        }
    }
}

fn hall(frame: &mut Frame<'_, impl World>, random: &mut FeatureRandom, left: bool, right: bool) {
    frame.fill([1, 1, 6], [3, 3, 6], AIR);
    for (x, z, side) in [
        (1, 1, "east"),
        (3, 1, "west"),
        (1, 5, "east"),
        (3, 5, "west"),
    ] {
        if random.next_f32() < 0.1 {
            frame.set([x, 2, z], facing(block::WALL_TORCH, side));
        }
    }
    if left {
        frame.fill([0, 1, 2], [0, 3, 4], AIR);
    }
    if right {
        frame.fill([4, 1, 2], [4, 3, 4], AIR);
    }
}

fn prison(frame: &mut Frame<'_, impl World>, random: &mut FeatureRandom) {
    frame.fill([1, 1, 10], [3, 3, 10], AIR);
    for z in [1, 3, 7, 9] {
        masonry(frame, random, [4, 1, z], [4, 3, z], false);
    }
    let bars = block::IRON_BARS;
    let along_z = connected(bars, &["north", "south"]);
    let along_x = connected(bars, &["east", "west"]);
    for y in 1..=3 {
        frame.fill([4, y, 4], [4, y, 6], along_z);
        frame.set([4, y, 5], connected(along_z, &["east"]));
        frame.fill([5, y, 5], [7, y, 5], along_x);
    }
    for z in [2, 8] {
        frame.set([4, 3, z], along_z);
        door_panels(frame, [4, 1, z], block::IRON_DOOR, "west");
    }
}

fn liquid(frame: &mut Frame<'_, impl World>, from: [i32; 3], to: [i32; 3], state: BlockState) {
    for x in from[0]..=to[0] {
        for z in from[2]..=to[2] {
            let spot = [x, from[1], z];
            if frame.holds(spot) {
                frame.set(spot, state);
                let [x, y, z] = frame.at(spot);
                frame
                    .world
                    .schedule_fluid_tick(x, y, z, state.data().fluid.kind());
            }
        }
    }
}

fn chest(
    frame: &mut Frame<'_, impl World>,
    random: &mut FeatureRandom,
    spot: [i32; 3],
    loot: &str,
) {
    if frame.holds(spot) && frame.get(spot).block() != block::CHEST.block() {
        let at = frame.at(spot);
        let state = shape::face_chest(frame.world, at, block::CHEST);
        frame.set_unturned(spot, state);
        frame.world.set_block_entity(
            at,
            "minecraft:chest",
            Compound::new()
                .with("LootTable", loot)
                .with("LootTableSeed", random.next_i64()),
        );
    }
}

fn loot_hall(frame: &mut Frame<'_, impl World>, random: &mut FeatureRandom, filled: &mut bool) {
    frame.fill([1, 1, 6], [3, 3, 6], AIR);
    frame.fill([3, 1, 2], [3, 1, 4], BRICKS);
    for spot in [[3, 1, 1], [3, 1, 5], [3, 2, 2], [3, 2, 4]] {
        frame.set(spot, block::STONE_BRICK_SLAB);
    }
    frame.fill([2, 1, 2], [2, 1, 4], block::STONE_BRICK_SLAB);
    let spot = CORRIDOR_CHEST;
    if !*filled && frame.holds(spot) {
        *filled = true;
        chest(frame, random, spot, "minecraft:chests/stronghold_corridor");
    }
}

fn crossroads(frame: &mut Frame<'_, impl World>, random: &mut FeatureRandom, centre: u8) {
    frame.fill([4, 1, 10], [6, 3, 10], AIR);
    frame.fill([0, 1, 4], [0, 3, 6], AIR);
    frame.fill([10, 1, 4], [10, 3, 6], AIR);
    match centre {
        0 => {
            frame.fill([5, 1, 5], [5, 3, 5], BRICKS);
            for (x, z, side) in [
                (4, 5, "west"),
                (6, 5, "east"),
                (5, 4, "north"),
                (5, 6, "south"),
            ] {
                frame.set([x, 3, z], facing(block::WALL_TORCH, side));
            }
            for x in [4, 6] {
                frame.fill([x, 1, 4], [x, 1, 6], SLAB);
            }
            for z in [4, 6] {
                frame.set([5, 1, z], SLAB);
            }
        }
        1 => {
            for side in [3, 7] {
                frame.fill([side, 1, 3], [side, 1, 7], BRICKS);
                frame.fill([3, 1, side], [7, 1, side], BRICKS);
            }
            frame.fill([5, 1, 5], [5, 3, 5], BRICKS);
            liquid(frame, [5, 4, 5], [5, 4, 5], block::WATER);
        }
        2 => {
            let cobble = block::COBBLESTONE;
            for side in [1, 9] {
                frame.fill([side, 3, 1], [side, 3, 9], cobble);
                frame.fill([1, 3, side], [9, 3, side], cobble);
            }
            for x in [4, 6] {
                for z in [4, 6] {
                    frame.fill([x, 1, z], [x, 3, z], cobble);
                }
            }
            for [x, z] in [[5, 4], [5, 6], [4, 5], [6, 5]] {
                for y in [1, 3] {
                    frame.set([x, y, z], cobble);
                }
            }
            frame.set([5, 3, 5], facing(block::WALL_TORCH, "south"));
            for x in 2..=8 {
                for z in 2..=8 {
                    if !(4..=6).contains(&x) || !(4..=6).contains(&z) {
                        frame.set([x, 3, z], block::OAK_PLANKS);
                    }
                }
            }
            frame.fill([9, 1, 3], [9, 3, 3], facing(block::LADDER, "west"));
            chest(
                frame,
                random,
                [3, 4, 8],
                "minecraft:chests/stronghold_crossing",
            );
        }
        _ => {}
    }
}

fn gallery(frame: &mut Frame<'_, impl World>, random: &mut FeatureRandom, exits: [bool; 4]) {
    for ((x, y, z), open) in [(0, 3, 1), (0, 5, 7), (9, 3, 1), (9, 5, 7)]
        .into_iter()
        .zip(exits)
    {
        if open {
            frame.fill([x, y, z], [x, y + 2, z + 2], AIR);
        }
    }
    frame.fill([5, 1, 10], [7, 3, 10], AIR);
    for (from, to) in [
        ([1, 2, 1], [8, 2, 6]),
        ([4, 1, 5], [4, 4, 9]),
        ([8, 1, 5], [8, 4, 9]),
        ([1, 4, 7], [3, 4, 9]),
        ([1, 3, 5], [3, 3, 6]),
    ] {
        masonry(frame, random, from, to, false);
    }
    frame.fill([1, 3, 4], [3, 3, 4], SLAB);
    frame.fill([1, 4, 6], [3, 4, 6], SLAB);
    masonry(frame, random, [5, 1, 7], [7, 1, 8], false);
    frame.fill([5, 1, 9], [7, 1, 9], SLAB);
    frame.fill([5, 2, 7], [7, 2, 7], SLAB);
    frame.fill([4, 5, 7], [4, 5, 9], SLAB);
    frame.fill([8, 5, 7], [8, 5, 9], SLAB);
    frame.fill([5, 5, 7], [7, 5, 9], with(SLAB, "type", "double"));
    frame.set([6, 5, 6], facing(block::WALL_TORCH, "north"));
}

fn library(frame: &mut Frame<'_, impl World>, random: &mut FeatureRandom, tall: bool) {
    for y in 1..=4 {
        for x in 2..=11 {
            for z in 1..=13 {
                if random.next_f32() < 0.07 {
                    frame.set([x, y, z], block::COBWEB);
                }
            }
        }
    }
    let wood = block::OAK_PLANKS;
    for z in 1..=13 {
        let pillar = z % 4 == 1;
        let state = if pillar { wood } else { block::BOOKSHELF };
        for x in [1, 12] {
            frame.fill([x, 1, z], [x, 4, z], state);
            if tall {
                frame.fill([x, 6, z], [x, 9, z], state);
            }
        }
        if pillar {
            frame.set([2, 3, z], facing(block::WALL_TORCH, "east"));
            frame.set([11, 3, z], facing(block::WALL_TORCH, "west"));
        }
    }
    for z in (3..=11).step_by(2) {
        for x in [3, 6, 9] {
            frame.fill([x, 1, z], [x + 1, 3, z], block::BOOKSHELF);
        }
    }
    if tall {
        library_balcony(frame);
    }
    let loot = "minecraft:chests/stronghold_library";
    chest(frame, random, [3, 3, 5], loot);
    if tall {
        frame.set([12, 9, 1], AIR);
        chest(frame, random, [12, 8, 1], loot);
    }
}

fn library_balcony(frame: &mut Frame<'_, impl World>) {
    let wood = block::OAK_PLANKS;
    for (from, to) in [
        ([1, 5, 1], [3, 5, 13]),
        ([10, 5, 1], [12, 5, 13]),
        ([4, 5, 1], [9, 5, 2]),
        ([4, 5, 12], [9, 5, 13]),
    ] {
        frame.fill(from, to, wood);
    }
    for spot in [[9, 5, 11], [8, 5, 11], [9, 5, 10]] {
        frame.set(spot, wood);
    }
    let fence = |sides: &[&str]| connected(block::OAK_FENCE, sides);
    let along_x = fence(&["east", "west"]);
    let along_z = fence(&["north", "south"]);
    frame.fill([3, 6, 3], [3, 6, 11], along_z);
    frame.fill([10, 6, 3], [10, 6, 9], along_z);
    frame.fill([4, 6, 2], [9, 6, 2], along_x);
    frame.fill([4, 6, 12], [7, 6, 12], along_x);
    for (spot, sides) in [
        ([3, 6, 2], ["south", "east"]),
        ([3, 6, 12], ["north", "east"]),
        ([10, 6, 2], ["south", "west"]),
        ([8, 6, 12], ["north", "west"]),
        ([8, 6, 11], ["south", "east"]),
        ([9, 6, 11], ["north", "west"]),
        ([9, 6, 10], ["south", "east"]),
        ([10, 6, 10], ["north", "west"]),
    ] {
        frame.set(spot, fence(&sides));
    }
    frame.fill([10, 1, 13], [10, 7, 13], facing(block::LADDER, "north"));
    frame.fill([6, 8, 7], [6, 9, 7], fence(&["east"]));
    frame.fill([7, 8, 7], [7, 9, 7], fence(&["west"]));
    frame.fill(
        [6, 7, 7],
        [7, 7, 7],
        fence(&["north", "east", "south", "west"]),
    );
    frame.set([5, 7, 7], fence(&["east"]));
    frame.set([8, 7, 7], fence(&["west"]));
    for (x, side) in [(6, "east"), (7, "west")] {
        frame.set([x, 7, 6], fence(&["south", side]));
        frame.set([x, 7, 8], fence(&["north", side]));
    }
    for [x, z] in [[5, 7], [8, 7], [6, 6], [6, 8], [7, 6], [7, 8]] {
        frame.set([x, 8, z], block::TORCH);
    }
}

fn portal(frame: &mut Frame<'_, impl World>, random: &mut FeatureRandom, spawned: &mut bool) {
    for (from, to) in [
        ([1, 6, 1], [1, 6, 14]),
        ([9, 6, 1], [9, 6, 14]),
        ([2, 6, 1], [8, 6, 2]),
        ([2, 6, 14], [8, 6, 14]),
        ([1, 1, 1], [2, 1, 4]),
        ([8, 1, 1], [9, 1, 4]),
    ] {
        masonry(frame, random, from, to, false);
    }
    for x in [1, 9] {
        liquid(frame, [x, 1, 1], [x, 1, 3], block::LAVA);
    }
    masonry(frame, random, [3, 1, 8], [7, 1, 12], false);
    liquid(frame, [4, 1, 9], [6, 1, 11], block::LAVA);
    let bars = block::IRON_BARS;
    let window = connected(bars, &["north", "south"]);
    for z in (3..=13).step_by(2) {
        for x in [0, 10] {
            frame.fill([x, 3, z], [x, 4, z], window);
        }
    }
    let window = connected(bars, &["east", "west"]);
    for x in (2..=8).step_by(2) {
        frame.fill([x, 3, 15], [x, 4, 15], window);
    }
    for y in 1..=3 {
        masonry(frame, random, [4, y, y + 4], [6, y, 7], false);
    }
    let stair = facing(block::STONE_BRICK_STAIRS, "south");
    for y in 1..=3 {
        frame.fill([4, y, y + 3], [6, y, y + 3], stair);
    }
    let mut eyes = [false; 12];
    for eye in &mut eyes {
        *eye = random.next_f32() > 0.9;
    }
    let mut eye = eyes.into_iter();
    for (side, points) in [
        ("south", [[4, 3, 8], [5, 3, 8], [6, 3, 8]]),
        ("north", [[4, 3, 12], [5, 3, 12], [6, 3, 12]]),
        ("east", [[3, 3, 9], [3, 3, 10], [3, 3, 11]]),
        ("west", [[7, 3, 9], [7, 3, 10], [7, 3, 11]]),
    ] {
        let base = facing(block::END_PORTAL_FRAME, side);
        for spot in points {
            let state = if eye.next() == Some(true) {
                with(base, "eye", "true")
            } else {
                base
            };
            frame.set(spot, state);
        }
    }
    if eyes.into_iter().all(|eye| eye) {
        frame.fill([4, 3, 9], [6, 3, 11], block::END_PORTAL);
    }
    let spot = SILVERFISH_SPAWNER;
    if !*spawned && frame.holds(spot) {
        *spawned = true;
        frame.set(spot, block::SPAWNER);
        frame.world.set_block_entity(
            frame.at(spot),
            "minecraft:mob_spawner",
            Compound::new()
                .with("Delay", 20i16)
                .with("MinSpawnDelay", 200i16)
                .with("MaxSpawnDelay", 800i16)
                .with("SpawnCount", 4i16)
                .with("MaxNearbyEntities", 6i16)
                .with("RequiredPlayerRange", 16i16)
                .with("SpawnRange", 4i16)
                .with("SpawnPotentials", Tag::list(Vec::new()))
                .with(
                    "SpawnData",
                    Compound::new()
                        .with("entity", Compound::new().with("id", "minecraft:silverfish")),
                ),
        );
    }
}
