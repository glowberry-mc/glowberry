//! Replays the polar bear plots against recordings. When one picks somebody
//! is a matter of chance, but what follows isn't.

use super::*;
use crate::game::{
    mobs::{
        allay::tests::{Watch, parsed},
        replay::{
            Case, Story, Teller, cases, compare, crowds, facts, look_on, order, spans, staged,
            stories_agree,
        },
    },
    trials::tests::canonical,
};
use glowberry_nbt::Compound;
use vanilla::feud::feud;

const BEARS: Teller = Teller {
    kind: "polar_bear",
    // A cub that keeps up with a grown one walks faster than one that strolls.
    pace: |plot| if plot == "cub_follows" { 0.18 } else { 0.3 },
    states: &["fights", "stands", "young"],
    telling,
};

/// Calls come at random, and one on fire runs out of earshot. One that swims
/// bobs, so whether it counts as running along level ground is luck.
fn telling(plot: &str, line: String, own: bool) -> Option<String> {
    let f = line.split(' ').collect::<Vec<_>>();
    if plot.ends_with("fire") && f[0].ends_with("hurt") {
        return None;
    }
    match f[0] {
        "damage" => Some(line),
        "shows" if own => {
            let (key, value) = f[2].split_once('=')?;
            let value = match value {
                "true" => 1,
                "false" => 0,
                value => value.parse::<i32>().ok()?,
            };
            let (word, value) = match key {
                "15" => ("fights", value & 4),
                "16" => ("young", value),
                "18" => ("stands", value),
                _ => return None,
            };
            Some(format!("{} {word} {value}", f[1]))
        }
        _ if f[1..] == ["runs", "1"] => (plot != "swim").then_some(line),
        _ => {
            let sound = f[0].strip_prefix("minecraft:entity.")?;
            let told = ["warning", "hurt", "death"]
                .iter()
                .any(|own| sound.ends_with(own));
            told.then(|| format!("{sound} {}", f[f.len() - 2]))
        }
    }
}

/// How long it stays angry for is a roll that it makes on every tick.
fn save(nbt: &Compound) -> String {
    let who = nbt.get("angry_at").map_or("nobody".into(), canonical);
    let angry = nbt.long("anger_end_time").unwrap_or(-1) > 0;
    let health = nbt.get("Health").map_or("none".into(), canonical);
    format!("{health} {angry} {who}")
}

fn play(watch: &mut Watch, case: &Case) -> [Story; 2] {
    let mut fallen = Default::default();
    BEARS.play(watch, case, |watch, _, tick, rows| {
        facts(watch, rows, tick, &mut fallen, save)
    })
}

fn agree(name: &str, ours: &Story, theirs: &Story) -> bool {
    let loose = |line: &str| line.ends_with(" runs 1");
    let exact = |line: &str| !loose(line);
    // Something else comes up before or after it has picked somebody, or it has
    // wandered off or drifted away by then.
    let chancy = [
        "egg",
        "near_hit",
        "fox_then",
        "call_busy",
        "hit_creative",
        "hit_twice",
        "hit_late",
        "cub_follows",
    ];
    let same = match chancy.iter().any(|kind| name.starts_with(kind)) {
        true => order(ours, exact) == order(theirs, exact),
        false => spans(ours, exact) == spans(theirs, exact),
    };
    same && order(ours, loose) == order(theirs, loose)
}

#[test]
fn matches_vanilla_bear_trace() {
    let Some(path) = std::env::var_os("GLOWBERRY_BEAR_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let script = include_str!("../../../../../../tools/mob-probe/polar-bears.txt");
    let only = std::env::var("GLOWBERRY_BEAR_CASE").unwrap_or_default();
    let (_dir, mut watch) = Watch::open();
    watch.replay.game.players[0].spawn_protection = 0;
    look_on(&mut watch.replay.game);
    stories_agree(&cases(script, &trace, &only), watch, 40, play, agree);
}

#[test]
fn bears_keep_vanilla_habits() {
    let Some(path) = std::env::var_os("GLOWBERRY_BEAR_HABITS") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let script = include_str!("../../../../../../tools/mob-probe/polar-bear-habits.txt");
    let (_dir, mut watch) = Watch::open();
    look_on(&mut watch.replay.game);
    let mut wrong = Vec::new();
    // The same crowd meets a fox or a cub a few times over.
    let mut sooner = std::collections::BTreeMap::<_, [Vec<[f64; 1]>; 2]>::new();
    for mut case in cases(script, &trace, "") {
        let ticks = case.plot.ticks;
        let crowds = crowds(
            &mut watch,
            &mut case,
            "polar_bear",
            |bear: &mut (Option<i64>, f64), tick, line| {
                if line == "moves" {
                    bear.1 += 1.;
                } else if line == "15=4" {
                    bear.0.get_or_insert(tick);
                }
            },
        );
        match case.plot.name.rsplit_once('_') {
            Some((name, _)) => {
                let all = sooner.entry(name.to_owned()).or_default();
                for (all, crowd) in all.iter_mut().zip(crowds) {
                    all.extend(crowd.iter().map(|bear| [bear.0.unwrap_or(ticks) as f64]));
                }
            }
            None => {
                let crowds = crowds.map(|crowd| crowd.iter().map(|bear| [bear.1]).collect());
                compare(&case.plot.name, ["ticks walking"], crowds, 4., &mut wrong);
            }
        }
    }
    for (name, crowds) in sooner {
        compare(
            &name,
            ["ticks before it goes for one"],
            crowds,
            4.,
            &mut wrong,
        );
    }
    watch.replay.game.world.shutdown();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Who the first bear or the second is after, and why.
fn after(watch: &Watch, name: &str) -> Option<(i32, Cause)> {
    let mind = feud(watch.replay.game.entities.mob(watch.find(name)))?;
    (mind.prey != 0).then_some((mind.prey, mind.cause))
}

#[test]
fn a_player_killed_in_one_plot_sees_the_next_bear_fight_back() {
    let (_dir, mut watch) = staged("case death 25\n0 mode 0 survival\n0 cmd kill P0");
    let game = &mut watch.replay.game;
    assert!(game.players[0].body_gone());
    look_on(game);
    let plots = crate::game::trials::tests::plots(
        "case fight 42
        0 cmd summon polar_bear 8.5 160 8.5 {}
        0 mode 0 survival
        0 at 0 8.5 160 10.5
        20 punch 0 E0",
    );
    watch.play(&plots[0], 42, |_| {});
    watch.replay.game.sync_entities();
    let game = &watch.replay.game;
    let bear = game.entities.mob(watch.find("E0"));
    assert_eq!(act(bear), Act::Attack);
    assert!(game.players[0].tracking.contains(&bear.id));
}

#[test]
fn a_cub_that_is_hit_calls_the_grown_ones_but_keeps_out_of_it() {
    for (away, comes) in [(16.5, true), (31.5, false)] {
        let (_dir, watch) = staged(&format!(
            "case call 60
            0 cmd summon polar_bear 8.5 160 8.5 {{Age:-24000,attributes:[{{id:movement_speed,base:0.0}}]}}
            0 cmd summon polar_bear 8.5 160 {away} {{attributes:[{{id:movement_speed,base:0.0}}]}}
            0 mode 0 survival
            0 at 0 8.5 160 -6.5
            20 cmd damage @e[type=polar_bear,limit=1,sort=nearest,x=8.5,y=160,z=8.5] 1 player_attack by P0"
        ));
        let player = watch.replay.game.players[0].entity_id;
        assert_eq!(after(&watch, "E0"), None);
        let called = comes.then_some((player, Cause::Call));
        assert_eq!(after(&watch, "E1"), called, "{away}");
        watch.replay.game.world.shutdown();
    }
}

#[test]
fn a_bear_lets_players_be_until_there_is_a_cub_about() {
    for cub in [false, true] {
        let cub_line = match cub {
            true => "0 cmd summon polar_bear 10.5 160 8.5 {Age:-24000,NoAI:1b}",
            false => "",
        };
        let (_dir, watch) = staged(&format!(
            "case near 100
            0 cmd summon polar_bear 8.5 160 8.5 {{attributes:[{{id:movement_speed,base:0.0}}]}}
            0 mode 0 survival
            0 at 0 8.5 160 1.5
            {cub_line}"
        ));
        let player = watch.replay.game.players[0].entity_id;
        assert_eq!(after(&watch, "E0"), cub.then_some((player, Cause::Guard)));
        assert_eq!(
            feud(watch.replay.game.entities.mob(watch.find("E0"))).is_some(),
            cub
        );
        watch.replay.game.world.shutdown();
    }
}

#[test]
fn a_bear_stays_angry_with_whoever_left() {
    use crate::world::Dimension;
    let (_dir, mut watch) = staged(
        "case left 40
        0 cmd summon polar_bear 8.5 160 8.5 {attributes:[{id:movement_speed,base:0.0}]}
        0 mode 0 survival
        0 at 0 8.5 160 -1.5
        20 cmd damage @e[type=polar_bear,limit=1] 1 player_attack by P0",
    );
    let player = watch.replay.game.players[0].entity_id;
    assert_eq!(after(&watch, "E0"), Some((player, Cause::Blow)));
    let slot = watch.find("E0");
    let game = &mut watch.replay.game;
    game.change_dimension(0, Dimension::Nether, [8., 100., 8.], None, false);
    game.enter(Dimension::Overworld);
    let angry = stored::anger(game.entities.mob(slot)).unwrap();
    assert_eq!(angry.target, Some(1));
    for tick in 40..60 {
        watch.tick(1000, tick);
    }
    assert_eq!(after(&watch, "E0"), None);
    let mob = watch.replay.game.entities.mob(watch.find("E0"));
    assert_eq!(stored::anger(mob), Some(angry));
    // It holds nothing against them there, though.
    assert!(matches!(
        watch.replay.game.bear_fights(slot).unwrap().pursuit,
        Some(Pursuit::Hold)
    ));
    watch.replay.game.world.shutdown();
}

#[test]
fn a_grudge_is_read_as_vanilla_reads_it() {
    let (_dir, mut watch) = staged("case 1 1");
    let game = &mut watch.replay.game;
    let (foe, ticks) = ("last_hurt_by_mob", "ticks_since_last_hurt_by_mob");
    for (nbt, since) in [
        (format!("{foe}:[I;0,0,0,1]"), Some(0)),
        (format!("{foe}:[I;0,0,0,1],{ticks}:5"), Some(5)),
        (format!("{ticks}:5b,{foe}:[I;0,0,0,1]"), Some(5)),
        (format!("{foe}:[I;0,0,0,1],{ticks}:200"), None),
        (format!("{foe}:[I;0,1],{ticks}:5"), None),
        (format!("{ticks}:5"), None),
        (format!("{foe}:3,{ticks}:\"5\""), None),
    ] {
        for kind in ["polar_bear", "panda"] {
            let own = parsed(&format!("{{NoAI:1b,{nbt}}}"));
            let own = own.as_compound().unwrap().clone();
            let kind = format!("minecraft:{kind}");
            let slot = game.summon(&kind, [8.5, 160., 8.5], own).unwrap();
            assert_eq!(game.entities.mob(slot).data.is_some(), since.is_some());
            let saved = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
            assert_eq!(saved.int(ticks), since, "{nbt}");
            assert_eq!(saved.contains(foe), since.is_some(), "{nbt}");
        }
    }
    watch.replay.game.world.shutdown();
}

#[test]
fn an_edit_only_touches_the_part_of_a_grudge_it_changes() {
    let (_dir, mut watch) = staged(
        "case 1 1
        0 cmd summon polar_bear 8.5 160 8.5 {last_hurt_by_mob:[I;0,0,0,1],ticks_since_last_hurt_by_mob:5}",
    );
    let slot = watch.find("E0");
    let game = &mut watch.replay.game;
    turn_on(game.entities.mob_mut(slot), 77, Cause::Hunt);
    feud_mut(game.entities.mob_mut(slot)).sore = false;
    let mut edit = |command: &str| {
        let bear = "entity @e[type=polar_bear,limit=1]";
        crate::game::commands::console(game, &command.replace("BEAR", bear));
        let feud = feud(game.entities.mob(slot)).unwrap();
        (feud.prey, feud.foe, feud.grudge, feud.sore)
    };
    let (_, _, left, _) = edit("data get BEAR Health");
    assert_eq!(edit("data merge BEAR {Health:20f}"), (77, 1, left, false));
    let sooner = "data modify BEAR ticks_since_last_hurt_by_mob set value 40";
    assert_eq!(edit(sooner), (77, 1, 60, true));
    let other = "data modify BEAR last_hurt_by_mob set value [I;0,0,0,9]";
    assert_eq!(edit(other), (77, 9, 60, true));
    assert_eq!(edit("data remove BEAR last_hurt_by_mob"), (77, 0, 0, false));
    watch.replay.game.world.shutdown();
}
