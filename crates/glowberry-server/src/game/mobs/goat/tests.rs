//! Replays the goat plots against recordings. A cage holds each goat still
//! until its ram is due, so from there on every tick is its own.

use glowberry_nbt::Tag;

use super::*;
use crate::{
    entity::{ITEMS, saved::StoredEntity},
    game::{
        mobs::{
            allay::tests::{Watch, parsed},
            replay::{Beliefs, Case, cases, differences, look_on, recorded, seen, staged},
        },
        trials::tests::canonical,
    },
};

/// Pose, voice and horns, with what a goat has unless told otherwise.
const SHOWN: [(&str, &str); 4] = [("6", "0"), ("18", "false"), ("19", "true"), ("20", "true")];

/// Lines both sides should agree on. Calls and steps come at random.
fn compared(line: String) -> Option<String> {
    let mut f = line.split(' ').collect::<Vec<_>>();
    let sound = f[0].contains("entity.goat.") || f[0].contains("instrument");
    match f[0] {
        "status" => ["18", "58", "59"].contains(&f[2]),
        "damage" => true,
        "motion" => f[1] == "P0",
        _ => sound && !["ambient", "step"].iter().any(|own| f[0].ends_with(own)),
    }
    .then(|| {
        if ["prepare_ram", "eat", "hurt", "death", "milk"]
            .iter()
            .any(|own| f[0].ends_with(own))
        {
            f.pop();
        }
        f.join(" ")
    })
}

/// Vanilla adds up to 0.05 more as the goat brushes past whoever it hit. We
/// leave that to the client.
fn nudged(game: &Game, [mut ours, mut theirs]: [Vec<String>; 2]) -> [Vec<String>; 2] {
    let body = game.players[0].hitbox();
    let mut mobs = game.entities.mob_slots();
    if !mobs.any(|slot| intersects(&game.entities.mob(slot).bbox(), &body)) {
        return [ours, theirs];
    }
    let push = |lines: &[String]| {
        let at = lines.iter().position(|line| line.starts_with("motion"))?;
        let mut n = lines[at]
            .split(' ')
            .skip(2)
            .map(|n| n.parse::<f64>().unwrap());
        Some((at, [n.next().unwrap(), n.next().unwrap()]))
    };
    if let (Some((a, [x, z])), Some((b, [u, v]))) = (push(&ours), push(&theirs))
        && (x - u).hypot(z - v) <= 0.05
    {
        ours.remove(a);
        theirs.remove(b);
    }
    [ours, theirs]
}

fn saved_line(nbt: &Compound) -> String {
    let keys = [
        "Age",
        "Health",
        "HasLeftHorn",
        "HasRightHorn",
        "IsScreamingGoat",
    ];
    let values = keys.map(|key| nbt.get(key).map_or("none".into(), canonical));
    let memories = nbt.compound("Brain").and_then(|b| b.get("memories"));
    format!("{values:?} {}", memories.map_or("{}".into(), canonical))
}

fn play(watch: &mut Watch, case: &Case) -> Vec<String> {
    let Case { plot, start, ticks } = case;
    let first = ticks[&0].iter().find_map(|row| {
        let (name, rest) = row.strip_prefix("at ")?.split_once(' ')?;
        rest.starts_with("goat ").then_some(name)
    });
    let goat = first.unwrap();
    watch.begin(plot, *start);
    let mut rams = false;
    let mut beliefs = [(); 2].map(|_| Beliefs::default());
    for tick in 0..=*ticks.keys().last().unwrap() {
        watch.act_all(plot, tick);
        watch.tick(*start, tick);
        watch.name();
        let none = Vec::new();
        let rows = ticks.get(&tick).unwrap_or(&none);
        let mut wrong = Vec::new();
        for viewer in 0..2 {
            let ours = seen(&mut watch.replay.packets[viewer], &watch.ids);
            let theirs = recorded(rows, viewer);
            let mut both = [ours, theirs];
            let [ours, theirs] = &mut both;
            let game = &watch.replay.game;
            let shown = beliefs[viewer].differences(game, &watch.ids, [ours, theirs], goat, &SHOWN);
            // Vanilla also gives the dead a pose, which clients work out.
            if !plot.name.starts_with("die") {
                wrong.extend(shown);
            }
            let [ours, theirs] = both.map(|lines| {
                let lines = lines.into_iter().filter_map(compared);
                // Onlookers aren't sent a player's motion.
                let own = |line: &String| viewer == 0 && tick > 0 || !line.starts_with("motion");
                lines.filter(own).collect::<Vec<_>>()
            });
            let [ours, theirs] = nudged(game, [ours, theirs]);
            wrong.extend(differences(ours, theirs));
        }
        if let Some(saved) = watch.saved.take() {
            let row = rows.iter().find_map(|row| row.strip_prefix("saved "));
            let wanted = parsed(row.unwrap());
            let [ours, theirs] = [&saved, wanted.as_compound().unwrap()].map(saved_line);
            wrong.extend(differences(vec![ours], vec![theirs]));
        }
        let game = &mut watch.replay.game;
        let slot = game.entities.mob_slots().find(|&slot| {
            let uuid = game.entities.identity(slot).1;
            watch.names.get(&uuid).is_some_and(|name| name == goat)
        });
        for row in rows {
            rams = match row.strip_prefix(&format!("thinks {goat} activity ")) {
                Some(activity) => activity == "ram",
                None => rams,
            };
        }
        // A dead one has nothing on its mind.
        if let Some(slot) = slot.filter(|&slot| game.entities.mob(slot).health > 0.) {
            let mob = game.entities.mob_mut(slot);
            if (act(mob).rams() || act(mob) == Act::Spoil) != rams {
                wrong.push(format!("  ours {:?}, vanilla rams: {rams}", act(mob)));
            }
            for (key, get, set) in [
                (
                    "ram_cooldown_ticks",
                    goat::ram_rest as fn(&Mob) -> u16,
                    set_ram_rest as fn(&mut Mob, u16),
                ),
                ("long_jump_cooling_down", goat::leap_rest, set_leap_rest),
            ] {
                let wanted = rows.iter().find_map(|row| {
                    row.strip_prefix(&format!("memory {goat} minecraft:{key} "))?
                        .parse::<u16>()
                        .ok()
                });
                let ours = get(mob);
                let wanted = wanted.map_or(0, |n| n + 1);
                // A fresh roll is vanilla's.
                let range = match key {
                    "ram_cooldown_ticks" if goat::screams(mob) => 101..=302,
                    "ram_cooldown_ticks" => 601..=6002,
                    _ => 301..=1202,
                };
                if ours != wanted {
                    if range.contains(&ours) && range.contains(&wanted) {
                        set(mob, wanted);
                    } else {
                        wrong.push(format!("  {key}: ours {ours}, vanilla {wanted}"));
                    }
                }
            }
            if let Some(row) = rows
                .iter()
                .find_map(|row| row.strip_prefix(&format!("at {goat} goat ")))
            {
                let theirs = row.split(' ').take(3).map(|n| n.parse::<f64>().unwrap());
                let miss = mob.pos.iter().zip(theirs).map(|(a, b)| (a - b).abs());
                let miss = miss.fold(0., f64::max);
                // Where it lands and how steeply it jumps are vanilla's rolls.
                if act(mob) == Act::Leap && timer(mob) > 0 {
                    let n = row.split(' ').take(6).map(|n| n.parse::<f64>().unwrap());
                    let n = n.collect::<Vec<_>>();
                    mob.pos.copy_from_slice(&n[..3]);
                    mob.vel.copy_from_slice(&n[3..]);
                }
                if rams && miss > 0.02 {
                    wrong.push(format!(
                        "  off by {miss:.3} at {:?}, vanilla {row}",
                        mob.pos
                    ));
                }
            }
        }
        let drops = rows.iter().filter_map(|row| row.strip_prefix("stack "));
        for drop in drops {
            let name = drop.split(' ').next().unwrap();
            if !watch.names.values().any(|known| known == name) {
                wrong.push(format!("  no {drop}"));
            }
        }
        if !wrong.is_empty() {
            return vec![format!("=== {} t {tick}\n{}", plot.name, wrong.join("\n"))];
        }
    }
    Vec::new()
}

#[test]
fn matches_vanilla_goat_trace() {
    let Some(path) = std::env::var_os("GLOWBERRY_GOAT_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let script = include_str!("../../../../../../tools/mob-probe/goats.txt");
    let only = std::env::var("GLOWBERRY_GOAT_CASE").unwrap_or_default();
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

const READY: &str = r#"Brain:{memories:{"minecraft:ram_cooldown_ticks":{value:5},"minecraft:long_jump_cooling_down":{value:4000}}}"#;

#[test]
fn a_ram_into_stone_costs_a_horn_that_can_be_blown() {
    let (_dir, watch) = staged(&format!(
        "case 45 45
        0 mode 0 survival
        0 at 0 8.5 160 15.5
        0 cmd fill 7 160 7 9 162 9 glass hollow
        5 cmd fill 7 160 7 9 162 9 air
        0 cmd summon goat 8.5 160 8.5 {{HasLeftHorn:0b,IsScreamingGoat:1b,{READY}}}
        26 cmd fill 0 160 13 16 161 13 stone"
    ));
    let game = &watch.replay.game;
    let mob = game.entities.mob(watch.find("E0"));
    assert!(!goat::horned(mob));
    // The rest starts at 101 to 301 and counts down for what is left of the plot.
    assert!((101 - 45..=301).contains(&goat::ram_rest(mob)));
    let slots = game.entities.all_slots().collect::<Vec<_>>();
    let horn = slots.iter().find(|slot| slot.pool() == ITEMS).unwrap();
    let nbt = game.entities.item(*horn).stack.to_nbt(|_| {}).unwrap();
    let tune = nbt
        .compound("components")
        .unwrap()
        .get("minecraft:instrument");
    let tune = tune.and_then(Tag::as_str).unwrap();
    let screamed = ["admire", "call", "yearn", "dream"];
    assert!(
        screamed
            .iter()
            .any(|name| tune == format!("minecraft:{name}_goat_horn"))
    );
    watch.replay.game.world.shutdown();
}

#[test]
fn a_goat_in_the_middle_of_a_ram_saves_as_one_at_rest() {
    let (_dir, watch) = staged(&format!(
        "case 20 20
        0 mode 0 survival
        0 at 0 8.5 160 15.5
        0 cmd fill 7 160 7 9 162 9 glass hollow
        5 cmd fill 7 160 7 9 162 9 air
        0 cmd summon goat 8.5 160 8.5 {{{READY}}}"
    ));
    let game = &watch.replay.game;
    let slot = watch.find("E0");
    assert!(act(game.entities.mob(slot)).rams());
    let nbt = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
    let registry = game.world.mob_registry();
    let saved = StoredEntity::read_counting(nbt, registry, &mut Default::default());
    let Ok(StoredEntity::Mob(back)) = saved else {
        panic!("lost a goat")
    };
    assert_eq!(act(&back), Act::Idle);
    // It looks for somebody again straight away.
    assert_eq!(goat::ram_rest(&back), 0);
    assert!(back.data.is_none());
    watch.replay.game.world.shutdown();
}

#[test]
fn only_a_goat_that_has_been_a_kid_saves_its_attack_base() {
    let (_dir, watch) = staged(
        "case ages 3
        0 cmd summon goat 8.5 160 8.5 {NoAI:1b}
        0 cmd summon goat 11.5 160 8.5 {NoAI:1b,Age:-2}
        0 cmd summon goat 5.5 160 8.5 {NoAI:1b,Age:-2000}",
    );
    let game = &watch.replay.game;
    for (name, base) in [("E0", None), ("E1", Some(2.)), ("E2", Some(1.))] {
        let slot = watch.find(name);
        let nbt = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
        let attack = "minecraft:attack_damage";
        let saved = crate::entity::attributes::entry(Some(&nbt), attack)
            .and_then(crate::entity::attributes::base);
        assert_eq!(saved, base, "{name}");
        assert_eq!(
            game.entities.mob(slot).registered_attribute(attack),
            Some(base.unwrap_or(2.))
        );
    }
}

#[test]
fn a_grown_goat_keeps_its_attack_base_after_edits_and_reload() {
    use crate::{entity::attributes, game::commands::console};
    let (_dir, mut watch) = staged(
        "case grown 2
         0 cmd summon goat 8.5 160 8.5 {NoAI:1b,Age:-1}",
    );
    let mut slot = watch.find("E0");
    let game = &mut watch.replay.game;
    let attack = "minecraft:attack_damage";
    for action in [
        "data merge entity @e[type=goat,limit=1] {HasLeftHorn:0b,IsScreamingGoat:1b}",
        "reload",
        "attribute @e[type=goat,limit=1] attack_damage modifier add test:extra 1 add_value",
        "attribute @e[type=goat,limit=1] attack_damage modifier remove test:extra",
    ] {
        if action == "reload" {
            let nbt = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
            game.entities.remove_where(|_, _| true);
            slot = game.summon(goat::NAME, [8.5, 160., 8.5], nbt).unwrap();
        } else {
            console(game, action);
        }
        game.tick_entities();
        let mob = game.entities.mob(slot);
        assert!(goat::screams(mob));
        let modified = action.contains("modifier add");
        assert_eq!(
            mob.registered_attribute(attack),
            Some(if modified { 3. } else { 2. })
        );
        assert_eq!(
            attributes::entry(mob.extra.as_deref(), attack).is_some(),
            modified
        );
        let saved = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
        assert_eq!(
            attributes::entry(Some(&saved), attack).and_then(attributes::base),
            Some(2.),
            "{action}"
        );
    }
    watch.replay.game.world.shutdown();
}

#[test]
fn kids_take_after_a_parent_and_have_both_horns() {
    let goat = || Mob::new(crate::entity::mob::test_type(goat::NAME), 1, [0.; 3]);
    let offspring = goat().ty.breeding.as_ref().unwrap().offspring;
    let mut rng = crate::rng::Rng::seeded(7);
    let mut screams = |voices: [u8; 2]| {
        let [first, second] = voices.map(|variant| {
            let mut parent = goat();
            parent.variant = variant | goat::LEFT | goat::RIGHT;
            parent
        });
        let born = (0..1000).filter(|_| {
            let mut kid = goat();
            offspring(&mut kid, &first, &second, 0, &mut rng);
            assert_eq!(kid.variant & (goat::LEFT | goat::RIGHT), 0);
            goat::screams(&kid)
        });
        born.count()
    };
    assert_eq!(screams([goat::SCREAMS; 2]), 1000);
    assert!((450..=570).contains(&screams([goat::SCREAMS, 0])));
    assert!((5..=40).contains(&screams([0; 2])));
}

#[test]
fn a_goat_that_greets_somebody_has_nothing_new_to_show() {
    let (_dir, mut watch) = staged("case 2 2\n0 cmd summon goat 8.5 160 8.5 {}");
    let slot = watch.find("E0");
    let game = &mut watch.replay.game;
    let friend = Target {
        feet: [8.5, 160., 16.5],
        eyes: Some(161.62),
        pursuit: None,
    };
    begin(game.entities.mob_mut(slot), Act::Greet, 50);
    game.entities.mob_mut(slot).sync.dirty = false;
    game.goat_idles(slot, Some(friend));
    let mob = game.entities.mob_mut(slot);
    assert_eq!((act(mob), timer(mob)), (Act::Greet, 49));
    assert!(!mob.sync.dirty);
    // Only a leap changes how it looks.
    for (next, ticks, news) in [
        (Act::Leap, 1, false),
        (Act::Leap, 0, true),
        (Act::Idle, 0, true),
    ] {
        mob.sync.dirty = false;
        begin(mob, next, ticks);
        assert_eq!(mob.sync.dirty, news, "{next:?} {ticks}");
    }
    watch.replay.game.world.shutdown();
}
