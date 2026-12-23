//! Displays, interactions and markers against the recordings of
//! `tools/mob-probe/displays`.
use std::collections::{BTreeMap, BTreeSet};

use super::{
    stands::{compare, hex, name_of, unordered, vector, wire},
    storage, *,
};
use crate::{
    entity::{
        ITEMS, PROPS, Slot,
        prop::{Kind, NAMES, flag, forget},
        riding::Vehicle,
        saved::StoredEntity,
    },
    game::commands::{console, probe_block, probe_run, probe_stack, probe_tag},
    inventory::HOTBAR,
    world::Traced,
};
use glowberry_data::{EntityTypeId, StaticRegistry, packets::play::clientbound};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    Reader,
    packets::block::{BlockHit, DIRECTIONS_3D},
};

/// Something a client was sent or a listener heard: what has to be the same,
/// and numbers that may be a rounding error out.
#[derive(Clone, Debug)]
struct Line(String, Vec<f64>);

impl Line {
    fn is(&self, other: &Self) -> bool {
        // Clients get velocities packed into fifteen bits an axis at best.
        let slack = if self.0.contains(" motion ") {
            5.0e-4
        } else {
            1.0e-5
        };
        self.0 == other.0
            && self.1.len() == other.1.len()
            && (self.1.iter().zip(&other.1))
                .all(|(a, b)| a.is_nan() && b.is_nan() || (a - b).abs() <= slack * a.abs().max(1.0))
    }
}

/// Each value in a metadata packet as a line of its own.
fn metadata(start: &str, bytes: &[u8], lines: &mut Vec<Line>) {
    let mut reader = Reader::new(bytes);
    loop {
        let slot = reader.u8().unwrap();
        if slot == 255 {
            break;
        }
        let kind = reader.varint().unwrap();
        let at = bytes.len() - reader.remaining();
        let (mut numbers, mut text) = (Vec::new(), None);
        let mut float = |reader: &mut Reader| numbers.push(f64::from(reader.f32().unwrap()));
        match kind {
            0 | 8 => drop(reader.u8().unwrap()),
            1 | 14 | 20 => drop(reader.varint().unwrap()),
            3 => float(&mut reader),
            5 | 6 => {
                if kind == 5 || reader.bool().unwrap() {
                    let mut left = &bytes[bytes.len() - reader.remaining()..];
                    let before = left.len();
                    let limits = glowberry_nbt::Limits::unlimited();
                    text = glowberry_nbt::read_network_slice(&mut left, limits)
                        .unwrap()
                        .into();
                    reader.bytes(before - left.len()).unwrap();
                }
            }
            7 => drop(
                ItemStack::decode_optional(
                    &mut reader,
                    glowberry_protocol::item::StackCodec::Trusted,
                )
                .unwrap(),
            ),
            39 => (0..3).for_each(|_| float(&mut reader)),
            40 => (0..4).for_each(|_| float(&mut reader)),
            // A mob's own.
            _ => return,
        }
        let value = match text {
            Some(mut text) => {
                anonymise(&mut text);
                plain(&text)
            }
            None if numbers.is_empty() => unordered(&bytes[at..bytes.len() - reader.remaining()]),
            None => String::new(),
        };
        lines.push(Line(format!("{start} {slot} {kind} {value}"), numbers));
    }
}

/// Takes out the ids that are new each run.
fn anonymise(tag: &mut Tag) {
    match tag {
        Tag::Compound(fields) => {
            for (key, value) in fields.iter_mut() {
                if key == "uuid"
                    || key == "insertion" && value.as_str().is_some_and(|s| s.len() == 36)
                {
                    *value = Tag::string("");
                }
                anonymise(value);
            }
        }
        Tag::List(parts) => parts.iter_mut().for_each(anonymise),
        _ => {}
    }
}

/// Text to compare, whatever order its keys came in.
fn plain(tag: &Tag) -> String {
    match tag {
        Tag::Compound(fields) => {
            let mut fields: Vec<_> = fields
                .iter()
                .map(|(key, value)| format!("{key}:{}", plain(value)))
                .collect();
            fields.sort();
            format!("{{{}}}", fields.join(","))
        }
        Tag::List(parts) => {
            let parts: Vec<_> = parts.iter().map(plain).collect();
            format!("[{}]", parts.join(","))
        }
        Tag::Byte(n) => format!("{}", *n),
        other => format!("{other:?}"),
    }
}

struct Client {
    name: &'static str,
    packets: OutboundReceiver,
}

struct Replay {
    _dir: TestWorld,
    game: Game,
    clients: Vec<Client>,
    /// Vanilla's label for each of our ids.
    names: BTreeMap<i32, String>,
    types: BTreeMap<i32, &'static str>,
    /// What vanilla last saved for each label.
    known: BTreeMap<String, Compound>,
    /// Who each client thinks sits on what, by vanilla and by us.
    seats: [BTreeMap<String, String>; 2],
    tick: usize,
    said: Vec<(ConnId, usize, i32, Bytes)>,
    heard: Vec<Line>,
    states: Vec<(usize, i32, Compound)>,
    results: Option<Vec<Option<i32>>>,
    /// What `store` put by, and what `peek` or `load` found.
    odd: Compound,
    found: Option<Option<Compound>>,
    faults: Vec<String>,
    /// Players about to get off what they ride.
    leaving: Vec<usize>,
    /// Whether someone joined this tick. They are shown nothing until the next.
    joined: bool,
    /// Those that have been somewhere that is no number.
    lost: BTreeSet<String>,
    /// How far our clock is ahead, once something has shown the time.
    ahead: Option<i64>,
}

/// Things vanilla forgets that Glowberry keeps for whoever knows them.
const UNKNOWN: [&str; 5] = [
    "mod:thing",
    "nonsense",
    "bogus",
    "oak_log[axis=x]",
    "\"@q\"",
];

/// Reads a compound, with "NaN" and "Infinity" in a list standing for the
/// numbers no command can write. Vanilla prints them as `NaNd`.
fn unreal(snbt: &str) -> Compound {
    fn read(key: &str, tag: &mut Tag) {
        let place = ["Pos", "Motion", "Rotation"].contains(&key);
        match tag {
            Tag::Compound(fields) => {
                for (key, tag) in fields.iter_mut() {
                    read(key, tag);
                }
            }
            Tag::List(list) => list.iter_mut().for_each(|tag| read(key, tag)),
            Tag::String(text) if &**text == "NaNf" => *tag = Tag::Float(f32::NAN),
            Tag::String(text) if place => {
                if let Ok(n) = text.trim_end_matches('d').parse() {
                    *tag = Tag::Double(n);
                }
            }
            _ => {}
        }
    }
    let mut nbt = Tag::compound(probe_tag(snbt));
    read("", &mut nbt);
    nbt.as_compound().cloned().unwrap()
}

fn is_prop(kind: &str) -> bool {
    NAMES
        .iter()
        .any(|name| name.strip_prefix("minecraft:") == Some(kind))
}

impl Replay {
    fn new() -> Self {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-displays-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        for rule in [
            "spawn_mobs false",
            "advance_time false",
            "advance_weather false",
            "random_tick_speed 0",
        ] {
            console(&mut game, &format!("gamerule {rule}"));
        }
        console(&mut game, "difficulty normal");
        let mut replay = Self {
            _dir: dir,
            game,
            clients: Vec::new(),
            names: BTreeMap::new(),
            types: BTreeMap::new(),
            known: BTreeMap::new(),
            seats: Default::default(),
            tick: 0,
            said: Vec::new(),
            heard: Vec::new(),
            states: Vec::new(),
            results: None,
            odd: Compound::new(),
            found: None,
            faults: Vec::new(),
            leaving: Vec::new(),
            joined: false,
            lost: BTreeSet::new(),
            ahead: None,
        };
        replay.join("Alice");
        replay.join("Bob");
        for x in -1..=1 {
            for z in -1..=1 {
                entity_chunks::tests::load(&mut replay.game, ChunkPos { x, z });
            }
        }
        replay
    }

    fn join(&mut self, name: &'static str) {
        let packets = join_reader(&mut self.game, self.clients.len() as ConnId + 1, name);
        let player = self.game.players.last_mut().unwrap();
        player.position = [8.5, 80.0, 5.5];
        player.awaiting_teleport = None;
        player.game_mode = GameMode::Survival;
        self.names.insert(player.entity_id, name.into());
        self.clients.push(Client { name, packets });
    }

    fn props(&self) -> Vec<Slot> {
        let entities = &self.game.entities;
        entities
            .all_slots()
            .filter(|&slot| slot.pool() == PROPS && !entities.removed(slot))
            .collect()
    }

    fn saved(&self, slot: Slot) -> Compound {
        let prop = self.game.entities.prop(slot).clone();
        StoredEntity::Prop(prop).into_nbt().unwrap()
    }

    fn states(&mut self) {
        for slot in self.game.entities.all_slots() {
            let (id, ..) = self.game.entities.identity(slot);
            let kind = self.game.entities.description(slot).0;
            self.types
                .insert(id, kind.strip_prefix("minecraft:").unwrap());
        }
        for slot in self.props() {
            // Vanilla has none where no chunk is loaded.
            let [x, _, z] = self.game.entities.prop(slot).pos;
            let [x, z] = [x, z].map(|n| n.floor() as i32 >> 4);
            if self.game.world.loaded(ChunkPos { x, z }).is_none() {
                continue;
            }
            let mut nbt = self.saved(slot);
            nbt.remove("id");
            nbt.remove("UUID");
            let id = self.game.entities.prop(slot).id;
            self.states.push((self.tick, id, nbt));
        }
    }

    fn game_tick(&mut self) {
        self.tick += 1;
        self.joined = false;
        for index in std::mem::take(&mut self.leaving) {
            self.game.dismount(index);
        }
        for player in &mut self.game.players {
            player.awaiting_teleport = None;
            for x in -1..=1 {
                for z in -1..=1 {
                    player.chunks.sent.insert(ChunkPos { x, z });
                }
            }
        }
        self.game.tick();
        self.listen();
    }

    fn listen(&mut self) {
        self.game.send_block_changes();
        let trace = self.game.world.trace.replace(Vec::new());
        for traced in trace.into_iter().flatten() {
            let Traced::Heard(event, pos) = traced else {
                continue;
            };
            let cell = pos[1].floor() as i32 >> 4;
            let centre = [8.5, f64::from(cell * 16) + 0.5, 8.5];
            let away: f64 = (pos.iter().zip(centre))
                .map(|(a, b)| (a.floor() - b.floor()).powi(2))
                .sum();
            let name = name_of(event);
            if away <= 64.0
                && matches!(cell, 5 | 6)
                && matches!(name, "entity_die" | "entity_dismount")
            {
                self.heard
                    .push(Line(format!("V {} {name}", self.tick), pos.into()));
            }
        }
        for (at, client) in self.clients.iter_mut().enumerate() {
            while let Ok(packet) = client.packets.try_recv() {
                let mut reader = Reader::new(&packet);
                let kind = reader.varint().unwrap();
                let body = packet.slice(packet.len() - reader.remaining()..);
                self.said.push((at as ConnId, self.tick, kind, body));
            }
        }
    }

    fn called(&self, id: i32) -> String {
        self.names.get(&id).cloned().unwrap_or_else(|| {
            let kind = self.types.get(&id).copied().unwrap_or("nothing");
            format!("{kind}#{id}")
        })
    }

    /// Our packets, with entities under vanilla's labels.
    fn packets(&self) -> Vec<Line> {
        let mut lines = self.heard.clone();
        for (client, tick, kind, body) in &self.said {
            let who = format!("{} {tick}", self.clients[*client as usize].name);
            let mut reader = Reader::new(body);
            let mut id = || self.called(reader.varint().unwrap());
            match *kind {
                clientbound::ADD_ENTITY => {
                    let name = id();
                    reader.uuid().unwrap();
                    let ty = EntityTypeId(reader.varint().unwrap() as u16);
                    let at = [0; 3].map(|_| reader.f64().unwrap());
                    reader.packed_vector().unwrap();
                    let [pitch, yaw, head] = [0; 3].map(|_| reader.u8().unwrap());
                    let kind = ty.name().strip_prefix("minecraft:").unwrap();
                    lines.push(Line(
                        format!("{who} add {name} {kind} {yaw} {pitch} {head}"),
                        at.into(),
                    ));
                }
                clientbound::REMOVE_ENTITIES => {
                    for _ in 0..reader.varint().unwrap() {
                        let name = self.called(reader.varint().unwrap());
                        lines.push(Line(format!("{who} remove {name}"), Vec::new()));
                    }
                }
                clientbound::SET_ENTITY_DATA => {
                    let start = format!("{who} data {}", id());
                    metadata(&start, &body[body.len() - reader.remaining()..], &mut lines);
                }
                clientbound::SET_ENTITY_MOTION => {
                    let start = format!("{who} motion {}", id());
                    lines.push(Line(start, reader.packed_vector().unwrap().into()));
                }
                clientbound::SET_PASSENGERS => {
                    let vehicle = id();
                    let riders: Vec<_> = (0..reader.varint().unwrap())
                        .map(|_| self.called(reader.varint().unwrap()))
                        .collect();
                    lines.push(Line(
                        format!("{who} riders {vehicle} [{}]", riders.join(", ")),
                        Vec::new(),
                    ));
                }
                clientbound::ENTITY_POSITION_SYNC | clientbound::TELEPORT_ENTITY => {
                    let what = if *kind == clientbound::TELEPORT_ENTITY {
                        "teleport"
                    } else {
                        "sync"
                    };
                    let name = id();
                    let rest = hex(&body[body.len() - reader.remaining()..]);
                    lines.push(Line(format!("{who} {what} {name} {rest}"), Vec::new()));
                }
                clientbound::MOVE_ENTITY_POS
                | clientbound::MOVE_ENTITY_POS_ROT
                | clientbound::MOVE_ENTITY_ROT => {
                    let name = id();
                    let (mut step, mut ground) = ([0; 3], false);
                    if *kind == clientbound::MOVE_ENTITY_ROT {
                        ground = reader.bool().unwrap();
                    } else {
                        ground |= reader.varint().unwrap() == 1;
                        step = step.map(|_| reader.u16().unwrap() as i16);
                    }
                    let turned = *kind != clientbound::MOVE_ENTITY_POS;
                    let angles = if turned {
                        [0; 2].map(|_| reader.u8().unwrap())
                    } else {
                        [0; 2]
                    };
                    lines.extend(moved(&who, &name, step, turned, angles, ground));
                }
                clientbound::SOUND => {
                    lines.extend(sound(&who, &body[..body.len() - 8]));
                }
                _ => {}
            }
        }
        lines
    }

    fn entity(&self, name: &str) -> i32 {
        if let Some((id, _)) = self.names.iter().find(|(_, label)| *label == name) {
            return *id;
        }
        let entities = &self.game.entities;
        entities
            .all_slots()
            .filter(|&slot| slot.pool() != ITEMS && !entities.removed(slot))
            .map(|slot| entities.identity(slot).0)
            .max()
            .unwrap()
    }

    /// Whoever a selector like `@e[tag=it,limit=1]` picks.
    fn pick(&self, selector: &str) -> Slot {
        let entities = &self.game.entities;
        let (key, value) = selector[3..selector.len() - 1]
            .split(',')
            .next()
            .unwrap()
            .split_once('=')
            .unwrap();
        entities
            .all_slots()
            .find(|&slot| {
                let (kind, extra) = entities.saved_fields(slot);
                !entities.removed(slot)
                    && (!slot.is_mob() || entities.mob(slot).health > 0.0)
                    && match key {
                        "type" => kind.strip_prefix("minecraft:") == Some(value),
                        _ => extra
                            .and_then(|nbt| nbt.list("Tags"))
                            .is_some_and(|tags| tags.iter().any(|tag| tag.as_str() == Some(value))),
                    }
            })
            .unwrap_or_else(|| panic!("nobody for {selector}"))
    }

    fn step(&mut self, line: &str) {
        self.tick = 0;
        self.results = None;
        self.found = None;
        let words: Vec<_> = line.split(' ').collect();
        let number = |at: usize| words[at].parse::<f64>().unwrap();
        match words[0] {
            "plot" => {
                for index in 0..self.game.players.len() {
                    self.game.dismount(index);
                    self.game.set_game_mode(index, GameMode::Survival);
                    let player = &mut self.game.players[index];
                    player.sneaking = false;
                    [player.yaw, player.pitch] = [0.0; 2];
                    player.position = [8.5, 80.0, 5.5];
                    for slot in 0..46 {
                        player.inventory.set_slot(slot, ItemStack::EMPTY);
                    }
                }
                self.game.bolts.clear();
                for line in [
                    "kill @e[type=!player]",
                    "fill 0 78 0 15 90 15 air",
                    "fill 0 79 0 15 79 15 stone",
                    "kill @e[type=!player]",
                ] {
                    console(&mut self.game, line);
                }
                self.game_tick();
                self.game_tick();
                self.names.retain(|_, name| !name.starts_with('e'));
                self.types.clear();
                self.seats = Default::default();
                self.known.clear();
                self.said.clear();
                self.heard.clear();
                self.game.world.trace = Some(Vec::new());
                self.tick = 0;
            }
            "view" => {
                let chunks = number(1) as u8;
                let config = &self.game.shared.config;
                config.view_distance.set(chunks);
                for player in &mut self.game.players {
                    player.client.view_distance = chunks;
                }
                self.game.view_distance_changed();
            }
            "leave" => {
                let conn = self.game.players[1].conn;
                self.game.leave(conn, None);
                self.clients.pop();
            }
            "join" => {
                self.join("Bob");
                self.joined = true;
            }
            "cmd" => self.command(&line[4..]),
            "store" => self.odd = unreal(&line[6..]),
            "peek" => {
                let id = self.entity(words[1]);
                let slot = self.game.entities.by_id(id).unwrap();
                self.found = Some(Some(self.saved(slot)));
            }
            "load" => {
                let nbt = unreal(line.splitn(3, ' ').nth(2).unwrap());
                self.found = Some(self.load(words[1], nbt));
            }
            "tick" => (0..number(1) as usize).for_each(|_| self.game_tick()),
            "trace" => {
                for _ in 0..number(1) as usize {
                    self.game_tick();
                    self.states();
                }
            }
            who => {
                let index = usize::from(who == "Bob");
                let off = words.last() == Some(&"off");
                let hand = if off { Hand::Off } else { Hand::Main };
                match words[1] {
                    "at" => {
                        self.game.players[index].position = [number(2), number(3), number(4)];
                        self.game.update_view_centre(index);
                    }
                    "sneak" => self.game.players[index].sneaking = words[2] == "true",
                    "input" if words[2] == "sneak" => self.leaving.push(index),
                    "input" => {}
                    "use" => {
                        let face = DIRECTIONS_3D
                            .into_iter()
                            .find(|face| format!("{face:?}").eq_ignore_ascii_case(words[5]))
                            .unwrap();
                        let [x, y, z] = [2, 3, 4].map(|at| number(at) as i32);
                        let packet = play::Serverbound::UseItemOn(UseItemOn {
                            hand,
                            sequence: 1,
                            hit: BlockHit {
                                pos: BlockPos::new(x, y, z),
                                face,
                                cursor: [6, 7, 8].map(|at| number(at) as f32),
                                inside: false,
                                world_border: false,
                            },
                        });
                        self.game.handle_packet(index, packet);
                    }
                    "tap" => {
                        let packet = play::Serverbound::Interact {
                            entity_id: self.entity(words[2]),
                            hand,
                            location: [3, 4, 5].map(number),
                            secondary: false,
                        };
                        self.game.handle_packet(index, packet);
                    }
                    "hit" => {
                        let id = self.entity(words[2]);
                        self.game
                            .handle_packet(index, play::Serverbound::Attack(id));
                    }
                    other => panic!("{other}"),
                }
            }
        }
        if !self.joined {
            self.pair();
        }
        self.listen();
        self.states();
    }

    /// Vanilla takes entities away and shows new ones between ticks.
    fn pair(&mut self) {
        self.game.sweep_entities();
        self.untrack();
        for slot in self.props() {
            let prop = self.game.entities.prop(slot);
            for player in &mut self.game.players {
                if crate::game::props::visible(prop, player, 160.0)
                    && player.tracking.insert(prop.id)
                {
                    for packet in crate::game::props::pairing(prop) {
                        player.send_bytes(packet);
                    }
                    crate::game::leads::pair_links(&self.game.entities, player, prop.id);
                }
            }
        }
    }

    fn untrack(&mut self) {
        for slot in self.props() {
            let prop = self.game.entities.prop(slot);
            for player in &mut self.game.players {
                if !crate::game::props::visible(prop, player, 160.0)
                    && player.tracking.remove(&prop.id)
                {
                    player.send(&play::RemoveEntities(&[prop.id]));
                }
            }
        }
    }

    /// Runs a command, or does by hand what vanilla's would if Glowberry
    /// doesn't have it.
    fn command(&mut self, line: &str) {
        let limit = if line.starts_with("setblock ") { 5 } else { 7 };
        let words: Vec<_> = line.splitn(limit, ' ').collect();
        match words[..] {
            ["setblock", x, y, z, state] if state.ends_with(" strict") => {
                let [x, y, z] = [x, y, z].map(|n| n.parse().unwrap());
                let state = probe_block(state.trim_end_matches(" strict"));
                self.game.world.set_block(BlockPos::new(x, y, z), state);
            }
            ["data", "merge", "storage", id, _, ..] => {
                let data = line.splitn(5, ' ').nth(4).unwrap();
                self.game.world.store_command_data(id, probe_tag(data));
            }
            _ if line.contains(" ~ ~ ~ ") && line.starts_with("tp ") => {
                let line = format!("execute positioned 0.0 0.0 0.0 run {line}");
                self.results = Some(probe_run(&mut self.game, &line));
            }
            ["ride", rider, "mount", mount] => {
                let mount = self.pick(mount);
                let id = self.game.entities.identity(mount).0;
                if rider == "Alice" {
                    if Vehicle::of(mount).is_some() && !self.is_marker(mount) {
                        self.game.board_player(0, id);
                    }
                } else if !self.is_marker(mount) {
                    let rider = self.pick(rider);
                    self.game.entities.link_rider(mount, rider);
                    // It goes to its seat from there on the next tick.
                    let at = self.game.entities.identity(mount).2;
                    self.game.entities.put(rider, at);
                }
                self.game.send_seats(id);
            }
            ["ride", rider, "dismount"] => {
                let id = self.game.entities.identity(self.pick(rider)).0;
                self.game.unseat(id);
            }
            ["rotate", who, yaw, pitch] => {
                let slot = self.pick(who);
                let prop = self.game.entities.prop_mut(slot);
                prop.rotation = [yaw, pitch].map(|angle| angle.parse().unwrap());
                prop.set(flag::GROUNDED, true);
            }
            ["item", "replace", "entity", who, _, "with", stack] => {
                let stack = match stack {
                    "air" => ItemStack::EMPTY,
                    text => probe_stack(text),
                };
                let index = match who {
                    "Alice" => 0,
                    _ => {
                        let slot = self.pick(who);
                        if words[4] != "weapon.mainhand"
                            && let prop = self.game.entities.prop_mut(slot)
                            && let Kind::Item { stack: shown, .. } = &mut prop.kind
                        {
                            *shown = stack;
                            prop.dirty |= 1 << play::DISPLAY_CONTENT;
                        }
                        return;
                    }
                };
                let slot = if words[4] == "weapon.mainhand" {
                    HOTBAR.start
                } else {
                    45
                };
                self.game.players[index].inventory.set_slot(slot, stack);
            }
            ["data", "modify", "entity", who, "{}", "merge", _] => {
                let slot = self.pick(who);
                let mut nbt = self.saved(slot);
                for (key, value) in self.odd.iter() {
                    nbt.insert(key, value.clone());
                }
                let done = self.game.edit_entity(slot, nbt);
                self.results = Some(vec![done.then_some(1)]);
            }
            ["data", "modify", "entity", who, "text", "set", value] => {
                self.modify(who, value.strip_prefix("value ").unwrap());
            }
            _ if line.contains(" run data modify ") => {
                let (_, rest) = line.split_once(" entity ").unwrap();
                let (who, value) = rest.split_once(" text set value ").unwrap();
                self.modify(who, value);
            }
            _ => self.results = Some(probe_run(&mut self.game, line)),
        }
    }

    fn is_marker(&self, slot: Slot) -> bool {
        slot.pool() == PROPS && self.game.entities.prop(slot).is_marker()
    }

    fn modify(&mut self, who: &str, text: &str) {
        let slot = self.pick(who);
        let mut nbt = self.saved(slot);
        let mut change = probe_tag(&format!("{{text:{text}}}"));
        nbt.insert("text", change.remove("text").unwrap());
        self.game.edit_entity(slot, nbt);
    }

    /// Reads one as from a chunk, and gives what a save would hold of it.
    fn load(&self, kind: &str, mut nbt: Compound) -> Option<Compound> {
        nbt.insert("id", format!("minecraft:{kind}"));
        nbt.insert("UUID", vec![1, 2, 3, 4]);
        for (key, value) in [("Pos", [8.5, 80.0, 8.5]), ("Motion", [0.0; 3])] {
            if !nbt.contains(key) {
                nbt.insert(key, value.map(Tag::Double).to_vec());
            }
        }
        if !nbt.contains("Rotation") {
            nbt.insert("Rotation", vec![Tag::Float(0.0); 2]);
        }
        let mobs = self.game.world.mob_registry();
        let stored = StoredEntity::read_counting(nbt.clone(), mobs, &mut Default::default());
        match stored.unwrap() {
            prop @ StoredEntity::Prop(_) => prop.into_nbt().ok(),
            dormant => {
                assert_eq!(dormant.into_nbt().unwrap(), nbt);
                None
            }
        }
    }

    /// Compares a step's outcome with what vanilla's was.
    fn check(&mut self, at: &str, step: &str, lines: &[&str]) {
        self.label(at, lines);
        self.check_states(at, lines);
        self.check_packets(at, lines);
        let results: Vec<_> = lines
            .iter()
            .filter_map(|line| line.strip_prefix("R "))
            .collect();
        // Nobody asks how many blocks a plot has or what a bolt does. A bad
        // slot name fails when the command runs rather than when it is read.
        let known = !["damage", "effect", "scoreboard", "tag "]
            .iter()
            .any(|word| step.starts_with(&format!("cmd {word}")))
            && !step.ends_with(" * *");
        if let Some(ours) = self.results.take().filter(|_| known) {
            let ours: Vec<_> = ours
                .iter()
                .map(|n| format!("{} {}", n.is_some(), n.unwrap_or(0)))
                .collect();
            // Nor how many drops lay about.
            let killed = step.starts_with("cmd kill") && !results.is_empty();
            // Vanilla has no result to give for an edit that can't be made.
            let failed = results.is_empty() && ours == ["false 0"];
            if ours != results && !killed && !failed {
                self.faults
                    .push(format!("{at}: came to {ours:?}, not {results:?}"));
            }
        }
        if let Some(ours) = self.found.take() {
            let theirs = lines
                .iter()
                .find_map(|line| line.strip_prefix("P "))
                .unwrap();
            let mut differ = Vec::new();
            match (theirs, ours) {
                ("none", None) => {}
                ("none", _) | (_, None) => differ.push(format!("only one has it: {theirs}")),
                (theirs, Some(mut ours)) => {
                    ours.remove("id");
                    ours.remove("UUID");
                    compare("", &unreal(theirs), &ours, &mut differ);
                }
            }
            // What vanilla forgets Glowberry has to have kept.
            differ.retain(|line| {
                !["vendor", "bogus", "Tags "]
                    .iter()
                    .any(|name| line.contains(name))
                    && !(line.starts_with("block_state") && step.contains("block_state:{"))
            });
            if !differ.is_empty() {
                self.faults.push(format!("{at}: {}", differ.join("; ")));
            }
        }
        for line in lines.iter().filter(|line| line.starts_with("H ")) {
            let words: Vec<_> = line.split(' ').collect();
            let player = &self.game.players[usize::from(words[1] == "Bob")];
            let inventory = &player.inventory;
            let ours = [inventory.main_hand(), inventory.off_hand()].map(wire);
            let theirs = [words[3], words[5]].map(|stack| match stack {
                "-" => "-".into(),
                stack => unordered(&storage::bytes(stack)),
            });
            let riding = match player.controls.vehicle {
                0 => "-".into(),
                id => self.called(id),
            };
            // A dead pig drops what it likes.
            if ours != theirs && !at.contains("[riding") || riding != words[7] {
                self.faults
                    .push(format!("{at}: holds {ours:?} on {riding}, not {line}"));
            }
        }
    }

    /// Entities of a kind get labels in the order they appear.
    fn label(&mut self, at: &str, lines: &[&str]) {
        let mut fresh = BTreeSet::new();
        for line in lines {
            let words: Vec<_> = line.splitn(6, ' ').collect();
            // Bolts and players aren't kept with the rest.
            if line.contains(" lightning_bolt ") || line.contains(" player ") {
                continue;
            }
            let (name, kind) = match words[..] {
                ["E", _, _, "gone"] => continue,
                ["E", _, name, kind, ..] => (name, kind),
                [_, _, "add", name, kind, _] => (name, kind),
                _ => continue,
            };
            if let Some(n) = name.strip_prefix('e').and_then(|n| n.parse::<u32>().ok())
                && n > 0
                && !self.names.values().any(|known| known == name)
            {
                fresh.insert((n, name, kind));
            }
        }
        for (_, name, kind) in fresh {
            let ours = self
                .types
                .iter()
                .find(|(id, ours)| **ours == kind && !self.names.contains_key(id));
            match ours {
                Some((&id, _)) => drop(self.names.insert(id, name.into())),
                None => self.faults.push(format!("{at}: no {name}, a {kind}")),
            }
        }
    }

    fn check_states(&mut self, at: &str, lines: &[&str]) {
        let mut ticks: Vec<_> = self.states.iter().map(|state| state.0).collect();
        ticks.push(self.tick);
        ticks.dedup();
        for tick in ticks {
            for line in lines {
                let words: Vec<_> = line.splitn(5, ' ').collect();
                match words[..] {
                    ["E", when, name, "gone"] if when.parse() == Ok(tick) => {
                        self.known.remove(name);
                    }
                    ["E", when, name, kind, nbt] if when.parse() == Ok(tick) && is_prop(kind) => {
                        let mut nbt = unreal(nbt);
                        let mut known = nbt.clone();
                        forget(&format!("minecraft:{kind}"), &mut known, None);
                        assert_eq!(known.len(), nbt.len(), "vanilla saves more than {known:?}");
                        nbt.get_mut("text").into_iter().for_each(anonymise);
                        let place = nbt.list("Pos").unwrap();
                        if place.iter().any(|n| n.as_double().unwrap().is_nan()) {
                            self.lost.insert(name.into());
                        }
                        self.known.insert(name.into(), nbt);
                    }
                    _ => {}
                }
            }
            let mut ours: BTreeMap<_, _> = self
                .states
                .iter()
                .filter(|state| state.0 == tick)
                .map(|(_, id, nbt)| (self.called(*id), nbt))
                .collect();
            for (name, theirs) in &self.known {
                let Some(ours) = ours.remove(name) else {
                    self.faults.push(format!("{at} @{tick}: {name} missing"));
                    continue;
                };
                let mut ours = ours.clone();
                ours.get_mut("text").into_iter().for_each(anonymise);
                for key in ["attack", "interaction"] {
                    let time = |nbt: &Compound| nbt.compound(key)?.long("timestamp");
                    // The scripts write small times of their own.
                    if let (Some(theirs), Some(time)) = (time(theirs), time(&ours))
                        && theirs > 100
                    {
                        let ahead = *self.ahead.get_or_insert(time - theirs);
                        let click = ours.compound_mut(key).unwrap();
                        click.insert("timestamp", time - ahead);
                    }
                }
                let mut differ = Vec::new();
                compare("", theirs, &ours, &mut differ);
                differ.retain(|line| {
                    !UNKNOWN.iter().any(|name| line.contains(name)) && !line.starts_with("Fire ")
                });
                if !differ.is_empty() {
                    self.faults
                        .push(format!("{at} @{tick} {name}: {}", differ.join("; ")));
                }
            }
            for name in ours.keys() {
                self.faults
                    .push(format!("{at} @{tick}: {name} still there"));
            }
        }
    }

    /// Whether a label belongs to one of the kinds checked here.
    fn ours(&self, name: &str) -> bool {
        self.names
            .iter()
            .any(|(id, label)| label == name && self.types.get(id).is_some_and(|ty| is_prop(ty)))
    }

    fn check_packets(&mut self, at: &str, lines: &[&str]) {
        let (mut wanted, mut others) = (Vec::new(), Vec::new());
        for line in lines {
            let line = line.split(" # ").next().unwrap();
            let words: Vec<_> = line.split(' ').collect();
            if words[0] == "V" && matches!(words[2], "entity_die" | "entity_dismount") {
                let heard = Line(words[..3].join(" "), vector(words[3]).into());
                if words[2] == "entity_dismount" || is_prop(words[4]) {
                    wanted.push(heard);
                } else {
                    others.push(heard);
                }
            }
            if !["Alice", "Bob"].contains(&words[0]) {
                continue;
            }
            let who = format!("{} {}", words[0], words[1]);
            let angle = |at: usize| play::pack_angle(words[at].parse().unwrap());
            match words[2] {
                "add" => wanted.push(Line(
                    format!(
                        "{who} add {} {} {} {} {}",
                        words[3],
                        words[4],
                        angle(6),
                        angle(7),
                        angle(8)
                    ),
                    vector(words[5]).into(),
                )),
                "data" => metadata(
                    &format!("{who} data {}", words[3]),
                    &storage::bytes(words[4]),
                    &mut wanted,
                ),
                "motion" => wanted.push(Line(words[..4].join(" "), vector(words[4]).into())),
                "move" => {
                    let step: Vec<i16> = ["xa=", "ya=", "za="]
                        .iter()
                        .map(|key| {
                            let rest = line.split(key).nth(1).unwrap();
                            let end = rest.find([',', ']']).unwrap();
                            rest[..end].parse().unwrap()
                        })
                        .collect();
                    let after: Vec<_> = line.rsplit(' ').take(5).collect();
                    let turned = after[1] == "true";
                    let angles = if turned {
                        [after[4], after[3]].map(|n| play::pack_angle(n.parse().unwrap()))
                    } else {
                        [0; 2]
                    };
                    let step = step.try_into().unwrap();
                    wanted.extend(moved(
                        &who,
                        words[3],
                        step,
                        turned,
                        angles,
                        after[0] == "true",
                    ));
                }
                "sound" => wanted.extend(sound(&who, &storage::bytes(words[3]))),
                "remove" | "riders" | "sync" | "teleport" => {
                    wanted.push(Line(line.into(), Vec::new()));
                }
                _ => {}
            }
        }
        // Only what is said about the kinds this is for.
        let about = |line: &Line| {
            let words: Vec<_> = line.0.split([' ', '[', ']', ',']).collect();
            match words.get(2) {
                // Vanilla tells clients of a place that is no number, or
                // leaves them with one it has lost. Glowberry does neither.
                Some(&("sync" | "remove")) if self.lost.contains(words[3]) => false,
                Some(&"riders") => words[3..].iter().any(|name| self.ours(name)),
                Some(&("add" | "data" | "motion" | "move" | "sync" | "teleport" | "remove")) => {
                    self.ours(words[3])
                }
                _ => true,
            }
        };
        wanted.retain(about);
        let mut extra: Vec<_> = self.packets().into_iter().filter(about).collect();
        // Vanilla holds news of who rides what back until the next tick.
        for (seats, lines) in self.seats.iter_mut().zip([&mut wanted, &mut extra]) {
            lines.retain(|line| {
                let words: Vec<_> = line.0.splitn(5, ' ').collect();
                let seat = format!("{} {}", words[0], words.get(3).unwrap_or(&""));
                match words[2] {
                    "riders" => drop(seats.insert(seat, words[4].into())),
                    "remove" => drop(seats.remove(&seat)),
                    _ => {}
                }
                words[2] != "riders"
            });
            seats.retain(|_, riders| riders != "[]");
        }
        if at.contains("] tick ") || at.contains("] trace ") {
            let [theirs, ours] = &self.seats;
            if ours != theirs {
                self.faults
                    .push(format!("{at}: seats {ours:?}, not {theirs:?}"));
            }
        }
        extra.retain(|line| {
            let found = wanted.iter().position(|other| other.is(line));
            found.map(|at| wanted.swap_remove(at)).is_none()
                && !others.iter().any(|other| other.is(line))
        });
        // Taking a matrix apart leaves negative noughts that vanilla sends
        // though they turn nothing.
        wanted.retain(|Line(text, turn)| {
            !(at.contains("transformation:[") || at.contains("[transformations |"))
                || !text.contains(" 40 ")
                || turn[..] != [0.0, 0.0, 0.0, 1.0]
        });
        for (what, lines) in [("extra", extra), ("missing", wanted)] {
            for Line(text, numbers) in lines {
                self.faults.push(format!("{at}: {what} {text} {numbers:?}"));
            }
        }
    }
}

/// A step on screen. Vanilla sends empty ones now and then.
fn moved(
    who: &str,
    name: &str,
    step: [i16; 3],
    turned: bool,
    angles: [u8; 2],
    ground: bool,
) -> Option<Line> {
    (turned || step != [0; 3]).then(|| {
        Line(
            format!("{who} move {name} {step:?} {turned} {angles:?} {ground}"),
            Vec::new(),
        )
    })
}

/// The dull thud of a hit that does nothing, which is all these ever play.
fn sound(who: &str, bytes: &[u8]) -> Option<Line> {
    let id = Reader::new(bytes).varint().unwrap();
    let sounds = StaticRegistry::get("minecraft:sound_event")
        .unwrap()
        .entries;
    (id > 0 && sounds[id as usize - 1].ends_with("player.attack.nodamage"))
        .then(|| Line(format!("{who} sound {}", hex(bytes)), Vec::new()))
}

/// Steps with a selector or command Glowberry doesn't have.
fn beyond(step: &str) -> bool {
    [",dx=", ",nbt=", "cmd effect ", "cmd damage "]
        .iter()
        .any(|part| step.contains(part))
}

/// `GLOWBERRY_DISPLAY_TRACE` is a directory of recordings.
#[test]
fn displays_match_vanilla() {
    let Some(dir) = std::env::var_os("GLOWBERRY_DISPLAY_TRACE") else {
        return;
    };
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|end| end == "txt"))
        .collect();
    files.sort();
    // Each recording has a world to itself, so they can share the wait.
    let outcomes: Vec<_> = std::thread::scope(|scope| {
        let runs: Vec<_> = files
            .iter()
            .map(|path| scope.spawn(|| replay(path)))
            .collect();
        runs.into_iter().map(|run| run.join().unwrap()).collect()
    });
    let steps: usize = outcomes.iter().map(|(steps, _)| steps).sum();
    let faults: Vec<_> = outcomes
        .into_iter()
        .flat_map(|(_, faults)| faults)
        .collect();
    assert!(steps > 0);
    if let Some(out) = std::env::var_os("GLOWBERRY_DISPLAY_FAULTS") {
        std::fs::write(out, faults.join("\n")).unwrap();
    }
    assert!(faults.is_empty(), "{} in {steps} steps", faults.len());
}

fn replay(path: &std::path::Path) -> (usize, Vec<String>) {
    let text = std::fs::read_to_string(path).unwrap();
    let file = path.file_stem().unwrap().to_str().unwrap();
    let mut replay = Replay::new();
    let (mut plot, mut scene) = (String::new(), String::new());
    let mut steps = 0;
    let lines: Vec<_> = text.lines().collect();
    for block in lines.chunk_by(|_, next| !next.starts_with("> ")) {
        let step = &block[0][2..];
        if let Some(name) = step.strip_prefix("plot ") {
            name.clone_into(&mut plot);
            scene.clear();
        }
        if step.starts_with("cmd summon ") || step.starts_with("cmd data ") {
            scene = step[4..].chars().take(140).collect();
        }
        if beyond(step) {
            continue;
        }
        replay.step(step);
        if !step.starts_with("plot ") {
            let at = format!("{file} [{plot} | {scene}] {step}");
            let before = replay.faults.len();
            replay.check(&at, step, &block[1..]);
            // Text can't read the NBT of anything but a player yet.
            if scene.contains(r#"entity:"@s""#) {
                replay.faults.truncate(before);
            }
        }
        replay.said.clear();
        replay.heard.clear();
        replay.states.clear();
        steps += 1;
    }
    (steps, replay.faults)
}

/// What one client was told in the last step.
fn told(replay: &mut Replay, who: &str) -> Vec<String> {
    let lines = replay.packets().into_iter().map(|line| line.0);
    let lines = lines
        .filter(|line| line.starts_with(who) && !line.starts_with("V "))
        .collect();
    replay.said.clear();
    lines
}

fn slots(lines: &[String]) -> Vec<u8> {
    lines
        .iter()
        .filter(|line| line.contains(" data "))
        .map(|line| line.split(' ').nth(4).unwrap().parse().unwrap())
        .collect()
}

#[test]
fn a_display_sends_what_it_was_given_then_only_what_changes() {
    let mut replay = Replay::new();
    replay.step("plot sending");
    replay.step(
        "cmd summon block_display 8.5 80 8.5 {block_state:\"minecraft:stone\",view_range:2f}",
    );
    let shown = told(&mut replay, "Alice");
    assert!(shown.iter().any(|line| line.contains(" add ")));
    let mut sent = slots(&shown);
    sent.sort_unstable();
    assert_eq!(sent, [play::DISPLAY_VIEW_RANGE, play::DISPLAY_CONTENT]);
    replay.step("tick 3");
    told(&mut replay, "");
    replay.step("cmd data merge entity @e[type=block_display,limit=1] {shadow_radius:1f}");
    replay.step("tick 1");
    assert_eq!(
        slots(&told(&mut replay, "Alice")),
        [play::DISPLAY_START, play::DISPLAY_SHADOW_RADIUS]
    );
    replay.step("tick 50");
    assert_eq!(
        told(&mut replay, ""),
        [""; 0],
        "it has nothing to say at rest"
    );
}

#[test]
fn an_interaction_remembers_who_clicked_and_who_hit() {
    let mut replay = Replay::new();
    for line in [
        "plot clicks",
        "cmd summon interaction 8.5 80 8.5 {Tags:[\"it\"]}",
        "Alice tap last 0 0.5 0",
        "Bob hit last",
    ] {
        replay.step(line);
    }
    for (relation, name) in [("target", "Alice"), ("attacker", "Bob")] {
        for (who, found) in [("Alice", name == "Alice"), ("Bob", name == "Bob")] {
            replay.step(&format!(
                "cmd execute as @e[tag=it] on {relation} if entity @s[name={who}]"
            ));
            let results = replay.results.take().unwrap();
            assert_eq!(
                results.iter().any(Option::is_some),
                found,
                "{relation} {who}"
            );
        }
    }
}

#[test]
fn nobody_hears_of_a_marker() {
    let mut replay = Replay::new();
    for line in [
        "plot marker",
        "cmd summon marker 8.5 80 8.5 {data:{owner:\"me\",n:3}}",
        "tick 25",
        "cmd tp @e[type=marker] 9.5 80 8.5",
        "tick 2",
        "cmd data merge entity @e[type=marker,limit=1] {data:{n:4}}",
        "cmd kill @e[type=item]",
    ] {
        replay.step(line);
    }
    let marker = replay.props()[0];
    let data = replay.saved(marker).remove("data").unwrap();
    assert_eq!(
        data,
        probe_tag("{data:{owner:\"me\",n:4}}")
            .remove("data")
            .unwrap()
    );
    replay.step("cmd kill @e[type=marker]");
    assert!(replay.props().is_empty());
    assert_eq!(told(&mut replay, ""), [""; 0]);
}

#[test]
fn a_place_no_world_reaches_is_brought_back_to_the_edge() {
    let mut replay = Replay::new();
    replay.step("plot far");
    for (pos, edge) in [
        ("1.0E40d,80d,8d", [30_000_512.0, 80.0, 8.0]),
        ("8d,-1.0E40d,8d", [8.0, -20_000_000.0, 8.0]),
        ("8d,1.0E40d,8d", [8.0, 20_000_000.0, 8.0]),
        ("8d,80d,-1.0E40d", [8.0, 80.0, -30_000_512.0]),
    ] {
        replay.step("cmd kill @e[type=!player]");
        replay.step("cmd summon text_display 8.5 80 8.5");
        replay.step("tick 2");
        replay.step(&format!(
            "cmd data merge entity @e[type=text_display,limit=1] {{Pos:[{pos}],line_width:71}}"
        ));
        assert_eq!(replay.results, Some(vec![Some(1)]));
        let slot = *replay.props().last().unwrap();
        assert_eq!(replay.game.entities.prop(slot).pos, edge);
        replay.step("tick 2");
    }
}

#[test]
fn an_edit_to_a_place_that_is_no_number_fails() {
    let mut replay = Replay::new();
    for line in [
        "plot unreal",
        "cmd summon text_display 8.5 80 8.5 {Tags:[\"a\"]}",
        "tick 2",
        // A UUID is never read, so a bad one can't keep the rest out.
        "store {Pos:[9d,\"NaN\",9d],line_width:71,UUID:\"x\"}",
        "cmd data modify entity @e[tag=a,limit=1] {} merge from storage probe:odd",
    ] {
        replay.step(line);
    }
    assert_eq!(replay.results, Some(vec![None]));
    replay.step("tick 2");
    replay.step("cmd data merge entity @e[tag=a,limit=1] {line_width:72}");
    assert_eq!(replay.results, Some(vec![None]));
    replay.step("cmd tp @e[tag=a] 9.5 81 8.5");
    replay.step("tick 2");
    let saved = replay.saved(replay.props()[0]);
    assert_eq!(saved.int("line_width"), Some(200));
    assert!(!saved.contains("vendor"));
    assert_eq!(
        replay.game.entities.prop(replay.props()[0]).pos,
        [9.5, 81.0, 8.5]
    );
}

#[test]
fn a_command_cannot_add_unknown_fields_but_leaves_saved_ones() {
    let mut replay = Replay::new();
    replay.step("plot fields");
    let own = "block_state:{id:\"oak_log\",properties:{axis:\"x\",future:\"on\"}},vendor:42";
    replay.step(&format!("cmd summon block_display 8.5 80 8.5 {{{own}}}"));
    let slot = replay.props()[0];
    assert!(replay.game.entities.prop(slot).extra.is_none());

    let nbt = probe_tag(&format!("{{{own}}}"));
    let kept = replay.load("block_display", nbt).unwrap();
    let stored = StoredEntity::read_counting(
        kept.with("id", "minecraft:block_display")
            .with("UUID", vec![1, 2, 3, 4]),
        replay.game.world.mob_registry(),
        &mut Default::default(),
    );
    let Ok(StoredEntity::Prop(prop)) = stored else {
        panic!("a dormant display")
    };
    let slot = replay.game.install_prop(prop);
    let mut data = replay.saved(slot);
    data.insert("other", 1);
    data.insert("view_range", 2.0_f32);
    assert!(replay.game.edit_entity(slot, data));
    let Kind::Block(state) = replay.game.entities.prop(slot).kind else {
        panic!("not a block")
    };
    assert_eq!(state, probe_block("oak_log[axis=x]"));
    let saved = replay.saved(slot);
    assert_eq!(saved.int("vendor"), Some(42));
    assert_eq!(saved.float("view_range"), Some(2.0));
    assert!(!saved.contains("other"));
    let state = saved.compound("block_state").unwrap();
    assert_eq!(
        state.compound("properties").unwrap().str("future"),
        Some("on")
    );
}

#[test]
fn what_glowberry_cannot_read_is_saved_as_it_came() {
    let game = Replay::new().game;
    for own in [
        r#"id:"minecraft:marker",vendor:42,width:2.0f"#,
        r#"id:"minecraft:block_display",block_state:{id:"minecraft:oak_log",properties:{axis:"x",future:"on"}}"#,
        r#"id:"minecraft:block_display",block_state:{id:"minecraft:oak_log",properties:{axis:"diagonal"}},"mod:glow":{a:1}"#,
        r#"id:"minecraft:block_display",block_state:{id:"mod:thing",properties:{lit:"true"}}"#,
        r#"id:"minecraft:item_display",item:{id:"mod:thing",count:1}"#,
        r#"id:"minecraft:text_display",text:{bogus:1},CustomName:"Sign""#,
        r#"id:"minecraft:interaction",Tags:["shop"],data:{price:3}"#,
        r#"id:"minecraft:marker",data:{list:[1,"two"]}"#,
    ] {
        let nbt = probe_tag(&format!(
            "{{{own},UUID:[I;1,2,3,4],Motion:[0.0d,0.0d,0.0d],Pos:[8.5d,80.0d,8.5d],Rotation:[45.0f,0.0f]}}"
        ));
        let stored = StoredEntity::read_counting(
            nbt.clone(),
            game.world.mob_registry(),
            &mut Default::default(),
        )
        .ok()
        .unwrap();
        assert!(matches!(stored, StoredEntity::Prop(_)), "{own}");
        let saved = stored.into_nbt().unwrap();
        for (key, value) in nbt.iter() {
            assert_eq!(saved.get(key), Some(value), "{own}");
        }
    }
}

#[test]
#[ignore = "release-mode heap and tick benchmark"]
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn display_benchmark() {
    use entity_chunks::tests::{benchmark_phase, heap_bytes};
    const EACH: usize = 1000;
    crate::memory::configure_allocator();
    eprintln!(
        "a display takes {} B in the pool",
        size_of::<crate::entity::prop::Prop>()
    );
    let cases = [
        ("block_display", "{block_state:\"minecraft:stone\"}"),
        (
            "block_display",
            "{block_state:\"minecraft:stone\",transformation:{left_rotation:[0f,0f,0f,1f],right_rotation:[0f,0f,0f,1f],scale:[2f,2f,2f],translation:[0f,1f,0f]}}",
        ),
        ("item_display", "{item:{id:\"minecraft:diamond\",count:1}}"),
        ("text_display", "{text:\"Welcome\"}"),
        ("interaction", "{}"),
        ("marker", "{}"),
    ];
    for (kind, nbt) in cases {
        let mut game = Replay::new().game;
        let empty = benchmark_phase(&mut game, |_, _| {});
        // The IO thread frees what it loaded in its own time.
        std::thread::sleep(std::time::Duration::from_secs(1));
        let before = heap_bytes();
        for i in 0..EACH {
            let at = [
                (i % 32) as f64 * 0.5 + 0.25,
                80.0,
                (i / 32) as f64 * 0.5 + 0.25,
            ];
            game.summon(&format!("minecraft:{kind}"), at, probe_tag(nbt))
                .unwrap();
        }
        let bytes = heap_bytes() as f64 - before as f64;
        let resting = benchmark_phase(&mut game, |_, _| {});
        eprintln!(
            "{kind} {nbt}: {:.1} B each, {:.0} ns/tick for {EACH}, {:.0} with none",
            bytes / EACH as f64,
            resting.0,
            empty.0,
        );
    }
}
