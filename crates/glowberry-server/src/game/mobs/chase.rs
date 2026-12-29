use super::*;
use crate::game::entity_chunks::tests::{TestWorld, join_probe, load, open_game};
use glowberry_anvil::{
    Difficulty,
    gamerules::{RuleValue, find_rule},
};
use glowberry_data::block;

fn arena() -> (TestWorld, Game) {
    let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
    let mut game = open_game(&dir.0);
    game.world.set_difficulty(Difficulty::Normal);
    game.world.set_day_time(18_000);
    game.world.step_time_and_weather();
    for name in ["spawn_mobs", "advance_time"] {
        game.world
            .set_game_rule(find_rule(name).unwrap(), RuleValue::Bool(false));
    }
    load(&mut game, ChunkPos { x: 0, z: 0 });
    for x in 0..16 {
        for z in 0..16 {
            game.world.set_block(BlockPos::new(x, 99, z), block::STONE);
            for y in 100..107 {
                game.world.set_block(BlockPos::new(x, y, z), block::AIR);
            }
        }
    }
    join_probe(&mut game, [12.5, 100., 8.5]);
    (dir, game)
}

// Target acquisition, first step, first blow and the gap to the second blow.
fn chase(game: &mut Game, plot: &str, seed: u64, phase: i32) -> [i32; 4] {
    game.entities.remove_where(|_, _| true);
    let search = plot == "player";
    game.players[0].game_mode = if search {
        GameMode::Survival
    } else {
        GameMode::Spectator
    };
    let prey = (!search).then(|| {
        let kind = if plot == "iron_golem" {
            "minecraft:zombie"
        } else {
            "minecraft:villager"
        };
        let other = game
            .summon(
                kind,
                [12.5, 100., 8.5],
                Compound::new().with("NoAI", plot != "shove"),
            )
            .unwrap();
        let mob = game.entities.mob_mut(other);
        mob.set_attribute("minecraft:max_health", 100.);
        mob.health = 100.;
        mob.on_ground = true;
        mob.set_attribute("minecraft:movement_speed", 0.);
        other
    });
    let kind = match plot {
        "wolf" => "minecraft:wolf",
        "iron_golem" => "minecraft:iron_golem",
        _ => "minecraft:zombie",
    };
    if game.next_entity_id & 1 != phase {
        game.next_entity_id += 1;
    }
    let slot = game
        .summon(kind, [4.5, 100., 8.5], Compound::new())
        .unwrap();
    if let Some(other) = prey {
        let target = game.entities.mob(other);
        let (uuid, id) = (target.uuid.as_u128(), target.id);
        let mob = game.entities.mob_mut(slot);
        if plot == "wolf" {
            crate::entity::mob::set_anger(mob, Some(uuid), game.world.game_time() + 500);
        } else {
            mob.goal_target = id;
        }
    }
    game.rng = crate::rng::Rng::seeded(seed);
    let mut times = [-1; 4];
    for t in 1..=160 {
        let health = prey.map(|other| game.entities.mob(other).health);
        game.world.tick();
        game.tick_entities();
        let mob = game.entities.mob(slot);
        if times[0] < 0 && (!search || mob.goal_target != 0) {
            times[0] = t;
        }
        if times[1] < 0 && mob.pos[0] > 4.5001 {
            times[1] = t;
        }
        if let Some(other) = prey {
            let target = game.entities.mob(other);
            if plot != "shove" {
                assert_eq!(target.pos, [12.5, 100., 8.5]);
            }
            if target.health < health.unwrap() {
                if times[2] > 0 {
                    if plot == "shove" {
                        assert!(target.pos[0] > 12.5);
                    }
                    times[3] = t - times[2];
                    break;
                }
                times[2] = t;
                if plot == "recovery" {
                    game.entities
                        .mob_mut(slot)
                        .knockback([-1., 0.], 0.6, &mut game.rng);
                }
            }
        } else if times[0] > 0 && times[1] > 0 {
            break;
        }
    }
    times
}

#[test]
fn melee_checks_and_repeat_hits() {
    let (_dir, mut game) = arena();
    let [_, step, hit, gap] = chase(&mut game, "wolf", 4, 0);
    assert_eq!((step, gap), (22, 20));
    assert!(hit > step);
    let [_, step, hit, gap] = chase(&mut game, "iron_golem", 2, 0);
    assert_eq!((step, hit, gap), (22, 69, 20));
    assert_eq!(chase(&mut game, "zombie", 1, 1), [1, 21, 79, 20]);
    assert_eq!(chase(&mut game, "recovery", 0, 0), [1, 22, 80, 33]);
    assert_eq!(chase(&mut game, "shove", 0, 0)[3], 20);
    let [found, moved, ..] = chase(&mut game, "player", 0, 0);
    assert!(found < moved && found > 0);
    assert_eq!(moved, 22);
    game.world.shutdown();
}

#[test]
fn chases_match_vanilla() {
    let Ok(path) = std::env::var("GLOWBERRY_CHASE_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game) = arena();
    let mut wrong = Vec::new();
    for plot in [
        "wolf",
        "iron_golem",
        "zombie",
        "recovery",
        "shove",
        "player",
    ] {
        let mut ours = Vec::new();
        let mut theirs = Vec::new();
        for line in trace.lines() {
            let mut row = line.split_whitespace();
            if row.next() != Some("chase") || row.next() != Some(plot) {
                continue;
            }
            let seed = row.next().unwrap().parse().unwrap();
            let phase = row.next().unwrap().parse().unwrap();
            let [found, moved, first, second]: [i32; 4] =
                std::array::from_fn(|_| row.next().unwrap().parse().unwrap());
            let end = row.next().unwrap().parse::<f64>().unwrap();
            if plot == "shove" {
                assert!(end > 12.5);
            } else {
                assert_eq!(end, 12.5);
            }
            let times = chase(&mut game, plot, seed, phase);
            assert!(
                times[1] > 0 && (plot == "player" || times[3] > 0),
                "{line} {times:?}"
            );
            ours.push(times.map(f64::from));
            theirs.push(
                [
                    found,
                    moved,
                    first,
                    if second > 0 { second - first } else { -1 },
                ]
                .map(f64::from),
            );
        }
        assert_eq!(ours.len(), if plot == "player" { 512 } else { 64 });
        replay::compare(
            plot,
            ["target", "movement", "first hit", "repeat"],
            [ours, theirs],
            &mut wrong,
        );
    }
    game.world.shutdown();
    assert!(wrong.is_empty(), "{wrong:?}");
}

#[test]
fn a_pig_needs_company_to_resume_walking() {
    let (_dir, mut game) = arena();
    let start = [8.5, 100., 8.5];
    game.players[0].game_mode = GameMode::Spectator;
    game.rng = crate::rng::Rng::seeded(527);
    let slot = game
        .summon("minecraft:pig", start, Compound::new())
        .unwrap();
    game.entities.mob_mut(slot).on_ground = true;
    // No neighbouring block to choose until the first 100 turns have passed.
    for x in 0..16 {
        for z in 0..16 {
            if (x, z) != (8, 8) {
                game.world.set_block(BlockPos::new(x, 99, z), block::AIR);
            }
        }
    }
    for _ in 0..100 {
        game.tick_mob(slot, 11);
    }
    for x in 0..16 {
        for z in 0..16 {
            game.world.set_block(BlockPos::new(x, 99, z), block::STONE);
        }
    }
    for _ in 0..400 {
        game.tick_mob(slot, 11);
        assert_eq!(game.entities.mob(slot).pos, start);
    }
    game.players[0].game_mode = GameMode::Creative;
    game.players[0].position[0] = start[0] + 32.;
    game.tick_mob(slot, 11);
    assert!(game.entities.mob(slot).idle_ticks() >= 100);
    game.players[0].position[0] -= 1.;
    assert!((0..1600).any(|_| {
        game.tick_mob(slot, 11);
        game.entities.mob(slot).pos != start
    }));
    game.shutdown();
}

fn idle_control(game: &mut Game, fields: &[&str]) {
    use glowberry_data::ItemId;
    let start = [8.5, 100., 8.5];
    game.players[0].game_mode = GameMode::Spectator;
    game.entities.remove_where(|_, _| true);
    if let ["clock", kind, running, stopped] = *fields {
        let name = format!("minecraft:{kind}");
        let slot = game.summon(&name, start, Compound::new()).unwrap();
        if !game.entities.mob(slot).has_idle_clock() {
            return;
        }
        for (no_ai, expected) in [(false, running), (true, stopped)] {
            let mob = game.entities.mob_mut(slot);
            mob.set_idle_ticks(0);
            mob.no_ai = no_ai;
            for _ in 0..4 {
                game.tick_mob(slot, 11);
            }
            assert_eq!(
                game.entities.mob(slot).idle_ticks(),
                expected.parse::<u16>().unwrap(),
                "{fields:?}"
            );
        }
        return;
    }
    let kind = if fields[0] == "feed" {
        "minecraft:pig"
    } else {
        fields[1]
    };
    let nbt = Compound::new().with("PersistenceRequired", fields[0] == "persistent");
    let slot = game.summon(kind, start, nbt).unwrap();
    game.players[0].game_mode = GameMode::Creative;
    game.players[0].position[2] = start[2] + 33.;
    game.entities.mob_mut(slot).set_idle_ticks(150);
    match *fields {
        ["distance" | "persistent", _, distance, expected] => {
            game.players[0].position[2] = start[2] + distance.parse::<f64>().unwrap();
            game.tick_mob(slot, 11);
            // The probe reads just before the AI turn adds its count.
            assert_eq!(
                game.entities.mob(slot).idle_ticks(),
                expected.parse::<u16>().unwrap() + 1,
                "{fields:?}"
            );
        }
        ["feed", expected] => {
            assert!(game.feed_mob(
                0,
                slot,
                false,
                ItemId::from_name("minecraft:carrot").unwrap()
            ));
            assert_eq!(
                game.entities.mob(slot).idle_ticks(),
                expected.parse::<u16>().unwrap()
            );
        }
        ["hurt", _, expected] => {
            game.entities.mob_mut(slot).hurt(1., false).unwrap();
            assert_eq!(
                game.entities.mob(slot).idle_ticks(),
                expected.parse::<u16>().unwrap()
            );
        }
        ["saved", _, present] => {
            let tag = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
            assert_eq!(tag.contains("NoActionTime"), present == "true");
        }
        ["noon", _, expected] => {
            game.entities.mob_mut(slot).set_idle_ticks(0);
            for _ in 0..4 {
                game.tick_mob(slot, 0);
            }
            assert_eq!(
                game.entities.mob(slot).idle_ticks(),
                expected.parse::<u16>().unwrap(),
                "{fields:?}"
            );
        }
        _ => panic!("{fields:?}"),
    }
    game.players[0].position = [8.5, 100., 28.5];
}

#[test]
fn falling_chickens_keep_their_walk_and_despawn_clocks() {
    let (_dir, mut game) = arena();
    game.players[0].position = [8.5, 100., 48.5];
    game.players[0].game_mode = GameMode::Creative;
    for (jockey, initial) in [(false, 75), (true, 560)] {
        let tag = Compound::new().with("IsChickenJockey", jockey);
        let slot = game
            .summon("minecraft:chicken", [8.5, 103., 8.5], tag)
            .unwrap();
        game.entities.mob_mut(slot).set_idle_ticks(initial);
        for tick in 1..=35 {
            game.tick_mob(slot, 11);
            assert_eq!(game.entities.mob(slot).idle_ticks(), initial + tick);
        }
        assert!(game.entities.mob(slot).on_ground);
        game.entities.remove_where(|_, _| true);
    }
    game.shutdown();
}

pub(super) fn rate_matches(expected: usize, count: usize, moved: usize, repeats: usize) -> bool {
    // Four standard errors of the difference between independent runs.
    let p = (expected + moved) as f64 / (count + repeats) as f64;
    let error = (p * (1. - p) * (1. / repeats as f64 + 1. / count as f64)).sqrt();
    let difference = (moved as f64 / repeats as f64 - expected as f64 / count as f64).abs();
    difference <= 4. * error && (expected != 0 || moved == 0)
}

#[test]
fn idle_walks_match_vanilla_alone() {
    idle_walks("alone");
}

#[test]
fn idle_walks_match_vanilla_near() {
    idle_walks("near");
}

#[test]
fn idle_walks_match_vanilla_idle() {
    idle_walks("idle");
}

fn idle_walks(condition: &str) {
    let Some(path) = std::env::var_os("GLOWBERRY_IDLE_WALKS") else {
        return;
    };
    let (_dir, mut game) = arena();
    game.world
        .set_game_rule(find_rule("mob_griefing").unwrap(), RuleValue::Bool(false));
    game.world.tick_at(10_000);
    game.players[0].position = [8.5, 100., 28.5];
    for x in -1..=1 {
        for z in -1..=1 {
            load(&mut game, ChunkPos { x, z });
        }
    }
    let mut floor = 0;
    let mut differences = Vec::new();
    for (index, row) in std::fs::read_to_string(path).unwrap().lines().enumerate() {
        let fields: Vec<_> = row.split_whitespace().collect();
        let ["walk", kind, depth, mode, count, early, late] = fields[..] else {
            if condition == "alone" {
                idle_control(&mut game, &fields);
            }
            continue;
        };
        if mode != condition {
            continue;
        }
        let depth = depth.parse::<i32>().unwrap();
        if floor != depth {
            for x in -8..=24 {
                for z in -8..=24 {
                    for y in 100 - depth..100 - floor {
                        game.world.set_block(BlockPos::new(x, y, z), block::STONE);
                    }
                }
            }
            floor = depth;
        }
        game.players[0].game_mode = if mode == "near" {
            GameMode::Creative
        } else {
            GameMode::Spectator
        };
        let name = format!("minecraft:{kind}");
        let count = count.parse::<usize>().unwrap();
        let early = early.parse::<usize>().unwrap();
        let expected = early + late.parse::<usize>().unwrap();
        // A stopped clock is deterministic. Sample more when comparing two rates.
        let repeats = if expected == 0 {
            8
        } else if kind == "creaking" {
            // A small sample can miss the second rest before tick 100.
            count * 2
        } else {
            count / 2
        };
        let mut moved = 0;
        let mut quick = 0;
        game.rng = crate::rng::Rng::seeded(527 + index as u64);
        for _ in 0..repeats {
            game.entities.remove_where(|_, _| true);
            let slot = game
                .summon_command(
                    &name,
                    [8.5, 100., 8.5],
                    // The probe creates a standing mob without spawn finalisation.
                    Some(if matches!(kind, "camel" | "camel_husk") {
                        Compound::new().with("LastPoseTick", 0i64)
                    } else {
                        Compound::new()
                    }),
                )
                .unwrap();
            let mob = game.entities.mob_mut(slot);
            mob.on_ground = true;
            if mode == "idle" && mob.has_idle_clock() {
                mob.set_idle_ticks(100);
            }
            for tick in 1..=400 {
                game.world.tick_at(game.world.game_time() + 1);
                game.tick_mob(slot, 11);
                let mob = game.entities.mob(slot);
                if (mob.pos[0] - 8.5).hypot(mob.pos[2] - 8.5) > 0.01 {
                    moved += 1usize;
                    quick += usize::from(tick <= 100);
                    break;
                }
                if mob.death_ticks >= 20 {
                    break;
                }
            }
        }
        let result = format!("{row} got {quick} early, {moved}/{repeats} total");
        eprintln!("{result}");
        if !rate_matches(expected, count, moved, repeats)
            || (repeats >= 96 && !rate_matches(early, count, quick, repeats))
        {
            differences.push(result);
        }
    }
    game.shutdown();
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn walk_surfaces_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_WALK_SURFACES") else {
        return;
    };
    let (_dir, mut game) = arena();
    game.players[0].game_mode = GameMode::Spectator;
    game.players[0].position = [8.5, 100., 28.5];
    game.world
        .set_game_rule(find_rule("mob_griefing").unwrap(), RuleValue::Bool(false));
    for x in -1..=1 {
        for z in -1..=1 {
            load(&mut game, ChunkPos { x, z });
        }
    }
    let mut differences = Vec::new();
    for row in std::fs::read_to_string(path).unwrap().lines() {
        let fields: Vec<_> = row.split_whitespace().collect();
        let plot = fields[0];
        let day = plot == "pool";
        game.world.set_day_time(if day { 6000 } else { 18000 });
        game.world.step_time_and_weather();
        let mut start = [8.5, 100., 8.5];
        let kind = match plot {
            "room" => fields[1],
            "lava" => {
                start[0] = fields[1].parse::<f64>().unwrap() + 0.5;
                if start[0] >= 9. {
                    start[1] -= 0.5;
                }
                "strider"
            }
            "pool" => "drowned",
            _ => panic!("{row}"),
        };
        for x in -8..=24 {
            for z in -8..=24 {
                for y in 92..=102 {
                    let state = match y {
                        99 if plot == "lava" && x >= 9 => block::LAVA,
                        99 if day && x >= 12 => block::WATER,
                        ..=99 => block::STONE,
                        102 if plot == "room" && x <= 5 => block::STONE,
                        _ if plot == "room" && x == 11 && z % 2 == 0 => block::STONE,
                        _ => block::AIR,
                    };
                    game.world.set_block(BlockPos::new(x, y, z), state);
                }
            }
        }
        let name = format!("minecraft:{kind}");
        let mut results = [0; 2];
        let count = fields[2].parse().unwrap();
        game.rng = crate::rng::Rng::seeded(527);
        for _ in 0..count {
            game.entities.remove_where(|_, _| true);
            let slot = game
                .summon_command(&name, start, Some(Compound::new()))
                .unwrap();
            let mob = game.entities.mob_mut(slot);
            mob.on_ground = true;
            if day {
                mob.set_idle_ticks(fields[1].parse().unwrap());
            }
            for tick in 1..=if day { 120 } else { 400 } {
                game.world.tick_at(game.world.game_time() + 1);
                game.tick_mob(slot, if day { 0 } else { 11 });
                let mob = game.entities.mob(slot);
                let index = match plot {
                    "room" if (mob.pos[0] - 8.5).hypot(mob.pos[2] - 8.5) > 0.01 => 0,
                    "lava" if let Some(at) = mob.path_target() => usize::from(at.x >= 9),
                    "pool" if mob.pos[0] >= 12. => usize::from(tick > 34),
                    _ => continue,
                };
                results[index] += 1;
                break;
            }
        }
        eprintln!("{row} got {results:?}");
        for (field, moved) in fields[3..].iter().zip(results) {
            if !rate_matches(field.parse().unwrap(), count, moved, count) {
                differences.push(format!("{row} got {results:?}"));
                break;
            }
        }
    }
    game.shutdown();
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn walk_edges_match_vanilla() {
    use crate::game::commands;
    let Some(path) = std::env::var_os("GLOWBERRY_WALK_EDGES") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game) = arena();
    game.players[0].game_mode = GameMode::Spectator;
    for x in -1..=1 {
        for z in -1..=1 {
            load(&mut game, ChunkPos { x, z });
        }
    }
    let start = [8.5, 100., 8.5];
    let mut rides = 0;
    for row in trace.lines() {
        game.entities.remove_where(|_, _| true);
        let fields: Vec<_> = row.split_whitespace().collect();
        match fields[..] {
            ["floor", floor, count] => {
                commands::console(&mut game, &format!("fill -4 99 -4 20 99 20 {floor} strict"));
                let slot = game
                    .summon("minecraft:pig", start, Compound::new())
                    .unwrap();
                let chosen = (0..1024)
                    .filter(|seed| {
                        game.rng = crate::rng::Rng::seeded(seed * 100003);
                        game.stroll_place(slot, [10, 0]).is_some()
                    })
                    .count();
                assert_eq!(chosen, count.parse::<usize>().unwrap(), "{row}");
            }
            ["hit", mode, hit, lost, idle] => {
                commands::console(&mut game, "fill -4 99 -4 20 99 20 stone");
                let slot = game
                    .summon(
                        "minecraft:pig",
                        start,
                        Compound::new().with("Invulnerable", mode == "invulnerable"),
                    )
                    .unwrap();
                game.tick();
                if mode == "cooldown" {
                    game.damage_mob(slot, 2., "minecraft:generic", None, 0, false);
                }
                if mode == "absorbed" {
                    commands::console(&mut game, "effect give @e[type=pig] absorption 5");
                }
                let mob = game.entities.mob_mut(slot);
                mob.set_idle_ticks(120);
                let before = mob.health;
                let accepted = game.apply_mob_hit(
                    slot,
                    if mode == "zero" { 0. } else { 1. },
                    "minecraft:generic",
                    HitSource::melee(None),
                    0,
                    false,
                );
                let mob = game.entities.mob(slot);
                assert_eq!(accepted, hit == "true", "{row}");
                assert_eq!(before - mob.health, lost.parse::<f32>().unwrap(), "{row}");
                assert_eq!(mob.idle_ticks(), idle.parse::<u16>().unwrap(), "{row}");
            }
            ["ride", moved, riding, carried, after, near] => {
                let fox = game
                    .summon("minecraft:fox", start, Compound::new())
                    .unwrap();
                let rider = game
                    .summon("minecraft:chicken", start, Compound::new())
                    .unwrap();
                game.entities.mount(fox, rider);
                let seat = game.entities.mob(rider).pos;
                let aboard = |game: &Game| {
                    game.entities.links.vehicle(game.entities.mob(rider).id)
                        == Some(game.entities.mob(fox).id)
                };
                game.rng = crate::rng::Rng::seeded(rides * 100003);
                game.mob_eats(fox, &loot::farm_stack("chorus_fruit", 1));
                assert_eq!(
                    game.entities.mob(fox).pos != start,
                    moved == "true",
                    "{row}"
                );
                assert_eq!(aboard(&game), riding == "true", "{row}");
                assert_eq!(
                    game.entities.mob(rider).pos != seat,
                    carried == "true",
                    "{row}"
                );
                game.tick();
                assert_eq!(aboard(&game), after == "true", "{row}");
                assert_eq!(
                    distance_squared(game.entities.mob(fox).pos, game.entities.mob(rider).pos) < 4.,
                    near == "true",
                    "{row}"
                );
                rides += 1;
            }
            _ => panic!("{row}"),
        }
    }
    assert_eq!(rides, 32);
}

#[test]
fn creakings_can_rest_before_their_first_walk_and_after_a_chase() {
    let (_dir, mut game) = arena();
    for x in -1..=1 {
        for z in -1..=1 {
            load(&mut game, ChunkPos { x, z });
        }
    }
    for x in -8..=24 {
        for z in -8..=24 {
            for y in 92..100 {
                game.world.set_block(BlockPos::new(x, y, z), block::STONE);
            }
        }
    }
    game.rng = crate::rng::Rng::seeded(527);
    let mut first = [0; 2];
    game.players[0].game_mode = GameMode::Spectator;
    for _ in 0..384 {
        game.entities.remove_where(|_, _| true);
        let slot = game
            .summon("minecraft:creaking", [8.5, 100., 8.5], Compound::new())
            .unwrap();
        game.entities.mob_mut(slot).on_ground = true;
        for tick in 1..=34 {
            game.tick_mob(slot, 11);
            let mob = game.entities.mob(slot);
            if (mob.pos[0] - 8.5).hypot(mob.pos[2] - 8.5) > 0.01 {
                assert_eq!(tick, 4);
                first[mob.id as usize % 2] += 1;
                break;
            }
        }
    }
    assert!(first.into_iter().all(|n| n > 0));
    assert!(rate_matches(686, 1536, first.iter().sum(), 384));

    let mut soon = 0;
    game.players[0].position = [8.5, 100., 0.5];
    for _ in 0..384 {
        game.entities.remove_where(|_, _| true);
        game.players[0].game_mode = GameMode::Survival;
        game.players[0].yaw = 0.;
        let slot = game
            .summon("minecraft:creaking", [8.5, 100., 8.5], Compound::new())
            .unwrap();
        game.entities.mob_mut(slot).on_ground = true;
        for _ in 0..40 {
            game.tick_mob(slot, 11);
        }
        game.players[0].yaw = 180.;
        for _ in 0..10 {
            game.tick_mob(slot, 11);
        }
        assert!(game.entities.mob(slot).has_path());
        game.players[0].game_mode = GameMode::Spectator;
        for t in 1..=30 {
            game.tick_mob(slot, 11);
            if game.entities.mob(slot).has_path() {
                assert!(t >= 3);
                soon += 1;
                break;
            }
        }
    }
    eprintln!(
        "tick four by id parity {first:?}, walking within 30 turns of losing a target {soon}/384"
    );
    // In two groups of 384 chases, 140 and 161 chose a route within 30 turns.
    assert!(rate_matches(301, 768, soon, 384));
}
fn first_idle_paths(kind: &str) -> Vec<usize> {
    let (_dir, mut game) = arena();
    game.players[0].game_mode = GameMode::Spectator;
    let mut starts = Vec::new();
    for seed in 1..=24 {
        game.rng = crate::rng::Rng::seeded(seed);
        let slot = game
            .summon_command(kind, [8.5, 100., 8.5], Some(Compound::new()))
            .unwrap();
        game.entities.mob_mut(slot).on_ground = true;
        for tick in 1..=45 {
            game.world.tick();
            game.tick_entities();
            if game.entities.mob(slot).has_path() {
                starts.push(tick);
                break;
            }
        }
        game.entities.remove_where(|_, _| true);
    }
    game.shutdown();
    starts
}

#[test]
fn idle_goats_take_time_to_set_off() {
    let starts = first_idle_paths("minecraft:goat");
    assert!(
        starts.iter().all(|&t| t >= 6) && starts.iter().any(|&t| t > 10),
        "{starts:?}"
    );
}

#[test]
fn a_villager_without_a_bed_rests_between_walk_attempts() {
    let starts = first_idle_paths("minecraft:villager");
    assert!(
        starts.contains(&3)
            && starts.iter().any(|&t| t > 20)
            && starts.iter().all(|&t| !(6..=20).contains(&t)),
        "{starts:?}"
    );
}
