//! Replays the fox plots against recordings. When a fox starts on something
//! is a matter of chance, but what follows isn't.

use std::collections::{HashMap, HashSet};

use crate::{
    entity::{
        mob::{
            Mob,
            vanilla::fox::{self, Act, SITTING, SLEEPING, act},
        },
        saved::StoredEntity,
    },
    game::{
        Game,
        entity_chunks::tests::TestWorld,
        mobs::{
            allay::tests::{Watch, parsed},
            fox::RUN,
            replay::{Case, cases, look_on, recorded, seen},
        },
        trials::tests::{Plot, plots},
    },
};
use glowberry_data::SoundEventId;
use glowberry_protocol::{Clientbound, Reader, packets::block::Sound};

/// What there is to say about a plot, with the tick each thing happened on.
type Story = Vec<(i64, String)>;

/// Calls come at random, and so does every look around, every mouthful and
/// every growl.
fn telling(line: String) -> Option<String> {
    let f = line.split(' ').collect::<Vec<_>>();
    let sound = f[0].contains("entity.fox.") || f[0].contains("pick_berries");
    let quiet = [
        "ambient", "screech", "sleep", "step", "aggro", "eat", "sniff",
    ];
    match f[0] {
        "damage" if f[1] == "P0" => None,
        "damage" | "wears" | "lies" => Some(line),
        _ if line.ends_with(" runs 1") => Some(line),
        "shows" => {
            let (key, value) = f[2].split_once('=')?;
            let value = i32::from(value.parse::<i32>().ok()? as u8);
            match key {
                "0" => Some(format!("{} burns {}", f[1], value & 1)),
                "15" => Some(format!("{} fights {}", f[1], value & 4)),
                "19" => Some(format!("{} looks {}", f[1], value & !1)),
                _ => None,
            }
        }
        _ if sound && !quiet.iter().any(|own| f[0].ends_with(own)) => {
            let name = f[0].rsplit_once(':').unwrap().1;
            Some(format!("{name} {}", f[f.len() - 2]))
        }
        _ => None,
    }
}

/// Adds a tick's lines, leaving out whatever changes nothing.
fn tell(story: &mut Story, tick: i64, lines: Vec<String>) {
    let mut lines = lines.into_iter().filter_map(telling).collect::<Vec<_>>();
    lines.sort();
    for line in lines.into_iter().rev() {
        let subject = line.rsplit_once(' ').unwrap().0;
        let mut before = story.iter().rev();
        let last = before.find(|(_, old)| old.rsplit_once(' ').unwrap().0 == subject);
        let state = [" looks ", " fights ", " runs ", " burns "]
            .iter()
            .any(|own| line.contains(own));
        let known = last.map_or(line.ends_with(" 0"), |(_, old)| *old == line);
        if !(state && known) {
            story.push((tick, line));
        }
    }
}

/// Where each fox is.
type Places = HashMap<String, [f64; 3]>;

fn places(game: &Game, names: &HashMap<i32, String>) -> Places {
    let mobs = game
        .entities
        .mob_slots()
        .map(|slot| game.entities.mob(slot));
    let foxes = mobs.filter(|mob| mob.type_id.name() == "minecraft:fox" && mob.health > 0.);
    let named = foxes.filter_map(|mob| Some((names.get(&mob.id)?.clone(), mob.pos)));
    named.collect()
}

fn recorded_places(rows: &[&str]) -> Places {
    let foxes = rows.iter().filter_map(|row| {
        let (name, rest) = row.strip_prefix("at ")?.split_once(" fox ")?;
        let mut n = rest.split(' ').map(|n| n.parse().unwrap());
        Some((name.to_owned(), std::array::from_fn(|_| n.next().unwrap())))
    });
    foxes.collect()
}

/// What lies on the ground and who may pick it up when, if a plot is about
/// that. How much a kill drops is up to chance.
fn litter(plot: &Plot, tick: i64, watch: &Watch, rows: &[&str]) -> [Vec<String>; 2] {
    let kill = plot.name.starts_with("kill");
    if !kill && !plot.name.starts_with("swap") {
        return Default::default();
    }
    let line = |name: &str, id: &str, count: i32, delay: String, thrower: &str| match kill {
        true => format!("lies {id} {}", if count > 3 { "many" } else { "few" }),
        false => format!("lies {name} {count} {id} {delay} {thrower}"),
    };
    let game = &watch.replay.game;
    let items = game.entities.all_slots();
    let items = items.filter(|slot| slot.pool() == crate::entity::ITEMS);
    let ours = items.map(|slot| {
        let item = game.entities.item(slot);
        let known = |uuid: Option<u128>| uuid.and_then(|uuid| watch.names.get(&uuid));
        let delay = match item.pickup_delay {
            0 => "0".into(),
            delay => format!("until {}", tick + i64::from(delay)),
        };
        let thrower = known(item.thrower).map_or("null".into(), |name| format!("{name:?}"));
        let name = &watch.names[&game.entities.identity(slot).1];
        let stack = &item.stack;
        line(name, stack.item().name(), stack.count(), delay, &thrower)
    });
    let theirs = rows.iter().filter_map(|row| {
        let (name, rest) = row.strip_prefix("stack ")?.split_once(' ')?;
        let (stack, rest) = rest.split_once("} ")?;
        let (delay, thrower) = rest.rsplit_once(' ')?;
        let stack = parsed(&format!("{stack}}}"));
        let stack = stack.as_compound()?;
        let (id, count) = (stack.str("id")?, stack.int("count")?);
        Some(line(name, id, count, delay.into(), thrower))
    });
    [ours.collect(), theirs.collect()]
}

/// Whoever went further along the ground in a tick than a fox does unless
/// it is running away.
fn runners(before: &Places, now: &Places) -> Vec<String> {
    let far = |name: &String, to: &[f64; 3]| {
        before
            .get(name)
            .is_some_and(|from| from[1] == to[1] && (to[0] - from[0]).hypot(to[2] - from[2]) > RUN)
    };
    let ran = now.iter().filter(|(name, to)| far(name, to));
    ran.map(|(name, _)| format!("{name} runs 1")).collect()
}

/// What happens in a plot here and in vanilla.
fn play(watch: &mut Watch, case: &Case) -> [Story; 2] {
    let Case { plot, start, ticks } = case;
    let mut stories = [Story::new(), Story::new()];
    let mut stood = [Places::new(), Places::new()];
    let mut lain = [(); 2].map(|_| HashSet::new());
    let none = Vec::new();
    watch.begin(plot, *start);
    for tick in 0..=plot.ticks {
        watch.act_all(plot, tick);
        watch.tick(*start, tick);
        watch.name();
        let rows = ticks.get(&tick).unwrap_or(&none);
        let game = &watch.replay.game;
        let now = [places(game, &watch.ids), recorded_places(rows)];
        let mut lines = [
            seen(&mut watch.replay.packets[0], &watch.ids),
            recorded(rows, 0),
        ];
        let litter = litter(plot, tick, watch, rows);
        for ((lines, lain), litter) in lines.iter_mut().zip(&mut lain).zip(litter) {
            lines.extend(litter.into_iter().filter(|line| lain.insert(line.clone())));
        }
        // Vanilla dresses whoever was just summoned.
        lines[1].retain(|line| tick >= 5 || !line.starts_with("wears"));
        for (((story, stood), now), mut lines) in
            stories.iter_mut().zip(&mut stood).zip(now).zip(lines)
        {
            lines.extend(runners(stood, &now));
            // One that keeps still isn't in the recording.
            stood.extend(now);
            lines.retain(|line| {
                let own = |name: &String| line.split(' ').nth(1) == Some(name);
                !["shows", "wears"].iter().any(|kind| line.starts_with(kind))
                    || stood.keys().any(own)
                    // A bite or a blow can set anyone alight. The axe kills at
                    // once, and only vanilla shows a body on fire.
                    || !plot.name.starts_with("kill_axe")
                        && telling(line.clone()).is_some_and(|told| told.contains(" burns "))
            });
            tell(story, tick, lines);
        }
    }
    stories
}

/// What it ate, picked up and ran from. An item shows a tick later in
/// vanilla and a fox takes a moment to get going.
fn loose(line: &str) -> bool {
    line.starts_with("wears") || line.ends_with(" runs 1")
}

/// Each thing once, in the order it first happened.
fn order(story: &Story, wanted: impl Fn(&str) -> bool) -> Vec<&str> {
    let mut seen = Vec::new();
    for (_, line) in story {
        if wanted(line) && !seen.contains(&line.as_str()) {
            seen.push(line);
        }
    }
    seen
}

/// Whether two stories tell of the same thing, whenever it began.
fn agree(name: &str, ours: &Story, theirs: &Story) -> bool {
    let both = [ours, theirs];
    let same = |wanted: &dyn Fn(&str) -> bool| {
        let [ours, theirs] = both.map(|story| order(story, wanted));
        ours == theirs
    };
    // The way there, a nap and how many berries or bites it gets are up to
    // chance.
    let chancy = ["run", "nap", "wake", "guard", "bush", "prey", "kill"];
    if chancy.iter().any(|kind| name.starts_with(kind)) {
        let woke = both.map(|story| {
            let woke = story.iter().find(|(_, line)| line == "E0 looks 0");
            woke.map(|&(tick, _)| tick)
        });
        let together = match woke {
            // Vanilla lights the place on a thread of its own, so it learns of a
            // lost roof whenever that is done.
            [Some(ours), Some(theirs)] if name == "wake_roof" => (300..=theirs).contains(&ours),
            [Some(ours), Some(theirs)] => (ours - theirs).abs() <= 3,
            [ours, theirs] => ours == theirs,
        };
        // Our zombies never bite a fox back.
        let kept = |line: &str| {
            !name.starts_with("guard")
                || [" looks 128", " fights 4", "damage E1", ".bite "]
                    .iter()
                    .any(|own| line.contains(own))
        };
        return together && same(&loose) && same(&|line| !loose(line) && kept(line));
    }
    let [ours, theirs] = both.map(|story| {
        let exact = story.iter().filter(|(_, line)| !loose(line));
        let exact = exact.collect::<Vec<_>>();
        let first = exact.first().map_or(0, |(tick, _)| *tick);
        let spans = exact
            .into_iter()
            .map(|(tick, line)| (tick - first, line.clone()));
        spans.collect::<Vec<_>>()
    });
    ours == theirs && same(&loose)
}

fn shown(story: &Story) -> String {
    let story = story.iter().map(|(tick, line)| format!("{tick}: {line}"));
    story.collect::<Vec<_>>().join("; ")
}

#[test]
fn matches_vanilla_fox_trace() {
    let Some(path) = std::env::var_os("GLOWBERRY_FOX_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let script = include_str!("../../../../../../tools/mob-probe/foxes.txt");
    let only = std::env::var("GLOWBERRY_FOX_CASE").unwrap_or_default();
    let (_dir, mut watch) = Watch::open();
    watch.replay.game.players[0].spawn_protection = 0;
    look_on(&mut watch.replay.game);
    let mut failures = Vec::new();
    let cases = cases(script, &trace, &only);
    for case in &cases {
        let name = &case.plot.name;
        let mut told = vec![format!("=== {name}")];
        let mut left = 10;
        let mut agreed = 0;
        loop {
            let [ours, theirs] = play(&mut watch, case);
            // Where nothing happens, a stray walk can still take it somewhere.
            let quiet = theirs.is_empty();
            if told.len() == 1 {
                told.push(format!("  vanilla {}", shown(&theirs)));
                left = if quiet { 3 } else { left };
            }
            told.push(format!("  ours    {}", shown(&ours)));
            left -= 1;
            agreed += u32::from(agree(name, &ours, &theirs));
            if agreed > u32::from(quiet) {
                break;
            }
            if left == 0 {
                failures.push(told.join("\n"));
                break;
            }
        }
    }
    watch.replay.game.world.shutdown();
    println!(
        "{} of {} plots agree",
        cases.len() - failures.len(),
        cases.len()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// What each fox of a crowd does with its time: how often it sits down, how
/// many ticks it spends sitting and sleeping, how often it sets off and how
/// many cells its routes have.
#[derive(Default)]
struct Pastime {
    foxes: HashMap<String, (u8, [f64; 5])>,
    screeches: f64,
}

impl Pastime {
    /// Takes what each fox shows at the end of a tick.
    fn note(&mut self, shown: impl Iterator<Item = (String, u8)>) {
        for (name, flags) in shown {
            let (before, [sits, seated, asleep, ..]) = self.foxes.entry(name).or_default();
            *sits += f64::from((flags & !*before) & SITTING);
            *seated += f64::from(flags & SITTING);
            *asleep += f64::from((flags / SLEEPING) & 1);
            *before = flags;
        }
    }

    fn sets_off(&mut self, name: String, cells: usize) {
        let (_, [.., walks, length]) = self.foxes.entry(name).or_default();
        *walks += 1.;
        *length += cells as f64;
    }

    /// The mean of each habit over the crowd and the square of its standard
    /// error. Screeches are rare enough for their number to vary as much as
    /// its own size.
    fn habits(&self) -> [(f64, f64); 6] {
        let count = self.foxes.len() as f64;
        let habit = |index: usize| {
            let each = self.foxes.values().map(|(_, habits)| habits[index]);
            let mean = each.clone().sum::<f64>() / count;
            let spread = each.map(|n| (n - mean).powi(2)).sum::<f64>();
            (mean, spread / (count - 1.) / count)
        };
        let screeches = (self.screeches / count, self.screeches / count / count);
        let [sits, seated, asleep, walks, cells] = std::array::from_fn(habit);
        [sits, seated, asleep, screeches, walks, cells]
    }
}

#[test]
fn foxes_keep_vanilla_habits() {
    let Some(path) = std::env::var_os("GLOWBERRY_FOX_HABITS") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let script = include_str!("../../../../../../tools/mob-probe/fox-habits.txt");
    let (_dir, mut watch) = Watch::open();
    look_on(&mut watch.replay.game);
    let mut wrong = Vec::new();
    for Case {
        mut plot, ticks, ..
    } in cases(script, &trace, "")
    {
        let mut theirs = Pastime::default();
        let mut shown = HashMap::new();
        for tick in 0..plot.ticks {
            for line in ticks
                .get(&tick)
                .map_or(Vec::new(), |rows| recorded(rows, 0))
            {
                let f = line.split(' ').collect::<Vec<_>>();
                theirs.screeches += f64::from(u8::from(f[0].ends_with("fox.screech")));
                if let Some(flags) = f.get(2).and_then(|f| f.strip_prefix("19=")) {
                    shown.insert(f[1].to_owned(), flags.parse::<i32>().unwrap() as u8);
                }
            }
            for row in ticks.get(&tick).into_iter().flatten() {
                if let Some(route) = row.strip_prefix("route ") {
                    let f = route.split(' ').collect::<Vec<_>>();
                    shown.entry(f[0].to_owned()).or_default();
                    // Ours never sets off for where it stands.
                    let cells = f[7].parse().unwrap();
                    if cells > 1 {
                        theirs.sets_off(f[0].to_owned(), cells);
                    }
                }
            }
            theirs.note(shown.iter().map(|(name, flags)| (name.clone(), *flags)));
        }
        let routed = plot.actions.iter().any(|(_, verb, _)| verb == "routes");
        let mut routes = HashMap::new();
        let mut ours = Pastime::default();
        watch.gather(&mut plot);
        watch.play(&plot, plot.ticks, |watch| {
            let heard = seen(&mut watch.replay.packets[0], &watch.ids);
            let screech = |line: &&String| line.contains("fox.screech");
            ours.screeches += heard.iter().filter(screech).count() as f64;
            let entities = &watch.replay.game.entities;
            let foxes = entities.mob_slots().map(|slot| entities.mob(slot));
            let foxes = foxes.collect::<Vec<_>>();
            for fox in foxes.iter().filter(|_| routed) {
                let Some((cells, next)) = fox.route() else {
                    routes.remove(&fox.id);
                    continue;
                };
                let old = routes.insert(fox.id, (cells.to_vec(), next));
                if old.is_none_or(|(old, before)| old != cells || before > next) {
                    ours.sets_off(fox.id.to_string(), cells.len());
                }
            }
            ours.note(foxes.iter().map(|fox| (fox.id.to_string(), fox.state[0])));
        });
        let names = [
            "sits",
            "ticks sitting",
            "ticks asleep",
            "screeches",
            "routes",
            "cells",
        ];
        for ((name, ours), theirs) in names.into_iter().zip(ours.habits()).zip(theirs.habits()) {
            let apart = (ours.0 - theirs.0).abs() / (ours.1 + theirs.1).sqrt().max(1e-9);
            let line = format!(
                "{}: {:.2} {name} against {:.2}, {apart:.1} standard errors apart",
                plot.name, ours.0, theirs.0
            );
            println!("{line}");
            // In a pen they all do much the same, so the error is tiny there.
            let leeway = match name {
                "routes" | "cells" => theirs.0 * 0.2,
                _ => 0.,
            };
            if apart > 4. && (ours.0 - theirs.0).abs() > leeway {
                wrong.push(line);
            }
        }
    }
    watch.replay.game.world.shutdown();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

fn fox() -> Mob {
    Mob::new(crate::entity::mob::test_type(fox::NAME), 1, [0.; 3])
}

#[test]
fn a_fox_saves_whom_it_trusts_but_not_what_it_hunts() {
    let (_dir, mut watch) = Watch::open();
    let plot =
        &plots("case 2 2\n0 cmd summon fox 8.5 160 8.5 {Type:snow,Trusted:[[I;0,0,0,1]]}")[0];
    watch.play(plot, 1, |_| {});
    let slot = watch.find("E0");
    let game = &mut watch.replay.game;
    let mob = game.entities.mob_mut(slot);
    fox::trust(mob, 2);
    fox::trust(mob, 3);
    fox::begin(mob, Act::Pounce, 0);
    fox::show(mob, fox::POUNCING | fox::CROUCHING, true);
    fox::mind_mut(mob).prey = 7;
    let nbt = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
    let registry = game.world.mob_registry();
    let saved = StoredEntity::read_counting(nbt, registry, &mut Default::default());
    let Ok(StoredEntity::Mob(back)) = saved else {
        panic!("lost a fox")
    };
    assert!(fox::snowy(&back));
    assert_eq!(act(&back), Act::Idle);
    assert!(fox::has(&back, fox::CROUCHING) && !fox::has(&back, fox::POUNCING));
    let mind = fox::mind(&back).unwrap();
    // A third friend took the second one's place.
    assert_eq!((mind.trusted, mind.prey), ([Some(1), Some(3)], 0));
    watch.replay.game.world.shutdown();
}

#[test]
fn a_fox_with_nothing_on_its_mind_owns_no_record() {
    let mut mob = fox();
    fox::mind_mut(&mut mob).prey = 7;
    fox::tidy(&mut mob);
    assert!(mob.data.is_some());
    fox::mind_mut(&mut mob).prey = 0;
    fox::tidy(&mut mob);
    assert!(mob.data.is_none());
}

/// Plays the first plot of a script to its end.
fn staged(script: &str, each: impl FnMut(&mut Watch)) -> (TestWorld, Watch) {
    let (dir, mut watch) = Watch::open();
    let plot = &plots(script)[0];
    watch.play(plot, plot.ticks, each);
    (dir, watch)
}

#[test]
fn a_fox_forgets_a_fight_once_it_is_over() {
    let (_dir, watch) = staged(
        "case bites 300
        0 cmd time set midnight
        0 cmd gamerule mob_drops false
        0 cmd summon chicken 8.5 160 11.5 {NoAI:1b,Health:4f}
        2 cmd summon fox 8.5 160 8.5",
        |_| {},
    );
    let game = &watch.replay.game;
    assert_eq!(game.entities.mob_slots().count(), 1);
    assert!(game.entities.mob(watch.find("E1")).data.is_none());
    watch.replay.game.world.shutdown();
}

#[test]
fn a_fox_takes_one_and_leaves_the_rest_lying() {
    let (_dir, watch) = staged(
        r#"case takes 24
        0 cmd fill 7 160 7 9 162 9 glass hollow
        3 cmd summon fox 8.5 160 8.5 {CanPickUpLoot:1b}
        20 cmd summon item 8.5 160 8.5 {Item:{id:"minecraft:apple",count:5}}"#,
        |_| {},
    );
    let entities = &watch.replay.game.entities;
    let rest = entities.item(watch.find("E1"));
    assert_eq!((rest.stack.count(), rest.pickup_delay), (4, 0));
    let mob = entities.mob(watch.find("E0"));
    assert_eq!(mob.equipment("mainhand").count(), 1);
    // It is sure to drop that, but counts towards the spawn caps as before.
    assert_eq!(mob.equipment_drop_chance("mainhand"), 2.);
    let kept = mob.extra.as_ref().unwrap().bool("PersistenceRequired");
    assert_ne!(kept, Some(true));
    watch.replay.game.world.shutdown();
}

#[test]
fn a_meal_is_heard_from_a_neutral_mob_and_leaves_no_trace() {
    let mut heard = Vec::new();
    let (_dir, watch) = staged(
        r#"case eats 640
        0 cmd time set midnight
        0 at 0 8.5 165 1.5
        0 cmd fill 6 159 6 10 162 10 glass hollow
        2 cmd summon fox 8.5 160 8.5 {equipment:{mainhand:{id:"minecraft:apple",count:1}}}"#,
        |watch| {
            while let Ok(body) = watch.replay.packets[0].try_recv() {
                let mut reader = Reader::new(&body);
                if reader.varint().unwrap() != Sound::ID {
                    continue;
                }
                let sound = SoundEventId((reader.varint().unwrap() - 1) as u16).name();
                let source = reader.varint().unwrap();
                reader.bytes(12).unwrap();
                let volume = f32::from_be_bytes(reader.bytes(4).unwrap().try_into().unwrap());
                if sound == "minecraft:entity.generic.eat" {
                    heard.push((source, volume));
                }
            }
        },
    );
    let [first, second] = heard[..] else {
        panic!("{heard:?}")
    };
    assert!([(6, 0.5), (6, 1.)].contains(&first));
    assert_eq!(second, (6, 1.));
    let mob = watch.replay.game.entities.mob(watch.find("E0"));
    assert!(
        mob.extra
            .as_ref()
            .is_none_or(|extra| !extra.contains("equipment"))
    );
    watch.replay.game.world.shutdown();
}

#[test]
fn a_litter_shares_a_coat_and_its_third_member_is_young() {
    let biomes = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
    let biome = |name| biomes.id_of(&format!("minecraft:{name}")).unwrap() as u16;
    let litter = fox().ty.hooks.natural_litter.unwrap();
    let mut rng = glowberry_features::random::CarverRandom::new(7);
    for (first, then, snowy) in [("snowy_taiga", "taiga", true), ("taiga", "grove", false)] {
        let mut group = None;
        let ages = [first, then, then, then].map(|name| {
            let mut mob = fox();
            litter(&mut mob, biome(name), &mut group, &mut rng);
            assert_eq!(fox::snowy(&mob), snowy);
            mob.age
        });
        assert!(ages[..2] == [0; 2] && ages[2..].iter().all(|&age| age < 0));
    }
}
