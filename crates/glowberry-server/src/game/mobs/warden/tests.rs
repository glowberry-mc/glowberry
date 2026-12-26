//! Replays the shrieker and warden plots against recordings. Vanilla's mobs
//! draw from randoms of their own, so each takes the recorded place after its
//! turn, and starts to sniff when the recording does.

use std::collections::{BTreeMap, HashMap};

use glowberry_block_updates::scheduled::TickStorage;
use glowberry_data::{SoundEventId, StaticRegistry};
use glowberry_nbt::Compound;
use glowberry_protocol::{
    Clientbound, Reader,
    packets::{
        block::{BlockPos, LevelEvent, Sound},
        play::{EntityEvent, LevelParticles, MovePlayer, UpdateMobEffect},
    },
};

use super::{super::ItemStack, *};
use crate::{
    effects::EffectId,
    entity::{mob::vanilla::warden::NAME, saved::StoredEntity},
    game::{
        commands::{console, probe_item, probe_tag},
        shriekers::Warnings,
        trials::tests::{Plot, Replay, clear_plot, due, open_replay, plots},
    },
    net::OutboundReceiver,
    world::chunk::ChunkPos,
};

const SITE: BlockPos = BlockPos::new(8, 160, 8);

fn int(reader: &mut Reader) -> i32 {
    i32::from_be_bytes(reader.bytes(4).unwrap().try_into().unwrap())
}

fn double(reader: &mut Reader) -> f64 {
    f64::from_be_bytes(reader.bytes(8).unwrap().try_into().unwrap())
}

/// What a client saw and heard of it, in the trace's words.
fn seen(packets: &mut OutboundReceiver, names: &HashMap<i32, String>) -> Vec<String> {
    let mut lines = Vec::new();
    let who = |id: i32| names.get(&id).cloned().unwrap_or("-".into());
    while let Ok(body) = packets.try_recv() {
        let mut reader = Reader::new(&body);
        let id = reader.varint().unwrap();
        if id == LevelEvent::ID {
            let event = int(&mut reader);
            if event == 3007 {
                lines.push(format!("event {event}"));
            }
        } else if id == EntityEvent::ID {
            let entity = int(&mut reader);
            let event = reader.bytes(1).unwrap()[0];
            if matches!(event, 4 | 61 | 62) {
                lines.push(format!("status {} {event}", who(entity)));
            }
        } else if id == UpdateMobEffect::ID {
            reader.varint().unwrap();
            let name = EffectId(reader.varint().unwrap() as u8).name();
            let [amplifier, ticks] = [0; 2].map(|_| reader.varint().unwrap());
            let flags = reader.bytes(1).unwrap()[0];
            lines.push(format!("effect {name} {amplifier} {ticks} {flags}"));
        } else if id == Sound::ID {
            let sound = SoundEventId((reader.varint().unwrap() - 1) as u16).name();
            reader.varint().unwrap();
            let at = [0; 3].map(|_| f64::from(int(&mut reader)) / 8.);
            let [volume, pitch] = [0; 2].map(|_| f32::from_bits(int(&mut reader) as u32));
            lines.extend(sound_line(sound, at, volume, pitch));
        } else if id == LevelParticles::ID {
            let kind = StaticRegistry::get("minecraft:particle_type")
                .unwrap()
                .entries[reader.varint().unwrap() as usize];
            let mut ticks = None;
            match kind {
                "minecraft:vibration" => {
                    if reader.varint().unwrap() == 0 {
                        reader.bytes(8).unwrap();
                    } else {
                        reader.varint().unwrap();
                        int(&mut reader);
                    }
                    ticks = reader.varint().ok();
                }
                "minecraft:sonic_boom" => {}
                _ => continue,
            }
            reader.bytes(2).unwrap();
            let at = [0; 3].map(|_| double(&mut reader));
            lines.push(particle_line(kind, at, ticks.unwrap_or(0)));
        }
    }
    lines
}

fn particle_line(kind: &str, at: [f64; 3], ticks: i32) -> String {
    let at = at.map(|v| format!("{v:.3}")).join(" ");
    format!("particle {kind} {at} {ticks}")
}

/// Ambient sounds come at any time.
fn sound_line(name: &str, at: [f64; 3], volume: f32, pitch: f32) -> Option<String> {
    let quiet = volume == 4. || name.ends_with(".step");
    if !name.starts_with("minecraft:entity.warden.") || quiet {
        return None;
    }
    let steady = if pitch == 1. { "steady" } else { "voice" };
    Some(format!("sound {name} {at:?} {volume} {steady}"))
}

fn expected(line: &str) -> Option<String> {
    let f = line.split(' ').collect::<Vec<_>>();
    let n = |i: usize| f[i].parse::<f64>().unwrap();
    match f[0] {
        "event" => (f[1] == "3007").then(|| "event 3007".into()),
        "status" => matches!(f[2], "4" | "61" | "62").then(|| line.to_owned()),
        "effect" => Some(line.to_owned()),
        "sound" => {
            let at = [n(3), n(4), n(5)].map(|v| (v * 8.).trunc() / 8.);
            sound_line(f[1], at, n(6) as f32, n(7) as f32)
        }
        "particles" if matches!(f[1], "minecraft:vibration" | "minecraft:sonic_boom") => {
            let ticks = f[10].parse().unwrap_or(0);
            Some(particle_line(f[1], [n(2), n(3), n(4)], ticks))
        }
        _ => None,
    }
}

/// What the recording says holds at the end of a tick.
#[derive(Default)]
struct State {
    memories: BTreeMap<(String, String), Option<i64>>,
    anger: BTreeMap<String, String>,
    flights: BTreeMap<String, String>,
    warnings: BTreeMap<usize, String>,
    /// Whether the first player has slipped past a listener.
    avoided: bool,
    poses: BTreeMap<String, String>,
    /// Where each mob is: position, velocity, rotation and whether it's on
    /// the ground.
    places: BTreeMap<String, String>,
    health: BTreeMap<usize, f32>,
    block: u16,
    level: i32,
}

fn anger_text(nbt: &Compound, names: &HashMap<u128, String>) -> String {
    let mut suspects = nbt
        .list("suspects")
        .unwrap_or_default()
        .iter()
        .filter_map(|entry| {
            let entry = entry.as_compound()?;
            let name = match entry.str("uuid") {
                Some(name) => name.to_owned(),
                None => names
                    .get(&crate::entity::saved::read_uuid(entry, "uuid")?)
                    .cloned()?,
            };
            // We drop somebody it isn't angry with straight away. Vanilla
            // keeps them until the next beat.
            let anger = entry.int("anger")?;
            (anger > 0).then(|| format!("{name}={anger}"))
        })
        .collect::<Vec<_>>();
    suspects.sort();
    suspects.join(" ")
}

fn flight_text(nbt: &Compound) -> String {
    let Some(event) = nbt.compound("event") else {
        return "none".into();
    };
    format!(
        "{} {:.3} {}",
        event.str("game_event").unwrap(),
        event.float("distance").unwrap(),
        nbt.int("event_delay").unwrap()
    )
}

impl State {
    fn read(&mut self, row: &str) {
        let (key, rest) = row.split_once(' ').unwrap_or((row, ""));
        let tag = |text: &str| probe_tag(&text.replace("\\s", " "));
        match key {
            "memory" => {
                let f = rest.split(' ').collect::<Vec<_>>();
                let until = rest
                    .rsplit_once(" until ")
                    .map(|(_, until)| until.parse().unwrap());
                self.memories
                    .insert((f[0].to_owned(), f[1].to_owned()), until);
            }
            "forgot" => {
                let (who, key) = rest.split_once(' ').unwrap();
                self.memories.remove(&(who.to_owned(), key.to_owned()));
            }
            "mind" => {
                let (who, rest) = rest.split_once(' ').unwrap();
                let (key, nbt) = rest.split_once(' ').unwrap();
                match key {
                    "anger" => {
                        self.anger
                            .insert(who.into(), anger_text(&tag(nbt), &HashMap::new()));
                    }
                    "listener" => {
                        self.flights.insert(who.into(), flight_text(&tag(nbt)));
                    }
                    _ => {}
                }
            }
            "warned" => {
                let (who, rest) = rest.split_once(' ').unwrap();
                self.warnings.insert(who.parse().unwrap(), rest.to_owned());
            }
            "avoided" => self.avoided = true,
            "health" => {
                let (who, health) = rest.split_once(' ').unwrap();
                self.health
                    .insert(who.parse().unwrap(), health.parse().unwrap());
            }
            "at" => {
                let f = rest.split(' ').collect::<Vec<_>>();
                self.places.insert(f[0].into(), rest.into());
                if f[1] == "warden" {
                    self.poses.insert(f[0].into(), f[12].into());
                }
            }
            "gone" => {
                self.memories.retain(|(who, _), _| who != rest);
                self.anger.remove(rest);
                self.flights.remove(rest);
                self.poses.remove(rest);
                self.places.remove(rest);
            }
            "state" => self.block = rest.parse().unwrap(),
            "nbt" => {
                self.level = if rest == "-" {
                    0
                } else {
                    tag(rest).int("warning_level").unwrap_or(0)
                }
            }
            _ => {}
        }
    }
}

thread_local! {
    /// Where vanilla's wardens end the tick.
    static PLACES: std::cell::RefCell<HashMap<u128, [f64; 9]>> = Default::default();
}

/// Moves a warden to its recorded place once it has moved itself, before it
/// listens and bumps into anyone.
pub(super) fn pin(game: &mut Game, slot: Slot) {
    let mob = game.entities.mob_mut(slot);
    let Some(place) = PLACES.with_borrow(|places| places.get(&mob.uuid.as_u128()).copied()) else {
        return;
    };
    let before = mob.pos;
    put(mob, place);
    game.entities.refile(slot, before);
}

fn put(mob: &mut Mob, [x, y, z, dx, dy, dz, yaw, pitch, head]: [f64; 9]) {
    mob.pos = [x, y, z];
    mob.vel = [dx, dy, dz];
    (mob.yaw, mob.pitch, mob.head_yaw) = (yaw as f32, pitch as f32, head as f32);
}

fn avoided() -> u16 {
    glowberry_data::advancements::find("minecraft:adventure/avoid_vibration").unwrap()
}

struct Watch {
    replay: Replay,
    ids: HashMap<i32, String>,
    names: HashMap<u128, String>,
    /// The network ids vanilla gave out, in order. What a mob does every so
    /// often is counted from its id.
    given: std::collections::VecDeque<i32>,
    scents: HashMap<String, u128>,
    restored: bool,
    thrown: bool,
    mobs: usize,
    spots: [[f64; 3]; 4],
}

impl Watch {
    fn game(&mut self) -> &mut Game {
        &mut self.replay.game
    }

    /// Has the next entity share its place in the two minute round with
    /// vanilla's.
    fn number(&mut self) {
        if let Some(id) = self.given.pop_front() {
            let next = &mut self.game().next_entity_id;
            *next = *next / 120 * 120 + 120 + id % 120;
        }
    }

    fn act(&mut self, plot: &Plot, verb: &str, rest: &str) {
        if verb == "cmd" && rest.starts_with("summon ") {
            self.number();
        }
        let f = rest.split(' ').collect::<Vec<_>>();
        let n = |i: usize| f[i].parse::<f64>().unwrap();
        let index = || f[0].parse::<usize>().unwrap();
        let game = &mut self.replay.game;
        match verb {
            "seed" | "mind" | "track" | "note" | "traits" | "save" => {}
            "discard" => {
                let gone = game.entities.remove_where(|_, slot| slot.is_mob());
                game.untrack_entities(&gone);
            }
            "kill" => {
                for slot in game.entities.mob_slots().collect::<Vec<_>>() {
                    game.damage_mob(slot, f32::MAX, "minecraft:generic_kill", None, 0, true);
                }
            }
            "fresh" => {
                for x in -1..=2 {
                    for z in -1..=2 {
                        *game.world.edit_ticks(ChunkPos { x, z }) = None;
                    }
                }
                for player in &mut game.players {
                    player.warnings = Warnings::default();
                }
                game.change_advancement(0, avoided(), None, false);
            }
            "cmd" if rest.starts_with("attribute ") => {}
            // Stands in for `/item replace`.
            "cmd" if rest.starts_with("item replace entity P0 armor.") => {
                let slot = if f[4] == "armor.chest" { 6 } else { 7 };
                let stack = probe_item(&f[6].replace("protection", "'minecraft:protection'"));
                game.players[0].inventory.set_slot(slot, stack);
            }
            // There is no `/damage` yet.
            "cmd" if rest.starts_with("damage @e[type=warden") => {
                let id = if f[5] == "P0" {
                    game.players[0].entity_id
                } else {
                    let pig = game
                        .entities
                        .mob_slots()
                        .find(|&slot| game.entities.mob(slot).type_id.name() == "minecraft:pig");
                    game.entities.mob(pig.unwrap()).id
                };
                let (_, _, feet) = game.creature(id).unwrap();
                let warden = game
                    .entities
                    .mob_slots()
                    .find(|&slot| game.entities.mob(slot).type_id.name() == NAME);
                game.damage_mob(
                    warden.unwrap(),
                    n(2) as f32,
                    "minecraft:mob_attack",
                    Some((id, feet)),
                    0,
                    false,
                );
            }
            "at" => {
                // Vanilla's players only stand on anything once they walk.
                let lift = if n(2) == 160.5 { 0.6 } else { 0. };
                self.spots[index()] = [n(1), n(2) + lift, n(3)];
                game.players[index()].position = self.spots[index()];
            }
            "walk" => {
                self.spots[index()] = [n(1), n(2), n(3)];
                game.apply_packet(
                    index(),
                    play::Serverbound::MovePlayer(MovePlayer {
                        position: Some([n(1), n(2), n(3)]),
                        rotation: None,
                        on_ground: f.len() < 5,
                    }),
                );
                game.apply_packet(index(), play::Serverbound::ClientTickEnd);
            }
            "sneak" => game.players[index()].sneaking = f[1] == "true",
            "warn" => {
                game.players[index()].warnings = Warnings {
                    level: n(1) as u8,
                    since: n(2) as i32,
                    cooldown: n(3) as i32,
                };
            }
            "emit" => {
                let event = StaticRegistry::get("minecraft:game_event")
                    .unwrap()
                    .id_of(&format!("minecraft:{}", f[3]))
                    .unwrap() as u16;
                let mut cause = Default::default();
                let mut sneaking = false;
                if let Some(name) = f.get(4) {
                    if let Some(player) = name.strip_prefix('P') {
                        let player = &game.players[player.parse::<usize>().unwrap()];
                        cause = player.cause();
                        sneaking = player.sneaking;
                    } else {
                        let slot = game.entities.all_slots().find(|&slot| {
                            self.names.get(&game.entities.identity(slot).1)
                                == Some(&(*name).to_owned())
                        });
                        // Once it has died nobody is behind the noise.
                        cause = slot.map_or(cause, |slot| game.entity_cause(slot));
                    }
                }
                game.world
                    .caused_event(&game.rules, event, [n(0), n(1), n(2)], sneaking, cause);
            }
            "mine" => {
                let pos = BlockPos::new(n(1) as i32, n(2) as i32, n(3) as i32);
                game.destroy_block(index(), pos);
            }
            "respawn" => game.respawn(index()),
            "restore" => {
                self.restored = true;
                for slot in game.entities.mob_slots().collect::<Vec<_>>() {
                    let mob = game.entities.mob(slot).clone();
                    let id = mob.id;
                    let nbt = StoredEntity::Mob(mob).into_nbt().unwrap();
                    let registry = game.world.mob_registry();
                    let Ok(StoredEntity::Mob(mut mob)) =
                        StoredEntity::read_counting(nbt, registry, &mut Default::default())
                    else {
                        panic!("lost a mob")
                    };
                    mob.id = id;
                    game.entities.remove_where(|_, other| other == slot);
                    let registry = game.world.mob_registry();
                    game.entities.add_mob(mob, registry);
                }
            }
            _ => {
                self.thrown |= verb == "throw";
                self.replay.act(plot, verb, rest);
            }
        }
    }

    /// Names newcomers in the order they came.
    fn name(&mut self) {
        let entities = &self.replay.game.entities;
        for slot in entities.all_slots().collect::<Vec<_>>() {
            let (id, uuid, _) = entities.identity(slot);
            let mobs = &mut self.mobs;
            let name = self.names.entry(uuid).or_insert_with(|| {
                *mobs += 1;
                format!("E{}", *mobs - 1)
            });
            self.ids.insert(id, name.clone());
            for player in &mut self.replay.game.players {
                player.tracking.insert(id);
            }
        }
    }

    fn wardens(&self) -> Vec<(String, Slot)> {
        let entities = &self.replay.game.entities;
        entities
            .mob_slots()
            .filter(|&slot| entities.mob(slot).type_id.name() == NAME)
            .filter_map(|slot| {
                let name = self.names.get(&entities.identity(slot).1)?;
                Some((name.clone(), slot))
            })
            .collect()
    }

    /// Settles what a warden leaves to chance before its turn.
    fn foresee(&mut self, rows: &[&str]) {
        for (name, slot) in self.wardens() {
            let sniffs = format!("memory {name} minecraft:is_sniffing");
            let shown = format!("see 0 metadata {name} ");
            let starts = rows.iter().any(|row| row.starts_with(&sniffs));
            let recalls = rows
                .iter()
                .any(|row| row.starts_with(&shown) && row.contains(" 16="));
            let digs = rows.iter().any(|row| {
                row.starts_with(&format!("at {name} ")) && row.contains(" DIGGING ")
                    || *row == format!("gone {name}")
            });
            // The last one it could smell may have died since.
            mind_mut(self.game().entities.mob_mut(slot)).scan = 0;
            self.game().smell(slot);
            let smelt = mind(self.game().entities.mob(slot)).scent;
            if smelt != 0 {
                self.scents.insert(name.clone(), smelt);
            }
            // A summoned one's nose reaches a little further or less far, at random.
            let scent = self.scents.get(&name).copied().unwrap_or(1);
            let mob = self.game().entities.mob_mut(slot);
            if digs {
                mob.reset_navigation();
            }
            let bored = !mind(mob).running(Timer::Dig);
            if bored && !digs && mind(mob).act == Act::Idle {
                // Still on a stroll, which keeps it from digging.
                mob.on_ground = false;
            }
            let mind = mind_mut(mob);
            mind.scan = UNSET - 1;
            if mind.act != Act::Sniffing && mind.nose == 0 {
                mind.scent = if starts { scent } else { 0 };
            }
            mind.recall = if recalls { 1 } else { 2 };
        }
    }

    fn tick(&mut self, start: i64, tick: i64) {
        let spots = self.spots;
        let game = self.game();
        for player in &mut game.players {
            player.position = spots[player.uuid.as_u128() as usize - 1];
            if player.on_ground {
                player.vitals.fall_distance = 0.;
            }
            player.keep_alive_pending = None;
            if !player.vitals.is_dead() {
                player.vitals.health = 20.;
            }
        }
        game.ticks += 1;
        game.world.tick_at(start + 1 + tick);
        game.spawning.random.reseed(tick * 104_729 + 31);
        game.tick_dimension();
    }

    /// Everything the recording keeps count of, compared.
    fn compare(&mut self, state: &State, rows: &[&str], tick: i64) -> Vec<String> {
        // A reload gives it a new id, which the trace doesn't keep.
        let unseen = |line: &String| {
            let dead = self.replay.game.players[0].vitals.is_dead();
            // No two throws have quite the same aim.
            let aimed = self.thrown && line.starts_with("particle minecraft:vibration");
            aimed
                || line.contains("resistance")
                || ((self.restored || dead) && line.contains("darkness"))
        };
        let mut wrong = Vec::new();
        let mut compare = |what: &str, actual: String, expected: String| {
            if actual != expected {
                wrong.push(format!("{what}:\n  got  {actual}\n  want {expected}"));
            }
        };
        let ids = self.ids.clone();
        for viewer in 0..2 {
            // The recorded clients only follow what is within two chunks.
            let from = self.spots[viewer];
            let far = self.wardens().iter().any(|&(_, slot)| {
                let at = self.replay.game.entities.mob(slot).pos;
                (at[0] - from[0]).hypot(at[2] - from[2]) > 24.
            });
            let unseen = |line: &String| unseen(line) || far && line.starts_with("status ");
            let prefix = format!("see {viewer} ");
            let actual = seen(&mut self.replay.packets[viewer], &ids);
            let mut actual = actual
                .into_iter()
                .filter(|line| !unseen(line))
                .collect::<Vec<_>>();
            let mut wanted = rows
                .iter()
                .filter_map(|row| expected(row.strip_prefix(&prefix)?))
                .filter(|line| !unseen(line))
                .collect::<Vec<_>>();
            actual.sort();
            wanted.sort();
            compare(
                &format!("seen by {viewer}"),
                actual.join("\n       "),
                wanted.join("\n       "),
            );
        }
        let mut poses = BTreeMap::new();
        for (name, slot) in self.wardens() {
            let mob = self.replay.game.entities.mob(slot);
            if mob.death_ticks > 0 {
                continue;
            }
            poses.insert(
                name.clone(),
                format!("{:?}", mind(mob).pose()).to_uppercase(),
            );
            let nbt = StoredEntity::Mob(mob.clone()).into_nbt().unwrap();
            let empty = Compound::new();
            let memories = nbt
                .compound("Brain")
                .and_then(|brain| brain.compound("memories"))
                .unwrap_or(&empty);
            let actual = memories
                .iter()
                .map(|(key, value)| {
                    let ends = value
                        .as_compound()
                        .and_then(|memory| memory.long("ttl"))
                        .map(|ttl| ttl + tick);
                    (key.to_string(), ends)
                })
                .collect::<BTreeMap<_, _>>();
            let wanted = state
                .memories
                .iter()
                .filter(|((who, _), _)| *who == name)
                .map(|((_, key), until)| (key.clone(), *until))
                .collect::<BTreeMap<_, _>>();
            for key in actual
                .keys()
                .chain(wanted.keys())
                .collect::<std::collections::BTreeSet<_>>()
            {
                compare(
                    &format!("{name} {key}"),
                    format!("{:?}", actual.get(key)),
                    format!("{:?}", wanted.get(key)),
                );
            }
            compare(
                &format!("{name} anger"),
                anger_text(nbt.compound("anger").unwrap(), &self.names),
                state.anger.get(&name).cloned().unwrap_or_default(),
            );
            let wanted = state.flights.get(&name).cloned().unwrap_or("none".into());
            compare(
                &format!("{name} flight"),
                flight_text(nbt.compound("listener").unwrap()),
                wanted,
            );
        }
        compare(
            "poses",
            format!("{poses:?}"),
            format!(
                "{:?}",
                state
                    .poses
                    .iter()
                    .filter(|(_, pose)| *pose != "DYING")
                    .collect::<BTreeMap<_, _>>()
            ),
        );
        for (&index, wanted) in &state.warnings {
            // A body that has gone counts nothing until it respawns.
            let mut players = self.replay.game.all_players();
            let player = players.find(|player| player.uuid.as_u128() == index as u128 + 1);
            let player = player.unwrap_or_else(|| panic!("player {index} left at {tick}"));
            if player.vitals.is_dead() {
                continue;
            }
            let Warnings {
                level,
                since,
                cooldown,
            } = player.warnings;
            compare(
                &format!("warnings {index}"),
                format!(
                    "level={level} cooldown={} since={}",
                    cooldown > 0,
                    i64::from(since) - tick
                ),
                wanted.clone(),
            );
        }
        let game = &self.replay.game;
        for (&index, &health) in &state.health {
            // One on its way back waits for its chunks.
            let returning =
                |player: &super::super::Player| player.vitals.is_dead() && !game.travels.is_empty();
            if game.players.get(index).is_none_or(returning) {
                continue;
            }
            compare(
                &format!("health {index}"),
                game.players[index].vitals.health.to_string(),
                health.to_string(),
            );
        }
        compare(
            "avoided",
            game.players[0].progress.done(avoided()).to_string(),
            state.avoided.to_string(),
        );
        compare(
            "block",
            game.world.block(SITE).0.to_string(),
            state.block.to_string(),
        );
        if game.world.block(SITE).block() == glowberry_data::block::SCULK_SHRIEKER.block() {
            compare(
                "warning",
                game.world.shrieker_warning(SITE).to_string(),
                state.level.to_string(),
            );
        }
        wrong
    }

    /// Puts every mob where vanilla's ends the tick, or has it go there.
    fn follow(&mut self, state: &State, now: bool) {
        for row in state.places.values() {
            let f = row.split(' ').collect::<Vec<_>>();
            let place = std::array::from_fn(|i| f[i + 2].parse::<f64>().unwrap());
            let entities = &mut self.replay.game.entities;
            let found = entities.mob_slots().find(|&slot| {
                let uuid = entities.identity(slot).1;
                self.names.get(&uuid).is_some_and(|name| name == f[0])
            });
            let Some(slot) = found else {
                continue;
            };
            let uuid = entities.identity(slot).1;
            PLACES.with_borrow_mut(|places| places.insert(uuid, place));
            if now {
                let mob = entities.mob_mut(slot);
                let before = mob.pos;
                put(mob, place);
                mob.on_ground = f[11] == "true";
                entities.refile(slot, before);
            }
        }
    }
}

fn replay(script: &str, trace: &str) -> (usize, usize) {
    let plots = plots(script)
        .into_iter()
        .map(|plot| (plot.name.clone(), plot))
        .collect::<HashMap<_, _>>();
    let only = std::env::var("GLOWBERRY_WARDEN_CASE").ok();
    let (_dir, opened) = open_replay();
    let mut watch = Watch {
        replay: opened,
        ids: HashMap::new(),
        names: HashMap::new(),
        given: Default::default(),
        scents: HashMap::new(),
        restored: false,
        thrown: false,
        mobs: 0,
        spots: [[8.5, 300., 8.5]; 4],
    };
    console(watch.game(), "gamerule random_tick_speed 0");
    let (mut cases, mut failures) = (0, 0);
    for case in trace.split("\ncase ").skip(1) {
        let (head, body) = case.split_once('\n').unwrap_or((case, ""));
        let (name, start) = head.split_once(' ').unwrap();
        let start = start.trim().parse::<i64>().unwrap();
        let Some(plot) = plots.get(name) else {
            continue;
        };
        if only
            .as_ref()
            .is_some_and(|only| !name.starts_with(only.as_str()))
        {
            continue;
        }
        let mut ticks: Vec<(i64, Vec<&str>)> = Vec::new();
        for row in body.lines() {
            if row.starts_with("t ") {
                ticks.push((row.split(' ').nth(1).unwrap().parse().unwrap(), vec![]));
            } else if let Some((_, rows)) = ticks.last_mut() {
                rows.push(row);
            }
        }
        // The ridden plot ends with a player still on the pig.
        for index in 0..watch.replay.game.players.len() {
            watch.replay.game.dismount(index);
            watch.replay.game.players[index].awaiting_teleport = None;
        }
        clear_plot(&mut watch.replay, plot.site);
        for player in &mut watch.game().players {
            player.sneaking = false;
            player.draw = None;
            for slot in crate::inventory::ARMOUR {
                player.inventory.set_slot(slot, ItemStack::EMPTY);
            }
            player.sent_equipment = Default::default();
        }
        for (rule, value) in [("spawn_mobs", false), ("spawn_wardens", true)] {
            console(watch.game(), &format!("gamerule {rule} {value}"));
        }
        console(watch.game(), "weather clear");
        watch.mobs = 0;
        watch.scents.clear();
        watch.restored = false;
        watch.thrown = false;
        watch.spots = [[8.5, 300., 8.5]; 4];
        watch.names = (0..4).map(|i| (i + 1, format!("P{i}"))).collect();
        watch.ids = (0..4)
            .map(|i| (watch.replay.game.players[i].entity_id, format!("P{i}")))
            .collect();
        // Ticks scheduled by the first commands count from here.
        watch.game().world.tick_at(start);
        let mut state = State::default();
        let mut next = 0;
        let mut wrong = Vec::new();
        for (at, rows) in &ticks {
            while next <= *at && wrong.is_empty() {
                let tick = next;
                next += 1;
                let rows = if tick == *at { &rows[..] } else { &[] };
                for packets in &mut watch.replay.packets {
                    while packets.try_recv().is_ok() {}
                }
                watch.given = rows
                    .iter()
                    .filter_map(|row| row.strip_prefix("id ")?.split(' ').nth(1)?.parse().ok())
                    .collect();
                for (when, verb, rest) in &plot.actions {
                    if due(when, tick) {
                        watch.act(plot, verb, rest);
                    }
                }
                watch.number();
                watch.name();
                watch.foresee(rows);
                for row in rows {
                    state.read(row);
                }
                watch.follow(&state, false);
                let before = watch.wardens().len();
                watch.tick(start, tick);
                watch.name();
                for (name, slot) in watch.wardens().into_iter().skip(before) {
                    // One that has just come up may smell somebody at once.
                    let sniffs = format!("memory {name} minecraft:is_sniffing");
                    let mind = mind_mut(watch.game().entities.mob_mut(slot));
                    mind.itching = rows.iter().any(|row| row.starts_with(&sniffs));
                    mind.clear(Timer::Sniff);
                }
                // Only the length of a rest between sniffs is left to chance.
                for (name, slot) in watch.wardens() {
                    let sniff = "minecraft:sniff_cooldown".to_owned();
                    let until = state.memories.get(&(name, sniff)).copied().flatten();
                    let mob = watch.game().entities.mob_mut(slot);
                    let starts = match mind(mob).act {
                        Act::Sniffing => mind(mob).clock == 0 && !mind(mob).resumed,
                        Act::Emerging => mind(mob).itching && mind(mob).clock == 1,
                        _ => false,
                    };
                    if starts && let Some(until) = until {
                        assert!((100..=200).contains(&(until - tick)), "{until} at {tick}");
                        mind_mut(mob).set(Timer::Sniff, (until - tick) as u32);
                    }
                }
                wrong = watch.compare(&state, rows, tick);
                watch.follow(&state, true);
                if !wrong.is_empty() {
                    failures += 1;
                    eprintln!("=== {name} t {tick}\n{}", wrong.join("\n"));
                }
            }
        }
        cases += 1;
    }
    watch.replay.game.world.shutdown();
    (cases, failures)
}

fn check(variable: &str, script: &str) {
    let Some(trace) = std::env::var_os(variable) else {
        return;
    };
    let trace = std::fs::read_to_string(trace).unwrap();
    let (cases, failures) = replay(script, &trace);
    assert!(cases > 0);
    assert_eq!(failures, 0, "of {cases}");
}

#[test]
fn shriekers_match_vanilla() {
    let script = include_str!("../../../../../../tools/spawn-probe/shriekers.txt");
    check("GLOWBERRY_SHRIEKER_TRACE", script);
}

#[test]
fn wardens_match_vanilla() {
    let script = include_str!("../../../../../../tools/spawn-probe/wardens.txt");
    check("GLOWBERRY_WARDEN_TRACE", script);
}

#[test]
fn a_mind_reads_back_as_it_was_saved() {
    let (_dir, mut replay) = open_replay();
    let game = &mut replay.game;
    console(game, "summon warden 8.5 160 8.5");
    let slot = game.entities.mob_slots().next().unwrap();
    for act in [Act::Idle, Act::Emerging, Act::Sniffing] {
        let mut mob = game.entities.mob(slot).clone();
        let mind = mind_mut(&mut mob);
        mind.begin(act);
        if act == Act::Emerging {
            mind.set(Timer::Climb, 60);
        }
        mind.set(Timer::Sniff, 30);
        mind.set(Timer::Boom, 7);
        mind.provoke(1, 90);
        mind.provoke(77, 12);
        mind.flight = Some(Flight {
            event: glowberry_data::game_event::STEP,
            source: [4.5, 160., 8.5],
            distance: 4.,
            remaining: 3,
            shown: true,
            cause: game.players[0].cause(),
        });
        let saved = StoredEntity::Mob(mob).into_nbt().unwrap();
        let registry = game.world.mob_registry();
        let read = StoredEntity::read_counting(saved.clone(), registry, &mut Default::default());
        let Ok(StoredEntity::Mob(read)) = read else {
            panic!("lost the warden")
        };
        assert_eq!(super::mind(&read).act, act);
        assert_eq!(StoredEntity::Mob(read).into_nbt().unwrap(), saved);
    }
}

#[test]
fn a_mind_reads_each_suspect_once_and_keeps_the_angriest() {
    let (_dir, mut replay) = open_replay();
    let game = &mut replay.game;
    let crowd = (100..400)
        .map(|n| format!("{{uuid:[I;0,0,0,{n}],anger:{}}}", n % 90))
        .collect::<Vec<_>>()
        .join(",");
    let nbt = format!(
        "{{anger:{{suspects:[{crowd},{{uuid:[I;0,0,0,1],anger:120}},\
         {{uuid:[I;0,0,0,2],anger:99}},{{uuid:[I;0,0,0,1],anger:110}},\
         {{uuid:[I;0,0,0,2],anger:0}}]}}}}"
    );
    console(game, &format!("summon warden 8.5 160 8.5 {nbt}"));
    let slot = game.entities.mob_slots().next().unwrap();
    let suspects = &mind(game.entities.mob(slot)).suspects;
    assert_eq!((suspects[0].uuid, suspects[0].anger), (1, 110));
    assert_eq!(suspects.len(), 64);
    let uuids = suspects.iter().map(|suspect| suspect.uuid);
    assert_eq!(
        uuids.collect::<std::collections::HashSet<_>>().len(),
        suspects.len()
    );
    assert!(suspects.iter().all(|suspect| suspect.anger >= 69));
    assert_eq!(mind(game.entities.mob(slot)).anger(2), 0);
}

#[test]
fn it_lets_go_of_someone_it_cannot_reach() {
    let (_dir, mut replay) = open_replay();
    let game = &mut replay.game;
    game.players[0].position = [8.5, 290., 8.5];
    game.players[0].game_mode = GameMode::Survival;
    let player = game.players[0].uuid.as_u128();
    console(game, "summon warden 8.5 160 8.5");
    let slot = game.entities.mob_slots().next().unwrap();
    let mind_now = mind_mut(game.entities.mob_mut(slot));
    mind_now.provoke(player, ANGRY + 1);
    mind_now.target = player;
    let mut held = 0;
    for tick in 1..=60 {
        game.players[0].position = [8.5, 290., 8.5];
        game.players[0].vitals.health = 20.;
        game.world.tick();
        game.tick_dimension();
        if mind(game.entities.mob(slot)).target != 0 {
            held = tick;
        }
    }
    // Two beats take it from 81 to 79.
    assert!((20..=40).contains(&held), "{held}");
    let mind = mind(game.entities.mob(slot));
    assert!((76..ANGRY).contains(&mind.anger(player)));
    assert_eq!(mind.act, Act::Idle);
}

#[test]
fn a_spawner_does_not_alert_a_warden_to_another_warden() {
    let (_dir, mut replay) = open_replay();
    let game = &mut replay.game;
    console(game, "gamerule spawn_mobs false");
    console(game, "difficulty normal");
    game.players[0].position = [8.5, 160., 20.5];
    console(game, "summon warden 6.5 160 8.5");
    let slot = game.entities.mob_slots().next().unwrap();
    game.world.tick();
    game.tick_dimension();
    console(
        game,
        r#"setblock 8 160 8 spawner{SpawnData:{entity:{id:"minecraft:warden",Pos:[10.5d,160d,8.5d]},custom_spawn_rules:{}},SpawnCount:1,Delay:0}"#,
    );
    game.tick_spawner(BlockPos::new(8, 160, 8), None);
    assert_eq!(game.entities.mob_slots().count(), 2);
    game.world.tick();
    let uuid = game.entities.mob(slot).uuid.as_u128();
    assert!(game.world.take_heard(uuid).is_none());
}

#[test]
fn its_ears_go_with_it() {
    let (_dir, mut replay) = open_replay();
    let game = &mut replay.game;
    for x in [4.5, 12.5] {
        console(game, &format!("summon warden {x} 160 8.5"));
    }
    game.world.tick();
    game.tick_dimension();
    assert_eq!(game.world.ears(), (2, true));
    for left in [1, 0] {
        let slot = game.entities.mob_slots().next().unwrap();
        let gone = game.entities.remove_where(|_, other| other == slot);
        game.untrack_entities(&gone);
        assert_eq!(game.world.ears(), (left, left > 0));
    }
    assert!(!game.world.listening());
}

#[test]
fn only_a_shrieker_that_can_summon_warns_and_only_those_near() {
    use glowberry_data::block::SCULK_SHRIEKER;
    let (_dir, mut replay) = open_replay();
    let game = &mut replay.game;
    for (player, z) in game.players.iter_mut().zip([8.5, 20.5, 30.5, 9.5]) {
        player.position = [8.5, 160., z];
        player.game_mode = GameMode::Survival;
    }
    game.players[3].game_mode = GameMode::Spectator;
    let levels = |game: &Game| [0, 1, 2, 3].map(|i| game.players[i].warnings.level);

    for (summons, warned) in [("false", [0; 4]), ("true", [1, 1, 0, 0])] {
        let state = SCULK_SHRIEKER.with_str("can_summon", summons).unwrap();
        game.world.set_block(SITE, state);
        game.set_off_shrieker(SITE, 0);
        let shrieks = game
            .world
            .block(SITE)
            .get(glowberry_data::property::SHRIEKING);
        assert_eq!(shrieks, Some(true));
        assert_eq!(levels(game), warned, "can_summon={summons}");
    }
    // Nobody can be warned twice in ten seconds, so it stays quiet.
    let state = SCULK_SHRIEKER.with_str("can_summon", "true").unwrap();
    game.world.set_block(SITE, state);
    game.set_off_shrieker(SITE, 1);
    assert_eq!(game.world.block(SITE), state);
    assert_eq!(levels(game), [1, 1, 0, 0]);
}
