//! Replays the panda plots against recordings. When one starts on something is
//! a matter of chance, but what follows isn't.

use super::*;
use crate::{
    entity::{
        mob::vanilla::panda::{LYING, SITTING, genes},
        saved::StoredEntity,
    },
    game::{
        mobs::{
            allay::tests::Watch,
            replay::{
                Case, PLAYS, PLAYS_APART, Story, Teller, cases, compare, crowds, episodes, facts,
                look_on, order, spans, staged, stories_agree,
            },
        },
        trials::tests::canonical,
    },
};
use glowberry_nbt::Compound;

const PANDAS: Teller = Teller {
    kind: "panda",
    // A cub that keeps up with a grown one walks faster than one that strolls.
    pace: |plot| if plot == "follow" { 0.06 } else { 0.15 },
    states: &[
        "fights", "cries", "sneezes", "eats", "main", "hidden", "poses", "young",
    ],
    telling,
};

/// Calls come at random and so does every bite of its food.
fn telling(plot: &str, line: String, own: bool) -> Option<String> {
    let f = line.split(' ').collect::<Vec<_>>();
    // One on fire runs out of earshot, and a newborn cub does as it likes.
    let burnt = plot.ends_with("burn") && f[0].ends_with("hurt");
    let newborn = plot.starts_with("breed") && f.contains(&"E2") && f[0] != "shows";
    let newborn = newborn || f[1] == "E2" && f[2].starts_with("23=");
    if burnt || newborn {
        return None;
    }
    match f[0] {
        // Zombies burn in the sun.
        "damage" => (own || f[1] == "P0").then_some(line),
        // One that turns up halfway shows what it holds along with itself.
        "wears" => (own && !plot.ends_with("reload") && plot != "storm_held").then_some(line),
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
                "18" => ("cries", value.min(1)),
                "19" => ("sneezes", value.min(1)),
                "20" => ("eats", value.min(1)),
                "21" if plot.starts_with("gene") => ("main", value),
                "22" if plot.starts_with("gene") => ("hidden", value),
                // Those are over before a lazy one is likely to lie down.
                "23" if !plot.starts_with("gene") => ("poses", value),
                _ => return None,
            };
            Some(format!("{} {word} {value}", f[1]))
        }
        _ if f[1..] == ["runs", "1"] || f[1..] == ["hops", "1"] => Some(line),
        _ => {
            let sound = f[0].strip_prefix("minecraft:entity.panda.")?;
            let told = ["bite", "cant_breed", "hurt", "pre_sneeze", "sneeze"].contains(&sound);
            told.then(|| format!("{sound} {}", f[f.len() - 2]))
        }
    }
}

fn save(nbt: &Compound) -> String {
    let keys = [
        "MainGene",
        "HiddenGene",
        "Health",
        "CanPickUpLoot",
        "attributes",
    ];
    let values = keys.map(|key| nbt.get(key).map_or("none".into(), canonical));
    // Vanilla writes out the usual speed too.
    values
        .join(" ")
        .replace("{base:0.15,id:minecraft:movement_speed}", "")
}

fn play(watch: &mut Watch, case: &Case) -> [Story; 2] {
    let mut fallen = Default::default();
    PANDAS.play(watch, case, |watch, _, tick, rows| {
        facts(watch, rows, tick, &mut fallen, save)
    })
}

/// An item shows a tick later in vanilla and one takes a moment to get going.
fn loose(line: &str) -> bool {
    line.starts_with("wears") || line.ends_with(" runs 1")
}

fn agree(name: &str, ours: &Story, theirs: &Story) -> bool {
    let bouts = |start, wanted: fn(&str) -> bool| {
        let [ours, theirs] =
            [ours, theirs].map(|story| episodes(story, [start, "E0 poses 0"], wanted));
        !theirs.is_empty() && ours == theirs
    };
    let moves = |line: &str| line.contains(" poses ") || line.contains(" hops ");
    if name == "roll_tempted" {
        return !ours.iter().chain(theirs).any(|(_, line)| moves(line));
    }
    if name.starts_with("roll") {
        return bouts("E0 poses 4", |line| {
            line.contains(" poses ") || line.contains(" hops ")
        });
    }
    if name == "sneeze" {
        // Either cub can roll about in the meantime, even halfway through one.
        let [ours, theirs] = [ours, theirs].map(|story| {
            let ends = ["E0 poses 2", "E0 poses 0"];
            let mut whole = episodes(story, ends, |line| !line.starts_with("E2"));
            whole.retain(|lines| !lines.iter().any(|(_, line)| line.starts_with("E0 hops")));
            whole
        });
        // Vanilla's long enough to hold a rarer one as well.
        return !ours.is_empty() && ours.is_subset(&theirs);
    }
    let exact = |line: &str| !loose(line);
    // How soon it bites, how long it sits there and when a storm breaks are up
    // to chance.
    let chancy = [
        "far",
        "pick",
        "held",
        "fed",
        "breed_s",
        "storm_h",
        "egg",
        "follow",
        "fight_creative",
    ];
    let same = match chancy.iter().any(|kind| name.starts_with(kind)) {
        true => {
            // One that has had enough may start on more.
            let told = |line: &str| exact(line) && !line.ends_with(" eats 0");
            order(ours, told) == order(theirs, told)
        }
        false => spans(ours, exact) == spans(theirs, exact),
    };
    same && order(ours, loose) == order(theirs, loose)
}

#[test]
fn matches_vanilla_panda_trace() {
    let Some(path) = std::env::var_os("GLOWBERRY_PANDA_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let script = include_str!("../../../../../../tools/mob-probe/pandas.txt");
    let only = std::env::var("GLOWBERRY_PANDA_CASE").unwrap_or_default();
    let (_dir, mut watch) = Watch::open();
    watch.replay.game.players[0].spawn_protection = 0;
    look_on(&mut watch.replay.game);
    stories_agree(&cases(script, &trace, &only), watch, 40, play, agree);
}

/// What a panda did with its time.
#[derive(Default)]
struct Pastime {
    shown: i32,
    since: [i64; 2],
    chewed: i32,
    habits: [f64; HABITS.len()],
}

const HABITS: [&str; 9] = [
    "sneezes",
    "rolls",
    "sits",
    "lies",
    "ticks sitting",
    "ticks lying",
    "meals",
    "ticks chewing",
    "ticks walking",
];

impl Pastime {
    fn note(&mut self, tick: i64, line: &str) {
        let Some((key, value)) = line.split_once('=') else {
            self.habits[8] += 1.;
            return;
        };
        let Ok(value) = value.parse::<i32>() else {
            return;
        };
        if key == "20" {
            self.habits[6] += f64::from(u8::from(self.chewed == 0 && value > 0));
            self.habits[7] += f64::from(u8::from(value > 0));
            self.chewed = value;
        } else if key == "23" {
            for (index, flag) in [2, 4, 8, 16].into_iter().enumerate() {
                self.habits[index] += f64::from(u8::from(value & !self.shown & flag != 0));
            }
            for (index, flag) in [8, 16].into_iter().enumerate() {
                if value & !self.shown & flag != 0 {
                    self.since[index] = tick;
                } else if self.shown & !value & flag != 0 {
                    self.habits[4 + index] += (tick - self.since[index]) as f64;
                }
            }
            self.shown = value;
        }
    }

    fn end(mut self, tick: i64) -> [f64; HABITS.len()] {
        self.note(tick, "23=0");
        self.habits
    }
}

#[test]
fn pandas_keep_vanilla_habits() {
    let Some(path) = std::env::var_os("GLOWBERRY_PANDA_HABITS") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let script = include_str!("../../../../../../tools/mob-probe/panda-habits.txt");
    let only = std::env::var("GLOWBERRY_PANDA_CASE").unwrap_or_default();
    let (_dir, mut watch) = Watch::open();
    look_on(&mut watch.replay.game);
    let mut wrong = Vec::new();
    for mut case in cases(script, &trace, &only) {
        let mut both = crowds(&mut watch, &mut case, "panda", Pastime::note);
        for _ in 1..PLAYS {
            let [ours, _] = crowds(&mut watch, &mut case, "panda", Pastime::note);
            both[0].extend(ours);
        }
        let both = both.map(|crowd| {
            crowd
                .into_iter()
                .map(|panda: Pastime| panda.end(case.plot.ticks))
                .collect()
        });
        compare(&case.plot.name, HABITS, both, PLAYS_APART, &mut wrong);
    }
    watch.replay.game.world.shutdown();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_panda_keeps_its_genes_and_shows_a_rare_one_only_if_it_has_two() {
    let (_dir, watch) = staged(
        "case genes 2
        0 cmd summon panda 4.5 160 8.5 {MainGene:brown,HiddenGene:weak}
        0 cmd summon panda 8.5 160 8.5 {MainGene:brown,HiddenGene:brown}
        0 cmd summon panda 12.5 160 8.5 {MainGene:lazy,HiddenGene:playful}",
    );
    let game = &watch.replay.game;
    let shown = [
        ("E0", [Gene::Brown, Gene::Weak], Gene::Normal),
        ("E1", [Gene::Brown, Gene::Brown], Gene::Brown),
        ("E2", [Gene::Lazy, Gene::Playful], Gene::Lazy),
    ];
    for (name, pair, shows) in shown {
        let slot = watch.find(name);
        assert!(game.entities.mob(slot).data.is_none());
        let nbt = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
        let registry = game.world.mob_registry();
        let saved = StoredEntity::read_counting(nbt, registry, &mut Default::default());
        let Ok(StoredEntity::Mob(back)) = saved else {
            panic!("lost a panda")
        };
        assert_eq!((genes(&back), nature(&back)), (pair, shows));
    }
    watch.replay.game.world.shutdown();
}

#[test]
fn a_cub_has_a_gene_from_each_parent_or_a_new_one() {
    let (_dir, watch) = staged(
        "case parents 2
        0 cmd summon panda 4.5 160 8.5 {MainGene:lazy,HiddenGene:lazy}
        0 cmd summon panda 12.5 160 8.5 {MainGene:playful,HiddenGene:playful}",
    );
    let game = &watch.replay.game;
    let [first, second] = ["E0", "E1"].map(|name| game.entities.mob(watch.find(name)));
    let inherit = first.ty.breeding.as_ref().unwrap().offspring;
    let mut rng = crate::rng::new();
    let (mut either, mut new) = ([0; 2], 0);
    for _ in 0..1000 {
        let mut cub = first.clone();
        inherit(&mut cub, first, second, 0, &mut rng);
        match genes(&cub) {
            [Gene::Lazy, Gene::Playful] => either[0] += 1,
            [Gene::Playful, Gene::Lazy] => either[1] += 1,
            _ => new += 1,
        }
    }
    assert!(either.iter().all(|&count| count > 400), "{either:?}");
    // Two chances of one in 32, some of which come to the same thing.
    assert!((25..100).contains(&new), "{new}");
    watch.replay.game.world.shutdown();
}

#[test]
fn a_worried_panda_hides_until_the_storm_is_over() {
    let storm = |end| {
        format!(
            "case storm 400
            0 cmd weather thunder
            100 cmd summon panda 8.5 160 8.5 {{MainGene:worried,HiddenGene:worried}}
            {end} cmd weather clear"
        )
    };
    let (_dir, watch) = staged(&storm(399));
    let mob = watch.replay.game.entities.mob(watch.find("E0"));
    assert_eq!(act(mob), Act::Hide);
    assert!(has(mob, SITTING) && !has(mob, LYING));
    watch.replay.game.world.shutdown();
    let (_dir, watch) = staged(&storm(250));
    let mob = watch.replay.game.entities.mob(watch.find("E0"));
    assert_ne!(act(mob), Act::Hide);
    watch.replay.game.world.shutdown();
}

#[test]
fn pandas_only_breed_near_enough_bamboo() {
    for (away, cubs) in [(13, 1), (20, 0)] {
        let (_dir, watch) = staged(&format!(
            "case bamboo 100
            0 cmd setblock 8 159 {away} grass_block
            0 cmd setblock 8 160 {away} bamboo
            0 cmd summon panda 8.5 160 8.5 {{InLove:600}}
            0 cmd summon panda 10.5 160 8.5 {{InLove:600}}"
        ));
        let entities = &watch.replay.game.entities;
        let young = entities
            .mob_slots()
            .filter(|&slot| entities.mob(slot).age < 0);
        let young = young.collect::<Vec<_>>();
        assert_eq!(young.len(), cubs, "bamboo at {away}");
        // Summoned ones leave food where it lies, and any other helps itself.
        assert!(young.iter().all(|&cub| entities.mob(cub).picks_up_loot()));
        watch.replay.game.world.shutdown();
    }
}

#[test]
fn food_puts_an_end_to_a_fight() {
    let (_dir, mut watch) = staged(
        "case 5 5
        0 mode 0 survival
        0 hold 0 bamboo 5
        0 cmd summon panda 8.5 160 8.5 {MainGene:aggressive,HiddenGene:aggressive,Age:9000}
        0 cmd summon husk 8.5 160 20.5 {NoAI:1b,PersistenceRequired:1b}",
    );
    let [slot, foe] = ["E0", "E1"].map(|name| watch.find(name));
    let game = &mut watch.replay.game;
    for busy in [Act::Attack, Act::Flee, Act::Stroll] {
        let foe = game.entities.mob(foe).id;
        turn_on(game.entities.mob_mut(slot), foe, Cause::Blow);
        stand(game.entities.mob_mut(slot));
        game.panda_turns_to(slot, busy);
        assert!(game.panda_fed(0, slot, Hand::Main));
        let mob = game.entities.mob(slot);
        assert_eq!(act(mob), Act::Idle, "{busy:?}");
        assert!(has(mob, SITTING) && !mob.flags.aggressive());
    }
    // One on its way to a meal is still after it.
    stand(game.entities.mob_mut(slot));
    game.panda_turns_to(slot, Act::Dine);
    assert!(game.panda_fed(0, slot, Hand::Main));
    assert_eq!(act(game.entities.mob(slot)), Act::Dine);
    watch.replay.game.world.shutdown();
}

#[test]
fn a_panda_stays_put_once_its_foe_is_gone() {
    let (_dir, mut watch) = staged("case 2 2\n0 cmd summon panda 8.5 160 8.5 {}");
    let slot = watch.find("E0");
    let game = &mut watch.replay.game;
    turn_on(game.entities.mob_mut(slot), 9999, Cause::Blow);
    let target = game.panda_fights(slot).unwrap();
    assert!(matches!(target.pursuit, Some(Pursuit::Hold)));
    watch.replay.game.world.shutdown();
}
