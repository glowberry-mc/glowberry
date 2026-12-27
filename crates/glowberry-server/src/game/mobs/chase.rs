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
