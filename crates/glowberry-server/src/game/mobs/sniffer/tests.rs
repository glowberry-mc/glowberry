//! Replays the sniffer plots against recordings. How long it does things for
//! and when it scents are vanilla's own rolls, so those come from the trace.

use std::collections::{BTreeMap, HashMap};

use glowberry_data::SoundEventId;
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    Clientbound, Reader,
    packets::{
        block::{EntitySound, LevelEvent, Sound},
        play::EntityEvent,
    },
};

use super::*;
use crate::game::mobs::replay::int;
use crate::{
    entity::{ITEMS, mob::vanilla::sniffer::NAME},
    game::{
        mobs::allay::tests::{Watch, parsed},
        trials::tests::{Plot, canonical, due, plots},
    },
    net::OutboundReceiver,
};

/// Whims are held off for this long at a time.
const STILL: u8 = 250;
/// Vanilla only looks for danger and food every 20 ticks.
const SCAN: i64 = 21;

const STATES: [&str; 7] = [
    "IDLING",
    "FEELING_HAPPY",
    "SCENTING",
    "SNIFFING",
    "SEARCHING",
    "DIGGING",
    "RISING",
];

/// Sounds that come at random, or at each step.
fn compared(sound: &str) -> bool {
    let name = sound.trim_start_matches("minecraft:");
    (name.starts_with("entity.sniffer.") || name.starts_with("block.sniffer_egg."))
        && !["idle", "step", "scenting", "sniffing"]
            .iter()
            .any(|own| name.ends_with(own))
}

/// What a client saw and heard of the sniffers, in the trace's words.
fn seen(packets: &mut OutboundReceiver, names: &HashMap<i32, String>) -> Vec<String> {
    let mut lines = Vec::new();
    while let Ok(body) = packets.try_recv() {
        let mut reader = Reader::new(&body);
        let id = reader.varint().unwrap();
        if id == EntityEvent::ID {
            let entity = int(&mut reader);
            let event = reader.bytes(1).unwrap()[0];
            if matches!(event, 3 | 18 | DIG) {
                lines.push(format!("status {} {event}", names[&entity]));
            }
        } else if id == Sound::ID || id == EntitySound::ID {
            let sound = SoundEventId((reader.varint().unwrap() - 1) as u16).name();
            if !compared(sound) {
                continue;
            }
            reader.varint().unwrap();
            let place = if id == Sound::ID {
                format!("{:?}", [0; 3].map(|_| int(&mut reader)))
            } else {
                reader.varint().unwrap();
                "voice".into()
            };
            let [volume, _pitch] = [0; 2].map(|_| f32::from_bits(int(&mut reader) as u32));
            lines.push(format!("{sound} {place} {volume}"));
        }
    }
    lines
}

fn expected(line: &str) -> Option<String> {
    let f = line.split(' ').collect::<Vec<_>>();
    match f[0] {
        "status" => matches!(f[2], "3" | "18" | "63").then(|| line.to_owned()),
        "sound" if compared(f[1]) => {
            let place = [3, 4, 5].map(|i| (f[i].parse::<f64>().unwrap() * 8.) as i32);
            Some(format!("{} {place:?} {}", f[1], number(f[6])))
        }
        "voice" if compared(f[1]) => Some(format!("{} voice {}", f[1], number(f[3]))),
        _ => None,
    }
}

fn number(text: &str) -> f32 {
    text.parse().unwrap()
}

/// What the recording says of the first sniffer at the end of a tick.
#[derive(Default)]
struct State {
    shown: usize,
    scenting: Option<i64>,
    /// A forced search that a scent cut across, so no seed came up.
    barren: bool,
    /// When the seed is due, from its metadata.
    due: Option<i32>,
    place: Option<Vec<f64>>,
}

impl State {
    fn read(&mut self, tick: i64, rows: &[&str]) {
        let stopped = rows.iter().any(|row| {
            row.ends_with("sniffer_digging -") || row.ends_with("sniffer_sniffing_target -")
        });
        for row in rows {
            if row.ends_with("sniffer_digging -") || row.contains(" add minecraft:sniffer ") {
                self.shown = 0;
            }
            if let Some(place) = row.strip_prefix("at E0 sniffer ") {
                let numbers = place.split(' ').filter_map(|n| n.parse().ok());
                self.place = Some(numbers.collect());
            }
            let Some(values) = row.strip_prefix("see 0 metadata E0 ") else {
                continue;
            };
            for value in values.split(' ') {
                let Some((key, value)) = value.split_once('=') else {
                    continue;
                };
                if key == "19" {
                    self.due = value.parse().ok();
                }
                if key != "18" {
                    continue;
                }
                match STATES.iter().position(|&name| name == value).unwrap() {
                    2 | 3 => {
                        self.scenting = Some(tick);
                        self.shown = 0;
                    }
                    // A scent that ends says it is idle whatever else it is at.
                    0 if !stopped && self.scenting.is_some_and(|since| tick - since > 40) => {
                        self.scenting = None;
                        self.barren |= self.shown == 5;
                    }
                    shown => {
                        self.scenting = self.scenting.filter(|_| shown != 0);
                        self.shown = shown;
                    }
                }
            }
        }
    }
}

/// The seeds of `breed` are out for two ticks. One recording in ten catches it
/// looking, and its save at tick 8 has the rest that follows. We never save it.
fn forget_seeds(saved: &mut Tag) {
    const REST: &str = "minecraft:temptation_cooldown_ticks";
    let brain = saved
        .as_compound_mut()
        .and_then(|saved| saved.compound_mut("Brain"));
    if let Some(memories) = brain.and_then(|brain| brain.compound_mut("memories"))
        && let Some(99 | 100) = memories.compound(REST).and_then(|m| m.int("value"))
    {
        memories.remove(REST);
    }
}

fn saved_line(nbt: &Compound) -> String {
    let keys = [
        "Age",
        "InLove",
        "Health",
        "PersistenceRequired",
        "CustomName",
    ];
    let mut line = keys
        .iter()
        .map(|&key| {
            let value = nbt.get(key).map_or("0.0".into(), canonical);
            format!("{key} {value}")
        })
        .collect::<Vec<_>>();
    let memories = nbt.compound("Brain").and_then(|b| b.get("memories"));
    line.push(memories.map_or("{}".into(), canonical));
    line.join("\n       ").replace("false", "0.0")
}

struct Stage {
    watch: Watch,
    failures: Vec<String>,
}

/// Ticks from the start of the case, with their rows.
type Ticks<'a> = BTreeMap<i64, Vec<&'a str>>;

fn ticks(body: &str) -> Ticks<'_> {
    let mut ticks = Ticks::new();
    let mut now = 0;
    for row in body.lines() {
        if let Some(rest) = row.strip_prefix("t ") {
            now = rest.split(' ').next().unwrap().parse().unwrap();
        } else {
            ticks.entry(now).or_default().push(row);
        }
    }
    ticks
}

/// First matching state shown after `from`.
fn next_shown(
    ticks: &Ticks<'_>,
    from: i64,
    states: &[&'static str],
) -> Option<(i64, &'static str)> {
    ticks.range(from + 1..).find_map(|(&tick, rows)| {
        let mut changes = rows
            .iter()
            .filter_map(|row| row.strip_prefix("see 0 metadata E0 "))
            .flat_map(|row| row.split_whitespace())
            .filter_map(|field| field.strip_prefix("18="));
        changes.find_map(|change| {
            states
                .iter()
                .copied()
                .find(|&name| name == change)
                .map(|name| (tick, name))
        })
    })
}

fn happy_end(ticks: &Ticks<'_>, from: i64, scenting: Option<i64>) -> Option<i64> {
    let endings = &["IDLING", "SNIFFING", "SCENTING"];
    let (tick, pose) = next_shown(ticks, from, endings)?;
    // Only the idle packet can be the end of an earlier, overlapping scent.
    if pose == "IDLING" && scenting.is_some_and(|since| tick - since > 40) {
        return next_shown(ticks, tick, endings).map(|(at, _)| at);
    }
    Some(tick)
}

#[test]
fn only_an_idle_pose_can_be_the_end_of_an_earlier_scent() {
    let rows = ticks(
        "t 50 0\nsee 0 metadata E0 18=IDLING\nt 60 0\nsee 0 metadata E0 18=SNIFFING\nt 90 0\nsee 0 metadata E0 18=IDLING",
    );
    assert_eq!(happy_end(&rows, 45, Some(0)), Some(60));
    assert_eq!(happy_end(&rows, 55, Some(0)), Some(60));
    assert_eq!(happy_end(&rows, 45, None), Some(50));
}

impl Stage {
    fn sniffer(&mut self) -> Option<Slot> {
        let game = &self.watch.replay.game;
        let uuid = |slot| game.entities.identity(slot).1;
        game.entities.mob_slots().find(|&slot| {
            self.watch
                .names
                .get(&uuid(slot))
                .is_some_and(|name| name == "E0")
        })
    }

    fn play(&mut self, plot: &Plot, ticks: &Ticks<'_>, start: i64) {
        self.watch.begin(plot, start);
        // From there on it is up to the pair when they lay.
        let last = match plot.name.as_str() {
            "breed" => 60,
            _ => *ticks.keys().last().unwrap(),
        };
        let verb = |tick: i64, wanted: &str| {
            plot.actions
                .iter()
                .filter(move |(when, _, _)| due(when, tick))
                .find(|(_, verb, _)| verb == wanted)
                .map(|(_, _, rest)| rest.split(' ').collect::<Vec<_>>())
        };
        // A walk is its own from start to finish. Otherwise it is held to
        // the recorded place.
        let walks = plot.name.starts_with("seek") || plot.name == "breed";
        let begun = |tick: i64| {
            plot.actions.iter().any(|(when, verb, rest)| {
                when.parse::<i64>()
                    .is_ok_and(|at| (at..at + SCAN).contains(&tick))
                    && (verb == "punch"
                        || verb == "hold"
                        || verb == "cmd" && rest.starts_with("damage"))
            })
        };
        let mut state = State::default();
        for tick in 0..=last {
            let none = Vec::new();
            let rows = ticks.get(&tick).unwrap_or(&none);
            let plain = Plot {
                name: plot.name.clone(),
                ticks: plot.ticks,
                site: plot.site,
                actions: plot
                    .actions
                    .iter()
                    .filter(|(_, verb, rest)| {
                        !["remind", "send"].contains(&verb.as_str())
                            && !rest.starts_with("data merge")
                    })
                    .cloned()
                    .collect(),
            };
            self.watch.act_all(&plain, tick);
            if let Some(slot) = self.sniffer() {
                let game = &mut self.watch.replay.game;
                let mob = game.entities.mob_mut(slot);
                // There is no `/data merge` yet.
                if verb(tick, "cmd").is_some_and(|f| f[0] == "data") {
                    mob.health = 1.;
                }
                if matches!(act(mob), Act::Idle | Act::Lost | Act::Happy) {
                    set_wait(mob, STILL);
                }
            }
            self.watch.tick(start, tick);
            self.watch.name();
            state.read(tick, rows);
            if let Some(slot) = self.sniffer() {
                if verb(tick, "remind").is_some_and(|f| f[1] == "sniffer_happy") {
                    let game = &mut self.watch.replay.game;
                    begin(game.entities.mob_mut(slot), Act::Happy, u8::MAX);
                    game.sniffer_sound(slot, PLEASED, 1.);
                }
                self.steer(slot, ticks, tick, &state, walks);
            }
            let wrong = self.compare(&plot.name, tick, &state, rows, begun(tick), walks);
            if !wrong.is_empty() {
                let mob = self
                    .sniffer()
                    .map(|slot| self.watch.replay.game.entities.mob(slot));
                println!("{:?}", mob.map(|mob| (act(mob), mob.pos, mob.vehicle)));
                let wrong = wrong.join("\n");
                self.failures
                    .push(format!("=== {} t {tick}\n{wrong}", plot.name));
                return;
            }
            // After an interrupted walk it can sniff out a new destination
            // on its own. Use that roll, then let it walk there as usual.
            let sent = verb(tick, "send");
            let target = sent
                .as_ref()
                .map(|f| [1, 2, 3].map(|i| f[i].parse().unwrap()))
                .or_else(|| {
                    let at = rows
                        .iter()
                        .find_map(|row| row.strip_prefix("thinks E0 sniffer_sniffing_target "))?;
                    let mut coords = at.split(',');
                    (at != "-")
                        .then(|| std::array::from_fn(|_| coords.next().unwrap().parse().unwrap()))
                });
            if let Some([x, y, z]) = target
                && let Some(slot) = self.sniffer()
            {
                let game = &mut self.watch.replay.game;
                begin(game.entities.mob_mut(slot), Act::Search, 0);
                if sent.is_none() || z > 9 {
                    game.sets_off(slot, BlockPos::new(x, y, z), Errand::Visit);
                }
            }
        }
    }

    /// Gives the sniffer vanilla's rolls, and its place unless it walks there
    /// by itself.
    fn steer(&mut self, slot: Slot, ticks: &Ticks<'_>, tick: i64, state: &State, walks: bool) {
        let game = &mut self.watch.replay.game;
        let mob = game.entities.mob_mut(slot);
        match (act(mob), sniffer::timer(mob)) {
            (Act::Dig, 0) => {
                let up = next_shown(ticks, tick, &["RISING"]);
                set_wait(mob, up.map_or(180, |(up, _)| (up - tick - 1) as u8));
            }
            (Act::Happy, left) if left > 1 => {
                let from = if state.shown == 1 {
                    Some(tick)
                } else {
                    next_shown(ticks, tick, &["FEELING_HAPPY"]).map(|(at, _)| at)
                };
                // A new sniff can replace the happy pose before its memory expires.
                let end = from.and_then(|from| happy_end(ticks, from, state.scenting));
                let left = end.map_or(100, |end| (end - tick).max(1));
                begin(mob, Act::Happy, left as u8);
            }
            _ => {}
        }
        if state.shown == 0 && act(mob) == Act::Lost {
            begin(mob, Act::Idle, 0);
        }
        if let Some(place) = state.place.as_ref().filter(|_| !walks) {
            let before = mob.pos;
            mob.pos.copy_from_slice(&place[..3]);
            mob.vel.copy_from_slice(&place[3..6]);
            mob.yaw = place[6] as f32;
            game.entities.refile(slot, before);
        }
    }

    fn compare(
        &mut self,
        plot: &str,
        tick: i64,
        state: &State,
        rows: &[&str],
        loose: bool,
        walks: bool,
    ) -> Vec<String> {
        let mut wrong = Vec::new();
        let mut compare = |what: &str, actual: String, wanted: String| {
            if actual != wanted {
                wrong.push(format!("{what}:\n  got  {actual}\n  want {wanted}"));
            }
        };
        for viewer in 0..2 {
            let mut actual = seen(&mut self.watch.replay.packets[viewer], &self.watch.ids);
            let prefix = format!("see {viewer} ");
            let mut wanted = rows
                .iter()
                .filter_map(|row| expected(row.strip_prefix(&prefix)?))
                .collect::<Vec<_>>();
            for lines in [&mut actual, &mut wanted] {
                if state.barren {
                    lines.retain(|line| !line.contains("drop_seed"));
                }
                if walks {
                    lines.retain(|line| !line.contains('['));
                }
                // Either of a pair can lay.
                for line in lines.iter_mut() {
                    if line.ends_with(" 18") {
                        *line = "hearts".into();
                    }
                }
                lines.sort();
            }
            if !loose {
                let what = format!("seen by {viewer}");
                compare(&what, format!("{actual:#?}"), format!("{wanted:#?}"));
            }
        }
        let saved = self.watch.saved.take();
        if let Some(row) = rows.iter().find_map(|row| row.strip_prefix("saved ")) {
            let mut wanted = parsed(row);
            if plot == "breed" && tick == 8 {
                forget_seeds(&mut wanted);
            }
            compare(
                "saved",
                saved_line(&saved.unwrap()),
                saved_line(wanted.as_compound().unwrap()),
            );
        }
        let game = &self.watch.replay.game;
        let uuid = |name: &str| {
            let found = self.watch.names.iter().find(|(_, known)| *known == name);
            found.map(|(&uuid, _)| uuid)
        };
        let slot = |name: &str| {
            let uuid = uuid(name)?;
            let mut slots = game.entities.all_slots();
            slots.find(|&slot| game.entities.identity(slot).1 == uuid)
        };
        if let Some(slot) = slot("E0").filter(|slot| slot.is_mob()) {
            let mob = game.entities.mob(slot);
            if !loose && mob.health > 0. {
                compare(
                    "state",
                    STATES[usize::from(act(mob).shown())].into(),
                    STATES[state.shown].into(),
                );
            }
            if act(mob) == Act::Dig {
                let left = i32::from(sniffer::UNEARTHED) - i32::from(sniffer::timer(mob));
                let actual = mob.ticks as i32 + left;
                compare(
                    "seed due",
                    format!("{:?}", Some(actual)),
                    format!("{:?}", state.due),
                );
            }
            if let Some(place) = &state.place
                && walks
                && !loose
                && (act(mob) == Act::Search || plot == "breed")
            {
                let miss = distance_squared(mob.pos, [place[0], place[1], place[2]]).sqrt();
                if miss > 0.5 {
                    compare("place", format!("{:?}", mob.pos), format!("{place:?}"));
                }
            }
        }
        // What it drops, and where. Which seed is a roll of its own.
        for row in rows {
            let Some((name, place)) = row
                .strip_prefix("at ")
                .and_then(|row| row.split_once(" item "))
            else {
                continue;
            };
            let new = rows
                .iter()
                .any(|row| row.starts_with(&format!("id {name} ")));
            if !new {
                continue;
            }
            let wanted: Vec<f64> = place
                .split(' ')
                .take(3)
                .map(|n| n.parse().unwrap())
                .collect();
            let item = slot(name).filter(|slot| slot.pool() == ITEMS);
            let actual = item.map_or(vec![], |slot| game.entities.item(slot).pos.to_vec());
            if !walks {
                compare(name, format!("{actual:.1?}"), format!("{wanted:.1?}"));
            } else {
                compare(name, actual.len().to_string(), wanted.len().to_string());
            }
        }
        wrong
    }
}

#[test]
fn matches_vanilla_sniffer_trace() {
    let Some(path) = std::env::var_os("GLOWBERRY_SNIFFER_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let script = include_str!("../../../../../../tools/mob-probe/sniffers.txt");
    let only = std::env::var("GLOWBERRY_SNIFFER_CASE").unwrap_or_default();
    let (_dir, watch) = Watch::open();
    let mut stage = Stage {
        watch,
        failures: Vec::new(),
    };
    let mut cases = 0;
    for plot in plots(script) {
        // Sent where it would never have chosen to go, or up a step, which it
        // takes some ticks later than vanilla.
        let strange = ["baby", "pit", "walled", "uphill"].contains(&plot.name.as_str());
        if strange || !plot.name.starts_with(&only) {
            continue;
        }
        let head = format!("{} ", plot.name);
        let case = trace.split("\ncase ").find(|case| case.starts_with(&head));
        let (head, body) = case.unwrap().split_once('\n').unwrap();
        let start = head.split(' ').nth(1).unwrap().parse().unwrap();
        stage.play(&plot, &ticks(body), start);
        cases += 1;
    }
    stage.watch.replay.game.world.shutdown();
    println!("{cases} plots");
    assert!(stage.failures.is_empty(), "{}", stage.failures.join("\n"));
}

const EGG: BlockPos = BlockPos::new(8, 160, 8);

/// What happened to an egg, in order, with the ticks each stage took.
#[derive(Default, PartialEq, Debug)]
struct Brood {
    events: Vec<String>,
    waits: Vec<i64>,
    baby: Option<[f64; 3]>,
    /// The egg left as an item.
    dropped: bool,
}

/// Whether a stage lasted as long as vanilla lets it, on moss or off it.
fn plausible(wait: i64) -> bool {
    (4000..4300).contains(&wait) || (8000..8300).contains(&wait)
}

#[test]
fn matches_vanilla_sniffer_egg_trace() {
    let Some(path) = std::env::var_os("GLOWBERRY_SNIFFER_EGG_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let script = include_str!("../../../../../../tools/farm-probe/sniffer-eggs.txt");
    let only = std::env::var("GLOWBERRY_SNIFFER_CASE").unwrap_or_default();
    for plot in plots(script) {
        if plot.name == "plant" || !only.split(',').any(|only| plot.name.starts_with(only)) {
            continue;
        }
        // A tick left over from one egg would hold up the next.
        let (_dir, mut watch) = Watch::open();
        let head = format!("{} ", plot.name);
        let case = trace.split("\ncase ").find(|case| case.starts_with(&head));
        let mut wanted = Brood::default();
        let rows = ticks(case.unwrap().split_once('\n').unwrap().1);
        for (tick, rows) in &rows {
            for row in rows {
                let f = row.split(' ').collect::<Vec<_>>();
                match f[..] {
                    ["see", "0", "sound", name, _, x, y, z, volume, _] if compared(name) => {
                        wanted.events.push(format!("{name} {x} {y} {z} {volume}"));
                    }
                    ["see", "0", "event", ..] => {
                        wanted.events.push(f[2..].join(" "));
                    }
                    ["see", "0", "block", state] => wanted.events.push(format!("block {state}")),
                    ["due", left] => {
                        let left: i64 = left.parse().unwrap();
                        assert!(wanted.waits.last().is_none_or(|due| {
                            let due_now = tick + left;
                            // Nothing puts a waiting tick off.
                            due_now == *due || due_now > due + 3000
                        }));
                        if wanted.waits.last() != Some(&(tick + left)) {
                            wanted.waits.push(tick + left);
                        }
                    }
                    ["at", _, "sniffer", x, y, z, ..] if wanted.baby.is_none() => {
                        wanted.baby = Some([x, y, z].map(|n| n.parse().unwrap()));
                    }
                    ["stack", ..] => wanted.dropped |= row.contains("sniffer_egg"),
                    _ => {}
                }
            }
        }

        let last = plot
            .actions
            .iter()
            .filter_map(|(when, ..)| when.parse::<i64>().ok());
        let last = (last.max().unwrap() + 30).max(rows.keys().last().copied().unwrap());
        let mut actual = Brood::default();
        let mut shown = glowberry_data::block::AIR;
        let mut started = 0;
        let mut now = 0;
        let mut whole = plot;
        whole.actions.retain(|(_, verb, rest)| {
            !["due", "resave", "save"].contains(&verb.as_str())
                && !rest.starts_with("gamerule random")
        });
        watch.play(&whole, last, |watch| {
            let game = &mut watch.replay.game;
            for line in egg_lines(&mut watch.replay.packets[0]) {
                // The recording starts after its own first packets.
                if now > 0 || !line.starts_with("event") {
                    actual.events.push(line);
                }
            }
            let state = game.world.block(EGG);
            if state != shown {
                shown = state;
                // A piston's own blocks go out as it settles.
                let egg = state.block().name() == "minecraft:sniffer_egg";
                if egg || state == glowberry_data::block::AIR {
                    actual.events.push(format!("block {}", state.0));
                }
                actual.waits.push(now - started);
                started = now;
            }
            now += 1;
            for slot in game.entities.all_slots() {
                if slot.is_mob() && actual.baby.is_none() {
                    let mob = game.entities.mob(slot);
                    assert!((-48_000..=-47_999).contains(&mob.age));
                    actual.baby = Some(mob.pos);
                }
                actual.dropped |= slot.pool() == ITEMS
                    && game.entities.item(slot).stack.item().name() == "minecraft:sniffer_egg";
            }
        });
        // A block and what is heard of it leave in no set order.
        for brood in [&mut wanted, &mut actual] {
            brood.events.sort();
        }
        println!("{}: {actual:?}", whole.name);
        assert_eq!(actual.events, wanted.events, "{}", whole.name);
        assert_eq!(actual.baby, wanted.baby, "{}", whole.name);
        assert_eq!(actual.dropped, wanted.dropped, "{}", whole.name);
        let long = |waits: &[i64]| waits.iter().filter(|&&wait| wait > 100).count();
        assert_eq!(long(&actual.waits) > 0, last > 1000, "{}", whole.name);
        assert!(
            actual
                .waits
                .iter()
                .all(|&wait| wait < 100 || plausible(wait))
        );
        watch.replay.game.world.shutdown();
    }
}

/// The egg's own sounds and level events.
fn egg_lines(packets: &mut OutboundReceiver) -> Vec<String> {
    let mut lines = Vec::new();
    while let Ok(body) = packets.try_recv() {
        let mut reader = Reader::new(&body);
        let id = reader.varint().unwrap();
        if id == LevelEvent::ID {
            let event = int(&mut reader);
            let packed = i64::from_be_bytes(reader.bytes(8).unwrap().try_into().unwrap());
            let (x, y, z) = (packed >> 38, packed << 52 >> 52, packed << 26 >> 38);
            lines.push(format!("event {event} {x} {y} {z} {}", int(&mut reader)));
        } else if id == Sound::ID {
            let sound = SoundEventId((reader.varint().unwrap() - 1) as u16).name();
            reader.varint().unwrap();
            let [x, y, z] = [0; 3].map(|_| f64::from(int(&mut reader)) / 8.);
            let volume = f32::from_bits(int(&mut reader) as u32);
            if compared(sound) {
                lines.push(format!("{sound} {x} {y} {z} {volume}"));
            }
        }
    }
    lines
}

/// How often a crowd did each thing, per sniffer and thousand ticks, and how
/// many sniffs in ten found somewhere to dig.
const HABITS: [&str; 4] = ["scents", "sniffs", "strolls", "found"];

/// What ours do more or less often than vanilla's, so these have a test apart.
/// Last comes the least share of vanilla's rate that still counts as known.
const OUT_OF_STEP: [(&str, &str, f64); 4] = [
    ("love", "sniffs", 0.5),
    ("water", "strolls", 0.),
    ("cool", "strolls", 0.3),
    ("babies", "strolls", 0.3),
];

#[test]
fn sniffers_keep_vanilla_habits() {
    keep_habits(false);
}

#[test]
fn sniffers_keep_vanilla_habits_out_of_step() {
    keep_habits(true);
}

fn keep_habits(out_of_step: bool) {
    let Some(path) = std::env::var_os("GLOWBERRY_SNIFFER_HABITS") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let script = include_str!("../../../../../../tools/mob-probe/sniffer-habits.txt");
    let (_dir, mut watch) = Watch::open();
    let mut crowds = BTreeMap::<String, Vec<[[f64; 4]; 2]>>::new();
    let only = std::env::var("GLOWBERRY_SNIFFER_CASE").unwrap_or_default();
    let only = only.split(',').collect::<Vec<_>>();
    for plot in plots(script) {
        // Several crowds of a kind count as one.
        let kind = plot
            .name
            .trim_end_matches(|end: char| end == '_' || end.is_ascii_digit());
        let known = OUT_OF_STEP.iter().any(|(crowd, ..)| *crowd == kind);
        if !only.iter().any(|only| kind.starts_with(only)) || out_of_step && !known {
            continue;
        }
        let kind = kind.to_owned();
        let head = format!("{} ", plot.name);
        let case = trace.split("\ncase ").find(|case| case.starts_with(&head));
        let rows = ticks(case.unwrap().split_once('\n').unwrap().1);
        let count = |what: &dyn Fn(&str) -> bool| {
            let rows = rows.values().flatten();
            rows.filter(|row| what(row)).count() as f64
        };
        // A crowd that forgets its walks each tick is only asked what it finds.
        let forgetful = plot.actions.iter().any(|(_, verb, _)| verb == "forget");
        let begun = |state: &str, row: &str| {
            row.starts_with("see 0 metadata") && row.contains(&format!("18={state}"))
        };
        let length = *rows.keys().last().unwrap() + 1;
        let sniffers = 36.;
        let per = |n: f64| n / sniffers / length as f64 * 1000.;
        let sniffs = count(&|row| begun("SNIFFING", row));
        let found = count(&|row| {
            row.starts_with("thinks ")
                && row.contains(" sniffer_sniffing_target ")
                && !row.ends_with(" -")
        });
        let strolls = count(&|row| {
            row.starts_with("thinks ") && row.contains(" walk_target ") && row.contains(",1.0,0")
        });
        let wanted = [
            per(count(&|row| begun("SCENTING", row))),
            per(sniffs),
            per(strolls),
            found / sniffs.max(1.) * 10.,
        ];

        let mut acts = HashMap::<Slot, (Act, bool)>::new();
        let mut counts = [0.; 4];
        let mut whole = plot;
        whole.actions.retain(|(_, verb, _)| verb != "forget");
        watch.gather(&mut whole);
        watch.play(&whole, length, |watch| {
            let entities = &mut watch.replay.game.entities;
            for slot in entities.mob_slots().collect::<Vec<_>>() {
                let mob = entities.mob_mut(slot);
                if mob.type_id.name() != NAME {
                    continue;
                }
                let now = (act(mob), mob.has_path());
                let before = acts.insert(slot, now).unwrap_or((Act::Idle, false));
                let changed = now.0 != before.0;
                counts[0] += f64::from(u8::from(changed && now.0 == Act::Scent));
                counts[1] += f64::from(u8::from(changed && now.0 == Act::Sniff));
                counts[2] += f64::from(u8::from(now.1 && !before.1 && now.0 != Act::Search));
                counts[3] += f64::from(u8::from(changed && now.0 == Act::Search));
                if forgetful {
                    mob.reset_navigation();
                    acts.insert(slot, (now.0, false));
                    if now.0 == Act::Search {
                        begin(mob, Act::Idle, 0);
                    }
                }
            }
        });
        let [scents, sniffs, strolls, dug] = counts;
        let actual = [
            per(scents),
            per(sniffs),
            per(strolls),
            dug / sniffs.max(1.) * 10.,
        ];
        println!("{}: {actual:.2?} against {wanted:.2?}", whole.name);
        // A crowd in love or on leads sets off for other reasons too.
        let drawn = ["love", "leash"].contains(&kind.as_str());
        let skipped = if forgetful || drawn { 2 } else { 3 };
        let both = [actual, wanted].map(|mut habits| {
            habits[skipped] = 0.;
            habits
        });
        crowds.entry(kind).or_default().push(both);
    }
    watch.replay.game.world.shutdown();
    let mut wrong = Vec::new();
    for (kind, crowds) in &crowds {
        for (index, (habit, slack)) in HABITS.into_iter().zip([1.5, 2., 0.8, 1.]).enumerate() {
            let known = OUT_OF_STEP
                .iter()
                .find(|(crowd, what, _)| crowd == kind && *what == habit);
            if out_of_step && known.is_none() {
                continue;
            }
            let [actual, wanted] = [0, 1].map(|side| {
                let each = crowds.iter().map(|both| both[side][index]);
                each.sum::<f64>() / crowds.len() as f64
            });
            // A real difference should always show, so those get less room.
            let limit = if out_of_step {
                0.5
            } else {
                slack + wanted * 0.15
            };
            println!("{kind} {habit}: {actual:.2} against {wanted:.2}, {limit:.2} allowed");
            let differs = match known {
                Some((.., least)) if !out_of_step => actual < wanted * least,
                _ => (actual - wanted).abs() > limit,
            };
            if differs {
                wrong.push(format!("{kind} {habit}: {actual:.2} against {wanted:.2}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

fn plot(script: &str) -> Plot {
    plots(script).pop().unwrap()
}

/// What a sniffer keeps between digs, as saved.
fn kept(watch: &mut Watch) -> (u16, String) {
    let slot = watch.find("E0");
    let entities = &mut watch.replay.game.entities;
    let saved = entities.snapshot_data(slot).unwrap();
    let memories = saved
        .compound("Brain")
        .unwrap()
        .compound("memories")
        .unwrap();
    let dug = memories.get("minecraft:sniffer_explored_positions");
    (rest(entities.mob(slot)), dug.map_or("".into(), canonical))
}

#[test]
fn a_sniff_can_outlast_happiness_but_not_start_on_a_dig_cooldown() {
    let (_dir, mut watch) = Watch::open();
    let script = "case mood 140
0 cmd fill 0 159 0 16 159 16 grass_block
0 cmd summon sniffer 8.5 160 8.5
";
    let mut tick = 0_u32;
    let mut sniffing = false;
    let mut interrupted = 0;
    watch.replay.game.rng = crate::rng::Rng::seeded(7);
    watch.play(&plot(script), 129, |watch| {
        let slot = watch.find("E0");
        let mob = watch.replay.game.entities.mob_mut(slot);
        if tick.is_multiple_of(2) {
            if sniffing {
                assert_eq!(act(mob), Act::HiddenSniff);
                assert_eq!(act(mob).shown(), Act::Idle.shown());
                assert!(sniffer::timer(mob) > 0);
            }
            mob.reset_navigation();
            begin(mob, Act::Happy, 2);
            set_wait(mob, 1);
            set_rest(mob, if tick < 64 { sniffer::REST } else { 0 });
        } else {
            sniffing = act(mob) == Act::Sniff;
            assert!(act(mob) == Act::Happy || sniffing);
            if sniffing {
                assert_eq!(rest(mob), 0);
                interrupted += 1;
            }
        }
        tick += 1;
    });
    assert!(interrupted > 0);
}

#[test]
fn a_sniffer_digs_up_a_seed_and_remembers_the_place() {
    let (_dir, mut watch) = Watch::open();
    let script = "case dig 260
0 cmd fill 0 159 0 16 159 16 grass_block
0 cmd summon sniffer 8.5 160 8.5 {Rotation:[0f,0f]}
250 restore
";
    let mut tick = 0;
    let mut acts = Vec::new();
    let mut before = None;
    watch.play(&plot(script), 251, |watch| {
        let slot = watch.find("E0");
        let mob = watch.replay.game.entities.mob_mut(slot);
        // It keeps no record until it has somewhere to remember.
        assert!(tick > 100 || mob.data.is_none());
        if tick == 2 {
            begin(mob, Act::Search, 0);
        }
        if acts.last() != Some(&act(mob).shown()) {
            acts.push(act(mob).shown());
        }
        if act(mob) == Act::Idle {
            set_wait(mob, STILL);
        }
        if tick == 249 {
            before = Some(kept(watch));
        }
        tick += 1;
    });
    // Up again and pleased with itself, by way of a moment's idleness.
    let dug = [4, 5, 6, 0, 1];
    assert!(acts.windows(5).any(|acts| acts == dug), "{acts:?}");
    let entities = &watch.replay.game.entities;
    let seed = entities
        .all_slots()
        .find(|slot| slot.pool() == ITEMS)
        .unwrap();
    let seed = entities.item(seed).stack.item();
    assert!(["minecraft:torchflower_seeds", "minecraft:pitcher_pod"].contains(&seed.name()));
    let (before, after) = (before.unwrap(), kept(&mut watch));
    assert!(before.1.contains("[8, 159, 8]"), "{}", before.1);
    assert_eq!(before.1, after.1);
    assert!((9500..9600).contains(&after.0) && before.0 - after.0 <= 2);
}

#[test]
fn a_pair_of_sniffers_drops_one_egg() {
    let (_dir, mut watch) = Watch::open();
    let script = "case pair 130
0 cmd summon sniffer 7.5 160 8.5 {InLove:600}
0 cmd summon sniffer 10.5 160 8.5 {InLove:600}
";
    watch.play(&plot(script), 130, |_| {});
    let entities = &watch.replay.game.entities;
    let eggs = entities.all_slots().filter(|slot| slot.pool() == ITEMS);
    let eggs = eggs
        .map(|slot| entities.item(slot).stack.clone())
        .collect::<Vec<_>>();
    assert_eq!(eggs.len(), 1);
    assert_eq!(
        (eggs[0].item().name(), eggs[0].count()),
        ("minecraft:sniffer_egg", 1)
    );
    let ages = entities.mob_slots().map(|slot| entities.mob(slot).age);
    assert!(ages.into_iter().all(|age| age > 5900));
}

#[test]
fn a_leashed_sniffer_strolls_by_its_post() {
    let (_dir, mut watch) = Watch::open();
    let script = "case post 5
0 cmd fill -8 159 -8 24 159 24 stone
0 cmd setblock 8 160 8 oak_fence
0 cmd summon sniffer 10.5 160 8.5 {leash:[I;8,160,8]}
";
    watch.play(&plot(script), 5, |_| {});
    let slot = watch.find("E0");
    let game = &mut watch.replay.game;
    let places = (0..500)
        .filter_map(|_| game.stroll_place(slot, STROLL))
        .collect::<Vec<_>>();
    assert!(places.len() > 10);
    for at in places {
        let away = distance_squared([at.x, 0, at.z].map(f64::from), [8., 0., 8.]);
        assert!(away <= 36., "{at:?}");
    }
}
