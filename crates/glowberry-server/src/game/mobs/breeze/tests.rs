//! Replays `tools/spawn-probe/breezes.txt` against a recording. A breeze draws
//! from its own random, so fights are compared by how their moves are spread.

use std::collections::BTreeMap;

use glowberry_protocol::{
    Clientbound, Reader,
    packets::block::{EntitySound, Sound},
};

use super::*;
use crate::{
    entity::Entities,
    game::trials::tests::{Plot, Replay, clear_plot, due, open_replay, plots},
    net::OutboundReceiver,
    rng::Rng,
};

/// An entity as the probe's `at` rows have it.
#[derive(Clone, Debug)]
struct Row {
    name: String,
    pos: [f64; 3],
    velocity: [f64; 3],
    pose: String,
    health: f64,
    /// The player who gets the credit for a shot.
    owner: Option<String>,
}

#[derive(Clone, Debug, Default)]
struct Tick {
    rows: Vec<Row>,
    sounds: Vec<String>,
    /// The block at the plot's centre.
    block: u16,
    blowback: bool,
}

const BLOWBACK: &str = "minecraft:adventure/blowback";

impl Tick {
    fn find(&self, name: &str) -> Option<&Row> {
        self.rows.iter().find(|row| row.name == name)
    }
}

fn recorded(body: &str) -> Vec<Tick> {
    let mut ticks: Vec<Tick> = Vec::new();
    let mut block = 0;
    let mut owners: BTreeMap<&str, String> = BTreeMap::new();
    for line in body.lines() {
        let f = line.split(' ').collect::<Vec<_>>();
        let n = |i: usize| f[i].parse::<f64>().unwrap();
        match f[..] {
            ["t", tick, ..] => ticks.resize(
                tick.parse::<usize>().unwrap() + 1,
                Tick {
                    block,
                    ..Tick::default()
                },
            ),
            ["state", state] => {
                block = state.parse().unwrap();
                ticks.last_mut().unwrap().block = block;
            }
            ["owner", shot, owner] => {
                let owner = owner.starts_with('P').then(|| owner.to_owned());
                ticks
                    .last_mut()
                    .and_then(|tick| tick.rows.last_mut())
                    .unwrap()
                    .owner
                    .clone_from(&owner);
                owners.remove(shot);
                owners.extend(owner.map(|owner| (shot, owner)));
            }
            ["see", "0", "earned", list] => {
                ticks.last_mut().unwrap().blowback = list.split(',').any(|id| id == BLOWBACK);
            }
            ["at", ..] if !matches!(f[2], "experience_orb" | "item") => {
                ticks.last_mut().unwrap().rows.push(Row {
                    name: format!("minecraft:{}", f[2]),
                    pos: [n(3), n(4), n(5)],
                    velocity: [n(6), n(7), n(8)],
                    pose: f[13].replace('_', ""),
                    health: f.get(14).map_or(0., |health| health.parse().unwrap()),
                    owner: owners.get(f[1]).cloned(),
                })
            }
            ["see", "0", "sound" | "voice", name, ..] if name.contains("entity.breeze.") => {
                ticks
                    .last_mut()
                    .unwrap()
                    .sounds
                    .push(format!("{} {name}", f[2]));
            }
            _ => {}
        }
    }
    ticks
}

fn heard(packets: &mut OutboundReceiver) -> Vec<String> {
    let mut sounds = Vec::new();
    while let Ok(body) = packets.try_recv() {
        let mut reader = Reader::new(&body);
        let kind = match reader.varint().unwrap() {
            Sound::ID => "sound",
            EntitySound::ID => "voice",
            _ => continue,
        };
        let sound = SoundEventId((reader.varint().unwrap() - 1) as u16);
        if sound.name().contains("entity.breeze.") {
            sounds.push(format!("{kind} {}", sound.name()));
        }
    }
    sounds
}

/// The probe's players have the UUIDs 1 to 4.
fn credited(owner: u128) -> Option<String> {
    (1..=4).contains(&owner).then(|| format!("P{}", owner - 1))
}

fn rows(entities: &Entities) -> Vec<Row> {
    entities
        .all_slots()
        .filter_map(|slot| {
            if slot.is_mob() {
                let mob = entities.mob(slot);
                let pose = match mob.type_id.name() {
                    "minecraft:breeze" => super::super::vanilla::breeze::pose(mob.breeze_phase()),
                    _ => glowberry_protocol::packets::play::EntityPose::Standing,
                };
                return Some(Row {
                    name: mob.type_id.name().into(),
                    pos: mob.pos,
                    velocity: mob.vel,
                    pose: format!("{pose:?}").to_uppercase(),
                    health: f64::from(mob.health),
                    owner: None,
                });
            }
            let (name, pos, velocity, owner) = match slot.pool() {
                crate::entity::ARROWS => {
                    let arrow = entities.arrow(slot);
                    (arrow.kind.name(), arrow.pos, arrow.velocity, arrow.owner)
                }
                crate::entity::BOBBERS => {
                    let hook = entities.bobber(slot);
                    // Only P0 casts.
                    (crate::entity::bobber::NAME, hook.pos, hook.velocity, 1)
                }
                crate::entity::FIREBALLS
                | crate::entity::LARGE_FIREBALLS
                | crate::entity::ICE_BALLS..=crate::entity::WIND_CHARGES => {
                    let ball = entities.fireball(slot);
                    if ball.removed {
                        return None;
                    }
                    (ball.name(), ball.pos, ball.velocity, ball.owner)
                }
                _ => return None,
            };
            Some(Row {
                name: name.into(),
                pos,
                velocity,
                pose: "STANDING".into(),
                health: 0.,
                owner: credited(owner),
            })
        })
        .collect()
}

/// Vanilla's mobs with no AI stay put and keep the speed a blast gives them.
/// Ours move, so each tick starts them from rest.
fn hold(entities: &mut Entities) -> Vec<(Slot, [f64; 3], [f64; 3])> {
    let still = entities
        .mob_slots()
        .filter(|&slot| entities.mob(slot).no_ai)
        .collect::<Vec<_>>();
    still
        .into_iter()
        .map(|slot| {
            let mob = entities.mob_mut(slot);
            (slot, mob.pos, std::mem::take(&mut mob.vel))
        })
        .collect()
}

/// Puts a shot that has just left on vanilla's course, since its spread is a
/// random of its own.
fn follow_launch(entities: &mut Entities, before: &Tick, now: &Tick) {
    for want in now
        .rows
        .iter()
        .filter(|row| before.find(&row.name).is_none())
    {
        let shots = entities.all_slots().filter(|slot| !slot.is_mob());
        for slot in shots.collect::<Vec<_>>() {
            if entities.description(slot).0 != want.name {
                continue;
            }
            let old = entities.identity(slot).2;
            if slot.pool() == crate::entity::BOBBERS {
                let hook = entities.bobber_mut(slot);
                (hook.pos, hook.velocity) = (want.pos, want.velocity);
            } else {
                let ball = entities.fireball_mut(slot);
                (ball.pos, ball.velocity) = (want.pos, want.velocity);
            }
            entities.refile(slot, old);
        }
    }
}

fn play(replay: &mut Replay, plot: &Plot, want: &[Tick]) -> Vec<Tick> {
    clear_plot(replay, plot.site);
    let blowback = glowberry_data::advancements::find(BLOWBACK).unwrap();
    let earlier = replay.game.players[0].progress.done(blowback);
    let kind = plot.name.split('_').next().unwrap();
    let random_launch = ["thrown", "dispensed", "bobber"].contains(&kind);
    // Each plot starts well clear of the last one's clocks.
    let start = replay.game.world.game_time() + 100;
    (0..want.len())
        .map(|tick| {
            for (when, verb, rest) in &plot.actions {
                if verb != "track" && due(when, tick as i64) {
                    replay.act(plot, verb, rest);
                }
            }
            for packets in &mut replay.packets {
                while tick == 0 && packets.try_recv().is_ok() {}
            }
            let game = &mut replay.game;
            game.world.tick_at(start + tick as i64);
            let held = hold(&mut game.entities);
            game.run_scheduled_ticks();
            game.tick_entities();
            game.sweep_entities();
            if random_launch && tick > 0 {
                follow_launch(&mut game.entities, &want[tick - 1], &want[tick]);
            }
            for (slot, pos, velocity) in held {
                let mob = game.entities.mob_mut(slot);
                let moved = std::mem::replace(&mut mob.pos, pos);
                mob.vel = std::array::from_fn(|axis| velocity[axis] + mob.vel[axis]);
                game.entities.refile(slot, moved);
            }
            Tick {
                rows: rows(&game.entities),
                sounds: heard(&mut replay.packets[0]),
                block: replay.game.world.block(plot.site).0,
                blowback: !earlier && replay.game.players[0].progress.done(blowback),
            }
        })
        .collect()
}

const BREEZE: &str = "minecraft:breeze";
const CHARGE: &str = "minecraft:breeze_wind_charge";
type Samples = BTreeMap<String, Vec<f64>>;

/// Every measure of a fight, by name.
fn measure(ticks: &[Tick], fighting: bool, samples: &mut Samples) {
    let target = [8.5, 160., -3.5];
    let mut add = |name: String, value: f64| samples.entry(name).or_default().push(value);
    let flat = |a: [f64; 3], b: [f64; 3]| (a[0] - b[0]).hypot(a[2] - b[2]);
    let mut since = 0;
    let mut before = "START".to_owned();
    let mut counts = BTreeMap::from([("SHOOTING", 0.), ("LONGJUMPING", 0.), ("SLIDING", 0.)]);
    let mut charges = 0;
    for (tick, now) in ticks.iter().enumerate().skip(1) {
        let (Some(row), Some(last)) = (now.find(BREEZE), ticks[tick - 1].find(BREEZE)) else {
            continue;
        };
        let flying = now.rows.iter().filter(|row| row.name == CHARGE).count();
        let had = ticks[tick - 1]
            .rows
            .iter()
            .filter(|row| row.name == CHARGE)
            .count();
        if flying > had {
            charges += 1;
            let shot = now.rows.iter().rfind(|row| row.name == CHARGE).unwrap();
            add("ticks to the charge".into(), (tick - since) as f64);
            let v = shot.velocity;
            add("charge speed".into(), v[0].hypot(v[1]).hypot(v[2]));
            let aim = heading(target[0] - row.pos[0], target[2] - row.pos[2]);
            let off = f64::from(heading(v[0], v[2]) - aim);
            add("charge yaw".into(), (off + 180.).rem_euclid(360.) - 180.);
        }
        if row.pose == last.pose {
            continue;
        }
        add(
            format!("{before} {} {}", last.pose, row.pose),
            (tick - since) as f64,
        );
        if let Some(count) = counts.get_mut(row.pose.as_str()) {
            *count += 1.;
        }
        match (last.pose.as_str(), row.pose.as_str()) {
            (_, "LONGJUMPING") => {
                let [x, y, z] = row.velocity;
                let (across, up) = (x.hypot(z), y + GRAVITY);
                add("jump angle".into(), up.atan2(across).to_degrees().round());
                add("jump speed".into(), up.hypot(across));
            }
            ("LONGJUMPING", _) => add("landing distance".into(), flat(row.pos, target)),
            ("SLIDING", _) => {
                let from = ticks[since - 1].find(BREEZE).unwrap().pos;
                add("slide length".into(), flat(row.pos, from));
                // With nobody there each stroll starts where the last one ended.
                if fighting {
                    add("slide end distance".into(), flat(row.pos, target));
                }
            }
            _ => {}
        }
        before.clone_from(&last.pose);
        since = tick;
    }
    for (pose, count) in counts {
        add(format!("{pose} count"), count);
    }
    add("charges".into(), f64::from(charges));
}

/// The largest gap between two samples' distributions, over what chance
/// allows one time in a thousand. Where ours is the sum of several `plays`,
/// that is what it allows a single one.
pub(in crate::game) fn separation(ours: &[f64], theirs: &[f64], plays: usize) -> f64 {
    let share = |list: &[f64], at: f64| {
        list.iter().filter(|&&value| value <= at).count() as f64 / list.len() as f64
    };
    let gap = ours
        .iter()
        .chain(theirs)
        .map(|&at| (share(ours, at) - share(theirs, at)).abs())
        .fold(0., f64::max);
    let (n, m) = (ours.len() as f64 / plays as f64, theirs.len() as f64);
    gap / (1.95 * ((n + m) / (n * m)).sqrt())
}

/// How often ours plays each fight. The gap allowed is that of a single play,
/// so chance reaches it about once in 100,000 comparisons.
const PLAYS: usize = 4;

/// Entities whose paths are certain, as the recording has them.
fn compare(name: &str, got: &[Tick], want: &[Tick]) -> Vec<String> {
    let mut wrong = Vec::new();
    for (tick, (got, want)) in got.iter().zip(want).enumerate() {
        let sounds = |tick: &Tick| {
            let mut sounds = tick.sounds.clone();
            // Strolls start when they like.
            sounds.retain(|sound| !sound.ends_with(".slide"));
            sounds
        };
        if sounds(got) != sounds(want) {
            wrong.push(format!(
                "{name} t {tick} got {:?} want {:?}",
                got.sounds, want.sounds
            ));
        }
        // Nothing vanilla has got rid of may linger.
        for row in &got.rows {
            if want.find(&row.name).is_none() {
                wrong.push(format!("{name} t {tick} still has {}", row.name));
            }
        }
        for want in &want.rows {
            let Some(got) = got
                .find(&want.name)
                .filter(|_| got.rows.iter().filter(|row| row.name == want.name).count() == 1)
                .or_else(|| got.rows.iter().find(|row| row.pos == want.pos))
            else {
                wrong.push(format!("{name} t {tick} no {}", want.name));
                continue;
            };
            // Being hurt with no attacker throws it a random way.
            let thrown = want.name == BREEZE && !name.starts_with("by_");
            // Vanilla reads a player's aim from a table of sines, and the
            // gap grows as a struck charge speeds up.
            let struck = ["back_", "aim_", "age_"]
                .iter()
                .any(|kind| name.starts_with(kind));
            let slack = if struck { 1.0e-3 } else { 1.0e-6 };
            let near = |a: [f64; 3], b: [f64; 3]| (0..3).all(|i| (a[i] - b[i]).abs() < slack);
            // These touch a target at another margin than everyone else's.
            let margin = [
                "minecraft:trident",
                "minecraft:small_fireball",
                "minecraft:fireball",
            ];
            let placed = margin.contains(&want.name.as_str()) || near(got.pos, want.pos);
            if (!thrown && !(placed && near(got.velocity, want.velocity)))
                || got.health != want.health
                || got.owner != want.owner
            {
                wrong.push(format!("{name} t {tick}\n  got  {got:?}\n  want {want:?}"));
            }
        }
    }
    // The packet for it waits for the next tick.
    let earned = |ticks: &[Tick]| ticks.iter().any(|tick| tick.blowback);
    if earned(got) != earned(want) {
        wrong.push(format!("{name}: blowback {}", earned(got)));
    }
    wrong
}

/// What ours does otherwise: idle slides come out shorter, and it never gives
/// up a leap to slide instead.
const OUT_OF_STEP: [&str; 3] = [
    "idle slide length",
    "idle STANDING SLIDING STANDING",
    "open INHALING STANDING SLIDING",
];

#[test]
fn breezes_match_vanilla() {
    replay_breezes(false);
}

#[test]
fn breezes_match_vanilla_out_of_step() {
    replay_breezes(true);
}

fn replay_breezes(out_of_step: bool) {
    let Some(path) = std::env::var_os("GLOWBERRY_BREEZE_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let plots = plots(include_str!(
        "../../../../../../tools/spawn-probe/breezes.txt"
    ));
    let (dir, mut replay) = open_replay();
    replay.game.rng = Rng::seeded(7);
    let mut measures: BTreeMap<String, [Samples; 2]> = BTreeMap::new();
    let mut wrong = Vec::new();
    let mut cases = 0;
    for case in trace.split("\ncase ").skip(1) {
        let (head, body) = case.split_once('\n').unwrap();
        let name = head.split(' ').next().unwrap();
        if out_of_step && !name.starts_with("idle_") && !name.starts_with("open_") {
            continue;
        }
        let plot = plots.iter().find(|plot| plot.name == name).unwrap();
        let want = recorded(body);
        let mut got = play(&mut replay, plot, &want);
        let (kind, _) = name.split_once('_').unwrap();
        cases += 1;
        match kind {
            "open" | "easy" | "hard" | "roof" | "idle" => {
                let [ours, vanilla] = measures.entry(kind.into()).or_default();
                measure(&got, kind != "idle", ours);
                for _ in 1..PLAYS {
                    got = play(&mut replay, plot, &want);
                    measure(&got, kind != "idle", ours);
                }
                measure(&want, kind != "idle", vanilla);
            }
            "blocks" => {
                let pressed =
                    |ticks: &[Tick]| ticks.iter().position(|tick| tick.block != ticks[0].block);
                if pressed(&got) != pressed(&want) {
                    wrong.push(format!(
                        "{name}: pressed at {:?}, not {:?}",
                        pressed(&got),
                        pressed(&want)
                    ));
                }
            }
            _ => wrong.extend(compare(name, &got, &want)),
        }
    }
    assert!(cases > 0);
    for (kind, [ours, vanilla]) in &measures {
        for (what, want) in vanilla {
            let apart = OUT_OF_STEP.contains(&format!("{kind} {what}").as_str());
            if apart != out_of_step {
                continue;
            }
            let got = ours.get(what).map_or(&[][..], Vec::as_slice);
            let mean = |list: &[f64]| list.iter().sum::<f64>() / list.len().max(1) as f64;
            let line = format!(
                "{kind} {what}: {} averaging {:.3}, vanilla {} averaging {:.3}",
                got.len(),
                mean(got),
                want.len(),
                mean(want)
            );
            // Moves this rare come from being thrown about.
            if want.len() < 8 {
                continue;
            }
            let gap = if got.is_empty() {
                f64::MAX
            } else {
                separation(got, want, PLAYS)
            };
            eprintln!("{line} gap {gap:.2}");
            if gap > 1. {
                wrong.push(line);
            }
        }
    }
    replay.game.world.shutdown();
    drop(dir);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
