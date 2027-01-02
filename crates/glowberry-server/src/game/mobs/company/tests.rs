//! Piglins and hoglins against `tools/mob-probe/piglins.txt`: who takes on
//! whom, who runs from it, and what follows a hunt.
use std::collections::BTreeMap;

use super::*;
use crate::game::{
    commands::console,
    mobs::allay::tests::Watch,
    trials::tests::{Plot, plots},
};

const PLOTS: &str = include_str!("../../../../../../tools/mob-probe/piglins.txt");
/// They look about once a second, each at a time of its own, and act on what
/// they saw the time before.
const LOOK: i64 = 30;
/// How long a fright can last, and a feast.
const FRIGHT: std::ops::RangeInclusive<i64> = 99..=400;
const FEAST: i64 = 299;
/// A stroll can take one out of reach before it first looks, so a plot that
/// comes out differently is played again.
const GOES: u32 = 3;
/// Vanilla's now and then takes two looks to turn on somebody, up to 38 ticks.
/// Ours takes one, so the plots played many times over get more goes.
const SAMPLE_GOES: u32 = 6;
/// About seven of the 704 need a second go, 49 of 4,576 over nine recordings.
/// More than this is a difference that the extra goes would hide.
const SECOND_GOES: usize = 18;
const SEEDS: i64 = 64;
/// What each one was up to and when it started, idling left out.
type Story = BTreeMap<String, Vec<(i64, String)>>;

fn tell(story: &mut Story, who: &str, tick: i64, now: String) {
    let past = story.entry(who.into()).or_default();
    if past.last().map(|(_, last)| last) != Some(&now) {
        past.push((tick, now));
    }
}

fn act(watch: &mut Watch, plot: &Plot, tick: i64) {
    for packets in &mut watch.replay.packets {
        while packets.try_recv().is_ok() {}
    }
    for (when, verb, rest) in &plot.actions {
        if when.parse() == Ok(tick) {
            match &**verb {
                "cmd" => console(&mut watch.replay.game, rest),
                // The probe does it on the spot too.
                "respawn" => watch.replay.game.players[0].vitals = Default::default(),
                _ => watch.act(plot, verb, rest),
            }
            watch.name();
        }
    }
}

fn play(watch: &mut Watch, plot: &Plot, start: i64, ticks: i64) -> Story {
    let mut story = Story::new();
    watch.begin(plot, start);
    for (rule, value) in [
        ("universal_anger", false),
        ("keep_inventory", false),
        ("forgive_dead_players", true),
    ] {
        console(&mut watch.replay.game, &format!("gamerule {rule} {value}"));
    }
    for player in &mut watch.replay.game.players {
        for slot in crate::inventory::ARMOUR {
            player.inventory.set_slot(slot, ItemStack::EMPTY);
        }
    }
    for tick in 0..ticks {
        act(watch, plot, tick);
        watch.tick(start, tick);
        watch.name();
        let entities = &watch.replay.game.entities;
        for slot in entities.mob_slots().collect::<Vec<_>>() {
            let mob = entities.mob(slot);
            if (!is_social(mob) && mob.type_id.name() != ZOGLIN) || mob.health <= 0. {
                continue;
            }
            let name = |id: i32| watch.ids.get(&id).cloned().unwrap_or("-".into());
            let foe = Some(mob.goal_target).filter(|&id| {
                let herd = |slot: Slot| entities.mob(slot).type_id == mob.type_id;
                id != 0
                    && !entities
                        .by_id(id)
                        .is_some_and(|slot| slot.is_mob() && herd(slot))
            });
            let now = match mood(mob) {
                Some(Mood::Fleeing(dread)) => format!("flees {}", name(dread.from)),
                _ if let Some(foe) = foe => format!("fights {}", name(foe)),
                Some(Mood::Feasting { dances, .. }) => {
                    (if *dances { "dances" } else { "feasts" }).into()
                }
                None => "idles".into(),
            };
            let who = name(mob.id);
            tell(&mut story, &who, tick, now);
            if memory(mob, ADMIRES).is_some() {
                tell(&mut story, &format!("{who} gold"), tick, "admires".into());
            } else if story.contains_key(&format!("{who} gold")) {
                tell(&mut story, &format!("{who} gold"), tick, "idles".into());
            }
        }
    }
    story
}

/// The recording's version of the same.
fn told(body: &str, until: i64) -> Story {
    let mut story = Story::new();
    let mut minds: BTreeMap<&str, [Option<&str>; 5]> = BTreeMap::new();
    let mut now = 0;
    let end = |minds: &BTreeMap<&str, [Option<&str>; 5]>, story: &mut Story, tick| {
        for (who, [flees, fights, feasts, dances, admires]) in minds {
            let mood = match (flees, fights, feasts, dances) {
                (Some(from), ..) => format!("flees {from}"),
                (_, Some(foe), ..) => format!("fights {foe}"),
                (_, _, _, Some(_)) => "dances".into(),
                (_, _, Some(_), _) => "feasts".into(),
                _ => "idles".into(),
            };
            tell(story, who, tick, mood);
            let gold = format!("{who} gold");
            if admires.is_some() {
                tell(story, &gold, tick, "admires".into());
            } else if story.contains_key(&gold) {
                tell(story, &gold, tick, "idles".into());
            }
        }
    };
    for row in body.lines() {
        let f: Vec<_> = row.split(' ').collect();
        match f[..] {
            ["t", tick, ..] => {
                end(&minds, &mut story, now);
                now = tick.parse().unwrap();
                if now > until {
                    return story;
                }
            }
            [
                "at",
                who,
                "piglin" | "piglin_brute" | "hoglin" | "zoglin",
                ..,
            ] => {
                minds.entry(who).or_default();
            }
            ["gone" | "removed", who, ..] => drop(minds.remove(who)),
            ["thinks", who, what, value, ..] => {
                let Some(mind) = minds.get_mut(who) else {
                    continue;
                };
                let slot = match what {
                    "avoid_target!" => 0,
                    "attack_target" => 1,
                    "celebrate_location!" => 2,
                    "dancing!" => 3,
                    "admiring_item!" => 4,
                    _ => continue,
                };
                mind[slot] = Some(value).filter(|value| *value != "-");
            }
            _ => {}
        }
    }
    end(&minds, &mut story, now);
    story
}

/// When somebody took to something, and for how long. Without an
/// end it went on for at least that long.
#[derive(Clone, Copy, Debug)]
struct Spell {
    from: i64,
    lasts: i64,
    ends: bool,
}

fn spells<'a>(story: &'a Story, who: &str, until: i64) -> Vec<(&'a str, Spell)> {
    let told = story.get(who).map_or(&[][..], Vec::as_slice);
    let mut spells: Vec<(&str, Spell)> = Vec::new();
    for (at, (from, what)) in told.iter().enumerate() {
        if what != "idles" {
            let end = told.get(at + 1).map(|(end, _)| *end);
            // Vanilla sometimes clears and reacquires the same target one tick apart.
            let mut start = *from;
            if what.starts_with("fights ")
                && at >= 2
                && told[at - 1].1 == "idles"
                && told[at - 1].0 + 1 == *from
                && told[at - 2].1 == *what
            {
                start = spells.pop().unwrap().1.from;
            }
            spells.push((
                what,
                Spell {
                    from: start,
                    lasts: end.unwrap_or(until) - start,
                    ends: end.is_some(),
                },
            ));
        }
    }
    spells
}

/// What a plot says about how long a mood lasts.
#[derive(Clone, Copy, PartialEq)]
enum Pace {
    /// They can walk, so they lose sight of what they run from and take their
    /// time to reach their gold.
    Free,
    Still,
    /// A young piglin that was hit runs for just as long each time.
    Fixed,
}

/// Whether two spells could be of one kind. A fight ends as the blows fall,
/// so only the others are held to their length.
fn alike(what: &str, a: Spell, b: Spell, pace: Pace) -> bool {
    let near = |a: i64, b: i64| (a - b).abs() <= LOOK;
    let flees = what.starts_with("flees ") && pace != Pace::Fixed;
    let free = what.starts_with("fights ") || pace == Pace::Free && (flees || what == "admires");
    let whole = if flees { *FRIGHT.start() } else { FEAST };
    let cut_short = |spell: Spell| spell.lasts < whole && pace != Pace::Fixed && what != "admires";
    let lasting = match (a.ends, b.ends) {
        // Both were cut short by something they saw.
        (true, true) if cut_short(a) && cut_short(b) => near(a.from + a.lasts, b.from + b.lasts),
        (true, true) if flees => FRIGHT.contains(&a.lasts) && FRIGHT.contains(&b.lasts),
        (true, true) => (a.lasts - b.lasts).abs() <= 1,
        // One that never let up isn't of a kind with one that did.
        (true, false) if flees => b.lasts <= *FRIGHT.end(),
        (false, true) if flees => a.lasts <= *FRIGHT.end(),
        (true, false) => a.lasts >= b.lasts,
        (false, true) => b.lasts >= a.lasts,
        (false, false) => true,
    };
    near(a.from, b.from) && (free || lasting)
}

/// How two stories differ beyond the odd second.
fn differs(ours: &Story, theirs: &Story, until: i64, pace: Pace) -> Vec<String> {
    let mut wrong = Vec::new();
    for who in theirs.keys().chain(ours.keys()) {
        let (mine, other) = (spells(ours, who, until), spells(theirs, who, until));
        let same = mine.len() == other.len()
            && mine
                .iter()
                .zip(&other)
                .enumerate()
                .all(|(i, (&(what, mut a), &(want, mut b)))| {
                    // A fight can resume as soon as a randomly timed fright ends.
                    if i > 0 && what.starts_with("fights ") && mine[i - 1].0.starts_with("flees ") {
                        let (ours, theirs) = (mine[i - 1].1, other[i - 1].1);
                        a.from -= ours.from + ours.lasts;
                        b.from -= theirs.from + theirs.lasts;
                    }
                    // A piglin that had to walk for gold can resume a fight
                    // only once it puts the gold away.
                    if pace == Pace::Free && what.starts_with("fights ") {
                        let gold = format!("{who} gold");
                        let delay = |story: &Story, from: i64| {
                            let end = spells(story, &gold, until)
                                .into_iter()
                                .map(|(_, s)| s.from + s.lasts)
                                .rfind(|&end| end <= from);
                            from - end.unwrap_or_default()
                        };
                        a.from = delay(ours, a.from);
                        b.from = delay(theirs, b.from);
                    }
                    what == want && alike(what, a, b, pace)
                });
        let line = format!("  {who}: got {mine:?}, want {other:?}");
        if !same && !wrong.contains(&line) {
            wrong.push(line);
        }
    }
    wrong
}

#[test]
fn piglins_match_vanilla() {
    let mut plots_by_name = BTreeMap::new();
    for plot in plots(PLOTS) {
        let name = plot.name.clone();
        assert!(
            plots_by_name.insert(name.clone(), plot).is_none(),
            "duplicate piglin case {name}"
        );
    }
    let Some(path) = std::env::var_os("GLOWBERRY_PIGLIN_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let only = std::env::var("GLOWBERRY_PIGLIN_CASE").unwrap_or_default();
    let (_dir, mut watch) = Watch::open();
    let (mut cases, mut again, mut wrong) = (0, 0, Vec::new());
    let mut samples = BTreeMap::<&str, [i64; 4]>::new();
    for case in trace.split("\ncase ").skip(1) {
        let (head, body) = case.split_once('\n').unwrap();
        let (name, start) = head.split_once(' ').unwrap();
        let start = start.parse().unwrap();
        if !name.contains(&*only) {
            continue;
        }
        let Some(plot) = plots_by_name.get(name) else {
            continue;
        };
        let ticks = body
            .lines()
            .filter_map(|row| {
                row.strip_prefix("t ")?
                    .split(' ')
                    .next()?
                    .parse::<i64>()
                    .ok()
            })
            .max()
            .unwrap();
        // Some plots only report the feast or the gold.
        let feast = !plot
            .actions
            .iter()
            .any(|(_, verb, rest)| verb == "watch" && rest.contains("attack_target"));
        // No two hunts go the same way once the blows fall.
        let scripted = plot
            .actions
            .iter()
            .any(|(_, verb, rest)| verb == "cmd" && rest.starts_with("damage "));
        let ticks = if name.starts_with("hunt_") && !scripted {
            ticks.min(30)
        } else if name.starts_with("stand_") {
            // The trace falls quiet once the pig is chosen. Allow the
            // whole plot for our next look after the stand goes.
            plot.ticks - 1
        } else {
            ticks
        };
        let still = plot.actions.iter().all(|(_, verb, rest)| {
            let quiet = ["movement_speed,base:0", "NoAI:1b", "summon item"];
            verb != "cmd"
                || !rest.starts_with("summon ")
                || quiet.iter().any(|word| rest.contains(word))
        });
        let pace = match still {
            _ if name == "hit_young_piglin" => Pace::Fixed,
            true => Pace::Still,
            false => Pace::Free,
        };
        let most = if name.contains("_sample_") {
            SAMPLE_GOES
        } else {
            GOES
        };
        let mut goes = 0;
        let differ = loop {
            let mut ours = play(&mut watch, plot, start, ticks + 1);
            let mut theirs = told(body, ticks);
            if feast {
                for (_, mood) in ours.values_mut().chain(theirs.values_mut()).flatten() {
                    if !["feasts", "dances", "admires"].contains(&mood.as_str()) {
                        *mood = "idles".into();
                    }
                }
            }
            let mut differ = differs(&ours, &theirs, ticks, pace);
            if name == "call_piglin" {
                for who in ["E1", "E2", "E3", "E4", "E5"] {
                    if ours.get(who) != theirs.get(who) {
                        differ.push(format!("{who} took up the grudge late"));
                    }
                }
            }
            if let Some((group, _)) = name.split_once("_sample_") {
                // A look has a random phase. Count each seed once, even if a
                // separate fright or fight needs another go.
                if goes == 0 {
                    let sample =
                        |story: &Story| spells(story, "E0 gold", ticks).first().map(|s| s.1);
                    let [count, missed, start, length] = samples.entry(group).or_default();
                    if let (Some(a), Some(b)) = (sample(&ours), sample(&theirs)) {
                        *count += 1;
                        *start += a.from - b.from;
                        if a.ends || b.ends {
                            *length += a.lasts - b.lasts;
                        }
                    } else {
                        // A stroll can take it away before it sees the item.
                        *missed += 1;
                    }
                }
            } else if ours.get("E0 gold") != theirs.get("E0 gold") {
                // It can spot an item during its one tick pickup delay.
                let delayed = plot
                    .actions
                    .iter()
                    .any(|(_, _, line)| line.contains("PickupDelay:1s"));
                let same_pickup = match (
                    spells(&ours, "E0 gold", ticks).as_slice(),
                    spells(&theirs, "E0 gold", ticks).as_slice(),
                ) {
                    ([(_, a)], [(_, b)]) => {
                        delayed
                            && a.ends
                            && b.ends
                            && (a.from - b.from).abs() <= 1
                            && a.from + a.lasts == b.from + b.lasts
                    }
                    _ => false,
                };
                if !same_pickup {
                    differ.push(format!(
                        "gold: got {:?}, want {:?}",
                        ours.get("E0 gold"),
                        theirs.get("E0 gold")
                    ));
                }
            }
            goes += 1;
            if goes == 1 && most == SAMPLE_GOES && !differ.is_empty() {
                again += 1;
            }
            if differ.is_empty() || goes == most {
                break differ;
            }
            println!("again: {name}\n{}", differ.join("\n"));
        };
        if !differ.is_empty() {
            wrong.push(format!("{name}\n{}", differ.join("\n")));
        }
        cases += 1;
    }
    println!("{again} samples needed a second go");
    if again > SECOND_GOES {
        wrong.push(format!("{again} samples needed a second go"));
    }
    // Four ticks covers the sampling error of 64 looks spread over 20 ticks.
    // The walk to the gold varies too, so allow eight ticks on the duration.
    for (group, [count, missed, start, length]) in samples {
        if count + missed < SEEDS && !only.is_empty() {
            continue;
        }
        if missed > 6 || count + missed != SEEDS {
            wrong.push(format!("{group}: {count} timed, {missed} missed"));
        } else if start.abs() > 4 * count || length.abs() > 8 * count {
            wrong.push(format!(
                "{group}: mean difference over {count} seeds, start {:+.2}, duration {:+.2}",
                start as f64 / count as f64,
                length as f64 / count as f64
            ));
        }
    }
    assert!(cases > 0);
    assert!(
        wrong.is_empty(),
        "{} of {cases}:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// A wall hides neither the blow nor who dealt it.
#[test]
fn a_hit_piglin_calls_the_others_through_a_wall() {
    let (_dir, mut watch) = Watch::open();
    let plot = plots(PLOTS)
        .into_iter()
        .find(|plot| plot.name == "hit_piglin_by_player")
        .unwrap();
    let story = play(&mut watch, &plot, 0, 60);
    // Three in the open, and one with stone all round it.
    for who in ["E1", "E2", "E3", "E14"] {
        let told = &story[who];
        assert!(
            told.iter()
                .any(|(tick, mood)| *tick == 45 && mood == "fights P0"),
            "{who}: {story:?}"
        );
    }
}

#[test]
fn a_piglin_admires_the_ingot_for_120_ticks() {
    let (_dir, mut watch) = Watch::open();
    let plot = plots(PLOTS)
        .into_iter()
        .find(|p| p.name == "admire_clock")
        .unwrap();
    let story = play(&mut watch, &plot, 0, 145);
    assert_eq!(
        story["E0 gold"],
        [(20, "admires".into()), (140, "idles".into())]
    );
}

#[test]
fn nobody_dances_over_a_player() {
    let (_dir, mut watch) = Watch::open();
    let plot = plots(PLOTS)
        .into_iter()
        .find(|plot| plot.name == "forgive_true_near")
        .unwrap();
    // Over a hoglin they would, had it died at this time.
    let story = play(&mut watch, &plot, 1_128_221, 90);
    assert_eq!(story["E0"].last(), Some(&(80, "feasts".into())));
}

#[test]
fn a_second_spell_counts_even_after_a_pause() {
    let mut once = Story::new();
    tell(&mut once, "E0", 1, "fights P0".into());
    tell(&mut once, "E0", 10, "idles".into());
    let mut twice = once.clone();
    tell(&mut twice, "E0", 12, "fights P0".into());
    assert!(!differs(&twice, &once, 20, Pace::Still).is_empty());
}

#[test]
fn only_willing_hunters_join_and_zoglins_pick_visible_prey() {
    let (_dir, mut watch) = Watch::open();
    for (case, yes, no) in [
        ("mixed_hunt", "E1", "E3"),
        ("enemy_wall", "E0", "E1"),
        ("enemy_player", "E0", "E1"),
    ] {
        let plot = plots(PLOTS).into_iter().find(|p| p.name == case).unwrap();
        let story = play(&mut watch, &plot, 0, 40);
        let foe = match case {
            "mixed_hunt" => "fights E0",
            "enemy_wall" => "fights E2",
            _ => "fights E1",
        };
        assert!(
            story[yes].iter().any(|(_, mood)| mood == foe),
            "{case}: {story:?}"
        );
        assert!(spells(&story, no, 40).is_empty(), "{case}: {story:?}");
    }
}

#[test]
fn zoglin_passes_over_hidden_and_removed_stands() {
    let (_dir, mut watch) = Watch::open();
    let plots = plots(PLOTS);
    for (case, first) in [
        ("stand_near_Marker", "fights E2"),
        ("stand_near_Invisible", "fights E2"),
        ("stand_near_Invulnerable", "fights E2"),
        ("stand_near_Small", "fights E1"),
        ("stand_plain", "fights E1"),
    ] {
        let plot = plots.iter().find(|p| p.name == case).unwrap();
        let story = play(&mut watch, plot, 0, 130);
        let fights = spells(&story, "E0", 130);
        assert_eq!(fights.first().unwrap().0, first, "{case}");
        assert_eq!(fights.last().unwrap().0, "fights E2", "{case}");
    }
    // Kill the stand on a look tick, while its slot is still in the section.
    let plot = plots.iter().find(|p| p.name == "stand_plain").unwrap();
    watch.begin(plot, 0);
    act(&mut watch, plot, 0);
    let (hunter, stand, pig) = (watch.find("E0"), watch.find("E1"), watch.find("E2"));
    let game = &mut watch.replay.game;
    game.entities.discard(stand);
    let mob = game.entities.mob_mut(hunter);
    mob.ticks = (-mob.id).rem_euclid(20) as u32;
    let hostile = mob.ty.hostile.as_ref().unwrap();
    game.hostile_goal(hunter, hostile);
    assert_eq!(
        game.entities.mob(hunter).goal_target,
        game.entities.mob(pig).id
    );
}
