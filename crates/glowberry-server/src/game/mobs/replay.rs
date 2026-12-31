//! What the replays of the newer animals share: a recording read back by the
//! tick, our own packets in the recording's words, and stories, which compare
//! what follows once something started by chance.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use glowberry_data::SoundEventId;
use glowberry_protocol::{
    Clientbound, Reader,
    packets::{
        block::{EntitySound, Sound},
        entity::SetEquipment,
        play::{EntityEvent, SetEntityData, SetEntityMotion},
        survival::DamageEvent,
    },
};

use super::*;
use crate::{
    game::{
        entity_chunks::tests::TestWorld,
        mobs::allay::tests::{Watch, parsed},
        trials::tests::{Plot, plots},
    },
    net::OutboundReceiver,
};

/// Has every player see the chunks around the plots, so changes reach them
/// the way they reach a client.
pub fn look_on(game: &mut Game) {
    for player in &mut game.players {
        let around = (-3..=3).flat_map(|x| (-3..=3).map(move |z| ChunkPos { x, z }));
        player.chunks.sent.extend(around);
    }
}

/// Ticks from the start of the case, with their rows.
pub type Ticks<'a> = BTreeMap<i64, Vec<&'a str>>;

pub struct Case<'a> {
    pub plot: Plot,
    pub start: i64,
    pub ticks: Ticks<'a>,
}

/// The cases of a script whose name starts with `only`, with their recording.
pub fn cases<'a>(script: &str, trace: &'a str, only: &str) -> Vec<Case<'a>> {
    let bodies = trace.split("\ncase ").skip(1).map(|case| {
        let (head, body) = case.split_once('\n').unwrap();
        let (name, start) = head.split_once(' ').unwrap();
        (name, (start.parse().unwrap(), body))
    });
    let bodies = bodies.collect::<HashMap<_, _>>();
    let wanted = plots(script)
        .into_iter()
        .filter(|plot| plot.name.starts_with(only));
    wanted
        .map(|plot| {
            let (start, body): (i64, &str) = bodies[plot.name.as_str()];
            let mut ticks = Ticks::new();
            let mut now = 0;
            for row in body.lines() {
                if let Some(rest) = row.strip_prefix("t ") {
                    now = rest.split(' ').next().unwrap().parse().unwrap();
                } else {
                    ticks.entry(now).or_default().push(row);
                }
            }
            Case { plot, start, ticks }
        })
        .collect()
}

pub(super) fn check_plots(
    script: &str,
    trace: &str,
    only: &str,
    play: fn(&mut Watch, &Case) -> Vec<String>,
) {
    let (_dir, mut watch) = Watch::open();
    watch.replay.game.players[0].spawn_protection = 0;
    look_on(&mut watch.replay.game);
    let mut failures = Vec::new();
    let cases = cases(script, trace, only);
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

pub(super) type Place = [f64; 9];

pub(super) fn put(mob: &mut Mob, [x, y, z, dx, dy, dz, yaw, pitch, head]: Place) {
    mob.pos = [x, y, z];
    mob.vel = [dx, dy, dz];
    (mob.yaw, mob.pitch, mob.head_yaw) = (yaw as f32, pitch as f32, head as f32);
}

pub(super) fn int(reader: &mut Reader) -> i32 {
    i32::from_be_bytes(reader.bytes(4).unwrap().try_into().unwrap())
}

pub(super) fn double(reader: &mut Reader) -> f64 {
    f64::from_be_bytes(reader.bytes(8).unwrap().try_into().unwrap())
}

type RecordedTicks<'a> = Vec<(i64, Vec<&'a str>)>;

/// In recording order, keeping even ticks with no rows.
pub(super) fn recorded_plots<'a>(
    plots: &'a [Plot],
    trace: &'a str,
    only: &'a str,
) -> impl Iterator<Item = (&'a Plot, i64, RecordedTicks<'a>)> {
    let by_name = plots
        .iter()
        .map(|plot| (plot.name.as_str(), plot))
        .collect::<HashMap<_, _>>();
    trace.split("\ncase ").skip(1).filter_map(move |case| {
        let (head, body) = case.split_once('\n').unwrap_or((case, ""));
        let (name, start) = head.split_once(' ').unwrap();
        let start = start.trim().parse().unwrap();
        let plot = *by_name.get(name)?;
        if !name.starts_with(only) {
            return None;
        }
        let mut ticks: Vec<(i64, Vec<&str>)> = Vec::new();
        for row in body.lines() {
            if row.starts_with("t ") {
                ticks.push((row.split(' ').nth(1).unwrap().parse().unwrap(), vec![]));
            } else if let Some((_, rows)) = ticks.last_mut() {
                rows.push(row);
            }
        }
        Some((plot, start, ticks))
    })
}

/// Three components in 15 bits each, times a common scale.
fn velocity(reader: &mut Reader) -> [f64; 3] {
    let low = reader.bytes(1).unwrap()[0];
    if low == 0 {
        return [0.; 3];
    }
    let next = reader.bytes(1).unwrap()[0];
    let high = int(reader) as u32;
    let bits = u64::from(high) << 16 | u64::from(next) << 8 | u64::from(low);
    let more = if low & 4 == 0 {
        0
    } else {
        reader.varint().unwrap() as u32
    };
    let scale = f64::from(more << 2 | u32::from(low & 3));
    [3, 18, 33].map(|shift| ((bits >> shift & 0x7fff) as f64 / 32766. * 2. - 1.) * scale)
}

fn sound_line(name: &str, place: &str, volume: f32, pitch: f32) -> String {
    format!("{name} {place} {volume} {pitch:.2}")
}

/// What a client saw and heard, one line each, in no set order.
pub fn seen(packets: &mut OutboundReceiver, names: &HashMap<i32, String>) -> Vec<String> {
    let mut lines = Vec::new();
    while let Ok(body) = packets.try_recv() {
        let mut reader = Reader::new(&body);
        let id = reader.varint().unwrap();
        if id == EntityEvent::ID {
            let name = &names[&int(&mut reader)];
            lines.push(format!("status {name} {}", reader.bytes(1).unwrap()[0]));
        } else if id == Sound::ID || id == EntitySound::ID {
            // Nought stands for a sound sent by its name, with a range of its own or none.
            let sound = match reader.varint().unwrap() {
                0 => {
                    let name = reader.string(256).unwrap();
                    if reader.bytes(1).unwrap()[0] != 0 {
                        reader.bytes(4).unwrap();
                    }
                    name
                }
                id => SoundEventId((id - 1) as u16).name(),
            };
            reader.varint().unwrap();
            let place = if id == Sound::ID {
                format!("{:?}", [0; 3].map(|_| int(&mut reader)))
            } else {
                reader.varint().unwrap();
                "voice".into()
            };
            let [volume, pitch] = [0; 2].map(|_| f32::from_bits(int(&mut reader) as u32));
            lines.push(sound_line(sound, &place, volume, pitch));
        } else if id == SetEntityMotion::ID {
            let name = &names[&reader.varint().unwrap()];
            let [x, _, z] = velocity(&mut reader);
            lines.push(format!("motion {name} {x:.3} {z:.3}"));
        } else if id == DamageEvent::ID {
            let name = &names[&reader.varint().unwrap()];
            let kind = reader.varint().unwrap();
            lines.push(format!("damage {name} {kind}"));
        } else if id == SetEquipment::ID {
            let name = &names[&reader.varint().unwrap()];
            // None of them has more than one thing on it.
            let worn = reader.bytes(1).unwrap()[0] & 0x7f;
            let count = reader.varint().unwrap();
            let item = match count {
                0 => "minecraft:air",
                _ => glowberry_data::ItemId(reader.varint().unwrap() as u16).name(),
            };
            lines.push(format!("wears {name} {worn} {count} {item}"));
        } else if id == SetEntityData::ID {
            let name = &names[&reader.varint().unwrap()];
            lines.extend(shown(&mut reader).map(|value| format!("shows {name} {value}")));
        }
    }
    lines
}

/// Metadata values up to the first of a kind none of these mobs has.
pub(in crate::game) fn shown(reader: &mut Reader) -> impl Iterator<Item = String> {
    std::iter::from_fn(|| {
        loop {
            let key = reader.bytes(1).unwrap()[0];
            if key == 0xff {
                return None;
            }
            let value = match reader.varint().unwrap() {
                0 => reader.bytes(1).unwrap()[0].to_string(),
                3 => format!("{:?}", f32::from_bits(int(reader) as u32)),
                8 => (reader.bytes(1).unwrap()[0] != 0).to_string(),
                1 | 20 | 36 => reader.varint().unwrap().to_string(),
                // No name, no owner and no particles.
                6 | 13 | 17 if reader.bytes(1).unwrap()[0] == 0 => continue,
                _ => return None,
            };
            return Some(format!("{key}={value}"));
        }
    })
}

/// What a client believes of the mobs from their metadata.
#[derive(Default)]
pub struct Beliefs {
    ours: HashMap<String, String>,
    theirs: HashMap<String, String>,
}

impl Beliefs {
    /// Takes the metadata out of both sides' lines. Vanilla only sends what
    /// changed, so what each side has shown by now is compared instead.
    /// `watched` has the keys to look at for one mob and what a client takes them for until told.
    pub fn differences(
        &mut self,
        game: &Game,
        names: &HashMap<i32, String>,
        [ours, theirs]: [&mut Vec<String>; 2],
        name: &str,
        watched: &[(&str, &str)],
    ) -> Vec<String> {
        // The harness has its players track newcomers without the pairing.
        for slot in game.entities.mob_slots() {
            let mob = game.entities.mob(slot);
            let Some(name) = names.get(&mob.id) else {
                continue;
            };
            if self.ours.contains_key(name) {
                continue;
            }
            self.ours.insert(name.clone(), String::new());
            let body = metadata(mob, true);
            let mut reader = Reader::new(&body);
            reader.varint().unwrap();
            reader.varint().unwrap();
            ours.splice(
                0..0,
                shown(&mut reader).map(|value| format!("shows {name} {value}")),
            );
        }
        let mut wrong = Vec::new();
        for (lines, beliefs) in [(ours, &mut self.ours), (theirs, &mut self.theirs)] {
            lines.retain(|line| {
                let Some((key, value)) =
                    line.strip_prefix("shows ").and_then(|l| l.split_once('='))
                else {
                    return true;
                };
                beliefs.insert(key.to_owned(), value.to_owned());
                false
            });
        }
        for (key, usual) in watched {
            let key = format!("{name} {key}");
            let [ours, theirs] = [&self.ours, &self.theirs]
                .map(|beliefs| beliefs.get(&key).map_or(*usual, String::as_str));
            if ours != theirs {
                wrong.push(format!("  {key}: ours {ours}, vanilla {theirs}"));
            }
        }
        wrong
    }
}

const POSES: [&str; 18] = [
    "STANDING",
    "FALL_FLYING",
    "SLEEPING",
    "SWIMMING",
    "SPIN_ATTACK",
    "CROUCHING",
    "LONG_JUMPING",
    "DYING",
    "CROAKING",
    "USING_TONGUE",
    "SITTING",
    "ROARING",
    "SNIFFING",
    "EMERGING",
    "DIGGING",
    "SLIDING",
    "SHOOTING",
    "INHALING",
];

/// An armadillo's shell.
const SHELLS: [&str; 4] = ["IDLE", "ROLLING", "SCARED", "UNROLLING"];

const WORN: [&str; 6] = ["MAINHAND", "OFFHAND", "FEET", "LEGS", "CHEST", "HEAD"];

/// The same lines from a recording's rows for one viewer.
pub fn recorded(rows: &[&str], viewer: usize) -> Vec<String> {
    let prefix = format!("see {viewer} ");
    let mut lines = Vec::new();
    for row in rows.iter().filter_map(|row| row.strip_prefix(&prefix)) {
        let f = row.split(' ').collect::<Vec<_>>();
        let n = |i: usize| f[i].parse::<f32>().unwrap();
        match f[0] {
            "status" => lines.push(row.to_owned()),
            "sound" => {
                let place = [3, 4, 5].map(|i| (f[i].parse::<f64>().unwrap() * 8.) as i32);
                lines.push(sound_line(f[1], &format!("{place:?}"), n(6), n(7)));
            }
            "voice" => lines.push(sound_line(f[1], "voice", n(3), n(4))),
            "damage" => {
                let kind = crate::vitals::DamageKind::named(f[2]).unwrap();
                let kind = glowberry_data::SyncedRegistry::get("minecraft:damage_type")
                    .and_then(|kinds| kinds.id_of(kind.registry_name()));
                lines.push(format!("damage {} {}", f[1], kind.unwrap()));
            }
            "equip" => {
                let worn = f[2].trim_matches(['[', '(', ')', ']', ',']);
                let (kind, stack) = worn.split_once(",\\s").unwrap();
                let worn = WORN.iter().position(|&own| own == kind).unwrap();
                let stack = stack.replace("\\s", " ");
                lines.push(format!("wears {} {worn} {stack}", f[1]));
            }
            "motion" => {
                let v = [2, 3, 4].map(|i| f[i].trim_matches(['(', ')', ',']).parse().unwrap());
                let [x, _, z]: [f64; 3] = v;
                lines.push(format!("motion {} {x:.3} {z:.3}", f[1]));
            }
            "metadata" => lines.extend(f[2..].iter().filter_map(|value| {
                let (key, value) = value.split_once('=')?;
                let known = |names: &[&str]| names.iter().position(|&name| name == value);
                let known = known(&POSES).or_else(|| known(&SHELLS));
                let value = known.map_or(value.to_owned(), |known| known.to_string());
                Some(format!("shows {} {key}={value}", f[1]))
            })),
            _ => {}
        }
    }
    lines
}

/// Lines of `ours` and `theirs` without a match in the other.
pub fn differences(mut ours: Vec<String>, mut theirs: Vec<String>) -> Vec<String> {
    ours.retain(|line| {
        let twin = theirs.iter().position(|other| other == line);
        twin.map(|at| theirs.swap_remove(at)).is_none()
    });
    let ours = ours.into_iter().map(|line| format!("  ours    {line}"));
    let theirs = theirs.into_iter().map(|line| format!("  vanilla {line}"));
    ours.chain(theirs).collect()
}

/// Plays the first plot of a script to its end.
pub fn staged(script: &str) -> (TestWorld, Watch) {
    let (dir, mut watch) = Watch::open();
    let game = &mut watch.replay.game;
    game.players[0].spawn_protection = 0;
    // What it leaves to chance comes out the same on every run.
    game.rng = crate::rng::Rng::seeded(42);
    game.world.rng = crate::rng::Rng::seeded(43);
    let plot = &plots(script)[0];
    watch.play(plot, plot.ticks, |_| {});
    (dir, watch)
}

/// What there is to say about a plot, with the tick each thing happened on.
pub type Story = Vec<(i64, String)>;

/// How the plots of one kind of mob are told.
pub struct Teller {
    /// The mobs whose looks and paces count.
    pub kind: &'static str,
    /// Further along the ground than one goes in a tick unless it is after
    /// something or running from it.
    pub pace: fn(&str) -> f64,
    /// The words of the lines that say how things are rather than what happened.
    pub states: &'static [&'static str],
    /// What a line is worth telling as, if at all, in a plot of this name.
    /// The last argument says whether it is about one of the `kind`.
    pub telling: fn(&str, String, bool) -> Option<String>,
}

/// Where each of them is.
type Places = HashMap<String, [f64; 3]>;

/// Where each of them stood last, and whether it was running and rising then.
type Stood = HashMap<String, ([f64; 3], [bool; 2])>;

impl Teller {
    fn places(&self, watch: &Watch) -> Places {
        let entities = &watch.replay.game.entities;
        let mobs = entities.mob_slots().map(|slot| entities.mob(slot));
        let mobs = mobs.filter(|mob| {
            let kind = mob.type_id.name().strip_prefix("minecraft:");
            kind == Some(self.kind) && mob.health > 0.
        });
        mobs.filter_map(|mob| Some((watch.ids.get(&mob.id)?.clone(), mob.pos)))
            .collect()
    }

    fn recorded_places(&self, rows: &[&str]) -> Places {
        let kind = format!(" {} ", self.kind);
        let places = rows.iter().filter_map(|row| {
            let (name, rest) = row.strip_prefix("at ")?.split_once(&kind)?;
            let mut n = rest.split(' ').map(|n| n.parse().unwrap());
            Some((name.to_owned(), std::array::from_fn(|_| n.next().unwrap())))
        });
        places.collect()
    }

    /// Who starts to run or hops up, taking each new place.
    fn paces(&self, plot: &str, stood: &mut Stood, now: Places) -> Vec<String> {
        let mut lines = Vec::new();
        let pace = (self.pace)(plot);
        for (name, to) in now {
            let (from, did) = stood.get(&name).copied().unwrap_or((to, [false; 2]));
            let runs = from[1] == to[1] && (to[0] - from[0]).hypot(to[2] - from[2]) > pace;
            let does = [runs, to[1] - from[1] > 0.2];
            for (word, starts) in ["runs", "hops"]
                .into_iter()
                .zip([0, 1].map(|i| does[i] && !did[i]))
            {
                if starts {
                    lines.push(format!("{name} {word} 1"));
                }
            }
            stood.insert(name, (to, does));
        }
        lines
    }

    /// Adds a tick's lines, leaving out whatever changes nothing.
    fn tell(&self, story: &mut Story, tick: i64, mut lines: Vec<String>) {
        lines.sort();
        for line in lines.into_iter().rev() {
            let subject = line.rsplit_once(' ').unwrap().0;
            let mut before = story.iter().rev();
            let last = before.find(|(_, old)| old.rsplit_once(' ').unwrap().0 == subject);
            let word = subject.rsplit(' ').next().unwrap();
            let known = last.map_or(line.ends_with(" 0"), |(_, old)| *old == line);
            if !(self.states.contains(&word) && known) {
                story.push((tick, line));
            }
        }
    }

    /// What happens in a plot here and in vanilla. `more` gives the lines that
    /// don't come from a packet.
    pub fn play(
        &self,
        watch: &mut Watch,
        case: &Case,
        mut more: impl FnMut(&mut Watch, &Plot, i64, &[&str]) -> [Vec<String>; 2],
    ) -> [Story; 2] {
        let Case { plot, start, ticks } = case;
        let mut stories = [Story::new(), Story::new()];
        let mut stood = [Stood::new(), Stood::new()];
        let none = Vec::new();
        watch.begin(plot, *start);
        // The storm of an earlier try would still be on its way out.
        watch.replay.game.world.clear_skies();
        for tick in 0..=plot.ticks {
            watch.act_all(plot, tick);
            watch.tick(*start, tick);
            watch.name();
            let rows = ticks.get(&tick).unwrap_or(&none);
            let now = [self.places(watch), self.recorded_places(rows)];
            let extra = more(watch, plot, tick, rows);
            let mut lines = [
                seen(&mut watch.replay.packets[0], &watch.ids),
                recorded(rows, 0),
            ];
            // Vanilla dresses whoever was just summoned.
            lines[1].retain(|line| tick >= 5 || !line.starts_with("wears"));
            for (((story, stood), (now, lines)), extra) in stories
                .iter_mut()
                .zip(&mut stood)
                .zip(now.into_iter().zip(lines))
                .zip(extra)
            {
                // One that keeps still isn't in the recording.
                let ran = self.paces(&plot.name, stood, now);
                let told = lines.into_iter().chain(ran).filter_map(|line| {
                    let own = line.split(' ').take(2).any(|word| stood.contains_key(word));
                    (self.telling)(&plot.name, line, own)
                });
                let lines = told.chain(extra).collect();
                self.tell(story, tick, lines);
            }
        }
        stories
    }
}

/// What fell and how long it lies there first, what a save of the first mob
/// holds in the words of `save`, and what clicks and `pockets` left a player with.
pub fn facts(
    watch: &mut Watch,
    rows: &[&str],
    tick: i64,
    fallen: &mut [HashSet<String>; 2],
    save: impl Fn(&Compound) -> String,
) -> [Vec<String>; 2] {
    let line = |name: &str, id: &str, count: i32, delay: i64| {
        let delay = delay.max(0);
        (name.to_owned(), format!("lies {id} {count} {delay}"))
    };
    let entities = &watch.replay.game.entities;
    let items = entities
        .all_slots()
        .filter(|slot| slot.pool() == crate::entity::ITEMS);
    let ours = items.map(|slot| {
        let item = entities.item(slot);
        let name = &watch.names[&entities.identity(slot).1];
        let stack = &item.stack;
        line(
            name,
            stack.item().name(),
            stack.count(),
            item.pickup_delay.into(),
        )
    });
    let theirs = rows.iter().filter_map(|row| {
        let (name, rest) = row.strip_prefix("stack ")?.split_once(' ')?;
        let (stack, rest) = rest.split_once("} ")?;
        let until = rest.strip_prefix("until ").map_or(tick, |rest| {
            rest.split(' ').next().unwrap().parse().unwrap()
        });
        let stack = parsed(&format!("{stack}}}"));
        let stack = stack.as_compound()?;
        Some(line(
            name,
            stack.str("id")?,
            stack.int("count")?,
            until - tick,
        ))
    });
    let mut lines = [ours.collect::<Vec<_>>(), theirs.collect()];
    for (lines, fallen) in lines.iter_mut().zip(fallen) {
        lines.retain(|(name, _)| fallen.insert(name.clone()));
    }
    let mut lines = lines.map(|lines| lines.into_iter().map(|(_, line)| line).collect::<Vec<_>>());
    let [ours, theirs] = &mut lines;
    ours.extend(
        watch
            .clicks()
            .into_iter()
            .map(|used| format!("used {used}")),
    );
    if let Some(saved) = watch.saved.take() {
        let mut line = format!("saved {}", save(&saved));
        for (uuid, name) in &watch.names {
            let words = [96, 64, 32, 0].map(|shift| (uuid >> shift) as i32);
            line = line.replace(&format!("{words:?}"), name);
        }
        ours.push(line);
    }
    let after = rows.iter().find_map(|row| row.strip_prefix("pockets 0 "));
    if let Some(pockets) = after {
        let stack = watch.replay.game.players[0].inventory.main_hand();
        ours.push(format!("holds {} {}", stack.count(), stack.item().name()));
        theirs.push(format!("holds {}", pockets[2..].replace("\\s", " ")));
    }
    for row in rows {
        if let Some(saved) = row
            .strip_prefix("saved ")
            .filter(|row| row.contains("UUID:\"E0\""))
        {
            theirs.push(format!(
                "saved {}",
                save(parsed(saved).as_compound().unwrap())
            ));
        } else if let Some(used) = row.strip_prefix("used ") {
            let f = used.split(' ').collect::<Vec<_>>();
            theirs.push(format!("used {} {} {}", f[0], f[2], f[3]));
        }
    }
    lines
}

/// Every stretch from a `start` to the `end` after it, by the tick, with the
/// wanted lines in it. One the plot cuts short doesn't count.
pub fn episodes<'a>(
    story: &'a Story,
    [start, end]: [&str; 2],
    wanted: impl Fn(&str) -> bool,
) -> BTreeSet<Vec<(i64, &'a str)>> {
    let mut whole = BTreeSet::new();
    let mut open: Option<(i64, Vec<_>)> = None;
    for (tick, line) in story {
        if line == start {
            open = Some((*tick, Vec::new()));
        }
        if let Some((since, lines)) = open.as_mut().filter(|_| wanted(line)) {
            lines.push((tick - *since, line.as_str()));
        }
        if line == end {
            whole.extend(open.take().map(|(_, lines)| lines));
        }
    }
    whole
}

/// Each thing once, in the order it first happened.
pub fn order(story: &Story, wanted: impl Fn(&str) -> bool) -> Vec<&str> {
    let mut seen = Vec::new();
    for (_, line) in story {
        if wanted(line) && !seen.contains(&line.as_str()) {
            seen.push(line);
        }
    }
    seen
}

/// The wanted lines with the ticks since the first of them.
pub fn spans(story: &Story, wanted: impl Fn(&str) -> bool) -> Vec<(i64, &str)> {
    let mut lines = story.iter().filter(|(_, line)| wanted(line)).peekable();
    let first = lines.peek().map_or(0, |(tick, _)| *tick);
    lines
        .map(|(tick, line)| (tick - first, line.as_str()))
        .collect()
}

fn told(story: &Story) -> String {
    let story = story.iter().map(|(tick, line)| format!("{tick}: {line}"));
    story.collect::<Vec<_>>().join("; ")
}

/// Plays each plot until the two stories agree, up to `tries` times: a recording can
/// hold something that only happens once in ten.
pub fn stories_agree(
    cases: &[Case],
    mut watch: Watch,
    tries: i32,
    mut play: impl FnMut(&mut Watch, &Case) -> [Story; 2],
    agree: impl Fn(&str, &Story, &Story) -> bool,
) {
    let mut failures = Vec::new();
    for case in cases {
        let name = &case.plot.name;
        let mut log = vec![format!("=== {name}")];
        let mut left = tries;
        let mut agreed = 0;
        loop {
            // Whether it makes up its mind on even ticks or odd ones goes by its id.
            let game = &mut watch.replay.game;
            game.next_entity_id += (game.next_entity_id + left) % 2;
            let [ours, theirs] = play(&mut watch, case);
            // Where nothing happens, a stray walk can still take it somewhere.
            let quiet = theirs.is_empty();
            if log.len() == 1 {
                log.push(format!("  vanilla {}", told(&theirs)));
                left = if quiet { 3 } else { left };
            }
            log.push(format!("  ours    {}", told(&ours)));
            left -= 1;
            agreed += u32::from(agree(name, &ours, &theirs));
            if agreed > u32::from(quiet) {
                break;
            }
            if left == 0 {
                failures.push(log.join("\n"));
                break;
            }
        }
    }
    watch.replay.game.world.shutdown();
    let agreed = cases.len() - failures.len();
    println!("{agreed} of {} plots agree", cases.len());
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A mean and the square of its standard error.
pub type Estimate = (f64, f64);

pub fn estimate(each: impl Iterator<Item = f64> + Clone) -> Estimate {
    let count = each.clone().count() as f64;
    let mean = each.clone().sum::<f64>() / count;
    let spread = each.map(|n| (n - mean).powi(2)).sum::<f64>();
    (mean, spread / (count - 1.) / count)
}

/// How many standard errors lie between two means.
pub fn apart(ours: Estimate, theirs: Estimate) -> f64 {
    (ours.0 - theirs.0).abs() / (ours.1 + theirs.1).sqrt().max(1e-9)
}

/// What each of a crowd of `kind` did here and in vanilla, taken down by
/// `note` from what the first player saw of it: `<key>=<value>` for
/// something it showed and `moves` for a tick that took it along.
pub fn crowds<S: Default>(
    watch: &mut Watch,
    case: &mut Case,
    kind: &str,
    note: impl Fn(&mut S, i64, &str),
) -> [Vec<S>; 2] {
    let mut theirs = HashMap::<String, S>::new();
    let mut last = HashMap::new();
    for (&tick, rows) in case.ticks.range(..case.plot.ticks) {
        for row in rows.iter().filter_map(|row| row.strip_prefix("at ")) {
            let f = row.split(' ').collect::<Vec<_>>();
            if f[1] == kind {
                let habits = theirs.entry(f[0].to_owned()).or_default();
                let old = last.insert(f[0], [f[2], f[4]]);
                if old.is_some_and(|old| old != [f[2], f[4]]) {
                    note(habits, tick, "moves");
                }
            }
        }
        for line in recorded(rows, 0) {
            let f = line.split(' ').collect::<Vec<_>>();
            if let Some(habits) = theirs.get_mut(f[1]).filter(|_| f[0] == "shows") {
                note(habits, tick, f[2]);
            }
        }
    }
    let mut ours = HashMap::<String, S>::new();
    let mut last = HashMap::new();
    let plot = &mut case.plot;
    watch.gather(plot);
    let mut tick = 0;
    watch.play(plot, plot.ticks, |watch| {
        let entities = &watch.replay.game.entities;
        for mob in entities.mob_slots().map(|slot| entities.mob(slot)) {
            if mob.type_id.name().strip_prefix("minecraft:") == Some(kind) {
                let name = watch.names[&mob.uuid.as_u128()].clone();
                let habits = ours.entry(name.clone()).or_default();
                let place = [mob.pos[0], mob.pos[2]];
                if last.insert(name, place).is_some_and(|old| old != place) {
                    note(habits, tick, "moves");
                }
            }
        }
        for line in seen(&mut watch.replay.packets[0], &watch.ids) {
            let f = line.split(' ').collect::<Vec<_>>();
            if let Some(habits) = ours.get_mut(f[1]).filter(|_| f[0] == "shows") {
                note(habits, tick, f[2]);
            }
        }
        tick += 1;
    });
    [ours, theirs].map(|crowd| crowd.into_values().collect())
}

/// How often ours plays a plot of habits. The gap allowed is still that of a
/// single play, which chance then reaches far less often.
pub const PLAYS: usize = 3;

/// The standard error a mean over several plays would have had from just one.
pub fn single((mean, error): Estimate, plays: usize) -> Estimate {
    (mean, error * plays as f64)
}

/// Tells how each habit of two crowds compares, where ours has played `plays`
/// times. One more than four standard errors of a single play apart goes in
/// `wrong`.
pub fn compare<const N: usize>(
    plot: &str,
    names: [&str; N],
    crowds: [Vec<[f64; N]>; 2],
    plays: usize,
    wrong: &mut Vec<String>,
) {
    for (index, name) in names.into_iter().enumerate() {
        let [ours, theirs] =
            [0, 1].map(|side| estimate(crowds[side].iter().map(|habits: &[f64; N]| habits[index])));
        let apart = apart(single(ours, plays), theirs);
        let line = format!(
            "{plot}: {:.2} {name} against {:.2}, {apart:.1} standard errors apart",
            ours.0, theirs.0
        );
        println!("{line}");
        if apart > 4. {
            wrong.push(line);
        }
    }
}
