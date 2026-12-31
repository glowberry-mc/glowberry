//! Replays the happy ghast plots against recordings. Where one drifts off to
//! is its own business, so each takes the recorded place after its turn. What
//! it was up to at the time decides how close it should have come by itself.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use glowberry_data::stat_type::CUSTOM;
use glowberry_nbt::Compound;
use glowberry_protocol::{
    Clientbound, Reader,
    packets::{
        block::{BlockPos, EntitySound, LevelEvent, PlayerInput},
        play::{EntityEvent, SetEntityLink, SetEquipment, SetPassengers, Sound, VehiclePosition},
    },
};

use super::*;
use crate::game::mobs::replay::{Place, double, int, put, recorded_plots};
use crate::{
    entity::mob::vanilla::happy_ghast::{Drifter, NAME},
    game::{
        entity_chunks::tests::TestWorld,
        mobs::allay::tests::{Watch, parsed},
        trials::tests::{Plot, canonical, plots},
    },
    net::OutboundReceiver,
    world::{
        chunk::ChunkPos,
        scheduled::{Kind, TickStorage},
    },
};

/// What moved a ghast on its last turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Course {
    /// Standing still, without AI or in a rider's hands.
    Held,
    /// A ghastling on its way to somebody.
    Errand,
    /// On a lead.
    Led,
    /// A grown one that wants a treat pushes off when it pleases.
    Lured,
    Adrift,
}

thread_local! {
    static PLACES: std::cell::RefCell<HashMap<u128, Place>> = Default::default();
    static MISSES: std::cell::RefCell<Vec<(Course, f64)>> = Default::default();
}

fn course(game: &Game, slot: Slot) -> Course {
    let mob = game.entities.mob(slot);
    let ridden = game.players.iter().any(|player| {
        player.controls.vehicle == mob.id && super::super::super::riding::controls(player, mob)
    });
    if game.entities.links.lead(mob.id).is_some() {
        Course::Led
    } else if ridden || mob.no_ai || still(mob) && mob.age >= 0 {
        Course::Held
    } else if mob.age >= 0 {
        match game.tempter(mob) {
            Some(_) => Course::Lured,
            None => Course::Adrift,
        }
    } else {
        match mob.data::<Drifter>().and_then(|drifter| drifter.errand) {
            Some(_) => Course::Errand,
            None => Course::Adrift,
        }
    }
}

/// Moves a ghast to its recorded place once it has moved itself, before it
/// looks for anybody standing on it.
pub(super) fn pin(game: &mut Game, slot: Slot) {
    let mob = game.entities.mob(slot);
    let Some(place) = PLACES.with_borrow(|places| places.get(&mob.uuid.as_u128()).copied()) else {
        return;
    };
    let miss = distance_squared(mob.pos, [place[0], place[1], place[2]]).sqrt();
    let course = course(game, slot);
    MISSES.with_borrow_mut(|misses| misses.push((course, miss)));
    let mob = game.entities.mob_mut(slot);
    if miss > 1e-4 && std::env::var("GLOWBERRY_HAPPY_GHAST_CASE").is_ok() {
        eprintln!(
            "{} {course:?} {:?} {:?} {} want {place:?}",
            mob.ticks, mob.pos, mob.vel, mob.yaw
        );
    }
    let before = mob.pos;
    put(mob, place);
    game.entities.refile(slot, before);
}

/// The sounds that belong to these plots and don't start at random.
fn matters(sound: &str) -> bool {
    ["ghast", "item.lead", "item.shears"]
        .iter()
        .any(|part| sound.contains(part))
        && !sound.ends_with(".ambient")
}

/// What a client saw and heard, in the trace's words.
fn seen(game: &Game, packets: &mut OutboundReceiver, names: &HashMap<i32, String>) -> Vec<String> {
    let mut lines = Vec::new();
    let who = |id: i32| names.get(&id).cloned().unwrap_or("-".into());
    while let Ok(body) = packets.try_recv() {
        let mut reader = Reader::new(&body);
        let id = reader.varint().unwrap();
        if id == EntityEvent::ID {
            let entity = int(&mut reader);
            if reader.bytes(1).unwrap()[0] == 3 {
                lines.push(format!("status {} 3", who(entity)));
            }
        } else if id == Sound::ID {
            let sound = glowberry_data::SoundEventId((reader.varint().unwrap() - 1) as u16).name();
            let _source = reader.varint().unwrap();
            let at = [0; 3].map(|_| f64::from(int(&mut reader)) / 8.);
            let volume = f32::from_bits(int(&mut reader) as u32);
            if matters(sound) {
                lines.push(format!("sound {sound} {at:?} {volume}"));
            }
        } else if id == SetEntityLink::ID {
            let [led, holder] = [0; 2].map(|_| int(&mut reader));
            lines.push(format!("lead {} {}", who(led), who(holder)));
        } else if id == SetPassengers::ID {
            let vehicle = reader.varint().unwrap();
            let count = reader.varint().unwrap();
            // The probe resolves packet ids against the world at tick end.
            let name = if game.entities.by_id(vehicle).is_some() {
                who(vehicle)
            } else {
                "-".into()
            };
            let mut line = format!("aboard {name}");
            for _ in 0..count {
                line = format!("{line} {}", who(reader.varint().unwrap()));
            }
            lines.push(line);
        } else if id == SetEquipment::ID {
            let entity = who(reader.varint().unwrap());
            if entity.starts_with('E') {
                let slot = reader.bytes(1).unwrap()[0];
                let empty = reader.varint().unwrap() == 0;
                lines.push(format!("equip {entity} {slot} {empty}"));
            }
        } else if id == VehiclePosition::ID {
            let at = [0; 3].map(|_| double(&mut reader));
            lines.push(format!("corrected {at:?}"));
        }
    }
    lines
}

fn expected(line: &str) -> Option<String> {
    let f = line.split(' ').collect::<Vec<_>>();
    match f[0] {
        "status" => (f[2] == "3").then(|| line.to_owned()),
        "lead" => Some(line.to_owned()),
        "aboard" => Some(line.trim_end().to_owned()),
        "sound" if matters(f[1]) => {
            let at = [3, 4, 5].map(|i| (f[i].parse::<f64>().unwrap() * 8.).trunc() / 8.);
            let volume = f[6].parse::<f32>().unwrap();
            Some(format!("sound {} {at:?} {volume}", f[1]))
        }
        "equip" if f[1].starts_with('E') && f[2].starts_with("[(BODY") => Some(format!(
            "equip {} 6 {}",
            f[1],
            f[2].contains("minecraft:air")
        )),
        "corrected" => {
            let at = line.split_once("position=(").unwrap().1;
            let at = at.split_once(')').unwrap().0.replace("\\s", "");
            let at = at.split(',').map(|v| v.parse::<f64>().unwrap());
            Some(format!("corrected {:?}", at.collect::<Vec<_>>()))
        }
        _ => None,
    }
}

/// Whether two lines say the same thing in about the same place. A ghast can
/// move before or after what it is heard doing.
fn alike(a: &str, b: &str) -> bool {
    let words = |line: &str| {
        line.split([' ', '[', ']', ','])
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let (a, b) = (words(a), words(b));
    a.len() == b.len() && a.iter().zip(&b).all(|(a, b)| {
        a == b
            || matches!((a.parse::<f64>(), b.parse::<f64>()), (Ok(a), Ok(b)) if (a - b).abs() < 0.5)
    })
}

/// What the recording says holds at the end of a tick.
#[derive(Default)]
struct State {
    places: BTreeMap<String, String>,
    seats: BTreeMap<usize, String>,
    /// The metadata a client has been sent, by mob and field.
    shown: BTreeMap<(String, String), bool>,
    /// Everything ours and vanilla's have dropped so far.
    dropped: [BTreeSet<u128>; 2],
    stacks: BTreeMap<String, i32>,
    /// For how many ticks the two have had a different number lying about.
    uneven: u32,
}

impl State {
    fn read(&mut self, row: &str) {
        let (key, rest) = row.split_once(' ').unwrap_or((row, ""));
        let f = rest.splitn(4, ' ').collect::<Vec<_>>();
        match key {
            "at" => drop(self.places.insert(f[0].into(), rest.into())),
            "seat" => drop(self.seats.insert(f[0].parse().unwrap(), rest[2..].into())),
            "stack" => {
                let count = f[1].strip_prefix("{count:").unwrap();
                let count = count.split([',', '}']).next().unwrap();
                self.stacks.insert(f[0].into(), count.parse().unwrap());
            }
            "gone" | "removed" => drop(self.places.remove(rest)),
            "see" if f[0] == "0" && f[1] == "metadata" => {
                for value in f[3].split(' ') {
                    let (field, value) = value.split_once('=').unwrap();
                    if ["true", "false"].contains(&value) {
                        self.shown
                            .insert((f[2].into(), field.into()), value == "true");
                    }
                }
            }
            _ => {}
        }
    }
}

struct Stage {
    watch: Watch,
    /// The vehicle each player was riding when the last tick began.
    seated: [i32; 4],
    pilots: [bool; 4],
    asked: Vec<String>,
    /// Weather of its own would get in the way.
    rain: f32,
    /// How far each side's rider had gone when a plot first asked.
    ridden: [Option<i64>; 2],
}

impl Stage {
    fn open() -> (TestWorld, Self) {
        let (dir, mut watch) = Watch::open();
        // Viewers need the rider's or lead holder's chunk before they can see the link.
        crate::game::mobs::replay::look_on(&mut watch.replay.game);
        let stage = Self {
            watch,
            seated: [0; 4],
            pilots: [false; 4],
            asked: Vec::new(),
            rain: 0.,
            ridden: [None; 2],
        };
        (dir, stage)
    }

    fn begin(&mut self, plot: &Plot, start: i64) {
        for index in 0..4 {
            self.watch.replay.game.dismount(index);
            self.watch.replay.game.players[index].awaiting_teleport = None;
        }
        self.watch.begin(plot, start);
        self.rain = 0.;
        self.ridden = [None; 2];
        self.seated = [0; 4];
        self.pilots = [false; 4];
    }

    fn act_all(&mut self, plot: &Plot, tick: i64) {
        for packets in &mut self.watch.replay.packets {
            while packets.try_recv().is_ok() {}
        }
        for (when, verb, rest) in &plot.actions {
            if crate::game::trials::tests::due(when, tick) {
                self.act(plot, verb, rest);
                self.watch.name();
            }
        }
    }

    fn chosen(&self, selector: &str) -> Slot {
        let game = &self.watch.replay.game;
        let kind = selector.split_once("type=").map(|(_, rest)| {
            let kind = rest.split([',', ']']).next().unwrap();
            format!("minecraft:{kind}")
        });
        let mut slots = game.entities.mob_slots();
        slots
            .find(|&slot| {
                let mob = game.entities.mob(slot);
                match &kind {
                    Some(kind) => mob.type_id.name() == kind,
                    None => mob.extra.as_ref().is_some_and(|extra| {
                        extra
                            .get("Tags")
                            .is_some_and(|tags| canonical(tags).contains("baby"))
                    }),
                }
            })
            .unwrap_or_else(|| panic!("nothing for {selector}"))
    }

    fn act(&mut self, plot: &Plot, verb: &str, rest: &str) {
        let f = rest.split(' ').collect::<Vec<_>>();
        let n = |i: usize| f[i].parse::<f64>().unwrap();
        let index = || f[0].parse::<usize>().unwrap();
        match verb {
            "fresh" | "tie" | "hear" | "traits" | "wet" | "seed" | "watch" | "lean" => {}
            // Nor `/data merge` or `/ride`.
            "cmd" if rest.starts_with("data merge entity ") => {
                let Some(from) = rest.find('{') else { panic!() };
                let missing = f[3].contains("tag=baby") && !plot.name.ends_with("baby");
                if missing {
                    return;
                }
                let slot = self.chosen(f[3]);
                let nbt = crate::game::commands::probe_tag(&rest[from..]);
                let mob = self.watch.replay.game.entities.mob_mut(slot);
                if let Some(age) = nbt.get("Age") {
                    mob.age = age.as_int().unwrap();
                }
                if let Some(health) = nbt.get("Health") {
                    mob.health = health.as_float().unwrap();
                }
            }
            "cmd" if rest.starts_with("ride ") => {
                let mount = self.chosen(f[3]);
                let game = &mut self.watch.replay.game;
                let id = game.entities.mob(mount).id;
                match f[1].strip_prefix('P') {
                    Some(player) => {
                        let player = player.parse::<usize>().unwrap();
                        game.climb_aboard(player, id);
                    }
                    None => {
                        let rider = self.chosen(f[1]);
                        let game = &mut self.watch.replay.game;
                        game.entities.mount(mount, rider);
                        game.send_seats(id);
                    }
                }
            }
            "cmd" if rest == "kill P0" => self.watch.replay.game.kill(0),
            "pilot" => self.pilots[index()] = true,
            "keys" => {
                let keys = f.get(1).copied().unwrap_or("");
                let mask = "fblrjsp"
                    .chars()
                    .enumerate()
                    .filter(|(_, key)| keys.contains(*key))
                    .fold(0, |mask, (bit, _)| mask | 1 << bit);
                let game = &mut self.watch.replay.game;
                game.players[index()].controls.input = PlayerInput(mask);
                game.set_sneaking(index(), mask & 32 != 0);
                if mask & 32 != 0 {
                    game.dismount(index());
                }
            }
            "drive" => {
                let game = &mut self.watch.replay.game;
                game.players[index()].awaiting_teleport = None;
                let at = game.players[index()].position;
                game.players[index()].last_tick_position = at;
                let report = VehiclePosition {
                    position: [n(1), n(2), n(3)],
                    rotation: [n(4) as f32, n(5) as f32],
                };
                game.move_vehicle(index(), report, false);
            }
            "rain" => self.rain = n(0) as f32,
            "punch" => {
                self.watch.replay.game.players[index()].last_attack = None;
                self.watch.act(plot, verb, rest);
            }
            // The probe's arms are longer than a player's.
            "interact" => {
                let slot = self.watch.find(f[1]);
                let entities = &self.watch.replay.game.entities;
                let pos = entities.identity(slot).2;
                let at = self.watch.replay.game.players[index()].position;
                // The probe can reach past the normal interaction range, but
                // cannot attach a lead that would already be stretched too far.
                let distance = distance_squared(pos, at);
                let held = self.watch.replay.game.players[index()]
                    .inventory
                    .main_hand();
                let far = distance > 49.
                    && (held.item().name() != "minecraft:lead"
                        || entities
                            .leash(slot)
                            .is_none_or(|lead| distance <= lead.snap.powi(2)));
                if far {
                    self.watch.replay.game.players[index()].position = pos;
                }
                self.watch.act(plot, verb, rest);
                if far {
                    self.watch.replay.game.players[index()].position = at;
                }
            }
            "solid" => {
                let game = &self.watch.replay.game;
                for slot in game.entities.mob_slots() {
                    let mob = game.entities.mob(slot);
                    let solid = game.world.solid_bodies.iter().any(|b| b.id == mob.id);
                    let name = &self.watch.ids[&mob.id];
                    self.asked.push(format!("solid {name} {solid}"));
                }
            }
            "stat" => {
                let game = &self.watch.replay.game;
                let stat = glowberry_data::custom_stat::HAPPY_GHAST_ONE_CM;
                let value = game.players[index()].statistics.get(CUSTOM, stat);
                let value = self.ridden(0, &value.to_string());
                self.asked.push(format!("stat {value}"));
            }
            _ => self.watch.act(plot, verb, rest),
        }
    }

    /// Statistics carry on from one plot to the next.
    fn ridden(&mut self, side: usize, value: &str) -> i64 {
        let value = value.parse::<i64>().unwrap();
        value - *self.ridden[side].get_or_insert(value)
    }

    fn ghasts(&self) -> Vec<(String, Slot)> {
        let entities = &self.watch.replay.game.entities;
        entities
            .mob_slots()
            .filter(|&slot| entities.mob(slot).type_id.name() == NAME)
            .filter_map(|slot| {
                let name = self.watch.names.get(&entities.identity(slot).1)?;
                Some((name.clone(), slot))
            })
            .collect()
    }

    fn tick(&mut self, start: i64, tick: i64) {
        let game = &mut self.watch.replay.game;
        for (index, player) in game.players.iter_mut().enumerate() {
            player.keep_alive_pending = None;
            player.awaiting_teleport = None;
            if player.vitals.is_dead() {
                continue;
            }
            // TrialProbe pilots run the mount physics locally even before
            // the first key is pressed.
            if self.pilots[index] {
                player.controls.awaiting_drive = false;
            }
            let rides = player.controls.vehicle != 0;
            if self.seated[index] != 0 && !rides {
                // Our rider steps off before the ghast moves. Carry the
                // landing point along with the probe's last step too.
                if let Some(slot) = game.entities.by_id(self.seated[index]) {
                    let (_, uuid, before) = game.entities.identity(slot);
                    if let Some(place) = PLACES.with_borrow(|places| places.get(&uuid).copied()) {
                        for axis in 0..3 {
                            player.position[axis] += place[axis] - before[axis];
                        }
                    }
                }
                self.watch.spots[index] = player.position;
            }
            self.seated[index] = player.controls.vehicle;
            if !rides {
                player.position = self.watch.spots[index];
                player.vitals.health = 20.;
            }
        }
        // Vanilla turns a ridden one the way it was going before the rider
        // turns it. A client that steers undoes that, so ours skips it.
        for slot in game.entities.mob_slots().collect::<Vec<_>>() {
            let mob = game.entities.mob(slot);
            let steered = game.players.iter().any(|player| {
                player.controls.vehicle == mob.id
                    && !player.controls.reported
                    && !mob.no_ai
                    && mob.type_id.name() == NAME
                    && super::super::super::riding::controls(player, mob)
                    && game.entities.links.riders(mob.id).next() == Some(player.entity_id)
            });
            if steered {
                let mob = game.entities.mob_mut(slot);
                mob.yaw = heading(mob.vel[0], mob.vel[2]);
            }
        }
        game.ticks += 1;
        game.world.set_rain_level(self.rain);
        game.world.tick_at(start + 1 + tick);
        game.tick_dimension();
    }

    fn compare(&mut self, state: &mut State, tick: i64, rows: &[&str]) -> Vec<String> {
        let mut wrong = Vec::new();
        let mut compare = |what: &str, actual: String, expected: String| {
            if actual != expected {
                wrong.push(format!("{what}:\n  got  {actual}\n  want {expected}"));
            }
        };
        for viewer in 0..2 {
            let prefix = format!("see {viewer} ");
            let mut actual = seen(
                &self.watch.replay.game,
                &mut self.watch.replay.packets[viewer],
                &self.watch.ids,
            );
            let mut wanted = rows
                .iter()
                .filter_map(|row| expected(row.strip_prefix(&prefix)?))
                .collect::<Vec<_>>();
            for lines in [&mut actual, &mut wanted] {
                // What a client is told on meeting one is another test's.
                lines.retain(|line| {
                    let met = ["equip", "lead", "aboard"];
                    tick > 0 || !met.iter().any(|kind| line.starts_with(kind))
                });
                // Several can climb aboard in a tick. Vanilla tells of it once.
                let boarding = |line: &String| {
                    let mut words = line.split(' ');
                    (words.next() == Some("aboard")).then(|| words.next().unwrap().to_owned())
                };
                let last = lines
                    .iter()
                    .enumerate()
                    .filter_map(|(i, line)| Some((boarding(line)?, i)))
                    .collect::<HashMap<_, _>>();
                let mut i = 0;
                lines.retain(|line| {
                    i += 1;
                    boarding(line).is_none_or(|vehicle| last[&vehicle] == i - 1)
                });
                lines.sort();
                lines.dedup();
            }
            if actual.len() == wanted.len() && actual.iter().zip(&wanted).all(|(a, b)| alike(a, b))
            {
                continue;
            }
            compare(
                &format!("seen by {viewer}"),
                actual.join("\n       "),
                wanted.join("\n       "),
            );
        }
        let asked = std::mem::take(&mut self.asked);
        let wanted = rows
            .iter()
            .filter_map(|row| {
                let f = row.split(' ').collect::<Vec<_>>();
                match f[0] {
                    "solid" => Some(format!("solid {} {}", f[1], f.len() > 2)),
                    "stat" => Some(format!("stat {}", self.ridden(1, f[3]))),
                    _ => None,
                }
            })
            .collect::<Vec<_>>();
        // Boats are solid of their own accord.
        let wanted = wanted
            .into_iter()
            .filter(|line| {
                line.starts_with("stat")
                    || asked
                        .iter()
                        .any(|a| a.split(' ').nth(1) == line.split(' ').nth(1))
            })
            .collect::<Vec<_>>();
        compare("answers", asked.join(", "), wanted.join(", "));
        let used = rows
            .iter()
            .filter_map(|row| {
                let f = row.strip_prefix("used ")?.split(' ').collect::<Vec<_>>();
                Some(format!("{} {} {}", f[0], f[2], f[3]))
            })
            .collect::<Vec<_>>();
        let clicks = self.watch.clicks();
        if !clicks.is_empty() {
            compare("clicks", clicks.join(", "), used.join(", "));
        }
        if let Some(saved) = self.watch.saved.take()
            && let Some(row) = rows
                .iter()
                .filter_map(|row| row.strip_prefix("saved "))
                .find(|row| row.contains("UUID:\"E0\""))
        {
            let wanted = parsed(row);
            let mut actual = show(&saved);
            let mut wanted = show(wanted.as_compound().unwrap());
            let same = |line: &String, other: &[String]| other.contains(line);
            let shared = actual.clone();
            if !row.contains("id:\"minecraft:happy_ghast\"") {
                // Of anything else only its lead is at stake.
                for lines in [&mut actual, &mut wanted] {
                    lines.retain(|line| line.starts_with("leash"));
                }
            }
            actual.retain(|line| !same(line, &wanted));
            wanted.retain(|line| !same(line, &shared));
            compare("saved", actual.join(", "), wanted.join(", "));
        }
        let game = &self.watch.replay.game;
        let lying = |slot: Slot| slot.pool() == crate::entity::ITEMS;
        let ours = game.entities.all_slots().filter(|&slot| lying(slot));
        let ours = ours.map(|slot| {
            let count = game.entities.item(slot).stack.count();
            (game.entities.identity(slot).1, count)
        });
        let theirs = state
            .places
            .iter()
            .filter(|(_, row)| row.contains(" item "));
        let theirs = theirs.map(|(name, _)| (name[1..].parse().unwrap(), state.stacks[name]));
        let lying: [BTreeMap<u128, i32>; 2] = [ours.collect(), theirs.collect()];
        for (dropped, lying) in state.dropped.iter_mut().zip(&lying) {
            dropped.extend(lying.keys());
        }
        let [ours, theirs] = state.dropped.each_ref().map(BTreeSet::len);
        compare("dropped", ours.to_string(), theirs.to_string());
        // One lands a little nearer or further off, so it's picked up a little
        // sooner or later. Two that land together become one stack.
        let [ours, theirs] = lying.map(|lying| lying.values().sum::<i32>());
        state.uneven = if ours == theirs { 0 } else { state.uneven + 1 };
        if state.uneven > 10 {
            compare("lying about", ours.to_string(), theirs.to_string());
        }
        for (name, slot) in self.ghasts() {
            let mob = game.entities.mob(slot);
            let Some(place) = state.places.get(&name).filter(|_| mob.death_ticks == 0) else {
                continue;
            };
            let health = place.rsplit(' ').next().unwrap();
            compare(
                &format!("{name} health"),
                mob.health.to_string(),
                health.parse::<f32>().unwrap().to_string(),
            );
            let known = |field: &str| state.shown.get(&(name.clone(), field.into())) == Some(&true);
            let baby = mob.age < 0;
            // A ghastling gives up gravity when it first sets off, whenever
            // that is.
            let floats = |yes: bool| !baby && yes;
            compare(
                &format!("{name} shows"),
                format!(
                    "baby {baby}, tows {}, still {}, floats {}",
                    mob.state[1] > 0,
                    still(mob),
                    floats(mob.flags.no_gravity())
                ),
                format!(
                    "baby {}, tows {}, still {}, floats {}",
                    known("16"),
                    known("18"),
                    known("19"),
                    floats(known("5"))
                ),
            );
        }
        for (&index, seat) in &state.seats {
            let player = &game.players[index];
            if player.vitals.is_dead() || (player.controls.vehicle == 0 && seat == "-") {
                continue;
            }
            let f = seat.split(' ').collect::<Vec<_>>();
            let vehicle = &self.watch.ids.get(&player.controls.vehicle);
            let vehicle = vehicle.map_or("-", |name| name.as_str());
            compare(&format!("mount of {index}"), vehicle.into(), f[0].into());
            if vehicle == f[0] && f.len() > 1 {
                let at: [f64; 3] = std::array::from_fn(|i| f[i + 1].parse().unwrap());
                // The probe's players drift a little as they hold their keys.
                if distance_squared(player.position, at) > 0.05_f64.powi(2) {
                    compare(
                        &format!("seat of {index}"),
                        format!("{:?}", player.position),
                        format!("{at:?}"),
                    );
                }
            }
        }
        for row in rows.iter().filter_map(|row| row.strip_prefix("landed ")) {
            let f = row.split(' ').collect::<Vec<_>>();
            let at: [f64; 3] = std::array::from_fn(|i| f[i + 1].parse().unwrap());
            let index = f[0].parse::<usize>().unwrap();
            let position = self.watch.replay.game.players[index].position;
            if distance_squared(position, at) > 0.5_f64.powi(2) {
                compare("landed", format!("{position:?}"), row.into());
            }
            // The probe already gave us the landing point. A mount that
            // threw its rider this tick must not carry them again next tick.
            self.seated[index] = 0;
            self.watch.replay.game.players[index].position = at;
            self.watch.spots[index] = at;
        }
        wrong
    }

    /// Puts everything where vanilla's ends the tick, or has it go there.
    fn follow(&mut self, state: &State, now: bool) {
        for row in state.places.values() {
            let f = row.split(' ').collect::<Vec<_>>();
            let place: Place = std::array::from_fn(|i| f[i + 2].parse::<f64>().unwrap());
            let entities = &mut self.watch.replay.game.entities;
            let names = &self.watch.names;
            let Some(slot) = entities.all_slots().find(|&slot| {
                let uuid = entities.identity(slot).1;
                names.get(&uuid).is_some_and(|name| name == f[0])
            }) else {
                continue;
            };
            let (_, uuid, before) = entities.identity(slot);
            let ghast = f[1] == "happy_ghast";
            if ghast {
                PLACES.with_borrow_mut(|places| places.insert(uuid, place));
            }
            if !now {
                continue;
            }
            let ground = f[11] == "true";
            if slot.is_mob() {
                let mob = entities.mob_mut(slot);
                if !ghast && mob.vehicle == 0 && std::env::var("GLOWBERRY_HAPPY_GHAST_CASE").is_ok()
                {
                    let miss = distance_squared(mob.pos, [place[0], place[1], place[2]]).sqrt();
                    if miss > 1e-3 {
                        eprintln!("{} off by {miss}: {:?} want {place:?}", f[0], mob.pos);
                    }
                }
                put(mob, place);
                mob.on_ground = ground;
            } else if slot.pool() == crate::entity::BOATS {
                let boat = entities.boat_mut(slot);
                let at = [place[0], place[1], place[2]];
                let miss = distance_squared(boat.pos, at).sqrt()
                    + f64::from((boat.rotation[0] - place[6] as f32).abs()) * 0.01;
                TOWS.with_borrow_mut(|tows| tows.push(miss));
                if miss > 1e-4 && std::env::var("GLOWBERRY_HAPPY_GHAST_CASE").is_ok() {
                    eprintln!(
                        "{} off by {miss}: {:?} {} want {place:?}",
                        f[0], boat.pos, boat.rotation[0]
                    );
                }
                boat.pos = at;
                boat.velocity = [place[3], place[4], place[5]];
                boat.rotation[0] = place[6] as f32;
            }
            entities.refile(slot, before);
        }
    }
}

thread_local! {
    /// How far off each tick of a boat on a lead ended.
    static TOWS: std::cell::RefCell<Vec<f64>> = Default::default();
}

/// Fields a save may write differently: where it is, which is only put right
/// at the end of a tick, and what vanilla's brain leaves lying around.
fn show(nbt: &Compound) -> Vec<String> {
    const LOOSE: [&str; 9] = [
        "NoGravity",
        "fall_distance",
        "Pos",
        "Motion",
        "Rotation",
        "UUID",
        "Brain",
        "attributes",
        "Passengers",
    ];
    let mut keys = nbt
        .iter()
        .map(|(key, value)| match key {
            key if LOOSE.contains(&key) => String::new(),
            key => format!("{key} {}", canonical(value))
                .replace("[0, 0, 0, 1]", "P0")
                .replace("{count:1,", "{"),
        })
        .filter(|line| !line.is_empty() && line != "equipment {}")
        .collect::<Vec<_>>();
    keys.sort();
    keys
}

/// Our rider falls off on dying, so this has a test of its own.
const DIES_ABOARD: &str = "dies_aboard";

fn replay(script: &str, trace: &str, only: &str) -> (usize, usize) {
    let (_dir, mut stage) = Stage::open();
    stage.watch.replay.game.players[0].spawn_protection = 0;
    let (mut cases, mut failures) = (0, 0);
    for (plot, start, ticks) in recorded_plots(&plots(script), &format!("\n{trace}"), only) {
        let name = plot.name.as_str();
        if name == DIES_ABOARD && only != name {
            continue;
        }
        stage.begin(plot, start);
        PLACES.with_borrow_mut(HashMap::clear);
        let mut state = State::default();
        let mut next = 0;
        'case: for (at, rows) in &ticks {
            // The recording leaves out the ticks when nothing changes.
            while next <= *at {
                let tick = next;
                next += 1;
                let rows = if tick == *at { &rows[..] } else { &[] };
                stage.act_all(plot, tick);
                for row in rows {
                    state.read(row);
                }
                stage.follow(&state, false);
                stage.tick(start, tick);
                stage.watch.name();
                let wrong = stage.compare(&mut state, tick, rows);
                // One under water throws its rider within the tick. Vanilla's
                // clients still see them aboard until the next.
                let thrown = name == "ride_pool_water" && (1..3).contains(&tick);
                stage.follow(&state, true);
                if !wrong.is_empty() && !thrown {
                    failures += 1;
                    eprintln!("=== {name} t {tick}\n{}", wrong.join("\n"));
                    break 'case;
                }
            }
        }
        cases += 1;
    }
    stage.watch.replay.game.world.shutdown();
    (cases, failures)
}

#[test]
fn matches_vanilla_happy_ghast_trace() {
    let Some(path) = std::env::var_os("GLOWBERRY_HAPPY_GHAST_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let script = include_str!("../../../../../../tools/mob-probe/happy-ghasts.txt");
    let only = std::env::var("GLOWBERRY_HAPPY_GHAST_CASE").unwrap_or_default();
    let (cases, failures) = replay(script, &trace, &only);
    let mut by_course = BTreeMap::<Course, Vec<f64>>::new();
    for (course, miss) in MISSES.take() {
        by_course.entry(course).or_default().push(miss);
    }
    println!("{cases} plots, {failures} apart");
    // Vanilla reads its sines from a table.
    let within = |misses: &[f64], reach: f64| {
        misses.iter().filter(|&&miss| miss < reach).count() as f64 / misses.len() as f64
    };
    for (course, misses) in &by_course {
        println!(
            "{course:?}: {:.4} of {}",
            within(misses, 1e-4),
            misses.len()
        );
    }
    let tows = TOWS.take();
    println!("boats: {:.4} of {}", within(&tows, 1e-4), tows.len());
    assert_eq!(failures, 0);
    if std::env::var_os("GLOWBERRY_HAPPY_GHAST_CASE").is_none() {
        assert_eq!(within(&tows, 1e-4), 1.);
        // The probe's rider has no client, so vanilla's ghast still pushes
        // itself about now and then. When it does so for a treat is chance.
        assert!(within(&by_course[&Course::Held], 1e-4) > 0.93);
        assert!(within(&by_course[&Course::Lured], 1e-4) > 0.88);
        // Many ways through open air are as short, but all at the same pace.
        assert!(within(&by_course[&Course::Errand], 0.0125) > 0.995);
    }
}

#[test]
fn a_rider_who_dies_stays_aboard_like_vanillas() {
    let Some(path) = std::env::var_os("GLOWBERRY_HAPPY_GHAST_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let script = include_str!("../../../../../../tools/mob-probe/happy-ghasts.txt");
    assert_eq!(replay(script, &trace, DIES_ABOARD), (1, 0));
}

const SOAKED_FEAT: &str = "minecraft:husbandry/place_dried_ghast_in_water";

/// Block sounds, the hatchling's cry and breaking, as the trace has them.
fn block_lines(packets: &mut OutboundReceiver) -> Vec<String> {
    let mut lines = Vec::new();
    while let Ok(body) = packets.try_recv() {
        let mut reader = Reader::new(&body);
        let id = reader.varint().unwrap();
        if id == Sound::ID || id == EntitySound::ID {
            let sound = glowberry_data::SoundEventId((reader.varint().unwrap() - 1) as u16).name();
            if soaks(sound) {
                lines.push(sound.to_owned());
            }
        } else if id == LevelEvent::ID && int(&mut reader) == 2001 {
            reader.bytes(8).unwrap();
            lines.push(format!("broke {}", int(&mut reader)));
        }
    }
    lines
}

/// Gives a block a random tick, or the scheduled one it waits for.
fn tick_block(game: &mut Game, pos: BlockPos, random: bool) {
    let mut level = blocks!(game);
    let state = level.block(pos);
    let rules = level.behaviour(state);
    if random {
        (rules.random_tick)(&mut level, pos, state, &mut game.rng);
    } else {
        (rules.scheduled_tick)(&mut level, pos, state);
    }
    let effects = level.effects;
    game.apply_effects(effects);
}

fn soaks(sound: &str) -> bool {
    ["block.dried_ghast", "item.bucket", "ghastling.spawn"]
        .iter()
        .any(|part| sound.contains(part))
}

#[test]
fn matches_vanilla_dried_ghast_trace() {
    let Some(path) = std::env::var_os("GLOWBERRY_DRIED_GHAST_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let script = include_str!("../../../../../../tools/farm-probe/dried-ghasts.txt");
    let only = std::env::var("GLOWBERRY_HAPPY_GHAST_CASE").unwrap_or_default();
    let feat = glowberry_data::advancements::find(SOAKED_FEAT).unwrap();
    let mut failures = 0;
    for plot in plots(script) {
        if !plot.name.starts_with(&only) || plot.name == "dry_dimension" {
            continue;
        }
        let head = format!("{} ", plot.name);
        let case = format!("\n{trace}");
        let case = case.split("\ncase ").find(|case| case.starts_with(&head));
        let body = case.unwrap().split_once('\n').unwrap().1;
        let mut ticks = BTreeMap::<i64, Vec<&str>>::new();
        for row in body.lines() {
            if let Some(tick) = row.strip_prefix("t ") {
                ticks.insert(tick.split(' ').next().unwrap().parse().unwrap(), vec![]);
            } else if let Some(mut last) = ticks.last_entry() {
                last.get_mut().push(row);
            }
        }
        let site = plot.site;
        // A tick left over from one block would hold up the next.
        let (_dir, mut watch) = Watch::open();
        watch.begin(&plot, 1000);
        watch.replay.game.change_advancement(0, feat, None, false);
        let mut state = 0;
        let mut ghast = false;
        for tick in 0..=*ticks.keys().last().unwrap() {
            for packets in &mut watch.replay.packets {
                while packets.try_recv().is_ok() {}
            }
            let mut due = Vec::new();
            for (when, verb, rest) in &plot.actions {
                if !crate::game::trials::tests::due(when, tick) {
                    continue;
                }
                let game = &mut watch.replay.game;
                match verb.as_str() {
                    "tie" | "hear" | "resave" => {}
                    "due" => {
                        let at = ChunkPos::of_block(site);
                        let now = game.world.game_time();
                        if let Some(ticks) = TickStorage::ticks(&game.world, at) {
                            ticks.for_each_saved(Kind::Block, at, now, |_, pos, left, _| {
                                if pos == site {
                                    due.push(format!("due {left}"));
                                }
                            });
                        }
                    }
                    "nudge" | "ripen" => {
                        tick_block(game, site, verb == "nudge");
                    }
                    _ => watch.act(&plot, verb, rest),
                }
            }
            watch.tick(1000, tick);
            watch.name();
            let rows = ticks.get(&tick).cloned().unwrap_or_default();
            let mut wrong = Vec::new();
            let mut compare = |what: &str, mut actual: Vec<String>, mut wanted: Vec<String>| {
                actual.sort();
                wanted.sort();
                if actual != wanted {
                    wrong.push(format!("{what}:\n  got  {actual:?}\n  want {wanted:?}"));
                }
            };
            let find = |prefix: &str| -> Vec<String> {
                let rows = rows.iter().filter(|row| row.starts_with(prefix));
                rows.map(|row| (*row).to_owned()).collect()
            };
            compare("due", due, find("due "));
            for (viewer, packets) in watch.replay.packets.iter_mut().enumerate() {
                let prefix = format!("see {viewer} ");
                let wanted = rows.iter().filter_map(|row| {
                    let f = row.strip_prefix(&prefix)?.split(' ').collect::<Vec<_>>();
                    match f[0] {
                        "sound" | "voice" if soaks(f[1]) => Some(f[1].to_owned()),
                        "event" if f[1] == "2001" => Some(format!("broke {}", f[5])),
                        _ => None,
                    }
                });
                let actual = block_lines(packets);
                compare(&format!("seen by {viewer}"), actual, wanted.collect());
            }
            for row in &rows {
                if let Some(id) = row
                    .strip_prefix("see 0 block ")
                    .or(row.strip_prefix("see 0 section "))
                {
                    state = id.parse().unwrap();
                }
            }
            let game = &watch.replay.game;
            compare(
                "block",
                vec![game.world.block(site).0.to_string()],
                vec![state.to_string()],
            );
            let earned = rows.iter().any(|row| row.contains(SOAKED_FEAT));
            if earned {
                let done = game.players[0].progress.done(feat);
                compare("feat", vec![done.to_string()], vec!["true".into()]);
            }
            if let Some(row) = rows.iter().find(|row| row.contains(" happy_ghast "))
                && !ghast
            {
                ghast = true;
                let f = row.split(' ').collect::<Vec<_>>();
                let mob = game.entities.mob(watch.find(f[1]));
                // It may bob up a little on its first turn in the water.
                let at = |at: [f64; 3], yaw: f64| {
                    let [x, y, z] = at.map(|v| (v * 10.).round() / 10.);
                    vec![format!("{x} {y} {z} {}", yaw.rem_euclid(360.).round())]
                };
                let place = [f[3], f[4], f[5]].map(|v| v.parse::<f64>().unwrap());
                compare(
                    "young",
                    at(mob.pos, mob.yaw.into()),
                    at(place, f[9].parse().unwrap()),
                );
                compare("age", vec![mob.age.to_string()], vec!["-23999".into()]);
            }
            if !wrong.is_empty() {
                failures += 1;
                eprintln!("=== {} t {tick}\n{}", plot.name, wrong.join("\n"));
                break;
            }
        }
        watch.replay.game.world.shutdown();
    }
    assert_eq!(failures, 0);
}

/// How one left to itself gets about: blocks a tick, blocks covered in ten
/// seconds, and how high and how far out from where it began it was on
/// average over the second half.
fn wandering(track: &[[f64; 3]]) -> [f64; 4] {
    let leg = |gap: usize| {
        let legs = track.iter().skip(gap).zip(track);
        mean_and_error(legs.map(|(a, b)| distance_squared(*a, *b).sqrt())).0
    };
    let late = || track[track.len() / 2..].iter();
    let out = |at: &[f64; 3]| (at[0] - track[0][0]).hypot(at[2] - track[0][2]);
    [
        leg(1),
        leg(200),
        mean_and_error(late().map(|at| at[1])).0,
        mean_and_error(late().map(out)).0,
    ]
}

fn mean_and_error(values: impl Iterator<Item = f64> + Clone) -> (f64, f64) {
    let count = values.clone().count() as f64;
    let mean = values.clone().sum::<f64>() / count;
    let spread = values.map(|v| (v - mean).powi(2)).sum::<f64>() / (count - 1.);
    (mean, (spread / count).sqrt())
}

#[test]
fn idle_happy_ghasts_drift_like_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_HAPPY_GHAST_IDLE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let script = include_str!("../../../../../../tools/mob-probe/happy-ghast-idle.txt");
    let only = std::env::var("GLOWBERRY_HAPPY_GHAST_CASE").unwrap_or_default();
    let (_dir, mut stage) = Stage::open();
    let mut kinds = BTreeMap::<String, [Vec<Vec<[f64; 3]>>; 2]>::new();
    for plot in plots(script) {
        if !plot.name.starts_with(&only) {
            continue;
        }
        let head = format!("\ncase {} ", plot.name);
        let trace = format!("\n{trace}");
        let case = trace.split_once(&head).unwrap().1;
        let case = case.split("\ncase ").next().unwrap();
        let mut wanted = Vec::new();
        let mut next = 0;
        for tick in case.split("\nt ").skip(1) {
            let at = tick.lines().find_map(|row| row.strip_prefix("at E0 "));
            if let Some(at) = at {
                let f = at.split(' ').collect::<Vec<_>>();
                wanted.push([1, 2, 3].map(|i| f[i].parse().unwrap()));
            } else {
                wanted.push(*wanted.last().unwrap());
            }
            next = tick.split(' ').next().unwrap().parse::<i64>().unwrap() + 1;
        }
        let kind = plot.name.trim_end_matches(|c: char| c.is_ascii_digit());
        let tracks = kinds.entry(kind.to_owned()).or_default();
        stage.begin(&plot, 1000);
        PLACES.with_borrow_mut(HashMap::clear);
        let mut actual = Vec::new();
        for tick in 0..next {
            stage.act_all(&plot, tick);
            stage.tick(1000, tick);
            let (_, slot) = stage.ghasts()[0];
            actual.push(stage.watch.replay.game.entities.mob(slot).pos);
        }
        tracks[0].push(actual);
        tracks[1].push(wanted);
    }
    let mut strays = Vec::new();
    for (kind, tracks) in &kinds {
        // The recording teleports this one, which leaves too little to compare.
        if kind == "far_from_home" {
            continue;
        }
        let [ours, vanilla]: [[_; 4]; 2] = tracks.each_ref().map(|tracks| {
            let ways = tracks.iter().map(|track| wandering(track));
            let ways = ways.collect::<Vec<_>>();
            std::array::from_fn(|i| mean_and_error(ways.iter().map(|way| way[i])))
        });
        let count = tracks[1].len();
        for (i, what) in ["speed", "leg", "height", "out"].into_iter().enumerate() {
            let ((ours, a), (vanilla, b)) = (ours[i], vanilla[i]);
            // Where each one goes is luck, so the means can differ by what
            // that explains, and a little more. Height is from the floor.
            let base = if what == "height" {
                vanilla - 160.
            } else {
                vanilla
            };
            let slack = 4. * a.hypot(b) + 0.05 * base.abs();
            let line =
                format!("{kind} x{count} {what}: {ours:.4} against {vanilla:.4} +- {slack:.4}");
            println!("{line}");
            if (ours - vanilla).abs() > slack {
                strays.push(line);
            }
        }
    }
    stage.watch.replay.game.world.shutdown();
    assert!(strays.is_empty(), "{strays:#?}");
}

fn play(stage: &mut Stage, script: &str, ticks: i64, mut each: impl FnMut(&mut Stage, i64)) {
    let plot = plots(script).remove(0);
    PLACES.with_borrow_mut(HashMap::clear);
    stage.begin(&plot, 1000);
    for tick in 0..ticks {
        stage.act_all(&plot, tick);
        stage.tick(1000, tick);
        stage.watch.name();
        each(stage, tick);
    }
}

#[test]
fn a_dried_ghast_soaks_through_and_hatches() {
    let (_dir, mut stage) = Stage::open();
    let script = "case soak 5\n0 put dried_ghast[waterlogged=true,facing=east]\n";
    let site = BlockPos::new(8, 160, 8);
    play(&mut stage, script, 5, |stage, tick| {
        let game = &mut stage.watch.replay.game;
        let state = game.world.block(site);
        assert_eq!(
            state.block().name(),
            if tick < 4 {
                "minecraft:dried_ghast"
            } else {
                "minecraft:water"
            }
        );
        assert_eq!(game.entities.mob_slots().count(), usize::from(tick == 4));
        tick_block(game, site, false);
    });
    let mob = stage.watch.replay.game.entities.mob(stage.watch.find("E0"));
    assert_eq!((mob.pos[0], mob.yaw), (8.5, -90.));
    assert!(mob.age < -23_900);
}

#[test]
fn a_dead_rider_keeps_the_seat_until_the_body_disappears() {
    for removal in [9, 24] {
        let (_dir, mut stage) = Stage::open();
        let script = "case death 72
0 mode 0 survival
0 at 0 8.5 160 14.5
0 at 1 8.5 160 4.5
0 cmd summon happy_ghast 8.5 160 8.5 {NoAI:1b,equipment:{body:{id:\"minecraft:white_harness\"}}}
1 cmd ride P0 mount @e[type=happy_ghast,limit=1]
";
        let mut empty = 0;
        play(&mut stage, script, 72, |stage, tick| {
            let slot = stage.watch.find("E0");
            let game = &mut stage.watch.replay.game;
            if tick == 4 {
                game.players[0].spawn_protection = 0;
                game.kill(0);
            }
            if tick == 9 && tick == removal {
                game.finish_respawn(0, game.dimension(), [8.5, 160., 14.5], [0.; 2]);
            }
            let rider = &game.players[0];
            let aboard = (1..removal).contains(&tick);
            assert_eq!(rider.controls.vehicle != 0, aboard, "tick {tick}");
            assert_eq!(
                game.entities.links.vehicle(rider.entity_id).is_some(),
                aboard
            );
            assert_eq!(
                still(game.entities.mob(slot)),
                (removal..69).contains(&tick),
                "tick {tick}"
            );
            empty += seen(game, &mut stage.watch.replay.packets[1], &stage.watch.ids)
                .iter()
                .filter(|line| *line == "aboard E0")
                .count();
        });
        assert_eq!(empty, 1);
    }
}

#[test]
fn riders_sit_round_the_edge_and_step_off_on_top() {
    let (_dir, mut stage) = Stage::open();
    let script = "case seats 40
0 cmd summon happy_ghast 8.5 160 8.5 {NoAI:1b,equipment:{body:{id:\"minecraft:white_harness\"}}}
0 mode 0 survival
0 mode 1 survival
0 mode 2 survival
0 mode 3 survival
0 at 0 8.5 160 12
0 at 1 8.5 160 5
0 at 2 5 160 8.5
0 at 3 12 160 8.5
1 interact 0 E0
2 interact 1 E0
3 interact 2 E0
4 interact 3 E0
10 keys 0 s
";
    play(&mut stage, script, 40, |stage, tick| {
        let game = &stage.watch.replay.game;
        let mob = game.entities.mob(stage.watch.find("E0"));
        let around = |index: usize| {
            let [x, y, z] = game.players[index].position;
            [x - mob.pos[0], y - mob.pos[1], z - mob.pos[2]]
        };
        if tick == 6 {
            for (index, player) in game.players.iter().enumerate() {
                assert_eq!(player.controls.vehicle, mob.id);
                let turn = f64::from(mob.yaw) + 90. * index as f64;
                let (sin, cos) = turn.to_radians().sin_cos();
                let seat = [-1.7 * sin, 3.4, 1.7 * cos];
                assert!(distance_squared(around(index), seat) < 1e-6);
            }
        }
        if tick >= 10 {
            assert_eq!(around(0), [0., 4., 0.]);
            assert!(still(mob) && game.world.solid_bodies.len() == 1);
        }
    });
    // Everybody goes when it dies, and nothing solid is left behind.
    let game = &mut stage.watch.replay.game;
    game.entities.remove_where(|_, slot| slot.is_mob());
    game.world.tick();
    game.tick_dimension();
    assert_eq!(game.world.solid_bodies.capacity(), 0);
}

#[test]
fn a_probe_click_cannot_attach_a_lead_past_its_breaking_distance() {
    let (_dir, mut stage) = Stage::open();
    let script = "case leads 6
0 fresh
0 tie
0 mode 0 survival
0 at 0 8.5 160 32.5
0 hold 0 lead 5
0 cmd summon happy_ghast 8.5 160 8.5 {NoAI:1b}
2 interact 0 E0
3 at 0 8.5 160 20.5
4 interact 0 E0
";
    play(&mut stage, script, 6, |stage, tick| {
        let player = &stage.watch.replay.game.players[0];
        assert_eq!(
            player.inventory.main_hand().count(),
            if tick < 4 { 5 } else { 4 }
        );
    });
}

#[test]
fn only_a_still_ghast_bears_anything_up() {
    let (_dir, mut stage) = Stage::open();
    let script = "case top 60
0 cmd summon happy_ghast 8.5 160 8.5 {NoAI:1b}
0 mode 0 survival
0 at 0 8.5 164 8.5
5 cmd summon pig 9.5 165 9.5 {NoAI:0b}
40 at 0 20.5 160 20.5
";
    let mut heights = Vec::new();
    // Counting down only starts once it has been about for a while.
    play(&mut stage, script, 100, |stage, tick| {
        if tick >= 5 {
            let game = &stage.watch.replay.game;
            heights.push(game.entities.mob(stage.watch.find("E1")).pos[1]);
        }
    });
    assert_eq!(heights[30], 164.);
    assert!(heights.last().unwrap() < &161.);
}

#[test]
fn a_boat_hangs_level_and_keeps_its_lead_over_a_save() {
    let (_dir, mut stage) = Stage::open();
    let script = "case hang 200
0 cmd summon happy_ghast 8.5 168 8.5 {NoAI:1b,UUID:[I;1,2,3,4]}
0 cmd summon oak_boat 10.5 160 9.5 {leash:{UUID:[I;1,2,3,4]},Rotation:[70f,0f]}
";
    play(&mut stage, script, 200, |_, _| {});
    let holder = stage.watch.find("E0");
    let boat = stage.watch.find("E1");
    let game = &mut stage.watch.replay.game;
    let hull = game.entities.boat(boat);
    let holder = game.entities.mob(holder);
    assert!(holder.state[1] > 0, "its ropes show");
    // Straight below, square to it and off the ground.
    assert!(
        (hull.pos[0] - 8.5).hypot(hull.pos[2] - 8.5) < 0.1,
        "{:?}",
        hull.pos
    );
    assert!((160.5..164.).contains(&hull.pos[1]), "{:?}", hull.pos);
    let askew = f64::from(hull.rotation[0]).rem_euclid(90.);
    assert!(askew.min(90. - askew) < 2., "{askew}");
    let saved = game.entities.snapshot_data(boat).unwrap();
    assert!(saved.compound("leash").is_some());
}

#[test]
fn one_left_alone_stays_near_its_home_and_the_ground() {
    let (_dir, mut stage) = Stage::open();
    let script = "case alone 2400
0 cmd summon happy_ghast 8.5 162 8.5 {equipment:{body:{id:\"minecraft:white_harness\"}}}
";
    let mut furthest = 0_f64;
    play(&mut stage, script, 2400, |stage, _| {
        let [x, y, z] = stage
            .watch
            .replay
            .game
            .entities
            .mob(stage.watch.find("E0"))
            .pos;
        furthest = furthest.max((x - 8.5).hypot(z - 8.5));
        // It coasts a little past where it was going.
        assert!((160.0..178.).contains(&y) && furthest < 36., "{x} {y} {z}");
    });
    assert!(furthest > 8., "{furthest}");
}
