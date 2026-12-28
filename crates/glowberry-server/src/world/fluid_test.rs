use glowberry_block_updates::scheduled::TickStorage;
use std::{fmt::Write as _, fs, path::Path};

use glowberry_anvil::{RuleValue, gamerules::find_rule};
use glowberry_data::{BlockId, BlockState, ItemId, block, property::LEVEL};

use crate::block::{BlockWorld, Changes, Effect, Rules, flags, interactions::Bucket};

use super::{ChunkPos, Dimension, World, fluid, scheduled::Kind, storage};

use super::BlockPos;
use super::tests::scratch_world;

const LAYOUTS: &str = include_str!("../../../../tools/fluid-probe/layouts.txt");

#[test]
fn marked_lava_exposes_a_cave_vine_tip() {
    use glowberry_data::property::{AGE, BERRIES};

    scratch_world("vine-tip", |world| {
        let at = ChunkPos { x: 0, z: 0 };
        let chunk = world.chunks.or_empty(at);
        chunk.freeze_worldgen_heightmaps();
        for z in [4, 10] {
            for (x, y, z) in [
                (6, 199, z),
                (5, 200, z),
                (6, 200, z - 1),
                (6, 200, z + 1),
                (7, 202, z),
            ] {
                chunk.set_block(x, y, z, block::STONE);
            }
            let stem = block::CAVE_VINES_PLANT.with(BERRIES, z == 10).unwrap();
            chunk.set_block(7, 201, z, stem);
            chunk.set_block(7, 200, z, block::CAVE_VINES);
            chunk.set_block(6, 200, z, block::LAVA);
            let source = BlockPos::new(6, 200, z as i32);
            chunk
                .generation
                .as_mut()
                .unwrap()
                .post_processing
                .push(crate::block_entity::LocalPos::from_block(source).unwrap());
        }
        world.finish_generated_shapes(at);
        let trace =
            std::env::var_os("GLOWBERRY_VINE_TRACE").map(|path| fs::read_to_string(path).unwrap());
        for z in [4, 10] {
            let fluid = world.block(BlockPos::new(7, 200, z));
            let tip = world.block(BlockPos::new(7, 201, z));
            assert_eq!(fluid, block::LAVA.with(LEVEL, 2).unwrap());
            assert_eq!(tip.block(), block::CAVE_VINES.block());
            assert_eq!(tip.get(BERRIES), Some(z == 10));
            assert!(tip.get(AGE).unwrap() < 25);
            if let Some(trace) = &trace {
                let row = trace
                    .lines()
                    .find(|line| line.starts_with(&format!("{z} ")))
                    .unwrap();
                let mut ids = row
                    .split_whitespace()
                    .skip(1)
                    .map(|s| BlockState(s.parse().unwrap()));
                assert_eq!(ids.next(), Some(fluid));
                let recorded = ids.next().unwrap();
                // The two independent vanilla runs give different ages.
                let age = recorded.get(AGE).unwrap();
                assert!(age < 25);
                assert_eq!(tip.with(AGE, age), Some(recorded));
            }
        }
    });
}

#[test]
fn marked_water_flows_once_before_saving() {
    scratch_world("generation-fluid", |world| {
        let at = super::ChunkPos { x: 3, z: -112 };
        let chunk = world.chunks.or_empty(at);
        chunk.freeze_worldgen_heightmaps();
        // The marked source in seed 4 feeds just the open block to its south.
        for (x, y, z, state) in [
            (4, 55, 9, block::WATER),
            (4, 54, 9, block::STONE),
            (3, 55, 9, block::STONE),
            (5, 55, 9, block::STONE),
            (4, 55, 8, block::STONE),
            (3, 55, 10, block::STONE),
            (5, 55, 10, block::STONE),
            (4, 55, 11, block::STONE),
            (4, 54, 10, block::GRAVEL),
            (4, 53, 10, block::STONE),
        ] {
            chunk.set_block(x, y, z, state);
        }
        chunk
            .generation
            .as_mut()
            .unwrap()
            .post_processing
            .push(crate::block_entity::LocalPos::from_block(BlockPos::new(52, 55, -1783)).unwrap());

        world.finish_generated_shapes(at);
        let flowed = BlockPos::new(52, 55, -1782);
        assert_eq!(world.block(flowed), block::WATER.with(LEVEL, 1).unwrap());
        let saved = super::storage::save(at, &world.chunks[&at], world.time);
        // Water spreading over supported gravel still schedules a gravity check.
        let ticks = saved.extra.list("block_ticks").unwrap();
        assert_eq!(ticks.len(), 1);
        let tick = ticks[0].as_compound().unwrap();
        assert_eq!(tick.str("i"), Some("minecraft:gravel"));
        assert_eq!(tick.int("y"), Some(flowed.y - 1));
        assert_eq!(tick.int("t"), Some(2));
        assert!(
            saved
                .extra
                .list("fluid_ticks")
                .unwrap()
                .iter()
                .any(|entry| {
                    let tick = entry.as_compound().unwrap();
                    tick.int("x") == Some(flowed.x)
                        && tick.int("y") == Some(flowed.y)
                        && tick.int("z") == Some(flowed.z)
                        && tick.str("i") == Some("minecraft:water")
                        && tick.int("t") == Some(5)
                })
        );
    });
}

#[test]
fn generation_refreshes_marked_plants_and_snow() {
    use glowberry_data::property::{DOUBLE_BLOCK_HALF, TallHalf};

    scratch_world("generation-shapes", |world| {
        let at = super::ChunkPos { x: 32, z: -48 };
        let chunk = world.chunks.or_empty(at);
        chunk.freeze_worldgen_heightmaps();
        let upper = block::TALL_GRASS
            .with(DOUBLE_BLOCK_HALF, TallHalf::Upper)
            .unwrap();
        // The dandelion is the one left by a sand disk in seed 12345.
        for (x, y, z, state, refresh) in [
            (0, 62, 9, block::SAND, false),
            (0, 63, 9, block::DANDELION, true),
            (1, 62, 9, block::GRASS_BLOCK, false),
            (1, 63, 9, block::DANDELION, true),
            (2, 62, 9, block::SAND, false),
            (2, 63, 9, block::TALL_GRASS, true),
            (2, 64, 9, upper, true),
            (3, 64, 9, block::ICE, false),
            (3, 65, 9, block::SNOW, true),
            (4, 64, 9, block::PACKED_ICE, false),
            (4, 65, 9, block::SNOW, true),
            (5, 62, 9, block::SAND, false),
            (5, 63, 9, block::WILDFLOWERS, true),
            (6, 62, 9, block::GRAVEL, false),
            (6, 63, 9, block::FIREFLY_BUSH, true),
        ] {
            chunk.set_block(x, y, z, state);
            if refresh {
                let mark = crate::block_entity::LocalPos::from_block(BlockPos::new(
                    at.x * 16 + x as i32,
                    y,
                    at.z * 16 + z as i32,
                ))
                .unwrap();
                chunk
                    .generation
                    .as_mut()
                    .unwrap()
                    .post_processing
                    .push(mark);
            }
        }
        world.finish_generated_shapes(at);
        let chunk = &world.chunks[&at];
        assert_eq!(chunk.block(0, 63, 9), block::AIR);
        assert_eq!(chunk.block(1, 63, 9), block::DANDELION);
        assert_eq!(chunk.block(2, 63, 9), block::AIR);
        assert_eq!(chunk.block(2, 64, 9), block::AIR);
        assert_eq!(chunk.block(3, 65, 9), block::AIR);
        assert_eq!(chunk.block(4, 65, 9), block::SNOW);
        assert_eq!(chunk.block(5, 63, 9), block::AIR);
        assert_eq!(chunk.block(6, 63, 9), block::AIR);
    });
}

/// The 26.4 post-processing pass keeps supported mushrooms beside lava.
#[test]
fn generated_mushrooms_survive_next_to_lava() {
    scratch_world("generation-mushrooms", |world| {
        let at = super::ChunkPos { x: 0, z: 0 };
        let chunk = world.chunks.get_mut(&at).unwrap();
        chunk.freeze_worldgen_heightmaps();
        // A sealed tunnel, so the lava at its end is the only light.
        for x in 2..=8 {
            for y in 10..=12 {
                for z in 7..=9 {
                    chunk.set_block(x, y, z, block::STONE);
                }
            }
        }
        chunk.set_block(3, 11, 8, block::LAVA);
        chunk.set_block(4, 10, 8, block::MYCELIUM);
        for x in 4..=7 {
            chunk.set_block(x, 11, 8, block::RED_MUSHROOM);
            let mark = crate::block_entity::LocalPos::from_block(BlockPos::new(x as i32, 11, 8));
            let proto = chunk.generation.as_mut().unwrap();
            proto.post_processing.push(mark.unwrap());
        }
        world.light.chunk_loaded(at.x, at.z);
        world.finish_generated_shapes(at);
        world.light.drain(&mut super::Loaded(&mut world.chunks));

        let chunk = &world.chunks[&at];
        // Light 14 on mycelium, then 13, 12 and 11 on stone.
        assert_eq!(chunk.block(4, 11, 8), block::RED_MUSHROOM);
        assert_eq!(chunk.block(5, 11, 8), block::RED_MUSHROOM);
        assert_eq!(chunk.block(6, 11, 8), block::RED_MUSHROOM);
        assert_eq!(chunk.block(7, 11, 8), block::RED_MUSHROOM);
    });
}

#[test]
fn generation_visits_each_mark_above_magma_in_turn() {
    scratch_world("generation-bubbles", |world| {
        let at = ChunkPos { x: 0, z: 0 };
        let chunk = world.chunks.get_mut(&at).unwrap();
        chunk.freeze_worldgen_heightmaps();
        for (x, visits) in [(3, 0), (7, 1), (11, 2)] {
            chunk.set_block(x, 44, 5, block::MAGMA_BLOCK);
            chunk.set_block(x, 45, 5, block::WATER);
            chunk.set_block(x, 46, 5, block::WATER);
            for (dx, z) in [(x - 1, 5), (x + 1, 5), (x, 4), (x, 6)] {
                chunk.set_block(dx, 45, z, block::STONE);
            }
            let pos = BlockPos::new(x as i32, 45, 5);
            let mark = crate::block_entity::LocalPos::from_block(pos).unwrap();
            let marks = &mut chunk.generation.as_mut().unwrap().post_processing;
            marks.extend(std::iter::repeat_n(mark, visits));
        }

        world.finish_generated_shapes(at);
        let chunk = &world.chunks[&at];
        assert_eq!(chunk.block(3, 45, 5), block::WATER);
        for x in [7, 11] {
            assert_eq!(chunk.block(x, 46, 5).block(), block::BUBBLE_COLUMN.block());
        }
        let saved = storage::save(at, chunk, world.time);
        let ticks = saved.extra.list("block_ticks").unwrap();
        assert_eq!(ticks.len(), 1);
        let tick = ticks[0].as_compound().unwrap();
        assert_eq!(tick.str("i"), Some("minecraft:bubble_column"));
        assert_eq!(tick.int("x"), Some(11));
        assert_eq!(tick.int("y"), Some(45));
        assert_eq!(tick.int("t"), Some(5));
    });
}

#[test]
fn generation_refreshes_seagrass_over_magma() {
    scratch_world("generation-seagrass", |world| {
        let at = super::ChunkPos { x: 8, z: 7 };
        let chunk = world.chunks.or_empty(at);
        chunk.freeze_worldgen_heightmaps();
        // Seed 1 grows seagrass across the chunk edge before magma replaces the gravel.
        chunk.set_block(0, 31, 4, block::MAGMA_BLOCK);
        chunk.set_block(0, 32, 4, block::SEAGRASS);
        chunk.set_block(0, 33, 4, block::WATER);
        let pos = BlockPos::new(128, 32, 116);
        let mark = crate::block_entity::LocalPos::from_block(pos).unwrap();
        chunk
            .generation
            .as_mut()
            .unwrap()
            .post_processing
            .push(mark);

        world.finish_generated_shapes(at);
        assert_eq!(world.block(pos), block::WATER);
        let saved = super::storage::save(at, &world.chunks[&at], world.time);
        let ticks = saved.extra.list("block_ticks").unwrap();
        assert!(ticks.iter().any(|entry| {
            let tick = entry.as_compound().unwrap();
            tick.str("i") == Some("minecraft:water")
                && tick.int("x") == Some(pos.x)
                && tick.int("y") == Some(pos.y)
                && tick.int("z") == Some(pos.z)
                && tick.int("t") == Some(20)
        }));
    });
}

#[test]
fn generated_water_falls_into_deep_lava() {
    scratch_world("generation-water-over-lava", |world| {
        let at = super::ChunkPos { x: 5, z: -8 };
        let chunk = world.chunks.or_empty(at);
        chunk.freeze_worldgen_heightmaps();
        // Vanilla's direct fluid tick replaces a lava source but keeps level 7.
        for (x, lava) in [(11, block::LAVA), (14, block::LAVA.with(LEVEL, 7).unwrap())] {
            chunk.set_block(x, -54, 10, block::WATER);
            chunk.set_block(x, -55, 10, lava);
            chunk.set_block(x, -56, 10, block::STONE);
            for (sx, z) in [(x - 1, 10), (x + 1, 10), (x, 9), (x, 11)] {
                chunk.set_block(sx, -55, z, block::STONE);
                chunk.set_block(sx, -54, z, block::STONE);
            }
            let mark = crate::block_entity::LocalPos::from_block(BlockPos::new(
                at.x * 16 + x as i32,
                -54,
                at.z * 16 + 10,
            ))
            .unwrap();
            chunk
                .generation
                .as_mut()
                .unwrap()
                .post_processing
                .push(mark);
        }
        world.finish_generated_shapes(at);
        let chunk = &world.chunks[&at];
        assert_eq!(
            chunk.block(11, -55, 10),
            block::WATER.with(LEVEL, 8).unwrap()
        );
        assert_eq!(
            chunk.block(14, -55, 10),
            block::LAVA.with(LEVEL, 7).unwrap()
        );
    });
}

#[test]
fn generated_water_spreads_sideways_into_deep_lava() {
    scratch_world("generation-water-beside-lava", |world| {
        let at = super::ChunkPos { x: 0, z: 0 };
        let chunk = world.chunks.or_empty(at);
        chunk.freeze_worldgen_heightmaps();
        // A direct vanilla fluid tick lets water replace lava levels 0 to 4.
        for (z, lava) in [(4, block::LAVA), (8, block::LAVA.with(LEVEL, 5).unwrap())] {
            for x in 6..=10 {
                for side in z - 1..=z + 1 {
                    chunk.set_block(x, 63, side, block::STONE);
                    let state = match (x, side == z) {
                        (7, true) => block::WATER,
                        (8 | 9, true) => lava,
                        _ => block::STONE,
                    };
                    chunk.set_block(x, 64, side, state);
                }
            }
            let pos = BlockPos::new(7, 64, z as i32);
            let mark = crate::block_entity::LocalPos::from_block(pos).unwrap();
            chunk
                .generation
                .as_mut()
                .unwrap()
                .post_processing
                .push(mark);
        }
        // The shallow lava wins the slope search over the level outlet to the west.
        chunk.set_block(8, 63, 8, block::AIR);
        chunk.set_block(6, 64, 8, block::AIR);
        world.finish_generated_shapes(at);
        assert_eq!(
            world.block(BlockPos::new(8, 64, 4)),
            block::WATER.with(LEVEL, 1).unwrap()
        );
        assert_eq!(world.block(BlockPos::new(9, 64, 4)), block::OBSIDIAN);
        assert_eq!(
            world.block(BlockPos::new(8, 64, 8)),
            block::LAVA.with(LEVEL, 5).unwrap()
        );
        assert_eq!(world.block(BlockPos::new(6, 64, 8)), block::AIR);
    });
}

#[test]
fn generated_water_solidifies_lava_across_a_chunk_edge() {
    scratch_world("generation-lava-edge", |world| {
        let west = super::ChunkPos { x: 0, z: 0 };
        let east = super::ChunkPos { x: 1, z: 0 };
        for (at, columns, mark) in [(west, 15..=15, 15), (east, 0..=1, 1)] {
            let chunk = world.chunks.or_empty(at);
            chunk.freeze_worldgen_heightmaps();
            for x in columns {
                chunk.set_block(x, -54, 8, block::WATER);
                chunk.set_block(x, -55, 8, block::LAVA);
                chunk.set_block(x, -56, 8, block::STONE);
            }
            let pos = BlockPos::new(at.x * 16 + mark, -54, 8);
            let local = crate::block_entity::LocalPos::from_block(pos).unwrap();
            chunk
                .generation
                .as_mut()
                .unwrap()
                .post_processing
                .push(local);
        }

        // In the mangrove sample the first fall notifies the next lava block.
        // Its conversion then notifies lava further along the seam.
        world.finish_generated_shapes(west);
        world.finish_generated_shapes(east);
        assert_eq!(
            world.block(BlockPos::new(15, -55, 8)),
            block::WATER.with(LEVEL, 8).unwrap()
        );
        for x in 16..=17 {
            assert_eq!(world.block(BlockPos::new(x, -55, 8)), block::OBSIDIAN);
        }
    });
}

#[test]
fn generated_water_looks_past_dry_dripstone_for_a_drop() {
    scratch_world("generation-water-slope", |world| {
        let at = super::ChunkPos { x: 43, z: -45 };
        let chunk = world.chunks.or_empty(at);
        chunk.freeze_worldgen_heightmaps();
        // At (699, 16, -706), north and east share a drop one turn away.
        for (x, y, z, state) in [
            (11, 16, 14, block::WATER),
            (11, 16, 15, block::WATER),
            (12, 16, 15, block::WATER),
            (10, 16, 14, block::STONE),
            (11, 15, 13, block::STONE),
            (11, 15, 14, block::STONE),
            (12, 15, 14, block::POINTED_DRIPSTONE),
        ] {
            chunk.set_block(x, y, z, state);
        }
        let origin = BlockPos::new(699, 16, -706);
        let local = crate::block_entity::LocalPos::from_block(origin).unwrap();
        chunk
            .generation
            .as_mut()
            .unwrap()
            .post_processing
            .push(local);

        world.finish_generated_shapes(at);
        assert_eq!(
            world.block(BlockPos::new(699, 16, -707)),
            block::WATER.with(LEVEL, 1).unwrap()
        );
    });
}

#[test]
fn generation_refreshes_an_unpaired_dripstone_tip() {
    scratch_world("generation-dripstone-tip", |world| {
        let at = super::ChunkPos { x: -47, z: 35 };
        let chunk = world.chunks.or_empty(at);
        chunk.freeze_worldgen_heightmaps();
        let merged =
            state("pointed_dripstone[thickness=tip_merge,vertical_direction=up,waterlogged=true]");
        chunk.set_block(6, 15, 13, block::DRIPSTONE_BLOCK);
        chunk.set_block(6, 16, 13, merged);
        chunk.set_block(6, 17, 13, block::WATER);
        chunk.set_block(6, 18, 13, block::WATER);
        chunk.set_block(6, 19, 13, block::GRAVEL);
        let pos = BlockPos::new(-746, 16, 573);
        chunk
            .generation
            .as_mut()
            .unwrap()
            .post_processing
            .push(crate::block_entity::LocalPos::from_block(pos).unwrap());

        world.finish_generated_shapes(at);
        assert_eq!(
            world.block(pos),
            merged.with_str("thickness", "tip").unwrap()
        );
    });
}

fn state(text: &str) -> BlockState {
    let (name, properties) = text.split_once('[').unwrap_or((text, ""));
    let mut state = BlockId::from_name(name).unwrap().default_state();
    for property in properties
        .trim_end_matches(']')
        .split(',')
        .filter(|s| !s.is_empty())
    {
        let (name, value) = property.split_once('=').unwrap();
        state = state.with_str(name, value).unwrap();
    }
    state
}

fn advance(world: &mut World, rules: &Rules, changes: &mut Changes) {
    world.time += 1;
    for (pos, id) in world.due_ticks(Kind::Block) {
        let state = world.block(pos);
        if state.block().0 == id {
            let mut level = BlockWorld::new(world, rules, changes);
            (rules.behaviour(state).scheduled_tick)(&mut level, pos, state);
            let effects = level.effects;
            schedule(world, effects);
        }
    }
    let due = world.due_ticks(Kind::Fluid);
    let flows = world.flows();
    let mut level = BlockWorld::new(world, rules, changes);
    for (pos, id) in due {
        fluid::tick(&mut level, pos, id, flows);
    }
    let effects = level.effects;
    schedule(world, effects);
}

fn schedule(world: &mut World, effects: Vec<Effect>) {
    for effect in effects {
        match effect {
            Effect::ScheduleTick { pos, block, delay } => {
                world.schedule_block_tick(pos, block, delay)
            }
            Effect::ScheduleFluid { pos, fluid, delay } => {
                world.schedule_tick(Kind::Fluid, pos, fluid.0, delay, 0)
            }
            _ => {}
        }
    }
}

#[test]
fn matches_vanilla_fluid_traces() {
    compare_trace("GLOWBERRY_FLUID_TRACE", LAYOUTS);
}

#[test]
fn matches_vanilla_block_support_trace() {
    compare_trace(
        "GLOWBERRY_BLOCK_SUPPORT_TRACE",
        include_str!("../../../../tools/block-support-probe/layouts.txt"),
    );
}

fn scratch_dimension(name: &str, dimension: Dimension, run: impl FnOnce(&mut World)) {
    scratch_world(name, |overworld| {
        if dimension == Dimension::Overworld {
            return run(overworld);
        }
        let mut world = overworld.open_dimension(dimension);
        overworld.hand_over(&mut world);
        for z in -1..=1 {
            for x in -1..=1 {
                world.add_test_chunk(ChunkPos { x, z }, 0);
            }
        }
        run(&mut world);
        world.hand_over(overworld);
    });
}

#[test]
fn saved_fluid_delays_resume_in_each_dimension() {
    for (dimension, lava_delay) in Dimension::ALL.into_iter().zip([30, 10, 30]) {
        scratch_dimension("fluid-reload", dimension, |world| {
            let at = ChunkPos { x: 0, z: 0 };
            let water = BlockPos::new(3, 80, 3);
            let lava = BlockPos::new(9, 80, 9);
            world.set_block(water, block::WATER);
            world.set_block(lava, block::LAVA);
            let saved = storage::save(at, &world.chunks[&at], world.time + 3);
            let mut chunk = storage::load(saved, dimension.height()).unwrap();
            world.time = 100;
            chunk.ticks.as_mut().unwrap().activate(world.time);
            world.chunks.insert(at, Box::new(chunk));
            for tick in 4..=lava_delay {
                world.time += 1;
                let due = world.due_ticks(Kind::Fluid);
                if tick == 5 {
                    assert_eq!(due, [(water, block::WATER.data().fluid.kind().0)]);
                } else if tick == lava_delay {
                    assert_eq!(due, [(lava, block::LAVA.data().fluid.kind().0)]);
                } else {
                    assert!(due.is_empty(), "{dimension:?} tick {tick}");
                }
            }
        });
    }
}

fn compare_trace(variable: &str, layouts: &str) {
    let Some(reference) = std::env::var_os(variable) else {
        return;
    };
    let reference = fs::read_to_string(reference).unwrap();
    let mut actual = String::new();
    let rules = Rules::vanilla();
    replay(
        &variable.to_lowercase(),
        Dimension::Overworld,
        layouts,
        "",
        &rules,
        &mut actual,
    );
    if variable == "GLOWBERRY_FLUID_TRACE" {
        let shared = include_str!("../../../../tools/fluid-probe/dimensions.txt");
        for dimension in Dimension::ALL {
            let name = dimension.id().strip_prefix("minecraft:").unwrap();
            replay(
                "dimension-fluids",
                dimension,
                shared,
                &format!("{name}/"),
                &rules,
                &mut actual,
            );
        }
    }
    if let Some(path) = std::env::var_os("GLOWBERRY_FLUID_ACTUAL") {
        fs::write(Path::new(&path), &actual).unwrap();
    }
    for (expected, actual) in reference.lines().zip(actual.lines()) {
        assert_eq!(actual, expected);
    }
    assert_eq!(actual.lines().count(), reference.lines().count());
}

fn replay(
    folder: &str,
    dimension: Dimension,
    layouts: &str,
    prefix: &str,
    rules: &Rules,
    actual: &mut String,
) {
    #[derive(Clone, Copy)]
    enum Edit {
        Place(BlockState),
        Pour(Bucket),
    }
    scratch_dimension(folder, dimension, |world| {
        // The probe builds outdoors. Scratch chunks start without sky light.
        world.light.chunk_loaded(0, 0);
        world.light.drain(&mut super::Loaded(&mut world.chunks));
        let mut changes = Changes::default();
        for case in layouts.split("case ").skip(1) {
            let mut lines = case.lines().filter(|line| {
                let line = line.trim();
                !line.is_empty() && !line.starts_with('#')
            });
            let header: Vec<_> = lines.next().unwrap().split_whitespace().collect();
            let name = header[0];
            let y: i32 = header[1].parse().unwrap();
            let ticks: i32 = header[2].parse().unwrap();
            let bottom: i32 = header[3].parse().unwrap();
            let top: i32 = header[4].parse().unwrap();
            for (key, value) in [
                ("water_source_conversion", header[5]),
                (
                    "lava_source_conversion",
                    header.get(6).copied().unwrap_or("false"),
                ),
            ] {
                world.set_game_rule(
                    find_rule(key).unwrap(),
                    RuleValue::Bool(value.parse().unwrap()),
                );
            }
            let edits: Vec<_> = lines
                .map(|row| {
                    let fields: Vec<_> = row.split_whitespace().collect();
                    let coords: Vec<i32> = fields[..fields.len() - 1]
                        .iter()
                        .map(|field| field.parse().unwrap())
                        .collect();
                    let name = fields.last().unwrap();
                    let edit = if name.ends_with("_bucket") {
                        Edit::Pour(
                            Bucket::from_item(
                                ItemId::from_name(name).unwrap(),
                                world.mob_registry(),
                            )
                            .unwrap(),
                        )
                    } else {
                        Edit::Place(state(name))
                    };
                    (coords, edit)
                })
                .collect();

            let mut previous = vec![0; 256 * (top - bottom + 1) as usize];
            for tick in 0..=ticks {
                for (edit, block) in &edits {
                    if edit[0] != tick {
                        continue;
                    }
                    let mut level = BlockWorld::new(world, rules, &mut changes);
                    let from = &edit[1..4];
                    let to = if edit.len() == 7 { &edit[4..] } else { from };
                    for z in from[2]..=to[2] {
                        for dy in from[1]..=to[1] {
                            for x in from[0]..=to[0] {
                                let pos = BlockPos::new(x, y + dy, z);
                                match *block {
                                    Edit::Place(state) => {
                                        level.set_block(pos, state, flags::DEFAULT);
                                    }
                                    Edit::Pour(bucket) => {
                                        crate::block::interactions::pour_at(
                                            &mut level, pos, bucket, None,
                                        )
                                        .unwrap();
                                    }
                                }
                            }
                        }
                    }
                    let effects = level.effects;
                    schedule(world, effects);
                }
                if tick != 0 {
                    advance(world, rules, &mut changes);
                }
                write!(actual, "{prefix}{name} {tick}").unwrap();
                let mut previous = previous.iter_mut();
                for dy in bottom..=top {
                    for z in 0..16 {
                        for x in 0..16 {
                            let id = world.block(BlockPos::new(x, y + dy, z)).id();
                            let last = previous.next().unwrap();
                            if id != *last {
                                write!(actual, " {x},{dy},{z}={id}").unwrap();
                                *last = id;
                            }
                        }
                    }
                }
                if !prefix.is_empty()
                    || name.starts_with("sponge_")
                    || name.starts_with("bucket_")
                    || name == "bubble_kelp"
                {
                    let at = super::ChunkPos { x: 0, z: 0 };
                    let mut extra = glowberry_nbt::Compound::new();
                    super::scheduled::ChunkTicks::save(
                        world.chunks[&at].ticks.as_deref(),
                        at,
                        world.time,
                        &mut extra,
                    );
                    for entry in extra.list("fluid_ticks").unwrap() {
                        let row = entry.as_compound().unwrap();
                        let dy = row.int("y").unwrap() - y;
                        if (bottom..=top).contains(&dy) {
                            let x = row.int("x").unwrap();
                            let z = row.int("z").unwrap();
                            let delay = row.int("t").unwrap();
                            write!(actual, " t={x},{dy},{z}:{delay}").unwrap();
                        }
                    }
                }
                actual.push('\n');
            }
        }
    });
}

#[test]
fn water_turns_down_a_hole_at_the_vanilla_tick() {
    scratch_world("fluid-hole", |world| {
        let mut changes = Changes::default();
        let rules = Rules::vanilla();
        for x in 0..16 {
            for z in 0..16 {
                world
                    .chunks
                    .get_mut(&super::ChunkPos { x: 0, z: 0 })
                    .unwrap()
                    .set_block(x, 0, z, block::STONE);
            }
        }
        let source = BlockPos::new(7, 1, 7);
        let hole = BlockPos::new(10, 0, 7);
        world.set_block(hole, block::AIR);
        world.set_block(source, block::WATER);
        for _ in 0..19 {
            advance(world, &rules, &mut changes);
        }
        assert_eq!(world.block(hole), block::AIR);
        assert_eq!(
            world.block(BlockPos::new(10, 1, 7)),
            block::WATER.with(LEVEL, 3).unwrap()
        );
        assert_eq!(world.block(BlockPos::new(7, 1, 8)), block::AIR);
        advance(world, &rules, &mut changes);
        assert_eq!(world.block(hole), block::WATER.with(LEVEL, 8).unwrap());
    });
}
