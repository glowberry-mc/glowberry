//! Light settled edit by edit must equal light worked out from scratch for
//! the same blocks. Vanilla's own fresh lighting is checked in `parity.rs`,
//! so this carries that parity over to any sequence of edits.

mod common;

use common::{World, state};
use glowberry_data::BlockState;

/// xorshift64, so failures reproduce.
struct Rng(u64);

impl Rng {
    fn next(&mut self, below: u32) -> i32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % u64::from(below)) as i32
    }
}

const PALETTE: [&str; 14] = [
    "air",
    "air",
    "air",
    "stone",
    "glass",
    "oak_leaves",
    "water",
    "torch",
    "glowstone",
    "oak_slab[type=top]",
    "oak_slab[type=bottom]",
    "oak_stairs[facing=east,half=top]",
    "tinted_glass",
    "redstone_torch",
];

fn build(blocks: &[(i32, i32, i32, BlockState)]) -> World {
    let mut world = World::new(0, 64);
    world.chunks(-1..=1, -1..=1);
    for &(x, y, z, state) in blocks {
        world.set_raw(x, y, z, state);
    }
    world
}

#[test]
fn edits_settle_to_fresh_light() {
    let palette: Vec<BlockState> = PALETTE.iter().map(|s| state(s)).collect();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut blocks = Vec::new();
    for x in -16..32 {
        for z in -16..32 {
            blocks.push((x, 0, z, state("stone")));
        }
    }
    // A cave-ish layer and a roof with holes, so sky and block light meet.
    for _ in 0..3000 {
        let (x, y, z) = (rng.next(48) - 16, rng.next(40) + 1, rng.next(48) - 16);
        blocks.push((x, y, z, palette[rng.next(palette.len() as u32) as usize]));
    }
    let mut world = build(&blocks);
    world.light_all();

    for round in 0..25 {
        for _ in 0..rng.next(12) + 1 {
            // Edits cluster so some batches open and close the same spot.
            let (x, y, z) = (rng.next(24) - 4, rng.next(48) + 1, rng.next(24) - 4);
            let state = palette[rng.next(palette.len() as u32) as usize];
            world.edit(x, y, z, state);
            blocks.push((x, y, z, state));
        }
        world.run();

        let mut fresh = build(&blocks);
        fresh.light_all();
        for &(cx, cz) in &world.order {
            for y in -16..80 {
                for z in cz * 16..cz * 16 + 16 {
                    for x in cx * 16..cx * 16 + 16 {
                        assert_eq!(
                            world.level(x, y, z),
                            fresh.level(x, y, z),
                            "round {round}: (block, sky) at {x} {y} {z}"
                        );
                    }
                }
            }
            let (ours, theirs) = (
                &world.chunks.0[&(cx, cz)].light,
                &fresh.chunks.0[&(cx, cz)].light,
            );
            for index in 0..world.height.light_sections() {
                assert_eq!(
                    ours.is_stored(index),
                    theirs.is_stored(index),
                    "round {round}: section {index} of ({cx}, {cz})"
                );
            }
        }
    }
}

#[test]
fn arrivals_settle_to_the_same_light_in_separate_passes() {
    const POSITIONS: [(i32, i32); 3] = [(0, 0), (1, 0), (1, 1)];

    fn add(world: &mut World, (cx, cz): (i32, i32)) {
        world.chunk(cx, cz);
        let (x, z) = (cx * 16, cz * 16);
        world.fill([x, 0, z], [x + 15, 0, z + 15], state("stone"));
        if cx == 0 {
            world.set_raw(15, 10, 15, state("glowstone"));
            world.fill([x, 2, z], [x + 15, 4, z + 15], state("water"));
        } else {
            world.fill([x, 20, z], [x + 15, 20, z + 15], state("stone"));
        }
        world.engine.chunk_loaded(cx, cz);
    }

    let mut together = World::new(0, 32);
    for pos in POSITIONS {
        add(&mut together, pos);
    }
    together.run();
    // Both kinds of light reach the chunk around the corner.
    let (block, sky) = together.level(16, 10, 16);
    assert!(block > 0 && sky > 0);

    for order in [POSITIONS, [(1, 1), (1, 0), (0, 0)]] {
        let mut staggered = World::new(0, 32);
        for pos in order {
            add(&mut staggered, pos);
            staggered.run();
        }
        for (cx, cz) in POSITIONS {
            for y in -16..48 {
                for z in cz * 16..cz * 16 + 16 {
                    for x in cx * 16..cx * 16 + 16 {
                        assert_eq!(
                            staggered.level(x, y, z),
                            together.level(x, y, z),
                            "(block, sky) at {x} {y} {z} after loading {order:?}"
                        );
                    }
                }
            }
        }
    }
}
