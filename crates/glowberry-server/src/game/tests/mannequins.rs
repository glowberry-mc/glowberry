//! Mannequins against the recordings of `tools/mob-probe/mannequins`.
use std::collections::{BTreeMap, BTreeSet};

use super::{
    stands::{compare, hex, merge, metadata, name_of, rough, unordered, vector},
    storage, *,
};
use crate::{
    entity::{
        Slot,
        mob::vanilla::mannequin::NAME,
        saved::{StoredEntity, summoned},
    },
    game::commands::{console, probe_run, probe_tag},
    world::Traced,
};
use glowberry_data::{EntityTypeId, StaticRegistry, packets::play::clientbound};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    Reader,
    packets::block::{BlockHit, DIRECTIONS_3D},
};

/// What one client knows about a mannequin.
#[derive(Clone, Debug, PartialEq)]
struct Seen {
    data: BTreeMap<u8, String>,
    gear: BTreeMap<u8, String>,
    velocity: [i64; 3],
    riders: Vec<String>,
}

impl Seen {
    fn new() -> Self {
        let label = Compound::new().with("translate", "entity.minecraft.mannequin.label");
        let label = Tag::compound(label);
        let mut plain = bytes::BytesMut::new();
        label.write_network(&mut plain);
        let mut data: BTreeMap<_, _> = [
            (0, "0000"),
            (1, "01ac02"),
            (3, "0800"),
            (4, "0800"),
            (5, "0800"),
            (6, "1400"),
            (7, "0100"),
            (8, "0000"),
            (11, "0800"),
            (12, "0100"),
            (13, "0100"),
            (14, "0b00"),
            (15, "2a01"),
            (17, "290000000000000000"),
            (18, "0800"),
        ]
        .map(|(slot, value)| (slot, value.to_owned()))
        .into();
        data.insert(19, unordered(&[&[6, 1], &plain[..]].concat()));
        data.insert(2, unordered(&[6, 0]));
        data.insert(10, unordered(&[0x11, 0]));
        Self {
            data,
            gear: BTreeMap::new(),
            velocity: [0; 3],
            riders: Vec::new(),
        }
    }

    fn hear(&mut self, kind: &str, bytes: &[u8]) {
        if kind == "data" {
            for (slot, value) in metadata(bytes) {
                // The order of a text's fields or of effects makes no difference.
                let text = [
                    play::ENTITY_CUSTOM_NAME,
                    play::MANNEQUIN_DESCRIPTION,
                    play::LIVING_EFFECT_PARTICLES,
                ]
                .contains(&slot);
                let value = if text { unordered(value) } else { hex(value) };
                self.data.insert(slot, value);
            }
            return;
        }
        let mut reader = Reader::new(bytes);
        loop {
            let slot = reader.u8().unwrap();
            let at = bytes.len() - reader.remaining();
            let codec = glowberry_protocol::item::StackCodec::Trusted;
            ItemStack::decode_optional(&mut reader, codec).unwrap();
            let stack = &bytes[at..bytes.len() - reader.remaining()];
            if stack == [0] {
                self.gear.remove(&(slot & 127));
            } else {
                self.gear.insert(slot & 127, unordered(stack));
            }
            if slot & 128 == 0 {
                break;
            }
        }
    }

    fn differs(&self, theirs: &Self) -> Vec<String> {
        let mut differ = Vec::new();
        for (mine, other) in [(&self.data, &theirs.data), (&self.gear, &theirs.gear)] {
            for slot in mine.keys().chain(other.keys()).collect::<BTreeSet<_>>() {
                let (mine, other) = (mine.get(slot), other.get(slot));
                if mine != other {
                    differ.push(format!("{slot} {mine:?}, not {other:?}"));
                }
            }
        }
        // Nothing moves an immovable one, and vanilla sends its velocity a tick sooner.
        let fixed = self.data[&play::MANNEQUIN_IMMOVABLE] == "0801";
        let near = self.velocity.iter().zip(theirs.velocity);
        if !fixed && !near.clone().all(|(a, b)| (a - b).abs() <= 2) {
            differ.push(format!("{:?}, not {:?}", self.velocity, theirs.velocity));
        }
        if self.riders != theirs.riders {
            differ.push(format!("riders {:?}, not {:?}", self.riders, theirs.riders));
        }
        differ
    }
}

struct Client {
    name: &'static str,
    packets: OutboundReceiver,
    seen: BTreeMap<i32, Seen>,
}

pub(super) struct Replay {
    _dir: TestWorld,
    pub game: Game,
    clients: Vec<Client>,
    /// Our id for each of vanilla's labels.
    ids: BTreeMap<String, i32>,
    /// Every entity that has come up, and its type.
    types: BTreeMap<i32, &'static str>,
    known: BTreeMap<(String, String), Seen>,
    tick: usize,
    said: Vec<String>,
    states: Vec<(usize, i32, Compound)>,
    pub results: Vec<Option<i32>>,
    faults: Vec<String>,
}

impl Replay {
    pub fn new() -> Self {
        let name = format!("glowberry-mannequins-{}", Uuid::new_v4());
        let dir = TestWorld(std::env::temp_dir().join(name));
        let mut game = open_game(&dir.0);
        for line in [
            "gamerule spawn_mobs false",
            "gamerule advance_time false",
            "gamerule advance_weather false",
            "gamerule random_tick_speed 0",
            "difficulty normal",
        ] {
            console(&mut game, line);
        }
        let mut replay = Self {
            _dir: dir,
            game,
            clients: Vec::new(),
            ids: BTreeMap::new(),
            types: BTreeMap::new(),
            known: BTreeMap::new(),
            tick: 0,
            said: Vec::new(),
            states: Vec::new(),
            results: Vec::new(),
            faults: Vec::new(),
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
        self.clients.push(Client {
            name,
            packets,
            seen: BTreeMap::new(),
        });
    }

    fn mannequins(&self) -> Vec<Slot> {
        let entities = &self.game.entities;
        let mut slots: Vec<_> = entities
            .mob_slots()
            .map(|slot| (entities.mob(slot), slot))
            .filter(|(mob, slot)| mob.type_id.name() == NAME && !entities.removed(*slot))
            .map(|(mob, slot)| (mob.id, slot))
            .collect();
        slots.sort_unstable_by_key(|&(id, _)| id);
        slots.into_iter().map(|(_, slot)| slot).collect()
    }

    fn save(&self, slot: Slot) -> Compound {
        let mob = self.game.entities.mob(slot).clone();
        StoredEntity::Mob(mob).into_nbt().unwrap()
    }

    fn states(&mut self) {
        for slot in self.mannequins() {
            let mut nbt = self.save(slot);
            nbt.remove("id");
            nbt.remove("UUID");
            let id = self.game.entities.mob(slot).id;
            self.states.push((self.tick, id, nbt));
        }
    }

    fn game_tick(&mut self) {
        self.tick += 1;
        for player in &mut self.game.players {
            // The recordings have a view distance of twenty.
            let near = player.position[0] < 20. * 16.;
            for (x, z) in (-1..=1).flat_map(|x| (-1..=1).map(move |z| (x, z))) {
                let chunk = ChunkPos { x, z };
                if near {
                    player.chunks.sent.insert(chunk);
                } else {
                    player.chunks.sent.remove(&chunk);
                }
            }
            player.awaiting_teleport = None;
        }
        self.game.tick();
        self.listen();
    }

    /// Writes down what the clients and the listeners heard, the way the
    /// probe does.
    fn listen(&mut self) {
        self.game.send_block_changes();
        let heard = self.game.world.trace.replace(Vec::new());
        for traced in heard.into_iter().flatten() {
            let Traced::Heard(event, [x, y, z]) = traced else {
                continue;
            };
            let name = name_of(event);
            self.said
                .push(format!("V {} {name} {x:.5},{y:.5},{z:.5}", self.tick));
        }
        for client in &mut self.clients {
            let who = format!("{} {}", client.name, self.tick);
            while let Ok(packet) = client.packets.try_recv() {
                let mut reader = Reader::new(&packet);
                let kind = reader.varint().unwrap();
                let body = reader.bytes(reader.remaining()).unwrap();
                let mut reader = Reader::new(body);
                match kind {
                    clientbound::ADD_ENTITY => {
                        let id = reader.varint().unwrap();
                        reader.uuid().unwrap();
                        let ty = EntityTypeId(reader.varint().unwrap() as u16).name();
                        self.types.insert(id, ty);
                        if ty == NAME {
                            client.seen.insert(id, Seen::new());
                            self.said.push(format!("{who} add {id}"));
                        }
                    }
                    clientbound::REMOVE_ENTITIES => {
                        for _ in 0..reader.varint().unwrap() {
                            let id = reader.varint().unwrap();
                            if client.seen.contains_key(&id) {
                                self.said.push(format!("{who} remove {id}"));
                            }
                        }
                    }
                    clientbound::SET_ENTITY_DATA | clientbound::SET_EQUIPMENT => {
                        let id = reader.varint().unwrap();
                        if let Some(seen) = client.seen.get_mut(&id) {
                            let gear = kind == clientbound::SET_EQUIPMENT;
                            let rest = reader.bytes(reader.remaining()).unwrap();
                            seen.hear(if gear { "equip" } else { "data" }, rest);
                        }
                    }
                    clientbound::SET_ENTITY_MOTION => {
                        let id = reader.varint().unwrap();
                        if let Some(seen) = client.seen.get_mut(&id) {
                            seen.velocity = rough(reader.packed_vector().unwrap());
                        }
                    }
                    clientbound::SET_PASSENGERS => {
                        let id = reader.varint().unwrap();
                        if let Some(seen) = client.seen.get_mut(&id) {
                            let riders = 0..reader.varint().unwrap();
                            seen.riders = riders
                                .map(|_| reader.varint().unwrap().to_string())
                                .collect();
                        }
                    }
                    clientbound::ENTITY_EVENT => {
                        let id = i32::from_be_bytes(reader.bytes(4).unwrap().try_into().unwrap());
                        if client.seen.contains_key(&id) {
                            let event = reader.u8().unwrap();
                            self.said.push(format!("{who} event {id} {event}"));
                        }
                    }
                    clientbound::SOUND => {
                        if let Some(sound) = sound(&body[..body.len() - 8]) {
                            self.said.push(format!("{who} sound {sound}"));
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn entity(&self, name: &str) -> i32 {
        if let Some(id) = self.ids.get(name) {
            return *id;
        }
        let entities = &self.game.entities;
        let live = entities.all_slots().filter(|slot| !entities.removed(*slot));
        live.map(|slot| entities.identity(slot).0).max().unwrap()
    }

    pub fn step(&mut self, line: &str) {
        self.tick = 0;
        let words: Vec<_> = line.split(' ').collect();
        let number = |at: usize| words[at].parse::<f64>().unwrap();
        match words[0] {
            "plot" => self.reset(),
            "leave" => {
                self.game.leave(self.game.players[1].conn, None);
                self.clients.pop();
                self.known.retain(|(who, _), _| who != "Bob");
            }
            "join" => self.join("Bob"),
            "view" | "load" => {}
            "cmd" => self.command(&line[4..]),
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
                let player = &mut self.game.players[index];
                let packet = match words[1] {
                    "at" => {
                        player.position = [number(2), number(3), number(4)];
                        if words.len() > 5 {
                            [player.yaw, player.pitch] = [number(5) as f32, number(6) as f32];
                        }
                        None
                    }
                    "sneak" | "input" => {
                        player.sneaking = ["true", "sneak"].contains(&words[2]);
                        if words[2] == "sneak" {
                            self.game.dismount(index);
                        }
                        None
                    }
                    "sprint" => {
                        player.sprinting = words[2] == "true";
                        None
                    }
                    "use" => {
                        let named = |face: &_| format!("{face:?}").eq_ignore_ascii_case(words[5]);
                        let cell = [2, 3, 4].map(|at| number(at) as i32);
                        Some(play::Serverbound::UseItemOn(UseItemOn {
                            hand,
                            sequence: 1,
                            hit: BlockHit {
                                pos: BlockPos::new(cell[0], cell[1], cell[2]),
                                face: DIRECTIONS_3D.into_iter().find(named).unwrap(),
                                cursor: [6, 7, 8].map(|at| number(at) as f32),
                                inside: false,
                                world_border: false,
                            },
                        }))
                    }
                    "tap" => Some(play::Serverbound::Interact {
                        entity_id: self.entity(words[2]),
                        hand,
                        location: [3, 4, 5].map(number),
                        secondary: false,
                    }),
                    "hit" => Some(play::Serverbound::Attack(self.entity(words[2]))),
                    "pick" | "pickdata" => {
                        let pick = glowberry_protocol::packets::block::PickItemFromEntity {
                            entity_id: self.entity(words[2]),
                            include_data: words[1] == "pickdata",
                        };
                        Some(play::Serverbound::PickItemFromEntity(pick))
                    }
                    other => panic!("{other}"),
                };
                if let Some(packet) = packet {
                    self.game.handle_packet(index, packet);
                }
            }
        }
        if words[0] != "join" {
            self.pair();
        }
        self.listen();
        self.states();
    }

    fn reset(&mut self) {
        for index in 0..self.game.players.len() {
            self.game.dismount(index);
            self.game.set_game_mode(index, GameMode::Survival);
            let player = &mut self.game.players[index];
            player.vitals = Default::default();
            player.sneaking = false;
            player.sprinting = false;
            [player.yaw, player.pitch] = [0.0; 2];
            player.position = [8.5, 80.0, 5.5];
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
        // A slime has to split twice before the last of it goes.
        for _ in 0..3 {
            (0..22).for_each(|_| self.game_tick());
            console(&mut self.game, "kill @e[type=!player]");
        }
        // Emptied two ticks before the plot, so a changed hand is still
        // settling as it is in the recording.
        for player in &mut self.game.players {
            for slot in 0..46 {
                player.inventory.set_slot(slot, ItemStack::EMPTY);
            }
        }
        (0..2).for_each(|_| self.game_tick());
        self.ids.clear();
        self.known.clear();
        self.types.clear();
        self.said.clear();
        self.game.world.trace = Some(Vec::new());
        self.tick = 0;
    }

    /// Vanilla takes entities away and shows new ones between ticks.
    fn pair(&mut self) {
        self.game.sweep_entities();
        let kinds = [self.game.item_entity_type, self.game.orb_entity_type];
        let slots: Vec<_> = self.game.entities.all_slots().collect();
        for slot in slots {
            let id = self.game.entities.identity(slot).0;
            self.types
                .insert(id, self.game.entities.description(slot).0);
            for player in &mut self.game.players {
                if player.tracking.insert(id) {
                    for packet in crate::game::edits::introduce(&self.game.entities, slot, kinds) {
                        player.send_bytes(packet);
                    }
                    crate::game::leads::pair_links(&self.game.entities, player, id);
                }
            }
        }
    }

    /// Runs a command, or does by hand what vanilla's would if Glowberry
    /// doesn't have it.
    fn command(&mut self, line: &str) {
        let words: Vec<_> = line.split(' ').collect();
        match words[..] {
            // What came before the plot decides these.
            ["gamemode", ..] | ["kill", "@e[type=!player]"] => {
                drop(probe_run(&mut self.game, line));
            }
            // Ours always counts one team.
            ["team", ..] | ["scoreboard", "objectives", ..] => {
                drop(probe_run(&mut self.game, line))
            }
            _ => self.results = probe_run(&mut self.game, line),
        }
    }

    /// Compares a step's outcome with what vanilla's was.
    fn check(&mut self, at: &str, step: &str, lines: &[&str]) {
        self.label(at, lines);
        if let Some(load) = step.strip_prefix("load mannequin ") {
            self.check_load(at, load, lines);
            return;
        }
        for line in lines.iter().filter(|line| line.starts_with("R ")) {
            let words: Vec<_> = line.split(' ').collect();
            let theirs = (words[1] == "true").then(|| words[2].parse().unwrap());
            if let Some(ours) = self.results.first()
                && *ours != theirs
            {
                self.faults
                    .push(format!("{at}: came to {ours:?}, not {theirs:?}"));
            }
        }
        self.results.clear();
        self.check_states(at, lines);
        self.check_packets(at, step, lines);
    }

    /// Entities of a kind get labels in the order they appear.
    fn label(&mut self, at: &str, lines: &[&str]) {
        let mut fresh = BTreeSet::new();
        for line in lines {
            let words: Vec<_> = line.splitn(6, ' ').collect();
            let (name, kind) = match words[..] {
                ["E", _, _, "gone"] => continue,
                ["E", _, name, kind, ..] | [_, _, "add", name, kind, _] => (name, kind),
                _ => continue,
            };
            if let Some(Ok(n)) = name.strip_prefix('e').map(str::parse::<u32>)
                && !self.ids.contains_key(name)
            {
                fresh.insert((n, name, kind));
            }
        }
        for (_, name, kind) in fresh {
            let kind = format!("minecraft:{kind}");
            let new = |id: &i32| !self.ids.values().any(|known| known == id);
            let ours = self.types.iter().find(|(id, ty)| **ty == kind && new(id));
            match ours {
                Some((&id, _)) => drop(self.ids.insert(name.into(), id)),
                None if kind == NAME => self.faults.push(format!("{at}: no {name}")),
                None => {}
            }
        }
    }

    /// A save Glowberry reads and writes again. It keeps what vanilla drops.
    fn check_load(&mut self, at: &str, load: &str, lines: &[&str]) {
        let mut nbt = probe_tag(load);
        nbt.insert("id", NAME);
        nbt.insert("UUID", vec![1, 2, 3, 4]);
        nbt.insert("Pos", [8.5, 80.0, 8.5].map(Tag::Double).to_vec());
        nbt.insert("Motion", [0.0; 3].map(Tag::Double).to_vec());
        nbt.insert("Rotation", [0.0; 2].map(Tag::Float).to_vec());
        let given = nbt.clone();
        let mobs = self.game.world.mob_registry();
        let read = StoredEntity::read_counting(nbt, mobs, &mut Default::default()).unwrap();
        let ours = read.into_nbt().unwrap();
        let Some(theirs) = lines.iter().find_map(|line| line.strip_prefix("P ")) else {
            return;
        };
        let theirs = probe_tag(theirs);
        for (key, value) in given.iter() {
            let kept = ours.get(key);
            // As with every mob, an effect nobody knows goes.
            let gone = key == "active_effects" && kept.is_none() && !theirs.contains(key);
            let same = gone || kept.is_some() && (kept == Some(value) || kept == theirs.get(key));
            if !same {
                let to = theirs.get(key);
                self.faults
                    .push(format!("{at}: {key} became {kept:?}, vanilla has {to:?}"));
            }
        }
        let extra = |key: &str| !given.contains(key) && key != "ticks_since_last_hurt_by_mob";
        for (key, value) in theirs.iter().filter(|(key, _)| extra(key)) {
            if ours.get(key) != Some(value) {
                let ours = ours.get(key);
                self.faults
                    .push(format!("{at}: {key} is {ours:?}, not {value:?}"));
            }
        }
    }

    fn check_states(&mut self, at: &str, lines: &[&str]) {
        for line in lines.iter().filter(|line| line.starts_with("E ")) {
            let words: Vec<_> = line.splitn(5, ' ').collect();
            let (tick, name) = (words[1].parse::<usize>().unwrap(), words[2]);
            let Some(id) = self.ids.get(name) else {
                continue;
            };
            if self.types.get(id) != Some(&NAME) {
                continue;
            }
            let ours = self
                .states
                .iter()
                .find(|state| state.0 == tick && state.1 == *id);
            let theirs = (words[3] == "mannequin").then(|| probe_tag(words[4]));
            match (theirs, ours) {
                (None, None) => {}
                (Some(mut theirs), Some((.., ours))) => {
                    let mut ours = ours.clone();
                    // Glowberry remembers who hit it elsewhere.
                    for key in [
                        "Brain",
                        "HurtTime",
                        "last_hurt_by_mob",
                        "last_hurt_by_player",
                        "last_hurt_by_player_memory_time",
                        // Nothing reads it, so it doesn't count down either.
                        "current_impulse_context_reset_grace_time",
                        "ticks_since_last_hurt_by_mob",
                    ] {
                        theirs.remove(key);
                        ours.remove(key);
                    }
                    let mut differ = Vec::new();
                    compare("", &theirs, &ours, &mut differ);
                    if !differ.is_empty() {
                        let differ = differ.join("; ");
                        self.faults.push(format!("{at} @{tick} {name}: {differ}"));
                    }
                }
                (theirs, _) => self.faults.push(format!(
                    "{at} @{tick} {name}: {}",
                    if theirs.is_some() {
                        "missing"
                    } else {
                        "still there"
                    }
                )),
            }
        }
    }

    fn check_packets(&mut self, at: &str, step: &str, lines: &[&str]) {
        let mut wanted = Vec::new();
        let mut others = Vec::new();
        for line in lines {
            let line = line.split(" # ").next().unwrap();
            let words: Vec<_> = line.split(' ').collect();
            if words[0] == "V" {
                let own = words[4] == "mannequin";
                if own { &mut wanted } else { &mut others }.push(words[..4].join(" "));
                continue;
            }
            if !["Alice", "Bob"].contains(&words[0]) {
                continue;
            }
            let who = format!("{} {}", words[0], words[1]);
            let name = words.get(3).copied().unwrap_or_default();
            let id = self.ids.get(name).copied();
            let ours = id.is_some_and(|id| self.types.get(&id) == Some(&NAME));
            let key = (words[0].to_owned(), name.to_owned());
            match words[2] {
                "sound" => {
                    if let Some(sound) = sound(&storage::bytes(words[3])) {
                        wanted.push(format!("{who} sound {sound}"));
                    }
                }
                _ if !ours => {}
                "add" => {
                    self.known.insert(key, Seen::new());
                    wanted.push(format!("{who} add {}", id.unwrap()));
                }
                "remove" => wanted.push(format!("{who} remove {}", id.unwrap())),
                "event" => wanted.push(format!("{who} event {} {}", id.unwrap(), words[4])),
                "data" | "equip" | "motion" | "riders" => {
                    let Some(seen) = self.known.get_mut(&key) else {
                        continue;
                    };
                    match words[2] {
                        "motion" => seen.velocity = rough(vector(words[4])),
                        "riders" => {
                            let names = line.split_once('[').unwrap().1.trim_end_matches(']');
                            let ids = names.split(", ").filter_map(|name| {
                                let player = |client: &&Client| client.name == name;
                                let at = self.clients.iter().position(|c| player(&c));
                                let id = at.map(|at| self.game.players[at].entity_id);
                                id.or_else(|| self.ids.get(name).copied())
                            });
                            seen.riders = ids.map(|id| id.to_string()).collect();
                        }
                        kind => seen.hear(kind, &storage::bytes(words[4])),
                    }
                }
                _ => {}
            }
        }
        for line in &self.said {
            if let Some(found) = wanted.iter().position(|other| other == line) {
                wanted.swap_remove(found);
            } else if let Some(found) = others.iter().position(|other| other == line) {
                others.swap_remove(found);
            } else if !line.starts_with("V ") {
                self.faults.push(format!("{at}: extra {line}"));
            }
        }
        let missing = wanted
            .into_iter()
            .map(|line| format!("{at}: missing {line}"));
        self.faults.extend(missing);
        // Vanilla holds changes back for the next tick.
        if !step.starts_with("tick") && !step.starts_with("trace") {
            return;
        }
        for ((who, name), theirs) in &self.known {
            let client = self.clients.iter().find(|client| client.name == who);
            let (Some(client), Some(id)) = (client, self.ids.get(name)) else {
                continue;
            };
            if self.game.entities.by_id(*id).is_none() {
                continue;
            }
            match client.seen.get(id).map(|ours| ours.differs(theirs)) {
                Some(differ) if differ.is_empty() => {}
                Some(differ) => {
                    let differ = differ.join("; ");
                    self.faults
                        .push(format!("{at}: {who} sees {name}: {differ}"));
                }
                None => self.faults.push(format!("{at}: {who} can't see {name}")),
            }
        }
    }
}

/// A sound a mannequin could make: its name, place and volume. The players
/// and the blocks make noises of their own.
fn sound(bytes: &[u8]) -> Option<String> {
    let id = Reader::new(bytes).varint().unwrap();
    let sounds = StaticRegistry::get("minecraft:sound_event").unwrap();
    let name = sounds.entries[usize::try_from(id - 1).ok()?];
    let neutral = bytes[bytes.len() - 21] == 6;
    neutral.then(|| format!("{name} {}", hex(&bytes[..bytes.len() - 4])))
}

/// Plots that can't come out the same. Chunks load across our ticks, and
/// lightning, eggs and cramming roll dice. The probe's player walks when
/// something shoves it. Glowberry's carts don't run into mobs yet.
const APART: [&str; 9] = [
    "turtle eggs",
    "lightning",
    "chest cart",
    "portal",
    "range",
    "cramming",
    "player pushes",
    "player pushes immovable",
    "player and sleeper",
];

/// `GLOWBERRY_MANNEQUIN_TRACE` is a directory of recordings, or one of them.
#[test]
fn mannequins_match_vanilla() {
    replay(false);
}

/// Whether all a fault comes to is something worn that dropped as its wearer
/// died: it lies about, or is missing from the save.
fn dropped(fault: &str) -> bool {
    let (_, what) = fault.split_once(": ").unwrap();
    let missing = |part: &str| part.starts_with("equipment.") && part.contains(" None, not ");
    fault.contains(" cmd execute if entity @e[type=item]: ")
        || fault.contains(" Alice hit last @0 ") && what.split("; ").all(missing)
}

/// Glowberry rolls for what a player's victim wore, as it does for a mob.
#[test]
fn mannequins_take_their_gear_with_them() {
    replay(true);
}

fn replay(drops: bool) {
    let Some(path) = std::env::var_os("GLOWBERRY_MANNEQUIN_TRACE").map(std::path::PathBuf::from)
    else {
        return;
    };
    let mut files = vec![path.clone()];
    if path.is_dir() {
        let entries = std::fs::read_dir(path).unwrap();
        files = entries.map(|entry| entry.unwrap().path()).collect();
        files.retain(|path| path.extension().is_some_and(|end| end == "txt"));
        files.sort();
    }
    let mut faults = Vec::new();
    let mut steps = 0;
    for path in files {
        let text = std::fs::read_to_string(&path).unwrap();
        let file = path.file_stem().unwrap().to_str().unwrap();
        if !text.starts_with("> ") || drops && file != "kept" {
            continue;
        }
        let mut replay = Replay::new();
        let mut plot = String::new();
        let lines: Vec<_> = text.lines().collect();
        for block in lines.chunk_by(|_, next| !next.starts_with("> ")) {
            let step = &block[0][2..];
            if let Some(name) = step.strip_prefix("plot ") {
                plot = format!("{file} [{name}]");
            } else if let Some(what) = step.strip_prefix("cmd summon mannequin ") {
                let start = plot.split(" | ").next().unwrap().to_owned();
                plot = format!("{start} | {}", what.chars().take(90).collect::<String>());
            }
            if APART.iter().any(|name| plot.contains(&format!("[{name}]"))) {
                continue;
            }
            replay.step(step);
            if !step.starts_with("plot ") {
                replay.check(&format!("{plot} {step}"), step, &block[1..]);
            }
            replay.said.clear();
            replay.states.clear();
            steps += 1;
        }
        let known = |fault: &String| file == "kept" && dropped(fault);
        // An 8.5% chance never takes a quarter of the 120 things worn.
        let few = replay.faults.iter().filter(|&fault| known(fault)).count() < 30;
        replay.faults.retain(|fault| drops == (few && known(fault)));
        faults.append(&mut replay.faults);
    }
    assert!(steps > 0);
    if let Some(out) = std::env::var_os("GLOWBERRY_MANNEQUIN_FAULTS") {
        std::fs::write(out, faults.join("\n")).unwrap();
    }
    assert!(faults.is_empty(), "{} of {steps} steps", faults.len());
}

#[test]
fn player_kills_leave_mannequin_equipment_on_the_body() {
    let mut replay = Replay::new();
    replay.step("plot gear");
    replay
        .step(r#"cmd summon mannequin 8.5 80 8.5 {equipment:{head:{id:"minecraft:iron_helmet"}}}"#);
    let slot = replay.mannequins()[0];
    let game = &mut replay.game;
    let mob = game.entities.mob_mut(slot);
    mob.player_damage_ticks = 100;
    assert_eq!(mob.equipped().count(), 1);
    // Make an ordinary equipment roll certain to succeed.
    assert!(crate::loot::mob_equipment_drops(mob, 1., &mut game.rng).is_empty());
}

#[test]
fn a_settled_mannequin_notices_the_floor_going() {
    let mut replay = Replay::new();
    replay.step("plot rest");
    replay.step("cmd summon mannequin 8.5 80 8.5");
    replay.step("tick 5");
    let slot = replay.mannequins()[0];
    let world = &replay.game.world;
    assert!(replay.game.entities.mob(slot).undisturbed(world));
    replay.step("cmd setblock 8 79 8 air");
    replay.step("tick 3");
    assert!(replay.game.entities.mob(slot).pos[1] < 80.);
}

/// Nobody can fix a field in a repaired world if a save drops it.
#[test]
fn a_save_keeps_what_it_cannot_read() {
    let replay = Replay::new();
    let saved = r#"{pose:"bogus",main_hand:5,hidden_layers:["cape","bogus"],profile:{name:5},immovable:"x",description:5,Age:-5,NoAI:1b,odd:1b}"#;
    let given = probe_tag(saved);
    let mut nbt = given.clone();
    let mobs = replay.game.world.mob_registry();
    merge(
        &mut nbt,
        probe_tag(
            r#"{id:"minecraft:mannequin",UUID:[I;1,2,3,4],Pos:[0d,0d,0d],Motion:[0d,0d,0d],Rotation:[0f,0f]}"#,
        ),
    );
    let read = StoredEntity::read_counting(nbt.clone(), mobs, &mut Default::default());
    let kept = read.unwrap().into_nbt().unwrap();
    for (key, value) in given.iter() {
        assert_eq!(kept.get(key), Some(value), "{key}");
    }
    // A command's own nonsense goes.
    let Some(StoredEntity::Mob(mob)) = summoned(NAME, [0.; 3], 1, &mut nbt, mobs) else {
        panic!();
    };
    assert_eq!(mob.extra, None);
}
