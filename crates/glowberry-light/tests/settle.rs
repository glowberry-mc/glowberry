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

#[test]
fn prelit_chunks_match_fresh_light_including_pre_drain_edits() {
    let palette: Vec<BlockState> = PALETTE.iter().map(|s| state(s)).collect();
    let mut rng = Rng(0xD1B5_4A32_D192_ED03);
    let mut blocks = Vec::new();
    for x in -16..32 {
        for z in -16..32 {
            blocks.push((x, 0, z, state("stone")));
        }
    }
    for _ in 0..3000 {
        let (x, y, z) = (rng.next(48) - 16, rng.next(40) + 1, rng.next(48) - 16);
        blocks.push((x, y, z, palette[rng.next(palette.len() as u32) as usize]));
    }
    // Isolated torch in an upper section that will be removed before the first drain.
    blocks.push((8, 52, 8, state("torch")));

    let mut prelit = build(&blocks);
    let mut worker = glowberry_light::Relighter::new(prelit.height);
    for pos in prelit.order.clone() {
        let chunk = prelit.chunks.0.get_mut(&pos).unwrap();
        worker.prelight(chunk);
        assert!(!chunk.light.is_lit());
    }

    // Simulate finish_generated_shapes editing blocks right before drain().
    let mut final_blocks = blocks;
    let pre_edits = [
        (8, 52, 8, state("air")),
        (0, 20, 0, state("water")),
        (15, 25, 15, state("glowstone")),
        (16, 25, 15, state("stone")),
        (-1, 10, 5, state("oak_slab[type=top]")),
    ];
    for &(x, y, z, st) in &pre_edits {
        prelit.set_raw(x, y, z, st);
        prelit.engine.block_changed(x, y, z);
        final_blocks.push((x, y, z, st));
    }
    prelit.light_all();

    let mut fresh = build(&final_blocks);
    fresh.light_all();

    assert_same_light(&prelit, &fresh);
}

fn assert_same_light(prelit: &World, fresh: &World) {
    for &(cx, cz) in &prelit.order {
        for y in -16..80 {
            for z in cz * 16..cz * 16 + 16 {
                for x in cx * 16..cx * 16 + 16 {
                    assert_eq!(
                        prelit.level(x, y, z),
                        fresh.level(x, y, z),
                        "(block, sky) at {x} {y} {z}"
                    );
                }
            }
        }
        let (ours, theirs) = (
            &prelit.chunks.0[&(cx, cz)].light,
            &fresh.chunks.0[&(cx, cz)].light,
        );
        assert!(ours.is_lit());
        for index in 0..prelit.height.light_sections() {
            assert_eq!(
                ours.is_stored(index),
                theirs.is_stored(index),
                "is_stored section {index} of ({cx}, {cz})"
            );
            for channel in glowberry_light::Channel::BOTH {
                assert_eq!(
                    ours.saved_layer(channel, index).map(|l| l.to_nibbles()),
                    theirs.saved_layer(channel, index).map(|l| l.to_nibbles()),
                    "saved_layer {channel:?} section {index} of ({cx}, {cz})"
                );
            }
        }
    }
}

#[test]
fn prelit_seams_survive_reload_and_neighbour_edits_on_every_face() {
    use glowberry_light::{Channel, ChunkLight, Relighter};

    // One isolated source makes a sparse layer. A grid of emitters in
    // another section mixes every cube, leaving the full nibble array.
    let mut blocks = vec![(2, 2, 2, state("torch"))];
    for x in (0..16).step_by(4) {
        for z in (0..16).step_by(4) {
            for y in (16..32).step_by(4) {
                blocks.push((x, y, z, state("glowstone")));
            }
        }
    }
    let mut fresh = build(&blocks);
    fresh.light_all();
    let mut prelit = build(&blocks);
    let mut worker = Relighter::new(prelit.height);
    for chunk in prelit.chunks.0.values_mut() {
        worker.prelight(chunk);
    }
    prelit.light_all();
    assert_same_light(&prelit, &fresh);

    // Loading preserves saved layers even if the neighbours no longer
    // require them. Compare the two histories after the same round trip.
    let reload = |original: &World| {
        let mut reloaded = build(&blocks);
        for (&pos, chunk) in &mut reloaded.chunks.0 {
            let light = &original.chunks.0[&pos].light;
            let layers = |channel| {
                (0..prelit.height.light_sections())
                    .map(|i| {
                        light
                            .saved_layer(channel, i)
                            .map(|layer| layer.to_nibbles())
                    })
                    .collect()
            };
            chunk.light = ChunkLight::from_saved(
                prelit.height,
                true,
                layers(Channel::Sky),
                layers(Channel::Block),
            );
        }
        reloaded.light_all();
        reloaded
    };
    let mut reloaded = reload(&prelit);
    let mut reference = reload(&fresh);
    assert_same_light(&reloaded, &reference);
    for (x, z) in [(-1, 3), (16, 9), (4, -1), (11, 16)] {
        for world in [&mut reloaded, &mut reference, &mut prelit, &mut fresh] {
            world.edit(x, 52, z, state("torch"));
            world.edit(x, 33, z, state("stone"));
            world.run();
        }
        assert_same_light(&reloaded, &reference);
        assert_same_light(&prelit, &fresh);
    }
}
