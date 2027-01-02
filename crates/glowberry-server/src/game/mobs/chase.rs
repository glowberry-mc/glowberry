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
            1,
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

/// Those that set off sooner or later than vanilla's, or less often, on a floor
/// this deep. That alone has a test apart.
const OUT_OF_STEP: [(&str, i32, &str); 8] = [
    ("armadillo", 1, "total"),
    ("breeze", 8, "early"),
    ("camel", 1, "early"),
    ("camel", 8, "early"),
    ("camel_husk", 1, "early"),
    ("camel_husk", 8, "early"),
    ("warden", 1, "early"),
    ("warden", 8, "early"),
];

#[test]
fn idle_walks_match_vanilla_out_of_step() {
    idle_walks("out of step");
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
        let out_of_step = condition == "out of step";
        let depth = depth.parse::<i32>().unwrap();
        let known = |what| OUT_OF_STEP.contains(&(kind, depth, what));
        if out_of_step && !known("early") && !known("total") || !out_of_step && mode != condition {
            continue;
        }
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
        } else if kind == "creaking" || out_of_step {
            // A small sample can miss the second rest before tick 100.
            count * 4
        } else {
            count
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
        // The limit is that of half the sample, which chance alone broke in one
        // run of 70. The whole sample stays inside it. A real difference should
        // always show, so those get no such room.
        let share = if out_of_step { 1 } else { 2 };
        for (what, vanilla, ours) in [("early", early, quick), ("total", expected, moved)] {
            let matches = if out_of_step == known(what) {
                what == "early" && repeats < 96
                    || rate_matches(vanilla, count, ours.div_ceil(share), repeats / share)
            } else {
                // However ours differ, a third of vanilla's share set off early
                // and three quarters of it in the end.
                let (least, of) = if what == "early" { (1, 3) } else { (3, 4) };
                out_of_step || ours * count * of >= vanilla * repeats * least
            };
            if !matches {
                differences.push(format!("{what}: {result}"));
            }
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

// The player looks away once the mob has settled on them. A weapon change
// is relative to the first step, so the random search cannot hide the wait.
fn search_player(game: &mut Game, plot: &str, seed: u64) -> [usize; 4] {
    game.entities.remove_where(|_, _| true);
    game.rng = crate::rng::Rng::seeded(seed);
    let player = &mut game.players[0];
    player.game_mode = GameMode::Survival;
    player.position[0] = if plot.ends_with("spider") { 7.5 } else { 12.5 };
    player.yaw = 90.;
    player.pitch = -7.;
    player.vitals = Default::default();
    let swap = plot.ends_with("swap");
    let kind = if swap { "skeleton" } else { plot };
    let slot = game
        .summon_command(
            &format!("minecraft:{kind}"),
            [4.5, 100., 8.5],
            Some(Compound::new()),
        )
        .unwrap();
    let mob = game.entities.mob_mut(slot);
    mob.on_ground = true;
    let equip = |mob: &mut Mob, item| {
        mob.hold(&loot::farm_stack(item, 1));
        mob.dressed();
    };
    if swap {
        equip(mob, "iron_sword");
    }
    let mut found = 0;
    let mut moved = 0;
    let mut jump = 0;
    let mut resumed = 0;
    for tick in 1..=100 {
        if found != 0 {
            game.players[0].yaw = 0.;
        }
        let sword_after = if plot == "swap" { 6 } else { 26 };
        if swap && moved != 0 {
            if tick == moved + 2 {
                equip(game.entities.mob_mut(slot), "bow");
            }
            if tick == moved + sword_after {
                equip(game.entities.mob_mut(slot), "iron_sword");
            }
        }
        game.world.tick();
        game.tick_entities();
        let mob = game.entities.mob(slot);
        if found == 0
            && mob.goal_target != 0
            && (plot != "enderman" || vanilla::enderman::target(mob) != 0)
        {
            found = tick;
        }
        if moved == 0 && mob.pos[0] > 4.5001 {
            moved = tick;
        }
        if jump == 0 && mob.pos[1] > 100.01 {
            jump = tick;
        }
        if !swap && found != 0 && moved != 0 {
            break;
        }
        if swap && moved != 0 && tick >= moved + sword_after && mob.goals.hostile().melee_ticks == 1
        {
            resumed = tick - moved;
            break;
        }
    }
    [found, moved, jump, resumed]
}

#[test]
fn melee_searches_wait_for_the_next_check() {
    let (_dir, mut game) = arena();
    let mut failures = Vec::new();
    for plot in [
        "wither_skeleton",
        "frostbite",
        "silverfish",
        "endermite",
        "ravager",
        "enderman",
        "drowned",
        "creeper",
    ] {
        let samples: Vec<_> = (1..=16)
            .map(|seed| search_player(&mut game, plot, seed))
            .collect();
        if samples
            .iter()
            .filter(|&&[found, moved, ..]| (2..20).contains(&found) && (21..=22).contains(&moved))
            .count()
            < 5
        {
            failures.push(format!("{plot} {samples:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    game.shutdown();
}

#[test]
fn a_spider_can_leap_between_melee_checks() {
    let (_dir, mut game) = arena();
    assert!((1..=16).any(|seed| {
        let [found, _, jump, _] = search_player(&mut game, "spider", seed);
        found > 1 && (found..20).contains(&jump)
    }));
    game.shutdown();
}

#[test]
fn changing_back_to_a_sword_keeps_the_original_check() {
    let (_dir, mut game) = arena();
    for plot in ["swap", "long_swap"] {
        let samples: Vec<_> = (1..=8)
            .map(|seed| search_player(&mut game, plot, seed))
            .collect();
        let expected = if plot == "swap" { 20 } else { 26 };
        assert!(
            samples
                .iter()
                .any(|&[_, moved, _, gap]| (21..=22).contains(&moved) && gap == expected),
            "{plot}: {samples:?}"
        );
    }
    game.shutdown();
}

#[test]
fn melee_waits_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_MELEE_WAITS") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game) = arena();
    game.world
        .set_game_rule(find_rule("mob_griefing").unwrap(), RuleValue::Bool(false));
    let mut plots = std::collections::BTreeMap::new();
    for row in trace.lines() {
        let fields: Vec<_> = row.split_whitespace().collect();
        let ["wait", plot, seed, found, moved, leap, _, _, resumed] = fields[..] else {
            assert!(row.starts_with("step "), "{row}");
            continue;
        };
        let [seed, found, moved, leap, resumed] =
            [seed, found, moved, leap, resumed].map(|s| s.parse::<usize>().unwrap());
        let samples = plots.entry(plot).or_insert_with(Vec::new);
        assert_eq!(samples.len(), seed);
        let actual = search_player(&mut game, plot, seed as u64);
        samples.push([[found, moved, leap, resumed.saturating_sub(moved)], actual]);
    }
    assert_eq!(plots.len(), 13);
    let mut differences = Vec::new();
    for (plot, samples) in plots {
        assert_eq!(samples.len(), 128);
        // Count the distinctive result of each plot. A stroll can happen
        // before the player is found, and either goal phase can run first.
        let [expected, actual] = [0, 1].map(|side| {
            samples
                .iter()
                .filter(|pair| {
                    let [found, moved, leap, gap] = pair[side];
                    match plot {
                        "swap" => (20..=21).contains(&gap),
                        "long_swap" => (26..=27).contains(&gap),
                        "spider" | "cave_spider" => (1..20).contains(&leap),
                        _ => found != 0 && (21..=22).contains(&moved),
                    }
                })
                .count()
        });
        let result = format!("{plot}: {actual} vs {expected} of {}", samples.len());
        eprintln!("{result}");
        if !rate_matches(expected, samples.len(), actual, samples.len()) {
            differences.push(result);
        }
    }
    game.shutdown();
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

fn step(game: &mut Game) {
    game.world.tick();
    game.tick_entities();
}

fn pending_check(game: &mut Game, kind: &str) -> Slot {
    game.entities.remove_where(|_, _| true);
    game.players[0].game_mode = GameMode::Survival;
    let slot = game
        .summon(kind, [4.5, 100., 8.5], Compound::new())
        .unwrap();
    let mob = game.entities.mob_mut(slot);
    mob.on_ground = true;
    let mut state = mob.goals.hostile();
    state.attack_cooldown = 14;
    mob.goals.set_hostile(state);
    slot
}

#[test]
fn raiders_keep_ticking_while_waiting_to_chase() {
    let (_dir, mut game) = arena();
    for kind in ["minecraft:ravager", "minecraft:vindicator"] {
        let slot = pending_check(&mut game, kind);
        let mob = game.entities.mob_mut(slot);
        mob.goal_target = game.players[0].entity_id;
        vanilla::illager::celebrate(mob, true);
        if kind == "minecraft:ravager" {
            mob.state[1] = 1;
        }
        step(&mut game);
        let mob = game.entities.mob(slot);
        if kind == "minecraft:ravager" {
            assert_eq!(&mob.state[1..3], &[0, 20]);
        }
        assert!(!vanilla::illager::celebrating(mob));
        assert_eq!(mob.goals.hostile().melee_ticks, 0);
    }
    game.shutdown();
}

fn close_melee_check(game: &mut Game, kind: &str) -> Slot {
    use crate::effects::{Effect, EffectId};
    use crate::game::effects::Living;

    let slot = pending_check(game, kind);
    // Keep the attacker in reach even if it strolls during the wait. Setting
    // base speed to zero would leave the angry enderman's speed bonus.
    let slowness = EffectId::named("minecraft:slowness").unwrap();
    game.add_effect(Living::Mob(slot), Effect::new(slowness, 20, 6, false));
    slot
}

#[test]
fn an_enderman_waits_to_chase_a_mite_then_hits_on_the_first_step() {
    let (_dir, mut game) = arena();
    let slot = close_melee_check(&mut game, "minecraft:enderman");
    game.players[0].game_mode = GameMode::Spectator;
    let mite = game
        .summon(
            "minecraft:endermite",
            [5.5, 100., 8.5],
            Compound::new().with("NoAI", true),
        )
        .unwrap();
    let id = game.entities.mob(mite).id;
    let mob = game.entities.mob_mut(slot);
    vanilla::enderman::set_target(mob, id);
    for _ in 1..14 {
        step(&mut game);
        assert_eq!(game.entities.mob(slot).goals.hostile().melee_ticks, 0);
        assert_eq!(game.entities.mob(mite).health, 8.);
    }
    step(&mut game);
    if game.entities.mob(slot).goals.hostile().melee_ticks == 0 {
        step(&mut game);
    }
    assert_eq!(game.entities.mob(slot).goals.hostile().melee_ticks, 1);
    assert!(game.entities.mob(mite).health < 8.);
    game.shutdown();
}

#[test]
fn close_frostbite_swaps_keep_the_melee_cooldown() {
    let (_dir, mut game) = arena();
    for (before, after) in [("ice_ball", "iron_sword"), ("iron_sword", "ice_ball")] {
        let slot = close_melee_check(&mut game, "minecraft:frostbite");
        game.players[0].position = [5.5, 100., 8.5];
        let mob = game.entities.mob_mut(slot);
        mob.goal_target = game.players[0].entity_id;
        mob.hold(&loot::farm_stack(before, 1));
        mob.dressed();
        for _ in 0..14 {
            step(&mut game);
        }
        if game.entities.mob(slot).goals.hostile().melee_ticks == 0 {
            step(&mut game);
        }
        let mob = game.entities.mob_mut(slot);
        assert_eq!(mob.goals.hostile().attack_cooldown, 30);
        mob.hold(&loot::farm_stack(after, 1));
        mob.dressed();
        step(&mut game);
        assert_eq!(game.entities.mob(slot).goals.hostile().attack_cooldown, 29);
    }
    game.shutdown();
}

#[test]
fn provocation_preserves_the_next_melee_check() {
    let (_dir, mut game) = arena();
    for kind in [
        "minecraft:spider",
        "minecraft:zombified_piglin",
        "minecraft:silverfish",
    ] {
        let slot = pending_check(&mut game, kind);
        let player = &game.players[0];
        let cause = Some((player.entity_id, player.position));
        assert!(game.damage_mob(slot, 1., "minecraft:player_attack", cause, 0, false));
        step(&mut game);
        let mob = game.entities.mob(slot);
        assert_eq!(mob.goal_target, game.players[0].entity_id, "{kind}");
        assert_eq!(mob.goals.hostile().attack_cooldown, 13, "{kind}");
    }
    game.shutdown();
}

#[test]
fn a_waiting_creeper_can_stroll() {
    let (_dir, mut game) = arena();
    assert!((1..=64).any(|seed| {
        game.rng = crate::rng::Rng::seeded(seed);
        let slot = pending_check(&mut game, "minecraft:creeper");
        game.entities.mob_mut(slot).goal_target = game.players[0].entity_id;
        (1..14).any(|_| {
            step(&mut game);
            game.entities.mob(slot).strolling()
        })
    }));
    game.shutdown();
}

#[test]
fn a_skeleton_can_flee_a_wolf_before_it_sinks() {
    let (_dir, mut game) = arena();
    game.summon(
        "minecraft:wolf",
        [4.5, 100., 8.5],
        Compound::new().with("NoAI", true),
    )
    .unwrap();
    let slot = game
        .summon("minecraft:skeleton", [7.5, 99.5, 8.5], Compound::new())
        .unwrap();
    for y in 96..100 {
        game.world.set_block(BlockPos::new(7, y, 8), block::WATER);
    }
    game.entities.mob_mut(slot).on_ground = false;
    game.rng = crate::rng::Rng::seeded(4);
    assert!((0..50).any(|_| {
        step(&mut game);
        let mob = game.entities.mob(slot);
        !mob.on_ground && mob.visiting().is_some()
    }));
    game.shutdown();
}

#[test]
fn silverfish_finish_only_strolls_started_before_retaliating() {
    let (_dir, mut game) = arena();
    game.world
        .set_game_rule(find_rule("mob_griefing").unwrap(), RuleValue::Bool(false));
    let mut walks = 0;
    for seed in 0..64 {
        game.rng = crate::rng::Rng::seeded(seed);
        let slot = pending_check(&mut game, "minecraft:silverfish");
        game.players[0].game_mode = GameMode::Spectator;
        for _ in 0..6 {
            step(&mut game);
        }
        let walking = game.entities.mob(slot).strolling();
        walks += usize::from(walking);
        game.players[0].game_mode = GameMode::Survival;
        let player = &game.players[0];
        let cause = Some((player.entity_id, player.position));
        assert!(game.damage_mob(slot, 1., "minecraft:player_attack", cause, 0, false));
        game.entities.mob_mut(slot).vel = [0.; 3];
        game.entities.mob_mut(slot).on_ground = true;
        for t in 7..=14 {
            step(&mut game);
            let mob = game.entities.mob(slot);
            if t == 7 && walking {
                assert!(mob.strolling(), "interrupted on seed {seed}");
            }
            assert!(
                walking || !mob.strolling(),
                "new stroll on seed {seed} tick {t}"
            );
        }
    }
    assert!(walks > 0 && walks < 64);
    game.shutdown();
}

#[test]
fn stroll_waits_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_STROLL_WAITS") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game) = arena();
    game.world
        .set_game_rule(find_rule("mob_griefing").unwrap(), RuleValue::Bool(false));
    let mut expected = [0; 2];
    let mut actual = [0; 2];
    let mut lines = trace.lines();
    for seed in 0..256 {
        game.entities.remove_where(|_, _| true);
        game.players[0].game_mode = GameMode::Spectator;
        game.rng = crate::rng::Rng::seeded(seed);
        let slot = game
            .summon("minecraft:silverfish", [4.5, 100., 8.5], Compound::new())
            .unwrap();
        game.entities.mob_mut(slot).on_ground = true;
        let mut previous = "-";
        let mut first = [0; 2];
        for t in 1..=22 {
            let row = lines.next().unwrap().split_whitespace().collect::<Vec<_>>();
            assert_eq!(row[0], "silverfish");
            assert_eq!(row[1].parse::<u64>().unwrap(), seed);
            assert_eq!(row[2].parse::<usize>().unwrap(), t);
            if t == 6 {
                expected[0] += usize::from(row[4] != "-");
            }
            if t == 7 {
                game.players[0].game_mode = GameMode::Survival;
                let player = &game.players[0];
                let cause = Some((player.entity_id, player.position));
                assert!(game.damage_mob(slot, 1., "minecraft:player_attack", cause, 0, false));
                game.entities.mob_mut(slot).vel = [0.; 3];
                game.entities.mob_mut(slot).on_ground = true;
            }
            if row[3] == "true" && t <= 20 {
                assert!(row[4] == "-" || row[4] == previous);
            }
            previous = row[4];
            step(&mut game);
            let mob = game.entities.mob(slot);
            if t == 6 {
                actual[0] += usize::from(mob.strolling());
            }
            for (when, x) in first.iter_mut().zip([row[5].parse().unwrap(), mob.pos[0]]) {
                if *when == 0 && x > 4.5001 {
                    *when = t;
                }
            }
        }
        expected[1] += usize::from(first[0] >= 21);
        actual[1] += usize::from(first[1] >= 21);
    }
    game.shutdown();
    eprintln!(
        "strolling before hit and moving on tick 21 or 22, vanilla {expected:?}, server {actual:?}"
    );
    for (a, b) in expected.into_iter().zip(actual) {
        assert!(rate_matches(a, 256, b, 256), "{a} vs {b}");
    }
}
