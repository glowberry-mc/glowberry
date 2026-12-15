//! Ordered replay of the block phase in tools/fire-probe.
use glowberry_block_updates::scheduled::TickStorage;
use std::{
    fmt::Write,
    path::Path,
    time::{Duration, Instant},
};

use glowberry_anvil::{Difficulty, RuleValue, gamerules::find_rule};
use glowberry_data::{
    BlockState, ItemId, SyncedRegistry, block,
    property::{Direction, WATERLOGGED},
};
use glowberry_protocol::packets::block::BlockPos;
use glowberry_protocol::{item::ItemStack, packets::play::GameMode};
use glowberry_terrain::random::Legacy;

use super::{
    Game,
    entity_chunks::tests::{TestWorld, join_probe, open_game},
    redstone::Present,
};
use crate::{
    block::{BlockWorld, Dispense, burning_at, flags},
    block_entity::{BlockEntityData, StorageBlockEntity, StorageKind},
    entity::{FIREBALLS, TNT},
    world::{Dimension, Traced, chunk::ChunkPos},
};

const P: BlockPos = BlockPos::new(15, 180, 8);

pub(super) fn plot(dim: Dimension, biome: &str, radius: i32) -> (TestWorld, Game) {
    let dir =
        TestWorld(std::env::temp_dir().join(format!("glowberry-fire-{}", uuid::Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    // A new player always joins the overworld. Move the observer into
    // the plot's dimension before installing its chunks.
    let observer = (radius >= 0).then(|| {
        join_probe(&mut game, [12.5, 180.5, 8.5]);
        game.players.pop().unwrap()
    });
    game.enter(dim);
    game.players.extend(observer);
    let id = SyncedRegistry::get("minecraft:worldgen/biome")
        .unwrap()
        .id_of(&format!("minecraft:{biome}"))
        .unwrap() as u16;
    for x in -1..=2 {
        for z in -1..=1 {
            game.world.add_test_chunk(ChunkPos { x, z }, id);
        }
    }
    game.world.tick();
    game.world.set_game_rule(
        find_rule("fire_spread_radius_around_player").unwrap(),
        RuleValue::Int(radius),
    );
    game.world.block_random = Legacy::new(42);
    (dir, game)
}

fn reload(dir: &Path) -> Game {
    let mut game = open_game(dir);
    // Loading a chunk activates its relative delays. Keep time still
    // until both halves of the house are back.
    let clock = game.world.game_time();
    let deadline = Instant::now() + Duration::from_secs(30);
    for x in -1..=2 {
        for z in -1..=1 {
            while game.world.chunk(ChunkPos { x, z }).is_none() {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(1));
                game.world.tick_at(clock);
            }
        }
    }
    assert_eq!(game.world.block(P).block(), block::FIRE.block());
    game
}

fn light(game: &mut Game, pos: BlockPos) {
    let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
    let state = burning_at(&level, pos).unwrap();
    level.set_block(pos, state, flags::DEFAULT);
    let effects = level.effects;
    game.apply_effects(effects);
}

pub(super) fn step(game: &mut Game, tick: i64, random_tick: Option<BlockPos>) {
    game.world.tick();
    game.world.block_random = Legacy::new(42 + tick * 100003);
    game.world.begin_block_ticks();
    let view = Present {
        players: &game.players,
        entities: &game.entities,
    };
    let mut level =
        BlockWorld::new(&mut game.world, &game.rules, &mut game.changes).with_entities(&view);
    assert!(level.run_block_ticks().is_none());
    if let Some(pos) = random_tick {
        let state = level.block(pos);
        assert!(state.data().takes_random_ticks());
        (level.behaviour(state).random_tick)(&mut level, pos, state, &mut game.rng);
    }
    let effects = level.effects;
    game.apply_effects(effects);
    game.tick_lightning();
    if !game.entities.is_empty() {
        let slot = game.entities.at(0);
        if slot.pool() == FIREBALLS && !game.entities.removed(slot) {
            game.tick_fireball(slot);
        }
    }
}

pub(super) fn drain(game: &mut Game, tick: i64, out: &mut String) {
    for change in game.world.trace.as_mut().unwrap().drain(..) {
        match change {
            Traced::Set(BlockPos { x, y, z }, state) => {
                writeln!(out, "{tick} set {x} {y} {z} {}", state.id()).unwrap()
            }
            Traced::Scheduled(BlockPos { x, y, z }, id, delay, priority) => {
                writeln!(out, "{tick} queue {x} {y} {z} {id} {delay} {priority}").unwrap()
            }
            _ => {}
        }
    }
    game.entities.remove_where(|entities, slot| {
        if slot.pool() != TNT {
            return false;
        }
        let tnt = entities.tnt(slot);
        let [x, y, z] = tnt.pos.map(|v| v.floor() as i32);
        writeln!(out, "{tick} tnt {x} {y} {z} {}", tnt.fuse).unwrap();
        true
    });
}

fn scatter(game: &mut Game, fields: &[&str]) {
    let samples = fields[1].parse::<u32>().unwrap();
    let mut totals = [0.0; 3];
    game.rng = crate::rng::Rng::seeded(42);
    for _ in 0..samples {
        let stack = ItemStack::new(ItemId::from_name("fire_charge").unwrap(), 1, None);
        game.dispense(
            BlockPos::new(15, 182, 8),
            Direction::Down,
            Dispense::Shoot(stack),
        );
        let [x, y, _] = game.entities.fireball(game.entities.at(0)).velocity;
        totals[0] += y;
        totals[1] += x * x;
        totals[2] += (y + 1.0).powi(2);
        game.entities.remove_where(|_, _| true);
    }
    let [mean, lateral, vertical] = totals.map(|sum| sum / f64::from(samples));
    for (value, expected) in [mean, lateral.sqrt(), vertical.sqrt()]
        .into_iter()
        .zip(&fields[2..])
    {
        assert!(
            (value - expected.parse::<f64>().unwrap()).abs() < 0.005,
            "{value} vs {expected}"
        );
    }
}

fn dispense(game: &mut Game, fields: &[&str]) {
    let pos = BlockPos::new(15, 182, 8);
    let state = game.world.block(pos);
    let mut storage = StorageBlockEntity::new(StorageKind::Dispenser);
    storage.items[0] = ItemStack::new(ItemId::from_name("fire_charge").unwrap(), 2, None);
    game.world
        .set_block_entity(pos, BlockEntityData::Storage(storage));
    let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
    (level.behaviour(state).scheduled_tick)(&mut level, pos, state);
    let effects = level.effects;
    game.apply_effects(effects);
    let storage = game.world.block_entity(pos).unwrap().as_storage().unwrap();
    assert_eq!(storage.items[0].count().to_string(), fields[1]);
    let ball = game.entities.fireball(game.entities.at(0));
    assert_eq!(
        ball.pos,
        [2, 3, 4].map(|i| fields[i].parse::<f64>().unwrap())
    );
}

fn replay(input: &str) -> (String, String) {
    let mut lines = input.lines();
    let header: Vec<_> = lines.next().unwrap().split_whitespace().collect();
    let dim = match header[1] {
        "the_nether" => Dimension::Nether,
        "the_end" => Dimension::End,
        "overworld" => Dimension::Overworld,
        _ => panic!("unknown dimension"),
    };
    let (dir, mut game) = plot(dim, header[4], header[5].parse().unwrap());
    let difficulty = [
        Difficulty::Peaceful,
        Difficulty::Easy,
        Difficulty::Normal,
        Difficulty::Hard,
    ][header[2].parse::<usize>().unwrap()];
    game.world.set_difficulty(difficulty);
    game.world.set_weather(0, 6000, header[3] == "true", false);
    for _ in 0..20 {
        game.world.step_time_and_weather();
    }
    let mut expected = String::new();
    let mut actual = String::new();
    for line in lines {
        let fields: Vec<_> = line.split_whitespace().collect();
        let pos = || {
            BlockPos::new(
                fields[1].parse().unwrap(),
                fields[2].parse().unwrap(),
                fields[3].parse().unwrap(),
            )
        };
        match fields[0] {
            "put" => {
                game.world
                    .set_block(pos(), BlockState(fields[4].parse().unwrap()));
            }
            "player" => {
                let player = &mut game.players[0];
                player.game_mode = match fields[1] {
                    "survival" => GameMode::Survival,
                    "creative" => GameMode::Creative,
                    "spectator" => GameMode::Spectator,
                    _ => unreachable!(),
                };
                player.position = [2, 3, 4].map(|i| fields[i].parse().unwrap());
                let view = Present {
                    players: &game.players,
                    entities: &game.entities,
                };
                let level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes)
                    .with_entities(&view);
                assert_eq!(level.can_spread_fire(P), fields[5] == "true", "{line}");
            }
            "scatter" => scatter(&mut game, &fields),
            "light" | "bolt" | "charge" | "dispense" => {
                game.world.trace = Some(Vec::new());
                match fields[0] {
                    "light" => light(&mut game, pos()),
                    "bolt" => {
                        game.strike([15.5, 180.0, 8.5], false, None);
                        game.bolts[0].random = Legacy::new(fields[1].parse().unwrap());
                        game.tick_lightning();
                    }
                    "dispense" => dispense(&mut game, &fields),
                    "charge" => {
                        game.launch_small_fireball((0, 0), [15.5, 182.5, 8.5], [0., -1., 0.]);
                    }
                    _ => unreachable!(),
                }
                drain(&mut game, 0, &mut actual);
                game.world.trace = None;
            }
            "run" | "lava" => {
                game.world.trace = Some(Vec::new());
                for tick in 1..=fields[1].parse().unwrap() {
                    step(&mut game, tick, (fields[0] == "lava").then_some(P));
                    drain(&mut game, tick, &mut actual);
                }
                game.world.trace = None;
            }
            "reload" => {
                game.save_and_flush();
                drop(game);
                game = reload(&dir.0);
            }
            "end" => {}
            _ => writeln!(expected, "{line}").unwrap(),
        }
    }
    (expected, actual)
}

#[test]
fn matches_vanilla_fire_trace() {
    let Some(path) = std::env::var_os("GLOWBERRY_FIRE_TRACE") else {
        return;
    };
    let input = std::fs::read_to_string(path).unwrap();
    assert!(input.ends_with("end\n") && input.contains("reload\n"));
    let mut failed = Vec::new();
    for case in input.split("plot ").skip(1) {
        let (expected, actual) = replay(case);
        if expected != actual {
            let i = expected
                .lines()
                .zip(actual.lines())
                .take_while(|(a, b)| a == b)
                .count();
            failed.push(format!(
                "{} event {i}: expected {:?}, got {:?}",
                case.lines().next().unwrap(),
                expected.lines().nth(i),
                actual.lines().nth(i)
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

#[test]
fn fire_waits_at_an_unloaded_border_and_spreads_when_it_opens() {
    let (_dir, mut game) = plot(Dimension::Overworld, "plains", -1);
    let edge = BlockPos::new(47, 180, 8);
    let across = BlockPos::new(48, 180, 8);
    let missing = ChunkPos::of_block(across);
    game.world
        .set_block(BlockPos::new(47, 179, 8), block::NETHERRACK);
    light(&mut game, edge);
    // A rising spark can reach air in the absent chunk beside this fuel.
    let lava = BlockPos::new(47, 180, 12);
    game.world.set_block(lava, block::LAVA);
    game.world
        .set_block(BlockPos::new(47, 181, 12), block::OAK_PLANKS);
    game.world.trace = Some(Vec::new());
    for tick in 1..134 {
        step(&mut game, tick, Some(lava));
        assert!(!game.world.is_loading(missing));
        assert!(game.world.loaded(missing).is_none());
    }
    assert!(game.world.has_block_tick(edge, block::FIRE.block()));
    assert!(
        game.world
            .trace
            .take()
            .unwrap()
            .iter()
            .all(|change| match change {
                Traced::Set(pos, _) | Traced::Scheduled(pos, ..) => pos.x < 48 && *pos != edge,
                _ => true,
            })
    );
    for z in -1..=1 {
        game.world.add_test_chunk(ChunkPos { x: 3, z }, 0);
    }
    game.world.set_block(across, block::WHITE_WOOL);
    // The held tick can consume wool across the boundary immediately.
    step(&mut game, 134, None);
    assert_ne!(game.world.block(across), block::WHITE_WOOL);
    assert_eq!(game.world.block(edge).block(), block::FIRE.block());
}

#[test]
fn fire_consumes_only_the_dry_slab() {
    let (_dir, mut game) = plot(Dimension::Overworld, "plains", -1);
    let wet = block::OAK_SLAB.with(WATERLOGGED, true).unwrap();
    let east = BlockPos::new(16, 180, 8);
    let west = BlockPos::new(14, 180, 8);
    game.world
        .set_block(BlockPos::new(15, 179, 8), block::NETHERRACK);
    game.world.set_block(east, wet);
    game.world.set_block(west, block::OAK_SLAB);
    light(&mut game, P);
    for tick in 1..=2000 {
        step(&mut game, tick, None);
    }
    assert_eq!(game.world.block(east), wet);
    assert_eq!(game.world.block(west), block::AIR);
}

#[test]
fn a_dead_player_does_not_keep_fire_spreading() {
    use crate::block::EntityView;
    let (_dir, mut game) = plot(Dimension::Overworld, "plains", 8);
    let near = |game: &Game| {
        Present {
            entities: &game.entities,
            players: &game.players,
        }
        .player_near(P, 8)
    };
    assert!(near(&game));
    game.players[0].vitals.health = 0.0;
    assert!(!near(&game));
}
