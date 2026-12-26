//! What the replays of the goats, foxes and armadillos share: a recording
//! read back by the tick, and our own packets in the recording's words.

use std::collections::{BTreeMap, HashMap};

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
    game::trials::tests::{Plot, plots},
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

fn int(reader: &mut Reader) -> i32 {
    i32::from_be_bytes(reader.bytes(4).unwrap().try_into().unwrap())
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
            let sound = SoundEventId((reader.varint().unwrap() - 1) as u16).name();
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
fn shown(reader: &mut Reader) -> impl Iterator<Item = String> {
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
                let pose = POSES.iter().position(|&pose| pose == value);
                let value = pose.map_or(value.to_owned(), |pose| pose.to_string());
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
