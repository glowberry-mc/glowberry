//! Jungle temples: three floors of cobblestone, part of it mossy, with
//! two arrow traps on tripwires downstairs and a chest behind a wall that
//! three levers open.
//!
//! Read off `tools/structure-probe place` traces. Every block of the
//! stonework draws a float as it is set, mossy at 0.4 and above, so the
//! fills run in vanilla's order. A temple is 12 by 15 from its chunk's
//! corner, which keeps all of it in the chunk it starts in.

use glowberry_data::{BlockState, block};
use glowberry_features::random::FeatureRandom;
use glowberry_nbt::Compound;

use super::built::{Frame, settle, with};
use crate::{
    World, shape,
    start::{Bounds, Built},
};

/// The share of the stonework that is plain cobblestone.
const PLAIN: f32 = 0.4;

/// What a temple remembers having placed.
pub struct Placed<'a> {
    pub main_chest: &'a mut bool,
    pub hidden_chest: &'a mut bool,
    pub traps: &'a mut [bool; 2],
}

/// Fills a box with stonework, a draw for each block.
fn stonework<W: World>(
    frame: &mut Frame<'_, W>,
    random: &mut FeatureRandom,
    from: [i32; 3],
    to: [i32; 3],
) {
    for y in from[1]..=to[1] {
        for x in from[0]..=to[0] {
            for z in from[2]..=to[2] {
                let state = if random.next_f32() < PLAIN {
                    block::COBBLESTONE
                } else {
                    block::MOSSY_COBBLESTONE
                };
                frame.set([x, y, z], state);
            }
        }
    }
}

fn stairs(facing: &str) -> BlockState {
    with(block::COBBLESTONE_STAIRS, "facing", facing)
}

/// Redstone dust joined to the given sides.
fn dust(sides: &[(&str, &str)]) -> BlockState {
    sides
        .iter()
        .fold(block::REDSTONE_WIRE, |state, (side, shape)| {
            with(state, side, shape)
        })
}

/// A loot container placed once: nothing happens if the spot is outside
/// the chunk or holds one already.
fn container<W: World>(
    frame: &mut Frame<'_, W>,
    random: &mut FeatureRandom,
    spot: [i32; 3],
    state: Option<BlockState>,
    placed: &mut bool,
) {
    let (id, table, wanted) = match state {
        Some(_) => (
            "minecraft:dispenser",
            "minecraft:chests/jungle_temple_dispenser",
            block::DISPENSER,
        ),
        None => (
            "minecraft:chest",
            "minecraft:chests/jungle_temple",
            block::CHEST,
        ),
    };
    if *placed || !frame.holds(spot) || frame.get(spot).block() == wanted.block() {
        return;
    }
    *placed = true;
    let at = frame.at(spot);
    match state {
        Some(state) => frame.set(spot, state),
        None => {
            let chest = shape::face_chest(frame.world, at, block::CHEST);
            frame.set_unturned(spot, chest);
        }
    }
    let loot = Compound::new()
        .with("LootTable", table)
        .with("LootTableSeed", random.next_i64());
    frame.world.set_block_entity(at, id, loot);
}

/// Places the part of a temple inside `clip`.
pub fn place<W: World>(
    world: &mut W,
    random: &mut FeatureRandom,
    clip: &Bounds,
    bounds: &mut Bounds,
    built: &mut Built,
    placed: Placed<'_>,
) {
    if !settle(world, clip, bounds, built) {
        return;
    }
    let mut frame = Frame::new(world, clip, *bounds, built);
    let frame = &mut frame;
    let (air, mossy) = (block::AIR, block::MOSSY_COBBLESTONE);

    // The base, then each floor's walls and the roof's two tiers.
    stonework(frame, random, [0, -4, 0], [11, 0, 14]);
    stonework(frame, random, [2, 1, 2], [9, 2, 2]);
    stonework(frame, random, [2, 1, 12], [9, 2, 12]);
    stonework(frame, random, [2, 1, 3], [2, 2, 11]);
    stonework(frame, random, [9, 1, 3], [9, 2, 11]);
    stonework(frame, random, [1, 3, 1], [10, 6, 1]);
    stonework(frame, random, [1, 3, 13], [10, 6, 13]);
    stonework(frame, random, [1, 3, 2], [1, 6, 12]);
    stonework(frame, random, [10, 3, 2], [10, 6, 12]);
    stonework(frame, random, [2, 3, 2], [9, 3, 12]);
    stonework(frame, random, [2, 6, 2], [9, 6, 12]);
    stonework(frame, random, [3, 7, 3], [8, 7, 11]);
    stonework(frame, random, [4, 8, 4], [7, 8, 10]);

    // The rooms, the stairwells through the floors, the doorways and the
    // windows.
    frame.fill([3, 1, 3], [8, 2, 11], air);
    frame.fill([4, 3, 6], [7, 3, 9], air);
    frame.fill([2, 4, 2], [9, 5, 12], air);
    frame.fill([4, 6, 5], [7, 6, 9], air);
    frame.fill([5, 7, 6], [6, 7, 8], air);
    frame.fill([5, 1, 2], [6, 2, 2], air);
    frame.fill([5, 2, 12], [6, 2, 12], air);
    frame.fill([5, 5, 1], [6, 5, 1], air);
    frame.fill([5, 5, 13], [6, 5, 13], air);
    for [x, z] in [[1, 5], [10, 5], [1, 9], [10, 9]] {
        frame.set([x, 5, z], air);
    }

    // Buttresses along every side, and the crest.
    for z in [0, 14] {
        for x in [2, 4, 7, 9] {
            stonework(frame, random, [x, 4, z], [x, 5, z]);
        }
    }
    stonework(frame, random, [5, 6, 0], [6, 6, 0]);
    for x in [0, 11] {
        for z in (2..=12).step_by(2) {
            stonework(frame, random, [x, 4, z], [x, 5, z]);
        }
        stonework(frame, random, [x, 6, 5], [x, 6, 5]);
        stonework(frame, random, [x, 6, 9], [x, 6, 9]);
    }
    for [x, z] in [[2, 2], [9, 2], [2, 12], [9, 12]] {
        stonework(frame, random, [x, 7, z], [x, 9, z]);
    }
    for [x, z] in [[4, 4], [7, 4], [4, 10], [7, 10]] {
        stonework(frame, random, [x, 9, z], [x, 9, z]);
    }
    stonework(frame, random, [5, 9, 7], [6, 9, 7]);
    frame.fill([5, 9, 6], [6, 9, 6], stairs("south"));
    frame.fill([5, 9, 8], [6, 9, 8], stairs("north"));

    // The front steps and the two flights up from the ground floor.
    frame.fill([4, 0, 0], [7, 0, 0], stairs("south"));
    for x in [4, 7] {
        for step in 0..3 {
            frame.set([x, 1 + step, 8 + step], stairs("south"));
        }
    }
    stonework(frame, random, [4, 1, 9], [4, 1, 9]);
    stonework(frame, random, [7, 1, 9], [7, 1, 9]);
    stonework(frame, random, [4, 1, 10], [7, 2, 10]);
    stonework(frame, random, [5, 4, 5], [6, 4, 5]);
    frame.set([4, 4, 5], stairs("east"));
    frame.set([7, 4, 5], stairs("west"));

    // The flight down to the cellar.
    for step in 0..4 {
        frame.fill([5, -step, 6 + step], [6, -step, 6 + step], stairs("north"));
        frame.fill([5, -step, 7 + step], [6, -step, 9 + step], air);
    }

    // The cellar's passages, with ribs along the long one.
    frame.fill([1, -3, 12], [10, -1, 13], air);
    frame.fill([1, -3, 1], [3, -1, 13], air);
    frame.fill([1, -3, 1], [9, -1, 5], air);
    for z in (1..=13).step_by(2) {
        stonework(frame, random, [1, -3, z], [1, -2, z]);
    }
    for z in (2..=12).step_by(2) {
        stonework(frame, random, [1, -1, z], [3, -1, z]);
    }
    stonework(frame, random, [2, -2, 1], [5, -2, 1]);
    stonework(frame, random, [7, -2, 1], [9, -2, 1]);
    stonework(frame, random, [6, -3, 1], [6, -3, 1]);
    stonework(frame, random, [6, -1, 1], [6, -1, 1]);

    // The first trap: a tripwire across the long passage, dust back to a
    // dispenser at its end.
    let hook = |facing: &str| {
        with(
            with(block::TRIPWIRE_HOOK, "facing", facing),
            "attached",
            "true",
        )
    };
    let wire = |sides: [&str; 2]| {
        sides
            .iter()
            .fold(with(block::TRIPWIRE, "attached", "true"), |state, side| {
                with(state, side, "true")
            })
    };
    let dispenser = |facing: &str| with(block::DISPENSER, "facing", facing);
    let along = dust(&[("north", "side"), ("south", "side")]);
    frame.set([1, -3, 8], hook("east"));
    frame.set([4, -3, 8], hook("west"));
    frame.fill([2, -3, 8], [3, -3, 8], wire(["east", "west"]));
    for z in (2..=7).rev() {
        frame.set([5, -3, z], along);
    }
    frame.set([5, -3, 1], dust(&[("south", "side"), ("west", "side")]));
    frame.set([4, -3, 1], dust(&[("east", "side"), ("west", "side")]));
    frame.set([3, -3, 1], mossy);
    container(
        frame,
        random,
        [3, -2, 1],
        Some(dispenser("south")),
        &mut placed.traps[0],
    );
    frame.set([3, -2, 2], with(block::VINE, "north", "true"));

    // The second: across the short passage, in front of the main chest.
    frame.set([7, -3, 1], hook("south"));
    frame.set([7, -3, 5], hook("north"));
    frame.fill([7, -3, 2], [7, -3, 4], wire(["north", "south"]));
    frame.set([8, -3, 6], dust(&[("east", "side"), ("west", "side")]));
    frame.set([9, -3, 6], dust(&[("north", "side"), ("west", "side")]));
    frame.set([9, -3, 5], dust(&[("north", "up"), ("south", "side")]));
    frame.set([9, -3, 4], mossy);
    frame.set([9, -2, 4], along);
    container(
        frame,
        random,
        [9, -2, 3],
        Some(dispenser("west")),
        &mut placed.traps[1],
    );
    frame.set([8, -1, 3], with(block::VINE, "east", "true"));
    frame.set([8, -2, 3], with(block::VINE, "east", "true"));
    container(frame, random, [8, -3, 3], None, placed.main_chest);
    frame.set([9, -3, 2], mossy);
    frame.set([8, -3, 1], mossy);
    frame.set([4, -3, 5], mossy);
    frame.fill([5, -2, 5], [5, -1, 5], mossy);
    frame.set([6, -3, 5], mossy);
    frame.fill([7, -2, 5], [7, -1, 5], mossy);
    frame.set([8, -3, 5], mossy);
    stonework(frame, random, [9, -1, 1], [9, -1, 5]);

    // The hidden room: three levers, and pistons that pull the wall back.
    frame.fill([8, -3, 8], [10, -1, 10], air);
    frame.fill([8, -2, 11], [10, -2, 11], block::CHISELED_STONE_BRICKS);
    let lever = with(with(block::LEVER, "face", "wall"), "facing", "south");
    frame.fill([8, -2, 12], [10, -2, 12], lever);
    stonework(frame, random, [8, -3, 8], [8, -3, 10]);
    stonework(frame, random, [10, -3, 8], [10, -3, 10]);
    frame.set([10, -2, 9], mossy);
    frame.fill([8, -2, 9], [8, -2, 10], along);
    let every = ["north", "east", "south", "west"].map(|side| (side, "side"));
    frame.set([10, -1, 9], dust(&every));
    let piston = |facing: &str| with(block::STICKY_PISTON, "facing", facing);
    frame.set([9, -2, 8], piston("up"));
    frame.fill([10, -2, 8], [10, -1, 8], piston("west"));
    frame.set([10, -2, 10], with(block::REPEATER, "facing", "south"));
    container(frame, random, [9, -3, 10], None, placed.hidden_chest);
}
