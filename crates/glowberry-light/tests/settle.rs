//! Light settled edit by edit must equal light worked out from scratch for
//! the same blocks. Vanilla's own fresh lighting is checked in `parity.rs`,
//! so this carries that parity over to any sequence of edits.

mod common;

use common::{World, state};
use glowberry_data::BlockState;
use glowberry_light::{Channel, ChunkLight};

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

fn reload(light: &ChunkLight) -> ChunkLight {
    let arrays = |channel| {
        (0..light.height().light_sections())
            .map(|i| {
                light
                    .saved_layer(channel, i)
                    .map(|layer| layer.to_nibbles())
            })
            .collect()
    };
    ChunkLight::from_saved(
        light.height(),
        true,
        arrays(Channel::Sky),
        arrays(Channel::Block),
    )
}

fn flat(world: &mut World) {
    world.chunk(0, 0);
    world.fill([0, 0, 0], [15, 0, 15], state("stone"));
}

fn tower(world: &mut World, height: i32) {
    world.chunk(1, 0);
    world.fill([24, 0, 8], [24, height, 8], state("stone"));
}

#[test]
fn open_sky_does_not_gain_layers_on_reload() {
    let mut world = World::new(0, 96);
    flat(&mut world);
    world.light_all();
    let light = &mut world.chunks.0.get_mut(&(0, 0)).unwrap().light;
    let sky = |light: &ChunkLight| light.saved_layer(Channel::Sky, 3).unwrap().to_nibbles();
    let saved = sky(light);
    *light = reload(light);
    world.light_all();
    let light = &world.chunks.0[&(0, 0)].light;
    assert!(light.is_stored(2));
    assert!(!light.is_stored(3));
    assert_eq!(sky(light), saved);
    assert_eq!(world.level(8, 40, 8).1, 15);
}

#[test]
fn reloaded_sky_matches_fresh_light_beside_towers() {
    let mut saved = World::new(0, 96);
    flat(&mut saved);
    saved.light_all();
    let mut rng = Rng(42);
    for height in std::iter::once(70).chain((0..12).map(|_| rng.next(96))) {
        let mut fresh = World::new(0, 96);
        flat(&mut fresh);
        tower(&mut fresh, height);
        fresh.light_all();
        for first in [None, Some(1), Some(0)] {
            let mut loaded = World::new(0, 96);
            for x in if first == Some(1) { [1, 0] } else { [0, 1] } {
                if x == 0 {
                    flat(&mut loaded);
                    let chunk = loaded.chunks.0.get_mut(&(0, 0)).unwrap();
                    chunk.light = reload(&saved.chunks.0[&(0, 0)].light);
                } else {
                    tower(&mut loaded, height);
                }
                loaded.engine.chunk_loaded(x, 0);
                if first == Some(x) {
                    loaded.run();
                }
            }
            loaded.run();
            for y in 0..96 {
                for x in 0..32 {
                    assert_eq!(
                        loaded.level(x, y, 8),
                        fresh.level(x, y, 8),
                        "height {height}, first {first:?}, ({x}, {y})"
                    );
                }
            }
            let light = &loaded.chunks.0[&(0, 0)].light;
            for i in 0..loaded.height.light_sections() {
                assert_eq!(
                    light.is_stored(i),
                    fresh.chunks.0[&(0, 0)].light.is_stored(i)
                );
            }
        }
    }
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
    // An out-of-bounds notification must not consume the column's first edit.
    prelit.engine.block_changed(8, 64, 8);
    let pre_edits = [
        (8, 52, 8, state("air")),
        (0, 20, 0, state("water")),
        (8, 46, 8, state("glowstone")),
        (15, 25, 15, state("glowstone")),
        (16, 25, 15, state("stone")),
        (16, 44, 15, state("oak_slab[type=bottom]")),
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
fn prelight_region_matches_fresh_3x3_including_corner_light() {
    let palette: Vec<BlockState> = PALETTE.iter().map(|s| state(s)).collect();
    let mut rng = Rng(0xA5A5_5A5A_1234_5678);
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
    // Roof over (0, 0), (0, -1) and (-1, 0) at y = 50, open sky only in diagonal (-1, -1)
    // so light must cross (-1, -1) -> (0, -1) -> (0, 0) to reach the centre corner.
    for x in -16..16 {
        for z in -16..16 {
            if !(x < 0 && z < 0) {
                blocks.push((x, 50, z, state("stone")));
            }
            for y in 42..50 {
                blocks.push((x, y, z, state("air")));
            }
        }
    }
    // Solid wall on (-1, 0)'s east face at y 42..50 so the only path into (0, 0) is via (0, -1).
    for y in 42..50 {
        for z in 0..16 {
            blocks.push((-1, y, z, state("stone")));
        }
    }

    let mut fresh = build(&blocks);
    fresh.light_all();
    assert!(
        fresh.level(0, 48, 0).1 >= 12,
        "corner sky light from diagonal (-1, -1) should reach (0, 48, 0)"
    );

    let mut staged = build(&blocks);
    let mut region_chunks: [Option<common::TestChunk>; 9] = std::array::from_fn(|i| {
        let cx = (i % 3) as i32 - 1;
        let cz = (i / 3) as i32 - 1;
        staged.chunks.0.remove(&(cx, cz))
    });
    let mut worker = glowberry_light::Relighter::new(staged.height);
    let no_borders: [Option<&glowberry_light::BorderFaces>; 9] = [None; 9];
    let sampled_full = {
        let mut refs: [Option<&mut common::TestChunk>; 9] =
            region_chunks.each_mut().map(Option::as_mut);
        worker
            .prelight_region(&mut refs, &no_borders, 1, None, |centre| {
                centre.light.clone()
            })
            .1
    };

    // Inside `sample_centre`, the centre matches the fully loaded 3x3.
    for y in -16..80 {
        for z in 0..16 {
            for x in 0..16 {
                assert_eq!(
                    (
                        sampled_full.level(glowberry_light::Channel::Block, x, y, z),
                        sampled_full.level(glowberry_light::Channel::Sky, x, y, z),
                    ),
                    fresh.level(x as i32, y, z as i32),
                    "sampled prelit centre (block, sky) at {x} {y} {z}"
                );
            }
        }
    }

    // After `prelight_region` returns, ALL nine chunks (including the centre)
    // must hold only their pure isolated prelight, never retaining cross-chunk light.
    let mut isolated_ref = build(&blocks);
    for (slot, (cx, cz)) in [(4, (0, 0)), (1, (0, -1))] {
        let mut isolated_only = isolated_ref.chunks.0.remove(&(cx, cz)).unwrap();
        worker.prelight(&mut isolated_only);
        let after = region_chunks[slot].as_ref().unwrap();
        assert!(after.light.is_prelit());
        assert!(!after.light.is_lit());
        for y in -16..80 {
            for z in 0..16 {
                for x in 0..16 {
                    for ch in glowberry_light::Channel::BOTH {
                        assert_eq!(
                            after.light.level(ch, x, y, z),
                            isolated_only.light.level(ch, x, y, z),
                            "chunk ({cx}, {cz}) retained cross-chunk {ch:?} light at {x} {y} {z}"
                        );
                    }
                }
            }
        }
    }

    // Thresholded surface sampling (min_level = 9, y_range = 46..=50) must match
    // fresh 3x3 for the `max(sky, block) > 8` predicate on every voxel in range.
    let sampled_surface = {
        let mut refs: [Option<&mut common::TestChunk>; 9] =
            region_chunks.each_mut().map(Option::as_mut);
        worker
            .prelight_region(&mut refs, &no_borders, 9, Some((46, 50)), |centre| {
                let mut out = Vec::new();
                for y in 46..=50 {
                    for z in 0..16 {
                        for x in 0..16 {
                            let sky = centre.light.level(glowberry_light::Channel::Sky, x, y, z);
                            let blk = centre.light.level(glowberry_light::Channel::Block, x, y, z);
                            out.push((x, y, z, sky.max(blk) > 8));
                        }
                    }
                }
                out
            })
            .1
    };
    for (x, y, z, got) in sampled_surface {
        let (blk, sky) = fresh.level(x as i32, y, z as i32);
        assert_eq!(
            got,
            sky.max(blk) > 8,
            "thresholded surface predicate at {x} {y} {z}"
        );
    }

    // Missing-diagonal case: (-1, -1) already left slots, leaving only its
    // BorderFaces snapshot. Corner sky light must still flow (-1,-1) -> (0,-1) -> (0,0).
    let mut with_border = build(&blocks);
    let mut diag = with_border.chunks.0.remove(&(-1, -1)).unwrap();
    worker.prelight(&mut diag);
    let diag_border = glowberry_light::BorderFaces::extract(&diag, with_border.height);
    let mut wire = Vec::new();
    diag_border.write(&mut wire);
    let mut slice = wire.as_slice();
    let decoded = glowberry_light::BorderFaces::read(with_border.height, &mut slice).unwrap();
    assert!(slice.is_empty());

    let mut region_without_diag: [Option<common::TestChunk>; 9] = std::array::from_fn(|i| {
        let cx = (i % 3) as i32 - 1;
        let cz = (i / 3) as i32 - 1;
        with_border.chunks.0.remove(&(cx, cz))
    });
    assert!(region_without_diag[0].is_none());
    let mut borders: [Option<&glowberry_light::BorderFaces>; 9] = [None; 9];
    borders[0] = Some(&decoded);
    let sampled_border = {
        let mut refs: [Option<&mut common::TestChunk>; 9] =
            region_without_diag.each_mut().map(Option::as_mut);
        worker
            .prelight_region(&mut refs, &borders, 1, None, |centre| centre.light.clone())
            .1
    };
    for y in -16..80 {
        for z in 0..16 {
            for x in 0..16 {
                assert_eq!(
                    sampled_border.level(glowberry_light::Channel::Sky, x, y, z),
                    fresh.level(x as i32, y, z as i32).1,
                    "border-seeded sampled sky at {x} {y} {z}"
                );
            }
        }
    }
}

#[test]
fn prelight_region_orphan_emitter_removal_matches_fresh() {
    // Diagonal (-1, -1) emits block light that reaches centre (0, 0) through (-1, 0),
    // then the emitter is removed at promotion (as with unsupported glow lichen).
    // Because `prelight_region` restores the centre to isolated prelight, final light
    // after draining all nine chunks matches a fresh relight with no orphaned glow.
    let mut blocks = Vec::new();
    for x in -16..32 {
        for z in -16..32 {
            blocks.push((x, 0, z, state("stone")));
            blocks.push((x, 20, z, state("stone")));
        }
    }
    blocks.push((-1, 10, -1, state("glowstone")));

    let mut staged = build(&blocks);
    let mut region_chunks: [Option<common::TestChunk>; 9] = std::array::from_fn(|i| {
        let cx = (i % 3) as i32 - 1;
        let cz = (i / 3) as i32 - 1;
        staged.chunks.0.remove(&(cx, cz))
    });
    let mut worker = glowberry_light::Relighter::new(staged.height);
    let no_borders: [Option<&glowberry_light::BorderFaces>; 9] = [None; 9];
    {
        let mut refs: [Option<&mut common::TestChunk>; 9] =
            region_chunks.each_mut().map(Option::as_mut);
        worker.prelight_region(&mut refs, &no_borders, 1, None, |_| ());
    }

    // Load centre first and drain, then promote diagonal with its emitter removed.
    let mut world = World::new(0, 64);
    for (i, chunk) in region_chunks.into_iter().enumerate() {
        let cx = (i % 3) as i32 - 1;
        let cz = (i / 3) as i32 - 1;
        world.chunks.0.insert((cx, cz), chunk.unwrap());
        world.order.push((cx, cz));
    }
    world.engine.chunk_loaded(0, 0);
    world.run();

    // Remove the glowstone at (-1, 10, -1) as promotion post-processing does.
    world.set_raw(-1, 10, -1, state("air"));
    world.engine.block_changed(-1, 10, -1);
    for &(cx, cz) in &world.order {
        if (cx, cz) != (0, 0) {
            world.engine.chunk_loaded(cx, cz);
        }
    }
    world.run();

    blocks.push((-1, 10, -1, state("air")));
    let mut fresh = build(&blocks);
    fresh.light_all();
    for &(cx, cz) in &world.order {
        for y in -16..80 {
            for z in cz * 16..cz * 16 + 16 {
                for x in cx * 16..cx * 16 + 16 {
                    assert_eq!(
                        world.level(x, y, z),
                        fresh.level(x, y, z),
                        "orphaned light at {x} {y} {z}"
                    );
                }
            }
        }
    }
}
