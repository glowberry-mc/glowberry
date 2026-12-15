//! Cases from the natural probe that need the game clock or light engine.

use super::*;
use crate::{block::relative, world::scheduled::Kind};
use glowberry_block_updates::scheduled::TickStorage;

#[test]
fn matches_vanilla_natural_trace_in_world() {
    let Some(path) = std::env::var_os("GLOWBERRY_NATURAL_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let mut lines = trace.lines();
    assert_eq!(lines.next_back(), Some("end"), "incomplete natural trace");
    let (_dir, mut game) = farm();
    let base = relative(P, Direction::Down);
    edit(&mut game, base, block::STONE);
    let item = ItemStack::new(ItemId::from_name("sea_pickle").unwrap(), 1, None);
    for line in lines {
        let mut parts = line.split_whitespace();
        match parts.next() {
            Some("pickle") => {
                let [water, count, result, light] = std::array::from_fn(|_| parts.next().unwrap());
                let target = if count == "1" {
                    edit(&mut game, P, state(water));
                    base
                } else {
                    P
                };
                let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
                assert_eq!(
                    click(&mut level, target, &item),
                    UseResult::Placed(P),
                    "{line}"
                );
                let effects = level.effects;
                game.apply_effects(effects);
                game.world.tick();
                assert_eq!(game.world.block(P), state(result), "{line}");
                assert_eq!(
                    game.world.block_light(P),
                    light.parse::<u8>().unwrap(),
                    "{line}"
                );
            }
            Some("coral") => coral(&mut game, line),
            _ => {}
        }
    }
}

fn coral(game: &mut Game, line: &str) {
    let f: Vec<_> = line.split_whitespace().collect();
    let live = state(f[1]);
    let near = relative(P, Direction::South);
    let east = relative(P, Direction::East);
    game.world
        .set_block(relative(P, Direction::West), block::STONE);
    game.world
        .set_block(relative(near, Direction::Down), block::STONE);
    game.world.set_block(near, state(f[2]));
    let mut bounds = (i64::MAX, 0);
    for i in 0..512 {
        game.world.set_block(P, state(f[7]));
        edit(game, P, live);
        assert_eq!(
            game.world.has_block_tick(P, live.block()),
            f[3] == "true",
            "{line}"
        );
        edit(
            game,
            east,
            if i % 2 == 0 { block::STONE } else { block::AIR },
        );
        let mut delay = 0;
        // Isolate the block clock, as the probe does. No fluid ticks run.
        if game.world.has_block_tick(P, live.block()) {
            loop {
                delay += 1;
                assert!(delay <= 100, "{line}");
                game.world.tick();
                if game
                    .world
                    .due_ticks(Kind::Block)
                    .contains(&(P, live.block().0))
                {
                    break;
                }
            }
        }
        bounds = (bounds.0.min(delay), bounds.1.max(delay));
    }
    assert_eq!(
        bounds,
        (f[4].parse().unwrap(), f[5].parse().unwrap()),
        "{line}"
    );
    let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
    (level.behaviour(live).scheduled_tick)(&mut level, P, live);
    assert_eq!(level.block(P), state(f[6]), "{line}");
}

#[test]
fn amethyst_grows_across_a_loaded_chunk_edge_and_leaves_its_water() {
    use glowberry_data::property::WATERLOGGED;
    let (_dir, mut game) = farm();
    let source = BlockPos::new(31, 80, 8);
    let at = relative(source, Direction::East);
    edit(&mut game, source, block::BUDDING_AMETHYST);
    for face in crate::block::NEIGHBOUR_ORDER {
        if face != Direction::East {
            edit(&mut game, relative(source, face), block::STONE);
        }
    }
    let revision = game.world.block_revision();
    for _ in 0..256 {
        tick_plot(&mut game, source);
    }
    assert_eq!(game.world.block_revision(), revision);
    assert!(game.world.loaded(ChunkPos::of_block(at)).is_none());
    load(&mut game, ChunkPos::of_block(at));
    edit(&mut game, at, block::WATER);
    for target in [
        block::SMALL_AMETHYST_BUD,
        block::MEDIUM_AMETHYST_BUD,
        block::LARGE_AMETHYST_BUD,
        block::AMETHYST_CLUSTER,
    ] {
        for _ in 0..512 {
            tick_plot(&mut game, source);
            if game.world.block(at).block() == target.block() {
                break;
            }
        }
        let bud = game.world.block(at);
        assert_eq!(bud.block(), target.block());
        assert_eq!(bud.get(FACING), Some(Direction::East));
        assert_eq!(bud.get(WATERLOGGED), Some(true));
    }
    edit(&mut game, source, block::AIR);
    assert_eq!(game.world.block(at), block::WATER);
}

#[test]
fn chorus_waits_for_the_chunk_beyond_a_possible_branch() {
    let (_dir, mut game) = farm();
    game.enter(crate::world::Dimension::End);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    let east = ChunkPos { x: 1, z: 0 };
    // An age 4 flower dies if it cannot grow upwards. A younger one
    // can check the next chunk even from one block further in.
    let flowers = [
        (
            BlockPos::new(15, 80, 8),
            block::CHORUS_FLOWER.with(AGE, 4).unwrap(),
        ),
        (BlockPos::new(14, 80, 12), block::CHORUS_FLOWER),
    ];
    for (pos, flower) in flowers {
        edit(&mut game, relative(pos, Direction::Down), block::END_STONE);
        edit(&mut game, pos, flower);
        let revision = game.world.block_revision();
        tick_plot(&mut game, pos);
        assert_eq!(game.world.block(pos), flower);
        assert_eq!(game.world.block_revision(), revision);
    }
    assert!(game.world.loaded(east).is_none());

    load(&mut game, east);
    edit(&mut game, BlockPos::new(16, 81, 8), block::VOID_AIR);
    for (pos, flower) in flowers {
        tick_plot(&mut game, pos);
        assert_eq!(game.world.block(pos).block(), block::CHORUS_PLANT.block());
        assert_eq!(game.world.block(relative(pos, Direction::Up)), flower);
    }
}

#[test]
fn chorus_in_the_end_branches_and_finishes_with_dead_flowers() {
    let (_dir, mut game) = farm();
    game.enter(crate::world::Dimension::End);
    let chunk = ChunkPos::of_block(P);
    load(&mut game, chunk);
    edit(&mut game, relative(P, Direction::Down), block::END_STONE);
    edit(&mut game, P, block::CHORUS_FLOWER);
    for _ in 0..32 {
        game.random_tick_chunk(chunk, 16384);
    }
    assert_eq!(game.world.block(P).block(), block::CHORUS_PLANT.block());
    let mut flowers = 0;
    for y in P.y..P.y + 32 {
        for z in 0..16 {
            for x in 0..16 {
                let state = game.world.block(BlockPos::new(x, y, z));
                if state.block() == block::CHORUS_FLOWER.block() {
                    assert_eq!(state.get(AGE), Some(5));
                    flowers += 1;
                }
            }
        }
    }
    assert!(flowers > 1);
}

#[test]
fn losing_support_breaks_dry_coral_without_scheduling_death() {
    let (_dir, mut game) = farm();
    let below = relative(P, Direction::Down);
    let fan = block::FIRE_CORAL_FAN
        .with_str("waterlogged", "false")
        .unwrap();
    edit(&mut game, below, block::STONE);
    // Bypass the placement tick to isolate the support update.
    game.world.set_block(P, fan);
    edit(&mut game, below, block::AIR);
    assert_eq!(game.world.block(P), block::AIR);
    assert!(!game.world.has_block_tick(P, fan.block()));
}

#[test]
fn water_restored_before_the_due_tick_saves_coral() {
    let (_dir, mut game) = farm();
    let at = BlockPos::new(15, 80, 8);
    let wet = relative(at, Direction::East);
    edit(&mut game, relative(at, Direction::Down), block::STONE);
    let fan = block::FIRE_CORAL_FAN
        .with_str("waterlogged", "false")
        .unwrap();
    edit(&mut game, at, fan);
    assert!(game.world.has_block_tick(at, fan.block()));
    edit(&mut game, wet, block::WATER);
    game.world.tick_at(game.world.game_time() + 100);
    game.run_scheduled_ticks();
    assert_eq!(game.world.block(at), fan);
    assert!(!game.world.has_block_tick(at, fan.block()));
    edit(&mut game, wet, block::AIR);
    game.world.tick_at(game.world.game_time() + 100);
    game.run_scheduled_ticks();
    assert_eq!(
        game.world.block(at).block(),
        block::DEAD_FIRE_CORAL_FAN.block()
    );
}

#[test]
fn opposing_dripstone_tips_merge_only_after_the_water_is_removed() {
    use glowberry_data::property::{
        THICKNESS, Thickness, VERTICAL_DIRECTION, VerticalDirection, WATERLOGGED,
    };
    let (_dir, mut game) = farm();
    let lower = relative(P, Direction::Down);
    let up = block::POINTED_DRIPSTONE;
    let down = up
        .with(VERTICAL_DIRECTION, VerticalDirection::Down)
        .unwrap();
    edit(&mut game, TOP, block::DRIPSTONE_BLOCK);
    edit(&mut game, relative(TOP, Direction::Up), block::WATER);
    edit(&mut game, relative(lower, Direction::Down), block::STONE);
    edit(&mut game, P, down);
    let wet = up.with(WATERLOGGED, true).unwrap();
    edit(&mut game, lower, wet);
    for _ in 0..1024 {
        tick_plot(&mut game, P);
    }
    assert_eq!(game.world.block(P), down);
    assert_eq!(game.world.block(lower), wet);

    edit(&mut game, lower, up);
    assert_eq!(game.world.block(P), down);
    for _ in 0..1024 {
        tick_plot(&mut game, P);
        if game.world.block(P) != down {
            break;
        }
    }
    for at in [P, lower] {
        assert_eq!(
            game.world.block(at).get(THICKNESS),
            Some(Thickness::TipMerge)
        );
    }
}
