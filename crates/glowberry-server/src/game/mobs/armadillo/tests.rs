//! Replays the armadillo plots against recordings. When one first notices
//! somebody, how soon a burn makes it run and its peeks are vanilla's rolls.
//! Everything after them is compared tick by tick.

use super::*;
use crate::game::{
    mobs::{
        allay::tests::{Watch, parsed},
        replay::{Beliefs, Case, cases, differences, look_on, recorded, seen, staged},
    },
    trials::tests::canonical,
};

/// The shell, with what a client takes it for until told.
const SHOWN: [(&str, &str); 2] = [("9", "12.0"), ("18", "0")];
/// Stands for a burn that has yet to sink in.
const WAITS: u8 = 30;
const DANGER: &str = "minecraft:danger_detected_recently ";

/// Lines both sides should agree on. Calls and steps come at random and so
/// does the pitch of most of the others.
fn compared(line: String) -> Option<String> {
    let mut f = line.split(' ').collect::<Vec<_>>();
    let sound = f[0].contains("entity.armadillo.");
    match f[0] {
        "damage" => return Some(line),
        "status" => return (f[2] != "64").then_some(line),
        _ if !sound || ["ambient", "step"].iter().any(|own| f[0].ends_with(own)) => return None,
        _ => {}
    }
    let steady = ["land", "unroll_start", "brush"];
    if !steady.iter().any(|own| f[0].ends_with(own)) {
        f.pop();
    }
    Some(f.join(" "))
}

fn saved_line(nbt: &Compound) -> String {
    let keys = ["Age", "Health", "state"];
    let values = keys.map(|key| nbt.get(key).map_or("none".into(), canonical));
    let left = nbt.compound("Brain").and_then(|b| b.compound("memories"));
    let left = left.and_then(|m| m.get(DANGER.trim_end()));
    format!("{values:?} {}", left.map_or("none".into(), canonical))
}

/// Whether vanilla's spider got out of the armadillo's way. Ours has to set off
/// on a flight, since a stroll can take it as far.
fn fled(place: [f64; 3]) -> bool {
    distance_squared(place, [8.5, 160., 8.5]) > 36.
}

/// The first tick from `since` on that a recording has it notice somebody by
/// itself.
fn noticed(case: &Case, name: &str, since: i64) -> Option<i64> {
    let memory = format!("memory {name} {DANGER}");
    let mut ticks = case.ticks.iter().filter(|&(&tick, rows)| {
        // A blow alone comes before the turn and loses a tick to it.
        let fresh = format!("until {}", tick + 80);
        let mut renewals = rows.iter().filter(|row| row.starts_with(&memory));
        tick >= since && renewals.any(|row| row.ends_with(&fresh))
    });
    ticks.next().map(|(&tick, _)| tick)
}

fn play(watch: &mut Watch, case: &Case) -> Vec<String> {
    let Case { plot, start, ticks } = case;
    let first = ticks[&0].iter().find_map(|row| {
        let (name, rest) = row.strip_prefix("at ")?.split_once(' ')?;
        rest.starts_with("armadillo ").then_some(name)
    });
    let name = first.unwrap();
    watch.begin(plot, *start);
    let mut beliefs = [(); 2].map(|_| Beliefs::default());
    let mut left = 0;
    let mut runs = false;
    let mut unaware = 0;
    let mut runs_off = false;
    let mut burnt = None;
    for tick in 0..=*ticks.keys().last().unwrap() {
        watch.act_all(plot, tick);
        let none = Vec::new();
        let rows = ticks.get(&tick).unwrap_or(&none);
        let slot = watch.find(name);
        // Anything lower than what is put there below comes from a fresh hit.
        if (1..WAITS).contains(&armadillo::fright(watch.replay.game.entities.mob(slot))) {
            burnt = Some(tick);
        }
        for row in rows {
            if let Some(until) = row.strip_prefix(&format!("memory {name} {DANGER}")) {
                let (_, until) = until.rsplit_once(' ').unwrap();
                left = until.parse::<i64>().unwrap() + 1;
            }
            if *row == format!("forgot {name} {}", DANGER.trim_end()) {
                left = 0;
            }
            if let Some(panics) = row.strip_prefix(&format!("thinks {name} is_panicking! ")) {
                runs = panics == "true";
                if runs {
                    // It is up to vanilla how long a burn takes to sink in. At
                    // times it needs a second go at finding somewhere to run.
                    let after = tick - burnt.unwrap_or_else(|| panic!("{} never burnt", plot.name));
                    assert!((0..=20).contains(&after), "{} ran after {after}", plot.name);
                }
            }
        }
        let mob = watch.replay.game.entities.mob_mut(slot);
        // Coming back from a save starts its clock again.
        let restored = |(when, verb, _): &(String, String, String)| {
            verb == "restore" && when.parse() == Ok(tick)
        };
        if (tick == 0 || plot.actions.iter().any(restored))
            && let Some(notices) = noticed(case, name, tick)
        {
            let turn = ((notices - tick) as u32).wrapping_add((mob.id as u32).wrapping_mul(7));
            mob.ticks = turn.next_multiple_of(LOOK) - turn;
            let soon = notices - tick < 2;
            armadillo::set_knows(mob, [soon; 2]);
            unaware = notices;
            // It has had a good look round by then.
            assert!(notices - tick < 25 || !plot.name.starts_with("s"));
        }
        // It may have looked before anybody came.
        if tick < unaware - 2 {
            armadillo::set_knows(mob, [false; 2]);
        }
        if armadillo::fright(mob) > 0 {
            armadillo::set_fright(mob, if runs { 1 } else { WAITS });
        }
        watch.tick(*start, tick);
        watch.name();
        let mut wrong = Vec::new();
        for viewer in 0..2 {
            let ours = seen(&mut watch.replay.packets[viewer], &watch.ids);
            let theirs = recorded(rows, viewer);
            let mut both = [ours, theirs];
            let [ours, theirs] = &mut both;
            let game = &watch.replay.game;
            let both_sides = [ours, theirs];
            wrong.extend(beliefs[viewer].differences(game, &watch.ids, both_sides, name, &SHOWN));
            let [ours, theirs] =
                both.map(|lines| lines.into_iter().filter_map(compared).collect::<Vec<_>>());
            wrong.extend(differences(ours, theirs));
        }
        if let Some(saved) = watch.saved.take() {
            let row = rows.iter().find_map(|row| row.strip_prefix("saved "));
            let wanted = parsed(row.unwrap());
            let [ours, theirs] = [&saved, wanted.as_compound().unwrap()].map(saved_line);
            wrong.extend(differences(vec![ours], vec![theirs]));
        }
        let wanted = (left - tick).max(0);
        let mob = watch.replay.game.entities.mob(watch.find(name));
        if i64::from(danger(mob)) != wanted {
            wrong.push(format!("  danger {}, vanilla {wanted}", danger(mob)));
        }
        if mob.panicking() != runs {
            wrong.push(format!("  runs {}, vanilla {runs}", mob.panicking()));
        }
        let place = format!("at {name} armadillo ");
        if let Some(row) = rows.iter().find_map(|row| row.strip_prefix(&place)) {
            let theirs = row.split(' ').take(3).map(|n| n.parse::<f64>().unwrap());
            // A blow by nobody sends it any way and it swims in fits and starts.
            let chancy = plot
                .actions
                .iter()
                .any(|(_, _, rest)| rest.contains("damage"));
            let chancy = chancy || plot.name == "adrift";
            let miss = mob.pos.iter().zip(theirs).map(|(a, b)| (a - b).abs());
            if !chancy && miss.fold(0., f64::max) > 1e-4 {
                wrong.push(format!("  at {:?} {:?}, vanilla {row}", mob.pos, mob.vel));
            }
        }
        for drop in rows.iter().filter_map(|row| row.strip_prefix("stack ")) {
            let name = drop.split(' ').next().unwrap();
            if !watch.names.values().any(|known| known == name) {
                wrong.push(format!("  no {drop}"));
            }
        }
        if let Some(pockets) = rows.iter().find_map(|row| row.strip_prefix("pockets 0 ")) {
            let stack = watch.replay.game.players[0]
                .inventory
                .slot(crate::inventory::HOTBAR.start);
            let ours = format!("0={}\\s{}", stack.count(), stack.item().name());
            let theirs = pockets.split(' ').next().unwrap();
            let theirs = theirs.split(',').next().unwrap();
            wrong.extend(differences(vec![ours], vec![theirs.into()]));
        }
        if plot.name.starts_with("flee") {
            let spider = watch.replay.game.entities.mob(watch.find("E1"));
            runs_off |= spider.visiting().is_some();
        }
        if !wrong.is_empty() {
            return vec![format!("=== {} t {tick}\n{}", plot.name, wrong.join("\n"))];
        }
    }
    if plot.name.starts_with("flee") {
        let mut rows = ticks.values().flatten().rev();
        let theirs = rows.find_map(|row| {
            let (_, place) = row.strip_prefix("at E1 ")?.split_once(' ')?;
            let mut n = place.split(' ').map(|n| n.parse().unwrap());
            Some(std::array::from_fn(|_| n.next().unwrap()))
        });
        if runs_off != fled(theirs.unwrap()) {
            return vec![format!("=== {} {runs_off}, vanilla {theirs:?}", plot.name)];
        }
    }
    Vec::new()
}

#[test]
fn matches_vanilla_armadillo_trace() {
    let Some(path) = std::env::var_os("GLOWBERRY_ARMADILLO_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let script = include_str!("../../../../../../tools/mob-probe/armadillos.txt");
    let only = std::env::var("GLOWBERRY_ARMADILLO_CASE").unwrap_or_default();
    let (_dir, mut watch) = Watch::open();
    watch.replay.game.players[0].spawn_protection = 0;
    look_on(&mut watch.replay.game);
    let mut failures = Vec::new();
    let cases = cases(script, &trace, &only);
    for case in &cases {
        failures.extend(play(&mut watch, case));
    }
    watch.replay.game.world.shutdown();
    println!(
        "{} of {} plots agree",
        cases.len() - failures.len(),
        cases.len()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// What lies on the ground.
fn dropped(game: &Game) -> Vec<&str> {
    let items = game.entities.all_slots();
    let items = items.filter(|slot| slot.pool() == crate::entity::ITEMS);
    items
        .map(|slot| game.entities.item(slot).stack.item().name())
        .collect()
}

#[test]
fn a_hurried_player_shuts_it_and_the_shell_takes_the_edge_off() {
    let (_dir, watch) = staged(
        "case 60 60
        0 mode 0 survival
        0 at 0 8.5 160 12.5
        0 sprint 0 true
        0 cmd summon armadillo 8.5 160 8.5 {attributes:[{id:movement_speed,base:0.0}]}
        50 cmd damage @e[type=armadillo,limit=1] 5 fall",
    );
    let game = &watch.replay.game;
    let slot = watch.find("E0");
    let mob = game.entities.mob(slot);
    assert_eq!(shell(mob), Shell::Shut);
    assert_eq!(mob.health, 10.);
    let nbt = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
    assert_eq!(nbt.str("state"), Some("scared"));
    watch.replay.game.world.shutdown();
}

#[test]
fn a_calm_player_leaves_it_be_and_brushes_it() {
    let (_dir, mut watch) = staged(
        "case 60 60
        0 mode 0 survival
        0 at 0 8.5 160 10.5
        0 hold 0 brush 1
        0 cmd summon armadillo 8.5 160 8.5 {attributes:[{id:movement_speed,base:0.0}]}
        50 interact 0 E0",
    );
    let game = &watch.replay.game;
    assert_eq!(shell(game.entities.mob(watch.find("E0"))), Shell::Open);
    let brush = game.players[0].inventory.main_hand();
    let wear = brush.integer_component("minecraft:damage", None);
    assert_eq!(wear, Some(i32::from(BRUSH_WEAR)));
    assert_eq!(dropped(game), ["minecraft:armadillo_scute"]);
    watch.clicks();
    watch.replay.game.world.shutdown();
}

#[test]
fn only_a_hit_that_counts_gets_it_out_of_its_shell() {
    let (_dir, mut watch) = staged(
        r#"case 58 58
        0 cmd summon zombie 8.5 160 13.5 {NoAI:1b,PersistenceRequired:1b}
        0 cmd summon armadillo 8.5 160 8.5 {active_effects:[{id:"minecraft:fire_resistance",duration:900}]}
        50 cmd damage @e[type=armadillo,limit=1] 3 generic
        52 cmd damage @e[type=armadillo,limit=1] 3 lava
        55 cmd damage @e[type=armadillo,limit=1] 3 cactus"#,
    );
    let slot = watch.find("E1");
    let game = &mut watch.replay.game;
    let mob = game.entities.mob(slot);
    assert_eq!((shell(mob), armadillo::fright(mob)), (Shell::Shut, 0));
    assert_eq!(mob.health, 11.);
    let hurt = |game: &mut Game| {
        game.damage_mob(slot, 4., "minecraft:cactus", None, 0, false);
        let mob = game.entities.mob(slot);
        (shell(mob), armadillo::fright(mob) > 0, mob.health)
    };
    // One that is worse than the last counts, and the shell still takes its share.
    assert_eq!(hurt(game), (Shell::Open, true, 10.5));
    // One that is already on the run keeps going.
    game.entities.mob_mut(slot).frighten(100);
    hurt(game);
    assert!(game.entities.mob(slot).panicking());
    watch.replay.game.world.shutdown();
}

#[test]
fn the_longest_wait_for_a_scute_wraps_like_vanillas() {
    let (_dir, watch) = staged(
        "case 9 9
        0 cmd summon armadillo 8.5 160 8.5 {scute_time:-2147483648}",
    );
    let slot = watch.find("E0");
    let entities = &watch.replay.game.entities;
    let nbt = entities.snapshot(slot).unwrap().into_nbt().unwrap();
    assert_eq!(nbt.int("scute_time"), Some(2147483639));
    assert!(dropped(&watch.replay.game).is_empty());
    watch.replay.game.world.shutdown();
}
