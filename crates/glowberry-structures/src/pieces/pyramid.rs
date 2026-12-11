//! Desert pyramids: a stepped sandstone pyramid between two towers, a
//! trapped treasure chamber under its floor and a buried room of sand to
//! one side with suspicious sand in it.
//!
//! All of it was read off `tools/structure-probe place` traces, with the
//! whole pyramid placed in one go so every write shows in order:
//!
//! - It settles on the lowest column under its box, sunk by up to two
//!   blocks. The draw for that is made in every chunk and used in the
//!   first.
//! - The level's own random decides one block of the buried room's
//!   stairwell and which blocks of its roof are sand, afresh in every
//!   chunk the pyramid is placed in.
//! - Suspicious sand is placed last, by randoms made from the world seed
//!   and a block: one in the room's roof, then five to seven of the room's
//!   83 blocks, shuffled. The rest of the room is filled with sand.

use glowberry_data::{BlockState, block};
use glowberry_features::{decoration::Heightmap, random::FeatureRandom};
use glowberry_nbt::Compound;
use glowberry_terrain::random::{Legacy, Rng};

use super::built::{Frame, with};
use crate::{
    World, shape,
    start::{Bounds, Built},
};

/// The share of the buried room's roof that is sandstone, not sand.
const ROOF_HOLDS: f32 = 0.33;

/// The lowest corner of the buried room's roof, which is five blocks
/// square, and of the room under it, which is three high.
const ROOF: [i32; 3] = [14, 0, 11];

/// The chests' places round the pressure plate, in the order they are
/// placed and remembered.
const CHESTS: [[i32; 3]; 4] = [[10, -11, 8], [12, -11, 10], [10, -11, 12], [8, -11, 10]];

/// A block's position as vanilla packs it into a long: what a suspicious
/// block's loot seed is.
fn packed([x, y, z]: [i32; 3]) -> i64 {
    ((i64::from(x) & 0x3ff_ffff) << 38)
        | ((i64::from(z) & 0x3ff_ffff) << 12)
        | (i64::from(y) & 0xfff)
}

fn stairs(facing: &str) -> BlockState {
    with(block::SANDSTONE_STAIRS, "facing", facing)
}

/// The pattern on each tower's two outer faces: three blocks across by
/// seven up, with `across` giving the block for a column 0 to 2 and a row.
fn tower_face<W: World>(frame: &mut Frame<'_, W>, at: impl Fn(i32, i32) -> [i32; 3]) {
    let (cut, orange, chiseled) = (
        block::CUT_SANDSTONE,
        block::ORANGE_TERRACOTTA,
        block::CHISELED_SANDSTONE,
    );
    let rows = [
        [cut, orange, cut],
        [cut, orange, cut],
        [orange, chiseled, orange],
        [cut, orange, cut],
        [orange, chiseled, orange],
        [orange, orange, orange],
        [cut, cut, cut],
    ];
    for (row, states) in rows.iter().enumerate() {
        for (column, &state) in states.iter().enumerate() {
            frame.set(at(column as i32, row as i32), state);
        }
    }
}

/// Places the part of a pyramid inside `clip`.
pub fn place<W: World>(
    world: &mut W,
    random: &mut FeatureRandom,
    clip: &Bounds,
    bounds: &mut Bounds,
    built: &mut Built,
    chests: &mut [bool; 4],
) {
    let sunk = random.below(3);
    if !built.settled() {
        let ground = (bounds.min[2]..=bounds.max[2])
            .flat_map(|z| (bounds.min[0]..=bounds.max[0]).map(move |x| (x, z)))
            .map(|(x, z)| world.height(Heightmap::MotionBlockingNoLeaves, x, z))
            .min()
            .expect("a box has columns");
        built.ground = Some(ground);
        *bounds = bounds.raised(ground - sunk - bounds.min[1]);
    }
    let seed = world.seed();
    let mut frame = Frame::new(world, clip, *bounds, built);
    let (sandstone, cut, chiseled, orange, air) = (
        block::SANDSTONE,
        block::CUT_SANDSTONE,
        block::CHISELED_SANDSTONE,
        block::ORANGE_TERRACOTTA,
        block::AIR,
    );

    // The base, the hollow steps above it and the columns under it.
    frame.fill([0, -4, 0], [20, 0, 20], sandstone);
    for step in 1..=9 {
        frame.fill([step, step, step], [20 - step, step, 20 - step], sandstone);
        frame.fill(
            [step + 1, step, step + 1],
            [19 - step, step, 19 - step],
            air,
        );
    }
    for x in 0..=20 {
        for z in 0..=20 {
            frame.support([x, -5, z], sandstone);
        }
    }

    // The two towers, each with a cap ringed by stairs.
    for x in [0, 16] {
        frame.hollow([x, 0, 0], [x + 4, 9, 4], sandstone, air);
        frame.fill([x + 1, 10, 1], [x + 3, 10, 3], sandstone);
        frame.set([x + 2, 10, 0], stairs("south"));
        frame.set([x + 2, 10, 4], stairs("north"));
        frame.set([x, 10, 2], stairs("east"));
        frame.set([x + 4, 10, 2], stairs("west"));
    }

    // The entrance and the passages from it to the towers.
    frame.hollow([8, 0, 0], [12, 4, 4], sandstone, air);
    frame.fill([9, 1, 0], [11, 3, 4], air);
    frame.fill([9, 1, 1], [9, 3, 1], cut);
    frame.fill([10, 3, 1], [11, 3, 1], cut);
    frame.fill([11, 1, 1], [11, 2, 1], cut);
    for x in [4, 12] {
        frame.hollow([x, 1, 1], [x + 4, 3, 3], sandstone, air);
        frame.fill([x, 1, 2], [x + 4, 2, 2], air);
    }

    // The hall: its ceiling with an opening, and four pillars.
    frame.fill([5, 4, 5], [15, 4, 15], sandstone);
    frame.fill([9, 4, 9], [11, 4, 11], air);
    for [x, z] in [[8, 8], [12, 8], [8, 12], [12, 12]] {
        frame.fill([x, 1, z], [x, 3, z], cut);
    }

    // The sides, with a window each onto the upper floor.
    frame.fill([1, 1, 5], [4, 4, 11], sandstone);
    frame.fill([16, 1, 5], [19, 4, 11], sandstone);
    frame.fill([6, 7, 9], [6, 7, 11], sandstone);
    frame.fill([14, 7, 9], [14, 7, 11], sandstone);
    frame.fill([5, 5, 9], [5, 7, 11], cut);
    frame.fill([15, 5, 9], [15, 7, 11], cut);
    frame.fill([5, 5, 10], [5, 6, 10], air);
    frame.set([6, 6, 10], air);
    frame.fill([15, 5, 10], [15, 6, 10], air);
    frame.set([14, 6, 10], air);

    // The way up from each tower.
    for x in [2, 18] {
        frame.fill([x, 4, 4], [x, 6, 4], air);
    }
    for x in [2, 18] {
        frame.set([x, 4, 5], stairs("south"));
        frame.set([x, 3, 4], stairs("south"));
    }
    frame.fill([1, 1, 3], [2, 2, 3], sandstone);
    frame.fill([18, 1, 3], [19, 2, 3], sandstone);
    frame.set([1, 1, 2], sandstone);
    frame.set([19, 1, 2], sandstone);
    frame.set([1, 2, 2], block::SANDSTONE_SLAB);
    frame.set([19, 2, 2], block::SANDSTONE_SLAB);
    frame.set([2, 1, 2], stairs("west"));
    frame.set([18, 1, 2], stairs("east"));

    // The aisles, lined with pillars.
    frame.fill([4, 3, 5], [4, 3, 17], sandstone);
    frame.fill([16, 3, 5], [16, 3, 17], sandstone);
    frame.fill([3, 1, 5], [4, 2, 16], air);
    frame.fill([15, 1, 5], [16, 2, 16], air);
    for z in (5..=17).step_by(2) {
        for x in [4, 16] {
            frame.set([x, 1, z], cut);
            frame.set([x, 2, z], chiseled);
        }
    }

    // The floor's pattern, round the block over the chamber.
    let floor = [
        [10, 7],
        [10, 8],
        [9, 9],
        [11, 9],
        [8, 10],
        [12, 10],
        [7, 10],
        [13, 10],
        [9, 11],
        [11, 11],
        [10, 12],
        [10, 13],
    ];
    for [x, z] in floor {
        frame.set([x, 0, z], orange);
    }
    frame.set([10, 0, 10], block::BLUE_TERRACOTTA);

    // The towers' faces: outwards, then to the front.
    for x in [0, 20] {
        tower_face(&mut frame, |column, row| [x, 2 + row, 1 + column]);
    }
    for x in [1, 17] {
        tower_face(&mut frame, |column, row| [x + column, 2 + row, 0]);
    }
    frame.fill([8, 4, 0], [12, 6, 0], cut);
    frame.set([8, 6, 0], air);
    frame.set([12, 6, 0], air);
    frame.set([9, 5, 0], orange);
    frame.set([10, 5, 0], chiseled);
    frame.set([11, 5, 0], orange);

    // The chamber under the floor: a shaft down to a pressure plate over
    // explosives, with a niche on each side.
    frame.fill([8, -14, 8], [12, -11, 12], cut);
    frame.fill([8, -10, 8], [12, -10, 12], chiseled);
    frame.fill([8, -9, 8], [12, -9, 12], cut);
    frame.fill([8, -8, 8], [12, -1, 12], sandstone);
    frame.fill([9, -11, 9], [11, -1, 11], air);
    frame.set([10, -11, 10], block::STONE_PRESSURE_PLATE);
    frame.fill([9, -13, 9], [11, -13, 11], block::TNT);
    for [x, z] in [[-1, 0], [1, 0], [0, -1], [0, 1]] {
        frame.fill(
            [10 + 2 * x, -11, 10 + 2 * z],
            [10 + 2 * x, -10, 10 + 2 * z],
            air,
        );
        frame.set([10 + 3 * x, -10, 10 + 3 * z], chiseled);
        frame.set([10 + 3 * x, -11, 10 + 3 * z], cut);
    }
    for (spot, placed) in CHESTS.into_iter().zip(chests.iter_mut()) {
        let at = frame.at(spot);
        if *placed || !frame.holds(spot) || frame.get(spot).block() == block::CHEST.block() {
            continue;
        }
        *placed = true;
        let chest = shape::face_chest(frame.world, at, block::CHEST);
        frame.set_unturned(spot, chest);
        let loot = Compound::new()
            .with("LootTable", "minecraft:chests/desert_pyramid")
            .with("LootTableSeed", random.next_i64());
        frame.world.set_block_entity(at, "minecraft:chest", loot);
    }

    // The buried room: a stairwell choked with sand, walls, a roof that is
    // part sand and a floor with a pattern of its own.
    for step in 0..3 {
        frame.set([13 + step, -1 - step, 17], stairs("west"));
    }
    let left = frame.world.random().next_bool();
    frame.fill([12, 0, 17], [16, 0, 17], block::SAND);
    frame.set([14, -1, 17], block::SAND);
    frame.set([15, -1, 17], if left { block::SAND } else { sandstone });
    frame.set([16, -1, 17], if left { sandstone } else { block::SAND });
    frame.set([15, -2, 17], block::SAND);
    frame.set([16, -2, 17], sandstone);
    frame.set([16, -3, 17], block::SAND);
    for (y, state) in [(-3, cut), (-2, chiseled), (-1, cut)] {
        frame.fill([13, y, 10], [13, y, 15], state);
        frame.fill([19, y, 10], [19, y, 15], state);
        frame.fill([13, y, 10], [19, y, 11], state);
        frame.fill([13, y, 16], [19, y, 16], state);
    }
    for x in 0..5 {
        for z in 0..5 {
            let holds = frame.world.random().next_float() < ROOF_HOLDS;
            let state = if holds { sandstone } else { block::SAND };
            frame.set([ROOF[0] + x, ROOF[1], ROOF[2] + z], state);
        }
    }
    frame.set([16, -4, 13], block::BLUE_TERRACOTTA);
    for [x, z] in [
        [1, 1],
        [1, -1],
        [-1, 1],
        [-1, -1],
        [2, 0],
        [-2, 0],
        [0, 2],
        [0, -2],
    ] {
        frame.set([16 + x, -4, 13 + z], orange);
    }
    for [x, z] in [[1, 0], [-1, 0], [0, 1], [0, -1]] {
        frame.set([16 + 3 * x, -4, 13 + 3 * z], orange);
    }
    for [x, z] in [[20, 13], [12, 13], [16, 9]] {
        frame.set([x, -3, z], cut);
        frame.set([x, -2, z], chiseled);
    }

    // Suspicious sand: one block of the room's roof, chosen by a random
    // made from the world seed and the roof's first block.
    let level = Legacy::new(seed).draw_position_seeder();
    let [x, y, z] = frame.at(ROOF);
    let mut roof = level.at(x, y, z);
    let (across, along) = (roof.next_int_below(5), roof.next_int_below(5));
    suspicious(&mut frame, [ROOF[0] + across, ROOF[1], ROOF[2] + along]);

    // Then a few of the room's blocks and its four doorways, in an order
    // shuffled by a random from the seed and the middle of the pyramid.
    let mut room: Vec<[i32; 3]> = Vec::with_capacity(83);
    for y in -3..=-1 {
        for x in 0..5 {
            for z in 0..5 {
                room.push([ROOF[0] + x, y, ROOF[2] + z]);
            }
        }
    }
    for [x, z] in [[13, 13], [19, 13], [16, 10], [16, 16]] {
        room.push([x, -3, z]);
        room.push([x, -2, z]);
    }
    // Sorted as the world has them: by height, then z, then x.
    room.sort_by_key(|&spot| {
        let [x, y, z] = frame.at(spot);
        (y, z, x)
    });
    let [x, y, z] = frame.centre();
    let mut order = level.at(x, y, z);
    for last in (1..room.len()).rev() {
        room.swap(last, order.next_int_below(last as i32 + 1) as usize);
    }
    let hidden = 5 + order.next_int_below(3) as usize;
    for (index, spot) in room.into_iter().enumerate() {
        if index < hidden {
            suspicious(&mut frame, spot);
        } else {
            frame.set(spot, block::SAND);
        }
    }
}

/// Suspicious sand holding the pyramid's archaeology loot.
fn suspicious<W: World>(frame: &mut Frame<'_, W>, spot: [i32; 3]) {
    if !frame.holds(spot) {
        return;
    }
    frame.set(spot, block::SUSPICIOUS_SAND);
    let at = frame.at(spot);
    let loot = Compound::new()
        .with("LootTable", "minecraft:archaeology/desert_pyramid")
        .with("LootTableSeed", packed(at));
    frame
        .world
        .set_block_entity(at, "minecraft:brushable_block", loot);
}
