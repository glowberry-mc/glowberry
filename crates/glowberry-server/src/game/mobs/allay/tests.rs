//! Replays the allay plots against recordings. Its idle moves are vanilla's
//! own business, so each allay takes the recorded place after its turn. How
//! it gets there on an errand is checked a tick at a time.

use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
};

use glowberry_data::{StaticRegistry, property::Direction};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    Clientbound, Reader,
    packets::{
        block::{BlockHit, UseItemOn},
        play::{EntityEvent, LevelParticles, TakeItemEntity},
    },
};

use super::*;
use crate::game::mobs::replay::{Place, double, int, put, recorded_plots};
use crate::{
    entity::{mob::vanilla::allay::NAME, saved::StoredEntity},
    game::{
        commands::{console, probe_item, probe_tag},
        entity_chunks::tests::TestWorld,
        tests::streams,
        trials::tests::{Plot, Replay, canonical, clear_plot, due, open_replay, plots},
    },
    net::OutboundReceiver,
};

thread_local! {
    static PLACES: std::cell::RefCell<HashMap<u128, Place>> = Default::default();
    /// How far off our own flights ended, by tick.
    static MISSES: std::cell::RefCell<Vec<f64>> = Default::default();
}

const FEATS: [&str; 2] = [
    "minecraft:husbandry/allay_deliver_item_to_player",
    "minecraft:husbandry/allay_deliver_cake_to_note_block",
];

/// Moves an allay to its recorded place once it has moved itself, before it
/// listens and picks things up.
pub(super) fn pin(game: &mut Game, slot: Slot) {
    let mob = game.entities.mob_mut(slot);
    let Some(place) = PLACES.with_borrow(|places| places.get(&mob.uuid.as_u128()).copied()) else {
        return;
    };
    let errand = mind(mob).and_then(|mind| mind.errand);
    if matches!(
        errand,
        Some(Errand::Fetch(_) | Errand::Deliver | Errand::Follow)
    ) && !mob.panicking()
    {
        let miss = distance_squared(mob.pos, [place[0], place[1], place[2]]).sqrt();
        MISSES.with_borrow_mut(|misses| misses.push(miss));
        if miss > 1e-4 && std::env::var_os("GLOWBERRY_ALLAY_CASE").is_some() {
            eprintln!(
                "{errand:?} {:?} {:?} {} want {place:?}",
                mob.pos, mob.vel, mob.yaw
            );
        }
    }
    let before = mob.pos;
    put(mob, place);
    game.entities.refile(slot, before);
}

/// What a client saw and heard of them, in the trace's words.
fn seen(packets: &mut OutboundReceiver, names: &HashMap<i32, String>) -> Vec<String> {
    let mut lines = Vec::new();
    let who = |id: i32| names.get(&id).cloned().unwrap_or("-".into());
    while let Ok(body) = packets.try_recv() {
        let mut reader = Reader::new(&body);
        let id = reader.varint().unwrap();
        if id == EntityEvent::ID {
            let entity = int(&mut reader);
            let event = reader.bytes(1).unwrap()[0];
            if matches!(event, 3 | 18) {
                lines.push(format!("status {} {event}", who(entity)));
            }
        } else if id == TakeItemEntity::ID {
            let [_, taker, amount] = [0; 3].map(|_| reader.varint().unwrap());
            lines.push(format!("take {} {amount}", who(taker)));
        } else if id == EntitySound::ID {
            let sound = SoundEventId((reader.varint().unwrap() - 1) as u16).name();
            let _source = reader.varint().unwrap();
            let entity = reader.varint().unwrap();
            let [volume, pitch] = [0; 2].map(|_| f32::from_bits(int(&mut reader) as u32));
            let name = who(entity);
            if name.starts_with('E') && sound != THROWN {
                lines.push(format!("voice {sound} {volume} {pitch}"));
            }
        } else if id == LevelParticles::ID {
            let kind = StaticRegistry::get("minecraft:particle_type")
                .unwrap()
                .entries[reader.varint().unwrap() as usize];
            if kind != "minecraft:vibration" {
                continue;
            }
            reader.varint().unwrap();
            reader.varint().unwrap();
            int(&mut reader);
            let ticks = reader.varint().unwrap();
            reader.bytes(2).unwrap();
            let at = [0; 3].map(|_| double(&mut reader));
            lines.push(format!("vibration {at:?} {ticks}"));
        }
    }
    lines
}

fn expected(line: &str) -> Option<String> {
    let f = line.split(' ').collect::<Vec<_>>();
    match f[0] {
        "status" => matches!(f[2], "3" | "18").then(|| line.to_owned()),
        "take" => Some(format!("take {} {}", f[2], f[3])),
        "voice" if f[1] != THROWN => {
            let [volume, pitch] = [3, 4].map(|i| f[i].parse::<f32>().unwrap());
            Some(format!("voice {} {volume} {pitch}", f[1]))
        }
        "particles" if f[1] == "minecraft:vibration" => {
            let at = [2, 3, 4].map(|i| f[i].parse::<f64>().unwrap());
            Some(format!("vibration {at:?} {}", f[10]))
        }
        _ => None,
    }
}

/// What the recording says holds at the end of a tick.
#[derive(Default)]
struct State {
    memories: BTreeMap<(String, String), String>,
    data: BTreeMap<(String, String), String>,
    places: BTreeMap<String, String>,
    dancing: BTreeMap<String, bool>,
    copied: BTreeMap<String, bool>,
    earned: Vec<String>,
    /// The next metadata describes one a client has only just met.
    fresh: bool,
}

const KEPT: [&str; 3] = ["listener", "Inventory", "PersistenceRequired"];

impl State {
    fn read(&mut self, row: &str) {
        let tag = |text: &str| canonical(&parsed(text));
        let (key, rest) = row.split_once(' ').unwrap_or((row, ""));
        let f = rest.splitn(3, ' ').collect::<Vec<_>>();
        let pair = |i: usize| (f[0].to_owned(), f[i].to_owned());
        match key {
            "memory" => {
                self.memories.insert(pair(1), tag(f[2]));
            }
            "forgot" => {
                self.memories.remove(&pair(1));
            }
            "mind" if KEPT.contains(&f[1]) => {
                self.data.insert(pair(1), tag(f[2]));
            }
            "at" => {
                self.places.insert(f[0].into(), rest.into());
            }
            "gone" | "removed" => {
                self.memories.retain(|(who, _), _| who != rest);
                self.data.retain(|(who, _), _| who != rest);
                self.places.remove(rest);
                self.dancing.remove(rest);
                self.copied.remove(rest);
            }
            "see" if f[1] == "add" && f[2].starts_with("minecraft:allay") => {
                self.fresh = true;
            }
            "see" if f[1] == "metadata" => {
                let (who, values) = f[2].split_once(' ').unwrap();
                if std::mem::take(&mut self.fresh) {
                    self.dancing.remove(who);
                    self.copied.remove(who);
                }
                for value in values.split(' ') {
                    match value.split_once('=') {
                        Some(("16", v)) => drop(self.dancing.insert(who.into(), v == "true")),
                        Some(("17", v)) => drop(self.copied.insert(who.into(), v == "false")),
                        _ => {}
                    }
                }
            }
            "see" if f[0] == "0" && f[1] == "earned" => {
                self.earned.extend(
                    f[2].split(',')
                        .filter(|name| FEATS.contains(name))
                        .map(str::to_owned),
                );
            }
            _ => {}
        }
    }
}

pub(in crate::game::mobs) fn parsed(text: &str) -> Tag {
    let text = text.replace("\\s", " ");
    let nbt = probe_tag(&format!("{{v:{text}}}"));
    nbt.get("v").unwrap().clone()
}

/// Plays a plot and knows its mobs by the recording's names. The sniffers'
/// replay uses it too.
pub(in crate::game::mobs) struct Watch {
    pub replay: Replay,
    pub ids: HashMap<i32, String>,
    pub names: HashMap<u128, String>,
    count: usize,
    pub spots: [[f64; 3]; 4],
    /// What each click left in the hand that made it.
    used: Vec<String>,
    /// The feats player 0 had done by the end of the last tick.
    done: Vec<String>,
    /// How the last save wrote the first mob.
    pub saved: Option<Compound>,
}

impl Watch {
    pub fn open() -> (TestWorld, Self) {
        let (dir, mut replay) = open_replay();
        console(&mut replay.game, "gamerule random_tick_speed 0");
        let watch = Self {
            replay,
            ids: HashMap::new(),
            names: HashMap::new(),
            count: 0,
            spots: [[8.5, 300., 8.5]; 4],
            used: Vec::new(),
            done: Vec::new(),
            saved: None,
        };
        (dir, watch)
    }

    pub fn begin(&mut self, plot: &Plot, start: i64) {
        clear_plot(&mut self.replay, plot.site);
        let game = &mut self.replay.game;
        for index in 0..game.players.len() {
            let rides = game.players[index].entity_id;
            if game.entities.links.vehicle(rides).is_some() {
                game.dismount(index);
            }
        }
        for player in &mut game.players {
            (player.sneaking, player.sprinting) = (false, false);
            player.awaiting_teleport = None;
            player.inventory.set_creative_mode(false);
            player.inventory.take_all();
        }
        for (rule, value) in [("spawn_mobs", false), ("mob_drops", true)] {
            console(game, &format!("gamerule {rule} {value}"));
        }
        self.count = 0;
        self.done.clear();
        self.spots = [[8.5, 300., 8.5]; 4];
        self.names = (0..4).map(|i| (i + 1, format!("P{i}"))).collect();
        self.ids = (0..4)
            .map(|i| (self.replay.game.players[i].entity_id, format!("P{i}")))
            .collect();
        self.replay.game.world.tick_at(start);
    }

    pub fn act_all(&mut self, plot: &Plot, tick: i64) {
        for packets in &mut self.replay.packets {
            while packets.try_recv().is_ok() {}
        }
        for (when, verb, rest) in &plot.actions {
            if due(when, tick) {
                self.act(plot, verb, rest);
                self.name();
            }
        }
    }

    /// Clears the ground for a plot with a `herd` and has it summoned.
    pub fn gather(&mut self, plot: &mut Plot) {
        let herd = plot.actions.iter().position(|(_, verb, _)| verb == "herd");
        if let Some(at) = herd {
            let (when, _, rest) = plot.actions.remove(at);
            let f = rest.splitn(5, ' ').collect::<Vec<_>>();
            let [side, gap] = [1, 2].map(|i| f[i].parse::<i32>().unwrap());
            for n in 0..side * side {
                let [x, z] = [n / side, n % side].map(|n| f64::from(n * gap) + 0.5);
                let rest = format!("summon {} {x} {} {z} {}", f[0], f[3], f[4]);
                plot.actions.push((when.clone(), "cmd".into(), rest));
            }
        }
        // The crowd's ground reaches past what a plot clears.
        for [x, z] in [[-24, -24], [9, -24], [-24, 9], [9, 9]] {
            let clear = format!("fill {x} 145 {z} {} 172 {} air", x + 32, z + 32);
            console(&mut self.replay.game, &clear);
        }
    }

    /// Plays a plot by itself up to `ticks`, with `each` looking on.
    pub fn play(&mut self, plot: &Plot, ticks: i64, mut each: impl FnMut(&mut Self)) {
        const START: i64 = 1000;
        self.begin(plot, START);
        for tick in 0..ticks {
            self.act_all(plot, tick);
            self.tick(START, tick);
            self.name();
            each(self);
        }
    }

    /// What each click since the last call left in the hand that made it.
    pub fn clicks(&mut self) -> Vec<String> {
        std::mem::take(&mut self.used)
    }

    pub fn find(&self, name: &str) -> Slot {
        let entities = &self.replay.game.entities;
        let mut slots = entities.all_slots();
        slots
            .find(|&slot| {
                let uuid = entities.identity(slot).1;
                self.names.get(&uuid).is_some_and(|known| known == name)
            })
            .unwrap_or_else(|| panic!("no {name}"))
    }

    pub fn act(&mut self, plot: &Plot, verb: &str, rest: &str) {
        let f = rest.split(' ').collect::<Vec<_>>();
        let n = |i: usize| f[i].parse::<f64>().unwrap();
        let index = || f[0].parse::<usize>().unwrap();
        let game = &mut self.replay.game;
        match verb {
            "seed" | "pockets" | "track" | "note" | "watch" | "lean" | "routes" => {}
            "save" => {
                let slot = self.find("E0");
                self.saved = self.replay.game.entities.snapshot_data(slot);
            }
            "fresh" => {
                for name in FEATS {
                    let id = glowberry_data::advancements::find(name).unwrap();
                    game.change_advancement(0, id, None, false);
                }
            }
            "interact" => {
                let hand = if f.len() > 2 { Hand::Off } else { Hand::Main };
                let id = {
                    let slot = self.find(f[1]);
                    self.replay.game.entities.identity(slot).0
                };
                let game = &mut self.replay.game;
                let at = super::super::super::bows::hand_slot(&game.players[index()], hand);
                game.interact_mob(index(), id, hand);
                let held = game.players[index()].inventory.slot(at);
                self.used
                    .push(format!("{} {} {}", f[0], held.item().name(), held.count()));
            }
            "shove" => {
                let slot = self.find(f[0]);
                let entities = &mut self.replay.game.entities;
                let before = entities.mob(slot).pos;
                entities.mob_mut(slot).pos = [n(1), n(2), n(3)];
                entities.refile(slot, before);
            }
            // This stands in for `/item replace`.
            "cmd" if rest.starts_with("item replace entity ") => {
                let mut stack = match f[6] {
                    "air" => ItemStack::EMPTY,
                    item => probe_item(item),
                };
                if let Some(count) = f.get(7) {
                    stack = stack.with_count(count.parse().unwrap());
                }
                if f[3] == "P0" {
                    let hand = if f[4] == "weapon.offhand" {
                        Hand::Off
                    } else {
                        Hand::Main
                    };
                    let at = super::super::super::bows::hand_slot(&game.players[0], hand);
                    game.players[0].inventory.set_slot(at, stack);
                } else {
                    let slot = self.find("E0");
                    self.replay.game.allay_hand(slot, &stack);
                }
            }
            // Nor `/ride` by a mob.
            "cmd" if rest.starts_with("ride @e") => {
                let [rider, mount] = ["E0", "E1"].map(|name| self.find(name));
                self.replay.game.entities.mount(mount, rider);
            }
            "punch" if f[1].starts_with('E') => {
                let id = {
                    let slot = self.find(f[1]);
                    self.replay.game.entities.identity(slot).0
                };
                self.replay.game.attack(index(), id);
            }
            "at" => {
                self.spots[index()] = [n(1), n(2), n(3)];
                game.players[index()].position = self.spots[index()];
            }
            "sneak" => game.players[index()].sneaking = f[1] == "true",
            "use" => {
                let pos = BlockPos::new(n(1) as i32, n(2) as i32, n(3) as i32);
                let spot = game.players[index()].position;
                let above = [n(1) + 0.5, n(2) + 1., n(3) + 0.5];
                if distance_squared(spot, above) > 16. {
                    game.players[index()].position = above;
                }
                game.use_item_on(
                    index(),
                    UseItemOn {
                        hand: Hand::Main,
                        hit: BlockHit {
                            pos,
                            face: Direction::Up,
                            cursor: [0.5; 3],
                            inside: false,
                            world_border: false,
                        },
                        sequence: 0,
                    },
                );
                game.players[index()].position = spot;
            }
            "emit" => {
                let event = StaticRegistry::get("minecraft:game_event")
                    .unwrap()
                    .id_of(&format!("minecraft:{}", f[3]))
                    .unwrap() as u16;
                let player = f.get(4).and_then(|name| name.strip_prefix('P'));
                let cause = player.map_or_else(Default::default, |player| {
                    game.players[player.parse::<usize>().unwrap()].cause()
                });
                if player.is_some() && game.players[0].game_mode == GameMode::Spectator {
                    return;
                }
                game.world
                    .caused_event(&game.rules, event, [n(0), n(1), n(2)], false, cause);
            }
            "discard" => {
                let gone = game.entities.remove_where(|_, slot| slot.is_mob());
                game.untrack_entities(&gone);
            }
            "kill" => {
                for slot in game.entities.mob_slots().collect::<Vec<_>>() {
                    game.damage_mob(slot, f32::MAX, "minecraft:generic_kill", None, 0, true);
                }
            }
            "respawn" => game.respawn(index()),
            "mine" => {
                let pos = BlockPos::new(n(1) as i32, n(2) as i32, n(3) as i32);
                game.destroy_block(index(), pos);
            }
            "restore" => {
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
            _ => self.replay.act(plot, verb, rest),
        }
    }

    /// Names newcomers in the order they came.
    pub fn name(&mut self) {
        let entities = &self.replay.game.entities;
        let mut slots = entities.all_slots().collect::<Vec<_>>();
        slots.sort_by_key(|&slot| entities.identity(slot).0);
        for slot in slots {
            let (id, uuid, _) = entities.identity(slot);
            let count = &mut self.count;
            let name = self.names.entry(uuid).or_insert_with(|| {
                *count += 1;
                format!("E{}", *count - 1)
            });
            self.ids.insert(id, name.clone());
            for player in &mut self.replay.game.players {
                player.tracking.insert(id);
            }
        }
    }

    /// Frees the names from `named` on if what had them is gone again. The
    /// recording never numbers an item that is taken as it is summoned.
    fn forget_since(&mut self, named: usize) {
        let fresh = (named..self.count).map(|n| format!("E{n}"));
        let fresh = fresh.collect::<Vec<_>>();
        let entities = &self.replay.game.entities;
        let stays = entities.all_slots().any(|slot| {
            let name = self.names.get(&entities.identity(slot).1);
            name.is_some_and(|name| fresh.contains(name))
        });
        if !stays {
            self.names.retain(|_, name| !fresh.contains(name));
            self.count = named;
        }
    }

    fn allays(&self) -> Vec<(String, Slot)> {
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

    pub fn tick(&mut self, start: i64, tick: i64) {
        let spots = self.spots;
        let game = &mut self.replay.game;
        for player in &mut game.players {
            player.position = spots[player.uuid.as_u128() as usize - 1];
            player.keep_alive_pending = None;
            if !player.vitals.is_dead() {
                player.vitals.health = 20.;
            }
        }
        game.ticks += 1;
        game.world.tick_at(start + 1 + tick);
        game.tick_dimension();
    }

    fn compare(&mut self, state: &State, rows: &[&str]) -> Vec<String> {
        let mut wrong = Vec::new();
        let mut compare = |what: &str, actual: String, expected: String| {
            if actual != expected {
                wrong.push(format!("{what}:\n  got  {actual}\n  want {expected}"));
            }
        };
        for viewer in 0..2 {
            let prefix = format!("see {viewer} ");
            let mut actual = seen(&mut self.replay.packets[viewer], &self.ids);
            let mut wanted = rows
                .iter()
                .filter_map(|row| expected(row.strip_prefix(&prefix)?))
                .collect::<Vec<_>>();
            if viewer == 1 && self.spots[0][0] > 40. {
                // The recording's own view stops short of this one.
                actual.retain(|line| !line.starts_with("take "));
            }
            actual.sort();
            wanted.sort();
            compare(
                &format!("seen by {viewer}"),
                actual.join("\n       "),
                wanted.join("\n       "),
            );
        }
        let used = rows
            .iter()
            .filter_map(|row| {
                let f = row.strip_prefix("used ")?.split(' ').collect::<Vec<_>>();
                Some(format!("{} {} {}", f[0], f[2], f[3]))
            })
            .collect::<Vec<_>>();
        if !self.used.is_empty() {
            compare("clicks", self.used.join(", "), used.join(", "));
        }
        self.used.clear();
        let saved = self.saved.take();
        if let Some(row) = rows.iter().find_map(|row| row.strip_prefix("saved ")) {
            // Its place is only put right at the end of a tick.
            const LOOSE: [&str; 9] = [
                "Pos",
                "Motion",
                "Rotation",
                "OnGround",
                "UUID",
                "fall_distance",
                "Brain",
                "attributes",
                // One in twenty, by chance.
                "LeftHanded",
            ];
            let show = |nbt: &Compound| {
                let mut keys = nbt
                    .iter()
                    // It gives up gravity on its first flight, whenever that is. No mob
                    // here saves the home that vanilla gives it with a lead.
                    .filter(|(key, _)| !["NoGravity", "home_pos", "home_radius"].contains(key))
                    .map(|(key, value)| match key {
                        key if LOOSE.contains(&key) => key.to_owned(),
                        key => format!("{key} {}", canonical(value)),
                    })
                    .collect::<Vec<_>>();
                keys.sort();
                keys.join("\n       ")
            };
            let wanted = parsed(row);
            compare(
                "saved",
                show(&saved.unwrap()).replace("[0, 0, 0, 1]", "P0"),
                show(wanted.as_compound().unwrap()),
            );
        }
        let entities = &self.replay.game.entities;
        for (name, slot) in self.allays() {
            let mob = entities.mob(slot);
            if mob.death_ticks > 0 {
                continue;
            }
            let mut nbt = StoredEntity::Mob(mob.clone()).into_nbt().unwrap();
            let empty = Compound::new();
            let memories = nbt
                .compound("Brain")
                .and_then(|brain| brain.compound("memories"))
                .unwrap_or(&empty);
            let actual = memories
                .iter()
                .map(|(key, memory)| {
                    let value = memory.as_compound().unwrap().get("value").unwrap();
                    let text = match crate::entity::saved::read_uuid(
                        memory.as_compound().unwrap(),
                        "value",
                    ) {
                        Some(uuid) => self.names.get(&uuid).cloned().unwrap(),
                        None => canonical(value),
                    };
                    format!("{key} {text}")
                })
                .collect::<std::collections::BTreeSet<_>>();
            let wanted = state
                .memories
                .iter()
                // The recording leaves its panic in, which isn't kept here.
                .filter(|((who, key), _)| *who == name && key != "minecraft:is_panicking")
                .map(|((_, key), value)| format!("{key} {value}"))
                .collect();
            if actual != wanted {
                compare(&name, format!("{actual:?}"), format!("{wanted:?}"));
            }
            if nbt.get("PersistenceRequired").is_none() {
                nbt.insert("PersistenceRequired", false);
            }
            for key in KEPT {
                let Some(wanted) = state.data.get(&(name.clone(), key.into())) else {
                    continue;
                };
                compare(
                    &format!("{name} {key}"),
                    canonical(nbt.get(key).unwrap()).replace("[0, 0, 0, 1]", "P0"),
                    wanted.clone(),
                );
            }
            let place = &state.places[&name];
            compare(
                &format!("{name} health"),
                mob.health.to_string(),
                place
                    .rsplit(' ')
                    .next()
                    .unwrap()
                    .parse::<f32>()
                    .unwrap()
                    .to_string(),
            );
            let known = |map: &BTreeMap<String, bool>| map.get(&name) == Some(&true);
            compare(
                &format!("{name} dancing"),
                dancing(mob).to_string(),
                known(&state.dancing).to_string(),
            );
            compare(
                &format!("{name} copied"),
                (copy_rest(mob) > 0).to_string(),
                known(&state.copied).to_string(),
            );
        }
        // Where a throw starts from and heads for.
        for row in rows {
            let Some(place) = row.strip_prefix("at ").filter(|row| row.contains(" item ")) else {
                continue;
            };
            let f = place.split(' ').collect::<Vec<_>>();
            let new = rows
                .iter()
                .any(|row| row.starts_with(&format!("id {} ", f[0])));
            let thrown = rows
                .iter()
                .any(|row| row.starts_with(&format!("stack {} ", f[0])) && row.ends_with("\"E0\""));
            if !new || !thrown {
                continue;
            }
            let item = entities.all_slots().find(|&slot| {
                self.names
                    .get(&entities.identity(slot).1)
                    .map(String::as_str)
                    == Some(f[0])
            });
            let Some(item) = item.filter(|slot| slot.pool() == ITEMS) else {
                compare(f[0], "nothing".into(), place.into());
                continue;
            };
            let item = entities.item(item);
            let actual = [item.pos, item.vel].concat();
            let wanted: Vec<f64> = f[2..8].iter().map(|v| v.parse().unwrap()).collect();
            if actual
                .iter()
                .zip(&wanted)
                .any(|(a, b)| (a - b).abs() > 1e-6)
            {
                compare(f[0], format!("{actual:?}"), format!("{wanted:?}"));
            }
        }
        let done = FEATS
            .iter()
            .filter(|name| {
                let id = glowberry_data::advancements::find(name).unwrap();
                self.replay.game.players[0].progress.done(id)
            })
            .map(|name| (*name).to_owned())
            .collect::<Vec<_>>();
        // Clients hear of one a tick later.
        let done = std::mem::replace(&mut self.done, done);
        compare("earned", format!("{done:?}"), format!("{:?}", state.earned));
        wrong
    }

    /// Puts everything where vanilla's ends the tick, or has it go there.
    fn follow(&mut self, state: &State, now: bool) {
        for row in state.places.values() {
            let f = row.split(' ').collect::<Vec<_>>();
            let place: Place = std::array::from_fn(|i| f[i + 2].parse::<f64>().unwrap());
            let entities = &mut self.replay.game.entities;
            let found = entities.all_slots().find(|&slot| {
                let uuid = entities.identity(slot).1;
                self.names.get(&uuid).is_some_and(|name| name == f[0])
            });
            let Some(slot) = found else {
                continue;
            };
            let (_, uuid, before) = entities.identity(slot);
            if slot.is_mob() {
                PLACES.with_borrow_mut(|places| places.insert(uuid, place));
            }
            if !now {
                continue;
            }
            let ground = f[11] == "true";
            if slot.is_mob() {
                let mob = entities.mob_mut(slot);
                put(mob, place);
                mob.on_ground = ground;
            } else if slot.pool() == ITEMS {
                let item = entities.item_mut(slot);
                item.pos = [place[0], place[1], place[2]];
                item.vel = [place[3], place[4], place[5]];
                item.on_ground = ground;
            }
            entities.refile(slot, before);
        }
    }
}

fn replay(script: &str, trace: &str) -> (usize, usize) {
    let only = std::env::var("GLOWBERRY_ALLAY_CASE").unwrap_or_default();
    let (_dir, mut watch) = Watch::open();
    let (mut cases, mut failures) = (0, 0);
    for (plot, start, ticks) in recorded_plots(&plots(script), trace, &only) {
        let name = plot.name.as_str();
        watch.begin(plot, start);
        // Vanilla picks a random first scan. The first item it notices gives
        // the phase of every scan. Flight runs before the mob clock advances.
        if let Some((tick, _)) = ticks
            .iter()
            .find(|(_, rows)| rows.contains(&"thinks E0 nearest_visible_wanted_item true"))
        {
            let next = &mut watch.replay.game.next_entity_id;
            *next += (-(*tick as i32) - *next).rem_euclid(SEARCH_EVERY as i32);
        }
        let mut state = State::default();
        let mut next = 0;
        'case: for (at, rows) in &ticks {
            // The recording leaves out the ticks when nothing changes.
            while next <= *at {
                let tick = next;
                next += 1;
                let rows = if tick == *at { &rows[..] } else { &[] };
                let named = watch.count;
                watch.act_all(plot, tick);
                for row in rows {
                    state.read(row);
                }
                watch.follow(&state, false);
                watch.tick(start, tick);
                watch.forget_since(named);
                watch.name();
                let wrong = watch.compare(&state, rows);
                watch.follow(&state, true);
                if !wrong.is_empty() {
                    failures += 1;
                    eprintln!("=== {name} t {tick}\n{}", wrong.join("\n"));
                    break 'case;
                }
            }
        }
        cases += 1;
    }
    watch.replay.game.world.shutdown();
    (cases, failures)
}

#[test]
fn matches_vanilla_allay_trace() {
    let Some(path) = std::env::var_os("GLOWBERRY_ALLAY_TRACE") else {
        return;
    };
    let script = include_str!("../../../../../../tools/mob-probe/allays.txt");
    // Where an allay drifts between errands is chance and moves the share of
    // exact turns by a few points, so that comes from several recordings.
    let (mut cases, mut failures) = (0, 0);
    for trace in streams::files(Path::new(&path), "allays.txt") {
        let (played, apart) = replay(script, &std::fs::read_to_string(trace).unwrap());
        cases += played;
        failures += apart;
    }
    assert!(cases > 0, "no recordings");
    let misses = MISSES.take();
    // Vanilla reads its sines from a table.
    let near = misses.iter().filter(|&&miss| miss < 1e-4).count();
    println!(
        "{cases} plots, {failures} apart, {near} of {} turns of flight exact",
        misses.len()
    );
    assert_eq!(failures, 0);
    let whole = std::env::var_os("GLOWBERRY_ALLAY_CASE").is_none();
    assert!(!whole || near * 10 > misses.len() * 7);
}

/// How far the idle get, by tick: the share of ticks spent moving, the mean
/// speed and the mean distance covered in ten seconds.
fn wanderings(tracks: &[Vec<[f64; 3]>]) -> [f64; 3] {
    let legs = |gap: usize| {
        let legs = tracks.iter().flat_map(move |track| {
            let later = track.iter().skip(gap);
            later
                .zip(track)
                .map(|(a, b)| distance_squared(*a, *b).sqrt())
        });
        legs.collect::<Vec<_>>()
    };
    let mean = |legs: &[f64]| legs.iter().sum::<f64>() / legs.len() as f64;
    let steps = legs(1);
    let moving = steps.iter().filter(|&&step| step > 0.05).count();
    [
        moving as f64 / steps.len() as f64,
        mean(&steps),
        mean(&legs(200)),
    ]
}

/// Each unbroken flight of the idle, from where it set off to where it stopped.
fn strolls(tracks: &[Vec<[f64; 3]>]) -> impl Iterator<Item = &[[f64; 3]]> {
    let moves = |a: &[f64; 3], b: &[f64; 3]| distance_squared(*a, *b).sqrt() > 0.05;
    let flights = tracks.iter().flat_map(move |track| track.chunk_by(moves));
    flights.filter(|flight| flight.len() > 1)
}

/// How many strolls end over 15 blocks away, and how many there are. A single
/// one rarely goes that far.
fn run_on(tracks: &[Vec<[f64; 3]>]) -> (usize, usize) {
    let far = |flight: &&[[f64; 3]]| distance_squared(flight[0], flight[flight.len() - 1]) > 225.;
    (strolls(tracks).filter(far).count(), strolls(tracks).count())
}

#[test]
fn idle_allays_drift_like_vanilla() {
    // Too few set off in one plot to tell, so all of them count together.
    let mut strolls = [0; 4];
    idle_allays(|name, ours, vanillas| {
        let (actual, wanted) = (wanderings(ours), wanderings(vanillas));
        let (far, count) = run_on(ours);
        let (vanilla_far, vanilla_count) = run_on(vanillas);
        println!("{name}: {actual:.3?} against {wanted:.3?}");
        println!("{far} of {count} strolls run on against {vanilla_far} of {vanilla_count}");
        for (actual, wanted) in actual.into_iter().zip(wanted) {
            assert!((actual / wanted - 1.).abs() < 0.3, "{name}");
        }
        for (sum, more) in strolls
            .iter_mut()
            .zip([vanilla_far, vanilla_count, far, count])
        {
            *sum += more;
        }
    });
    let [vanilla_far, vanilla_count, far, count] = strolls;
    assert!(
        count == 0
            || crate::game::mobs::chase::rate_matches(vanilla_far, vanilla_count, far, count),
        "{strolls:?} strolls run on"
    );
}

#[test]
fn idle_allays_fly_as_fast_and_as_straight_as_vanillas() {
    idle_allays(|name, ours, vanillas| {
        // Ours rests too little, so it should never move half as much.
        let ([moving, _, far], [vanilla_moving, _, vanilla_far]) =
            (wanderings(ours), wanderings(vanillas));
        println!("{name}: moves {moving:.3} against {vanilla_moving:.3}");
        println!("{name}: gets {far:.2} blocks away against {vanilla_far:.2}");
        assert!(moving * 2. > vanilla_moving, "{name}: rests too long");
        assert!(far * 2. > vanilla_far, "{name}: stays too near");
        // How far 30 ticks of flight take one for each block it flies.
        let [actual, wanted] = [ours, vanillas].map(|tracks| {
            let gone = |a: [f64; 3], b: [f64; 3]| distance_squared(a, b).sqrt();
            let legs = strolls(tracks).flat_map(|flight| flight.windows(31));
            let (far, flown) = legs.fold((0., 0.), |(far, flown), leg| {
                let steps = leg.windows(2).map(|step| gone(step[0], step[1]));
                (far + gone(leg[0], leg[30]), flown + steps.sum::<f64>())
            });
            far / flown
        });
        println!("{name}: {actual:.3} as straight against {wanted:.3}");
        assert!((actual - wanted).abs() < 0.03, "{name}");
        let [actual, wanted] = [ours, vanillas].map(|tracks| {
            let steps = strolls(tracks).flat_map(|flight| flight.windows(2));
            let steps = steps.map(|step| distance_squared(step[0], step[1]).sqrt());
            let (count, sum) = steps.fold((0., 0.), |(count, sum), step| (count + 1., sum + step));
            sum / count
        });
        println!("{name}: {actual:.4} against {wanted:.4}");
        assert!((actual / wanted - 1.).abs() < 0.3, "{name}");
    });
}

fn idle_allays(mut compare: impl FnMut(&str, &[Vec<[f64; 3]>], &[Vec<[f64; 3]>])) {
    let Some(path) = std::env::var_os("GLOWBERRY_ALLAY_IDLE_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let script = include_str!("../../../../../../tools/mob-probe/allay-idle.txt");
    let (_dir, mut watch) = Watch::open();
    for plot in plots(script) {
        let case = trace
            .split("\ncase ")
            .find(|case| case.starts_with(&format!("{} ", plot.name)))
            .unwrap();
        let mut places = BTreeMap::<String, [f64; 3]>::new();
        let mut wanted = BTreeMap::<String, Vec<[f64; 3]>>::new();
        let ticks = case.split("\nt ").skip(1);
        for tick in ticks {
            for row in tick.lines().filter_map(|row| row.strip_prefix("at ")) {
                let f = row.split(' ').collect::<Vec<_>>();
                if f[1] == "allay" {
                    places.insert(f[0].into(), [2, 3, 4].map(|i| f[i].parse().unwrap()));
                }
            }
            for (name, place) in &places {
                wanted.entry(name.clone()).or_default().push(*place);
            }
        }
        let count = wanted.values().map(Vec::len).max().unwrap();
        let mut actual = BTreeMap::<String, Vec<[f64; 3]>>::new();
        watch.play(&plot, count as i64, |watch| {
            for (name, slot) in watch.allays() {
                let pos = watch.replay.game.entities.mob(slot).pos;
                actual.entry(name).or_default().push(pos);
            }
        });
        let [actual, wanted] = [actual, wanted].map(|of| of.into_values().collect::<Vec<_>>());
        compare(&plot.name, &actual, &wanted);
    }
}

fn plot(script: &str) -> Plot {
    plots(script).remove(0)
}

fn pocketed(watch: &Watch, player: usize) -> i32 {
    let diamond = probe_item("diamond");
    let inventory = &watch.replay.game.players[player].inventory;
    crate::inventory::HOTBAR
        .map(|slot| inventory.slot(slot))
        .filter(|stack| stack.item() == diamond.item())
        .map(ItemStack::count)
        .sum()
}

#[test]
fn an_allay_brings_back_more_of_what_it_was_given() {
    let (_dir, mut watch) = Watch::open();
    let script = "case errand 300
0 mode 0 survival
0 at 0 8.5 160 10.5
0 hold 0 diamond
0 cmd summon allay 8.5 161 8.5
1 interact 0 E0
2 cmd summon item 2.5 160 8.5 {Item:{id:\"minecraft:diamond\",count:2}}
2 cmd summon item 4.5 160 8.5 {Item:{id:\"minecraft:emerald\",count:2}}
";
    let mut returned = false;
    watch.play(&plot(script), 300, |watch| {
        returned |= pocketed(watch, 0) == 2
    });
    assert!(returned);
    // The player it likes can't hurt it, and anybody else can.
    let slot = watch.find("E0");
    let game = &mut watch.replay.game;
    for (player, hurt) in [(0, false), (1, true)] {
        let source = (
            game.players[player].entity_id,
            game.players[player].position,
        );
        let hit = game.damage_mob(slot, 1., "minecraft:player_attack", Some(source), 0, false);
        assert_eq!(hit, hurt);
    }
}

#[test]
fn seeing_another_item_does_not_delay_a_delivery() {
    let (_dir, mut watch) = Watch::open();
    watch.replay.game.next_entity_id = SEARCH_EVERY as i32;
    let script = r#"case delivery 1
0 mode 0 survival
0 at 0 8.5 160 8.5
0 cmd summon allay 8.5 161 8.5 {equipment:{mainhand:{id:"minecraft:diamond",count:1}},Inventory:[{id:"minecraft:diamond",count:1}],Brain:{memories:{"minecraft:liked_player":{value:[I;0,0,0,1]}}}}
0 cmd summon item 14.5 161 8.5 {NoGravity:1b,Item:{id:"minecraft:diamond",count:2}}
"#;
    watch.play(&plot(script), 1, |watch| {
        let mob = watch.replay.game.entities.mob(watch.find("E0"));
        let mind = mind(mob).unwrap();
        assert_ne!(mind.spotted, 0);
        assert!(mind.pocket.is_empty());
    });
}

#[test]
fn a_note_block_is_kept_through_a_save_and_forgotten_when_broken() {
    let (_dir, mut watch) = Watch::open();
    let script = "case tune 60
0 cmd summon allay 6.5 161 8.5
0 cmd setblock 9 160 8 note_block
2 emit 9.5 160.5 8.5 note_block_play
20 restore
40 cmd setblock 9 160 8 air
";
    let mut kept = Vec::new();
    watch.play(&plot(script), 45, |watch| {
        let slot = watch.find("E0");
        let mob = watch.replay.game.entities.mob(slot);
        // One with nothing on its mind keeps no record.
        assert!(!kept.is_empty() || mind(mob).is_none());
        kept.push(mind(mob).and_then(|mind| mind.note).is_some());
    });
    assert!(!kept[1] && kept[15..39].iter().all(|&kept| kept) && !kept[42]);
}

#[test]
fn a_dancing_allay_is_copied_once() {
    let (_dir, mut watch) = Watch::open();
    let script = "case dance 60
0 cmd summon allay 8.5 161 8.5
0 cmd setblock 9 160 8 jukebox
0 mode 0 survival
0 at 0 8.5 160 10.5
0 hold 0 music_disc_cat
2 use 0 9 160 8 up
10 hold 0 amethyst_shard 2
12 interact 0 E0
14 interact 0 E0
30 cmd setblock 9 160 8 air
";
    let mut counts = Vec::new();
    watch.play(&plot(script), 32, |watch| {
        let entities = &watch.replay.game.entities;
        let allays = watch.allays();
        let dancers = allays
            .iter()
            .filter(|(_, slot)| dancing(entities.mob(*slot)));
        counts.push((dancers.count(), allays.len()));
    });
    assert_eq!(
        [1, 5, 25, 31].map(|tick| counts[tick]),
        [(0, 1), (1, 1), (2, 2), (0, 2)]
    );
}

#[test]
fn an_allay_on_top_of_its_note_block_drops_the_item_still() {
    let (_dir, mut watch) = Watch::open();
    let script = "case vertical 8
0 cmd setblock 6 160 8 note_block
0 cmd summon allay 6.5 162.5 8.5 {attributes:[{id:\"minecraft:flying_speed\",base:0},{id:\"minecraft:movement_speed\",base:0}],equipment:{mainhand:{id:\"minecraft:quartz\",count:1}},Inventory:[{id:\"minecraft:quartz\",count:2}],Brain:{memories:{\"minecraft:liked_player\":{value:[I;0,0,0,1]},\"minecraft:liked_noteblock\":{value:{pos:[I;6,160,8],dimension:\"minecraft:overworld\"}},\"minecraft:liked_noteblock_cooldown_ticks\":{value:500}}}}
";
    let mut thrown = Vec::new();
    watch.play(&plot(script), 8, |watch| {
        let entities = &watch.replay.game.entities;
        let area = Aabb {
            min: [4., 158., 6.],
            max: [9., 165., 11.],
        };
        entities.visit_items_in(&area, |slot| thrown.push(entities.item(slot).vel));
    });
    assert!(!thrown.is_empty());
    assert!(
        thrown
            .iter()
            .all(|vel| vel[0] == 0. && vel[1] <= 0. && vel[2] == 0.)
    );
}

/// Plays a plot until the player has all three diamonds. How long it took.
fn delivery(watch: &mut Watch, plot: &Plot) -> Option<i64> {
    let (mut done, mut tick) = (None, 0);
    watch.play(plot, 400, |watch| {
        if done.is_none() && pocketed(watch, 0) == 3 {
            done = Some(tick);
        }
        tick += 1;
    });
    done
}

const DELIVERIES: &str = include_str!("../../../../../../tools/mob-probe/allay-deliveries.txt");

/// A mob's goals have a turn every other tick and an allay's round is an even
/// number of ticks, so its errands can't wait for that turn: half of them
/// would never see it.
#[test]
fn a_delivery_starts_on_any_tick() {
    let (_dir, mut watch) = Watch::open();
    let plots = plots(DELIVERIES);
    for id in 0..8 {
        // An odd or even id is what picks a mob's ticks.
        let next = &mut watch.replay.game.next_entity_id;
        *next += (*next + id) & 1;
        let took = delivery(&mut watch, &plots[0]);
        assert!(took.is_some_and(|ticks| ticks < 200), "{id}: {took:?}");
    }
}

/// Where an allay wanders is up to chance, so this compares the spread of
/// how long deliveries take.
#[test]
fn deliveries_take_as_long_as_vanillas() {
    let Some(path) = std::env::var_os("GLOWBERRY_ALLAY_DELIVERIES") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let mut theirs = Vec::new();
    for case in trace.split("\ncase ").skip(1) {
        let (mut tick, mut got) = (0, 0);
        for row in case.lines() {
            let f = row.split(' ').collect::<Vec<_>>();
            match f[..] {
                ["t", now, ..] => tick = now.parse().unwrap(),
                ["see", "0", "take", _, "P0", count] => {
                    got += count.parse::<i32>().unwrap();
                    if got == 3 {
                        theirs.push(tick);
                    }
                }
                _ => {}
            }
        }
    }
    let (_dir, mut watch) = Watch::open();
    let mut ours = plots(DELIVERIES)
        .iter()
        .map(|plot| delivery(&mut watch, plot).unwrap_or(i64::MAX))
        .collect::<Vec<_>>();
    for times in [&mut ours, &mut theirs] {
        times.sort_unstable();
        let at = |share: usize| times[(times.len() - 1) * share / 100];
        println!(
            "{} runs: {:?}",
            times.len(),
            [0, 10, 50, 90, 95, 100].map(at)
        );
    }
    // The widest gap between the two spreads. Ours flies back along the floor
    // and vanilla's in an arc, so they differ by 0.125 however many there are.
    // With 600 of each, chance adds too little to reach the limit.
    let share = |times: &[i64], tick| {
        times.partition_point(|&time| time <= tick) as f64 / times.len() as f64
    };
    let gap = ours
        .iter()
        .chain(&theirs)
        .map(|&tick| (share(&ours, tick) - share(&theirs, tick)).abs())
        .fold(0., f64::max);
    assert!(gap < 0.195, "{gap}\n{ours:?}\n{theirs:?}");
}
