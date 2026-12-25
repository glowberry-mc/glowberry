//! Cushions, paintings and item frames against the recordings of
//! `tools/mob-probe/decor`.
use std::collections::{BTreeMap, BTreeSet};

use super::{
    stands::{compare, hex, name_of, unordered, vector, wire},
    storage, *,
};
use crate::{
    entity::{self, ITEMS, PAINTINGS, Slot, painting::Variant, saved::StoredEntity},
    game::commands::{console, probe_run, probe_tag},
    world::Traced,
};
use glowberry_data::{EntityTypeId, StaticRegistry, packets::play::clientbound};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    Reader,
    packets::block::{BlockHit, DIRECTIONS_3D},
};

const KINDS: [&str; 4] = ["cushion", "painting", "item_frame", "glow_item_frame"];
const EVENTS: [&str; 6] = [
    "entity_die",
    "entity_place",
    "entity_dismount",
    "block_change",
    "projectile_land",
    "explode",
];
/// Glowberry has neither of these yet.
const MISSING: [&str; 2] = ["cmd summon dragon_fireball", "cmd summon shulker_bullet"];
/// Commands whose results are another matter: the console clears up with some
/// and the rest are about mobs that stand in for shooters.
const UNCOUNTED: [&str; 9] = [
    "cmd kill",
    "cmd setblock",
    "cmd fill",
    "cmd effect",
    "cmd gamemode",
    "cmd summon pig",
    "cmd summon item",
    "cmd summon leash_knot",
    "cmd team",
];
/// Sounds worth hearing, and whether their pitch is drawn.
const SOUNDS: [(&str, bool); 8] = [
    ("entity.cushion.", false),
    ("entity.painting.", false),
    ("item_frame.", false),
    ("player.attack.nodamage", false),
    ("arrow.hit", true),
    ("trident.hit", false),
    ("crossbow.hit", true),
    ("generic.burn", true),
];

fn short(kind: &str) -> &str {
    kind.strip_prefix("minecraft:").unwrap_or(kind)
}

/// Each value in a metadata packet by its slot. Items hold their components
/// in any order.
fn values(bytes: &[u8]) -> BTreeMap<u8, String> {
    let mut reader = Reader::new(bytes);
    let mut out = BTreeMap::new();
    loop {
        let slot = reader.u8().unwrap();
        if slot == 255 {
            return out;
        }
        let kind = reader.varint().unwrap();
        let at = bytes.len() - reader.remaining();
        match kind {
            0 | 8 => drop(reader.u8().unwrap()),
            1 | 12 | 34 | 43 => drop(reader.varint().unwrap()),
            6 => {
                if reader.bool().unwrap() {
                    let mut left = &bytes[bytes.len() - reader.remaining()..];
                    let before = left.len();
                    let limits = glowberry_nbt::Limits::unlimited();
                    glowberry_nbt::read_network_slice(&mut left, limits).unwrap();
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
            other => panic!("serialiser {other} in {}", hex(bytes)),
        }
        out.insert(
            slot,
            unordered(&bytes[at..bytes.len() - reader.remaining()]),
        );
    }
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len() / 2)
        .map(|i| u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).unwrap())
        .collect()
}

/// What a client would show without being told.
fn plain(kind: &str) -> BTreeMap<u8, String> {
    let mut plain = BTreeMap::from([
        (0, "00"),
        (1, unordered(&unhex("ac02")).leak() as &str),
        (2, "00"),
        (3, "00"),
    ]);
    match kind {
        "cushion" => drop(plain.insert(8, "00")),
        "painting" => plain.extend([(8, "03"), (9, "01")]),
        _ => plain.extend([(8, "03"), (9, "00"), (10, "00")]),
    }
    plain
        .into_iter()
        .map(|(slot, value)| (slot, value.to_owned()))
        .collect()
}

fn sound(bytes: &[u8]) -> Option<String> {
    let mut reader = Reader::new(bytes);
    let id = reader.varint().unwrap();
    let sounds = StaticRegistry::get("minecraft:sound_event")
        .unwrap()
        .entries;
    let name = sounds.get(usize::try_from(id).ok()?.checked_sub(1)?)?;
    let (_, drawn) = SOUNDS.iter().find(|(part, _)| name.contains(part))?;
    let rest = &bytes[bytes.len() - reader.remaining()..];
    // Volume then pitch, before the seed vanilla draws.
    let keep = if *drawn { 17 } else { 21 };
    Some(format!("{name} {}", hex(&rest[..keep])))
}

/// A burst of particles, its place rounded off.
fn tufts(bytes: &[u8]) -> String {
    let at = [5, 13, 21].map(|i| f64::from_be_bytes(bytes[i..i + 8].try_into().unwrap()));
    format!("{at:.4?} {}{}", hex(&bytes[29..]), hex(&bytes[..5]))
}

/// Everything one side did in a step.
#[derive(Default)]
struct Seen {
    lines: BTreeMap<String, usize>,
    events: Vec<(usize, String, [f64; 3])>,
}

impl Seen {
    fn note(&mut self, line: String) {
        *self.lines.entry(line).or_default() += 1;
    }
}

struct Client {
    name: &'static str,
    packets: OutboundReceiver,
}

type Shown = BTreeMap<(String, i32), BTreeMap<u8, String>>;

/// What we show, since which tick and where in the script.
type Unsettled = (BTreeMap<u8, String>, usize, String);

struct Replay {
    _dir: TestWorld,
    game: Game,
    clients: Vec<Client>,
    /// Ours for each of vanilla's labels.
    ids: BTreeMap<String, i32>,
    kinds: BTreeMap<i32, &'static str>,
    /// What each client has been told of each entity, by us and by vanilla.
    shown: [Shown; 2],
    /// Where they differ, what ours was, the tick it began and the step.
    unsettled: BTreeMap<(String, i32), Unsettled>,
    tick: usize,
    seen: Seen,
    /// Items that came into view. Some are gone again by the end of a step.
    dropped: Vec<(i32, String)>,
    results: Option<Vec<Option<i32>>>,
    odd: Compound,
    found: Option<Option<Compound>>,
    faults: Vec<String>,
    leaving: Vec<usize>,
    /// While something Glowberry lacks is in the plot.
    absent: bool,
    /// Vanilla's labels for what this doesn't follow.
    strangers: BTreeSet<String>,
    joined: bool,
}

impl Replay {
    fn new() -> Self {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-decor-{}", Uuid::new_v4())));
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
            ids: BTreeMap::new(),
            kinds: BTreeMap::new(),
            shown: Default::default(),
            unsettled: BTreeMap::new(),
            tick: 0,
            seen: Seen::default(),
            dropped: Vec::new(),
            results: None,
            odd: Compound::new(),
            found: None,
            faults: Vec::new(),
            leaving: Vec::new(),
            absent: false,
            strangers: BTreeSet::new(),
            joined: false,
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
        self.ids.insert(name.into(), player.entity_id);
        self.clients.push(Client { name, packets });
    }

    fn saved(&mut self, slot: Slot) -> Compound {
        let mut nbt = self
            .game
            .entities
            .snapshot_single(slot)
            .unwrap()
            .into_nbt()
            .unwrap();
        nbt.remove("id");
        nbt.remove("UUID");
        nbt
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
        // Nobody answers, and a long script on a busy machine takes a while.
        for player in &mut self.game.players {
            player.keep_alive_pending = None;
            player.keep_alive_sent = crate::host::Instant::now();
        }
        self.game.tick();
        self.listen();
    }

    fn called(&self, id: i32) -> String {
        let known = self.ids.iter().find(|(_, ours)| **ours == id);
        match (known, self.kinds.get(&id)) {
            (Some((name, _)), None) => name.clone(),
            (_, Some(kind)) => (*kind).into(),
            _ => "nothing".into(),
        }
    }

    fn listen(&mut self) {
        self.game.send_block_changes();
        for slot in self.game.entities.all_slots() {
            let (id, ..) = self.game.entities.identity(slot);
            self.kinds
                .insert(id, short(self.game.entities.description(slot).0));
        }
        let trace = self.game.world.trace.replace(Vec::new());
        for traced in trace.into_iter().flatten() {
            if let Traced::Heard(event, pos) = traced {
                self.seen
                    .events
                    .push((self.tick, name_of(event).into(), pos));
            }
        }
        for at in 0..self.clients.len() {
            while let Ok(packet) = self.clients[at].packets.try_recv() {
                self.packet(self.clients[at].name, &packet);
            }
        }
    }

    fn packet(&mut self, client: &str, packet: &[u8]) {
        let mut reader = Reader::new(packet);
        let kind = reader.varint().unwrap();
        let who = format!("{client} {}", self.tick);
        let rest = |reader: &Reader| packet[packet.len() - reader.remaining()..].to_vec();
        match kind {
            clientbound::ADD_ENTITY => {
                let id = reader.varint().unwrap();
                reader.uuid().unwrap();
                let ty = EntityTypeId(reader.varint().unwrap() as u16);
                let at = [0; 3].map(|_| reader.f64().unwrap());
                reader.packed_vector().unwrap();
                let [pitch, yaw, _] = [0; 3].map(|_| reader.u8().unwrap());
                let kind = short(ty.name());
                self.kinds.insert(id, kind);
                if KINDS.contains(&kind) {
                    let data = reader.varint().unwrap();
                    self.seen
                        .note(format!("{who} add {kind} {at:.4?} {yaw} {pitch} {data}"));
                    self.shown[0].insert((client.into(), id), plain(kind));
                } else if kind == "item" {
                    self.dropped
                        .push((id, format!("{who} add {kind} {at:.4?}")));
                }
            }
            clientbound::REMOVE_ENTITIES => {
                for _ in 0..reader.varint().unwrap() {
                    let id = reader.varint().unwrap();
                    if self.shown[0].remove(&(client.into(), id)).is_some() {
                        let name = self.called(id);
                        self.seen.note(format!("{who} remove {name}"));
                    }
                }
            }
            clientbound::SET_ENTITY_DATA => {
                let id = reader.varint().unwrap();
                if let Some(shown) = self.shown[0].get_mut(&(client.into(), id)) {
                    shown.extend(values(&rest(&reader)));
                }
            }
            clientbound::SET_PASSENGERS => {
                let vehicle = self.called(reader.varint().unwrap());
                let riders: Vec<_> = (0..reader.varint().unwrap())
                    .map(|_| self.called(reader.varint().unwrap()))
                    .collect();
                self.seen
                    .note(format!("{who} riders {vehicle} [{}]", riders.join(", ")));
            }
            clientbound::SOUND => {
                if let Some(sound) = sound(&rest(&reader)) {
                    self.seen.note(format!("{who} sound {sound}"));
                }
            }
            clientbound::LEVEL_PARTICLES => {
                self.seen
                    .note(format!("{who} particles {}", tufts(&rest(&reader))));
            }
            _ => {}
        }
    }

    fn entity(&self, name: &str) -> i32 {
        if let Some(id) = self.ids.get(name) {
            return *id;
        }
        if self.strangers.contains(name) {
            return -1;
        }
        let entities = &self.game.entities;
        entities
            .all_slots()
            .filter(|&slot| slot.pool() != ITEMS && !entities.removed(slot))
            .map(|slot| entities.identity(slot).0)
            .max()
            .unwrap_or(-1)
    }

    fn step(&mut self, line: &str) {
        self.tick = 0;
        self.results = None;
        self.found = None;
        let words: Vec<_> = line.split(' ').collect();
        let number = |at: usize| words[at].parse::<f64>().unwrap();
        match words[0] {
            "plot" => self.reset(),
            "watch" => {}
            "leave" => {
                let conn = self.game.players[1].conn;
                self.game.leave(conn, None);
                self.clients.pop();
                self.shown.iter_mut().for_each(|shown| {
                    shown.retain(|(who, _), _| who != "Bob");
                });
            }
            "join" => {
                self.join("Bob");
                self.joined = true;
            }
            "cmd" => {
                self.results = Some(probe_run(&mut self.game, &line[4..]));
                // The probe takes bodies away at once.
                if line == "cmd kill @e[type=!player]" {
                    self.bury();
                }
            }
            "store" => self.odd = probe_tag(&line[6..]),
            "load" => {
                let nbt = probe_tag(line.splitn(3, ' ').nth(2).unwrap());
                self.found = Some(self.load(words[1], nbt));
            }
            "peek" => {
                let slot = self.game.entities.by_id(self.entity(words[1])).unwrap();
                self.found = Some(Some(self.saved(slot)));
            }
            "tick" | "trace" => (0..number(1) as usize).for_each(|_| self.game_tick()),
            who => {
                let index = usize::from(who == "Bob");
                let hand = match words.last() {
                    Some(&"off") => Hand::Off,
                    _ => Hand::Main,
                };
                let player = &mut self.game.players[index];
                let packet = match words[1] {
                    "at" | "move" => {
                        player.position = [number(2), number(3), number(4)];
                        if words.len() > 5 {
                            [player.yaw, player.pitch] = [number(5) as f32, number(6) as f32];
                        }
                        self.game.update_view_centre(index);
                        return;
                    }
                    "sneak" => {
                        player.sneaking = words[2] == "true";
                        return;
                    }
                    "input" => {
                        if words[2] == "sneak" {
                            self.leaving.push(index);
                        }
                        return;
                    }
                    "use" => {
                        let face = DIRECTIONS_3D
                            .into_iter()
                            .find(|face| format!("{face:?}").eq_ignore_ascii_case(words[5]))
                            .unwrap();
                        let [x, y, z] = [2, 3, 4].map(|at| number(at) as i32);
                        play::Serverbound::UseItemOn(UseItemOn {
                            hand,
                            sequence: 1,
                            hit: BlockHit {
                                pos: BlockPos::new(x, y, z),
                                face,
                                cursor: [6, 7, 8].map(|at| number(at) as f32),
                                inside: false,
                                world_border: false,
                            },
                        })
                    }
                    "air" => {
                        play::Serverbound::UseItem(glowberry_protocol::packets::block::UseItem {
                            hand,
                            sequence: 1,
                            yaw: player.yaw,
                            pitch: player.pitch,
                        })
                    }
                    "tap" => play::Serverbound::Interact {
                        secondary: player.sneaking,
                        entity_id: self.entity(words[2]),
                        hand,
                        location: [3, 4, 5].map(number),
                    },
                    "hit" => play::Serverbound::Attack(self.entity(words[2])),
                    other => panic!("{other}"),
                };
                self.game.handle_packet(index, packet);
            }
        }
    }

    fn reset(&mut self) {
        for index in 0..self.game.players.len() {
            self.game.dismount(index);
            let player = &mut self.game.players[index];
            player.sneaking = false;
            [player.yaw, player.pitch] = [0.0; 2];
            player.position = [8.5, 80.0, 5.5];
            for slot in 0..46 {
                player.inventory.set_slot(slot, ItemStack::EMPTY);
            }
        }
        for line in [
            "kill @e[type=!player]",
            "fill 0 78 0 15 90 15 air",
            "fill 0 79 0 15 79 15 stone",
            "kill @e[type=!player]",
        ] {
            console(&mut self.game, line);
        }
        self.game.bolts.clear();
        self.game_tick();
        self.game_tick();
        self.ids.retain(|name, _| !name.starts_with('e'));
        self.strangers.clear();
        self.absent = false;
        self.shown = Default::default();
        self.game.world.trace = Some(Vec::new());
        self.results = None;
    }

    /// Vanilla takes entities away and shows new ones between ticks.
    fn pair(&mut self) {
        self.game.sweep_entities();
        for slot in self.game.entities.all_slots() {
            if !slot.is_fixture() && slot.pool() != ITEMS {
                continue;
            }
            let id = self.game.entities.identity(slot).0;
            for player in &mut self.game.players {
                if player.tracking.insert(id) {
                    let kinds = [self.game.item_entity_type, self.game.orb_entity_type];
                    for body in edits::introduce(&self.game.entities, slot, kinds) {
                        player.send_bytes(body);
                    }
                    leads::pair_links(&self.game.entities, player, id);
                }
            }
        }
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
        let stored = StoredEntity::read_counting(nbt, mobs, &mut Default::default());
        let mut saved = stored.ok()?.into_nbt().ok()?;
        saved.remove("id");
        saved.remove("UUID");
        Some(saved)
    }

    /// A painting is drawn from the largest that fit, so ours takes on
    /// vanilla's if it is as large.
    fn repaint(&mut self, slot: Slot, theirs: &Compound) {
        let area = |of: Variant| u32::from(of.size[0]) * u32::from(of.size[1]);
        let theirs = theirs.str("variant").and_then(Variant::named);
        let painting = self.game.entities.painting_mut(slot);
        if let Some(theirs) = theirs
            && area(theirs) == area(painting.variant)
        {
            painting.variant = theirs;
        }
    }

    /// Takes what was just killed out of the world without waiting for it to
    /// fall over.
    fn bury(&mut self) {
        let mobs = self.game.entities.all_slots();
        for slot in mobs.filter(|slot| slot.is_mob()).collect::<Vec<_>>() {
            self.game.entities.mob_mut(slot).death_ticks = 20;
        }
    }

    /// Whatever a player throws scatters, so ours takes the way vanilla's went.
    fn aim(&mut self, lines: &[&str]) {
        let entities = &mut self.game.entities;
        let thrown = entities
            .all_slots()
            .filter(|&slot| {
                matches!(
                    slot.pool(),
                    entity::ARROWS | entity::FIREBALLS | entity::BOBBERS | entity::ICE_BALLS
                        ..=entity::WIND_CHARGES
                )
            })
            .max_by_key(|&slot| entities.identity(slot).0);
        let motion = lines.iter().find_map(|line| {
            let words: Vec<_> = line.strip_prefix("E 0 ")?.splitn(3, ' ').collect();
            let fixed = KINDS.contains(&words[1]) || words[1] == "item";
            (!fixed && words.len() == 3).then(|| probe_tag(words[2]))
        });
        if let Some((slot, nbt)) = thrown.zip(motion)
            && let Some(Tag::List(motion)) = nbt.get("Motion")
        {
            for (axis, speed) in motion.iter().enumerate() {
                if let Tag::Double(speed) = speed {
                    entities.set_velocity(slot, axis, *speed);
                }
            }
        }
    }

    /// Vanilla's side of a step, giving its fixtures our ids as they appear.
    fn theirs(&mut self, lines: &[&str]) -> Seen {
        let mut seen = Seen::default();
        let mut kinds: BTreeMap<&str, &str> = BTreeMap::new();
        let mut fleeting = BTreeSet::new();
        for line in lines {
            let words: Vec<_> = line.split(' ').collect();
            match words[..] {
                [_, _, "add", name, kind, ..] | ["E", _, name, kind, ..]
                    if KINDS.contains(&kind) =>
                {
                    kinds.insert(name, kind);
                }
                [_, _, "add", name, "item", ..] => drop(self.strangers.insert(name.into())),
                _ => {}
            }
        }
        // Some of what falls out of a blast goes up in it.
        let lasting: BTreeSet<_> = lines
            .iter()
            .filter_map(|line| match line.split(' ').collect::<Vec<_>>()[..] {
                ["E", _, name, "item", ..] => Some(name),
                _ => None,
            })
            .collect();
        // Ours never show something that goes in the packet that made it.
        for line in lines {
            if let [who, tick, "add", name, ..] = line.split(' ').collect::<Vec<_>>()[..]
                && lines.contains(&&*format!("{who} {tick} remove {name}"))
            {
                kinds.remove(name);
                fleeting.insert(name);
            }
        }
        for (name, kind) in kinds {
            if self.ids.contains_key(name) {
                continue;
            }
            let taken: BTreeSet<_> = self.ids.values().copied().collect();
            let fresh = self
                .kinds
                .iter()
                .filter(|(id, ours)| **ours == kind && !taken.contains(id))
                .map(|(id, _)| *id)
                // Earlier plots' are long gone.
                .rfind(|id| self.game.entities.by_id(*id).is_some())
                .or_else(|| {
                    let mut all = self.kinds.iter().rev();
                    all.find(|(id, ours)| **ours == kind && !taken.contains(id))
                        .map(|(id, _)| *id)
                });
            if let Some(id) = fresh {
                self.ids.insert(name.into(), id);
            }
        }
        for line in lines {
            let line = line.split(" # ").next().unwrap();
            let words: Vec<_> = line.split(' ').collect();
            match words[..] {
                ["V", tick, event, pos, ..] if EVENTS.contains(&event) => {
                    seen.events
                        .push((tick.parse().unwrap(), event.into(), vector(pos)));
                }
                [who, tick, "add", name, kind, pos, yaw, pitch, _, data]
                    if !fleeting.contains(name) =>
                {
                    let at = vector(pos);
                    if KINDS.contains(&kind) {
                        let [yaw, pitch] = [yaw, pitch]
                            .map(|n| (n.parse::<f32>().unwrap() * 256.0 / 360.0) as i32 as u8);
                        seen.note(format!(
                            "{who} {tick} add {kind} {at:.4?} {yaw} {pitch} {data}"
                        ));
                        let id = self.ids.get(name).copied().unwrap_or(-1);
                        self.shown[1].insert((who.into(), id), plain(kind));
                    } else if kind == "item" && lasting.contains(name) {
                        seen.note(format!("{who} {tick} add {kind} {at:.4?}"));
                    }
                }
                [who, tick, "remove", ref names @ ..] => {
                    for name in names {
                        let Some(&id) = self.ids.get(name.trim_end_matches(',')) else {
                            continue;
                        };
                        if self.shown[1].remove(&(who.into(), id)).is_some() {
                            let name = self.called(id);
                            seen.note(format!("{who} {tick} remove {name}"));
                        }
                    }
                }
                [who, _, "data", name, bytes] => {
                    if let Some(id) = self.ids.get(name)
                        && let Some(shown) = self.shown[1].get_mut(&(who.into(), *id))
                    {
                        shown.extend(values(&unhex(bytes)));
                    }
                }
                [who, tick, "sound", bytes] => {
                    if let Some(sound) = sound(&unhex(bytes)) {
                        seen.note(format!("{who} {tick} sound {sound}"));
                    }
                }
                [who, tick, "particles", bytes] => {
                    seen.note(format!("{who} {tick} particles {}", tufts(&unhex(bytes))));
                }
                _ => {}
            }
        }
        seen
    }

    fn check(&mut self, at: &str, step: &str, lines: &[&str]) {
        let theirs = self.theirs(lines);
        for (id, line) in std::mem::take(&mut self.dropped) {
            if self.game.entities.by_id(id).is_some() {
                self.seen.note(line);
            }
        }
        let mut ours = std::mem::take(&mut self.seen);
        self.absent |= MISSING.iter().any(|start| step.starts_with(start));
        if self.absent {
            self.absent = !step.starts_with("cmd kill @e[type=!player]");
            return;
        }
        let mut faults = Vec::new();
        // How long a drop lasts in a fire is down to luck.
        let burning = ["fire strict", "lava strict", "lightning_bolt"]
            .iter()
            .any(|it| at.contains(it) || step.contains(it));
        // Vanilla has some of its own particles and drops to show.
        let relevant = |line: &str| {
            if burning && (line.contains(" add item ") || line.contains(".generic.burn ")) {
                return false;
            }
            if line.contains(" particles ") {
                return line.ends_with("01e9120000");
            }
            // What falls out of the floor or a pig, and the probe's own reads.
            !(line.contains(" add item ")
                && (step.starts_with("cmd kill") || line.contains(", 79.")))
                && !(line.contains(" sound ") && step.starts_with("load"))
        };
        for (line, count) in &theirs.lines {
            let mut had = ours.lines.remove(line).unwrap_or(0);
            // A piston breaks things after ours have been swept for the tick.
            if had < *count && at.contains("redstone_block") {
                let [who, tick, rest] = line.splitn(3, ' ').collect::<Vec<_>>()[..] else {
                    unreachable!()
                };
                let next = tick.parse::<usize>().unwrap() + 1;
                had += ours
                    .lines
                    .remove(&format!("{who} {next} {rest}"))
                    .unwrap_or(0);
            }
            if had != *count && relevant(line) {
                faults.push(format!("{had} not {count} of {line}"));
            }
        }
        for (line, count) in &ours.lines {
            if relevant(line) && !line.contains(" riders ") {
                faults.push(format!("{count} not 0 of {line}"));
            }
        }
        // Killing anything else is another matter.
        let killing = step.starts_with("cmd kill") || step.starts_with("cmd data");
        ours.events
            .retain(|(_, name, at)| EVENTS.contains(&&**name) && !killing && at[1] < 320.0);
        let events: Vec<_> = theirs.events.iter().filter(|_| !killing).collect();
        let same = events.len() == ours.events.len()
            && events.iter().zip(&ours.events).all(|(a, b)| {
                a.0 == b.0 && a.1 == b.1 && (0..3).all(|i| (a.2[i] - b.2[i]).abs() < 1.0e-3)
            });
        if !same {
            faults.push(format!("events {:.4?}, not {events:.4?}", ours.events));
        }
        self.check_shown(at);
        self.check_saves(step, lines, &mut faults);
        self.check_results(step, lines, &mut faults);
        if step.contains(" air") {
            self.aim(lines);
        }
        for fault in faults {
            self.faults.push(format!("{at}: {fault}"));
        }
    }

    /// Vanilla tells its clients of a change on a later tick and we do so at
    /// once, so a difference only counts if nothing ever settles it.
    fn check_shown(&mut self, at: &str) {
        let [ours, theirs] = &self.shown;
        self.unsettled
            .retain(|key, _| ours.contains_key(key) && theirs.contains_key(key));
        for (key, ours) in ours {
            match theirs.get(key) {
                Some(theirs) if ours != theirs => {
                    let now = (ours.clone(), self.tick, at.to_owned());
                    let entry = self.unsettled.entry(key.clone()).or_insert(now.clone());
                    if entry.0 != *ours {
                        *entry = now;
                    }
                }
                _ => drop(self.unsettled.remove(key)),
            }
        }
    }

    /// The end of a plot.
    fn settle(&mut self) {
        for (key, (ours, since, at)) in std::mem::take(&mut self.unsettled) {
            if since < self.tick {
                let theirs = &self.shown[1][&key];
                self.faults
                    .push(format!("{at}: {key:?} shows {ours:?}, not {theirs:?}"));
            }
        }
        self.shown = Default::default();
    }

    /// The last look at each fixture in a step.
    fn check_saves(&mut self, step: &str, lines: &[&str], faults: &mut Vec<String>) {
        let mut last = BTreeMap::new();
        for line in lines {
            let words: Vec<_> = line.splitn(5, ' ').collect();
            match words[..] {
                ["E", _, name, "gone"] => drop(last.insert(name, None)),
                ["E", _, name, kind, nbt] if KINDS.contains(&kind) => {
                    last.insert(name, Some(nbt));
                }
                _ => {}
            }
        }
        for (name, theirs) in last {
            let slot = self
                .ids
                .get(name)
                .and_then(|id| self.game.entities.by_id(*id))
                .filter(|&slot| !self.game.entities.removed(slot));
            match (theirs, slot) {
                (None, None) => {}
                (Some(theirs), Some(slot)) => {
                    let theirs = probe_tag(theirs);
                    if step.contains(" use ") && slot.pool() == PAINTINGS {
                        self.repaint(slot, &theirs);
                    }
                    let mut differ = Vec::new();
                    compare("", &theirs, &self.saved(slot), &mut differ);
                    // Vanilla keeps these on things that hang. They change
                    // nothing there.
                    differ.retain(|line| {
                        !["fall_distance", "OnGround", "Fire", "Motion"]
                            .iter()
                            .any(|field| line.starts_with(field))
                            && !(line.starts_with("Rotation") && step.starts_with("cmd rotate"))
                            // Vanilla notes the new cell a tick later.
                            && !(line.starts_with("block_pos") && step.starts_with("cmd ride"))
                            // It drops what it doesn't know. We hold on to it.
                            && !(slot.pool() == entity::CUSHIONS
                                && line.ends_with("not there")
                                && ["NoAI", "Invisible", "Item", "foo"].iter().any(|it| line.starts_with(it)))
                    });
                    if !differ.is_empty() {
                        faults.push(format!("{name}: {}", differ.join("; ")));
                    }
                }
                (theirs, ours) => faults.push(format!("{name} is {ours:?}, not {theirs:?}")),
            }
        }
        if let Some(ours) = self.found.take() {
            let theirs = lines.iter().find_map(|l| l.strip_prefix("P ")).unwrap();
            let mut differ = Vec::new();
            match ours {
                Some(ours) if theirs != "none" => {
                    compare("", &probe_tag(theirs), &ours, &mut differ);
                }
                None if theirs == "none" => {}
                ours => differ.push(format!("loads as {ours:?}, not {theirs}")),
            }
            differ.retain(|line| !line.starts_with("fall_distance"));
            if !differ.is_empty() {
                faults.push(differ.join("; "));
            }
        }
    }

    fn check_results(&mut self, step: &str, lines: &[&str], faults: &mut Vec<String>) {
        let theirs: Vec<_> = lines.iter().filter_map(|l| l.strip_prefix("R ")).collect();
        let counted =
            !step.ends_with(" {}") && !UNCOUNTED.iter().any(|start| step.starts_with(start));
        if let Some(ours) = self.results.take().filter(|_| counted) {
            let ours: Vec<_> = ours
                .iter()
                .map(|n| format!("{} {}", n.is_some(), n.unwrap_or(0)))
                .collect();
            let failed = theirs.is_empty() && ours == ["false 0"]
                || ours.is_empty() && theirs == ["false 0"];
            if ours != theirs && !failed {
                faults.push(format!("came to {ours:?}, not {theirs:?}"));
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
            let seat = match words[7] {
                "-" => 0,
                name => self.ids.get(name).copied().unwrap_or(-1),
            };
            let ridden = player.controls.vehicle;
            if ours != theirs || seat != ridden && (seat != -1 || ridden == 0) {
                faults.push(format!("holds {ours:?} on {ridden}, not {line}"));
            }
        }
    }
}

/// `GLOWBERRY_DECOR_TRACE` is a directory of recordings.
#[test]
fn decor_matches_vanilla() {
    let Some(dir) = std::env::var_os("GLOWBERRY_DECOR_TRACE") else {
        return;
    };
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|end| end == "txt"))
        .collect();
    files.sort();
    let next = std::sync::Mutex::new(files.into_iter());
    let faults = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some(path) = { next.lock().unwrap().next() } {
                    let found = replay(&path);
                    faults.lock().unwrap().extend(found);
                }
            });
        }
    });
    let mut faults = faults.into_inner().unwrap();
    faults.sort();
    if let Some(out) = std::env::var_os("GLOWBERRY_DECOR_FAULTS") {
        std::fs::write(out, faults.join("\n")).unwrap();
    }
    assert!(faults.is_empty(), "{} faults", faults.len());
}

fn replay(path: &std::path::Path) -> Vec<String> {
    let text = std::fs::read_to_string(path).unwrap();
    let file = path.file_stem().unwrap().to_str().unwrap();
    let mut replay = Replay::new();
    let (mut plot, mut scene) = (String::new(), String::new());
    let lines: Vec<_> = text.lines().collect();
    for block in lines.chunk_by(|_, next| !next.starts_with("> ")) {
        let step = &block[0][2..];
        if let Some(name) = step.strip_prefix("plot ") {
            replay.settle();
            name.clone_into(&mut plot);
            scene.clear();
        }
        if step.starts_with("cmd summon ") || step.starts_with("cmd setblock ") {
            scene = step[4..].chars().take(110).collect();
        }
        replay.step(step);
        if !replay.joined && !step.starts_with("tick") && !step.starts_with("trace") {
            replay.pair();
        }
        replay.listen();
        if step.starts_with("plot ") {
            replay.strangers.extend(block.iter().filter_map(|line| {
                let words: Vec<_> = line.split(' ').collect();
                (words.get(3) == Some(&"item")).then(|| words[2].to_owned())
            }));
            replay.seen = Seen::default();
            replay.dropped.clear();
            continue;
        }
        let at = format!("{file} [{plot} | {scene}] {step}");
        replay.check(&at, step, &block[1..]);
    }
    replay.settle();
    replay.faults
}

fn slots(replay: &Replay, pool: usize) -> Vec<Slot> {
    let entities = &replay.game.entities;
    entities
        .all_slots()
        .filter(|&slot| slot.pool() == pool && !entities.removed(slot))
        .collect()
}

fn drops(replay: &Replay) -> Vec<&'static str> {
    slots(replay, ITEMS)
        .into_iter()
        .map(|slot| replay.game.entities.item(slot).stack.item().name())
        .collect()
}

#[test]
fn a_cushion_seats_one_player_until_its_floor_goes() {
    let mut replay = Replay::new();
    for line in [
        "plot seat",
        "cmd gamemode survival Alice",
        "cmd item replace entity Alice weapon.mainhand with red_cushion 2",
        "Alice use 8 79 8 up 0.1 1 0.9",
        "Alice use 8 79 8 up 0.5 1 0.5",
        "tick 1",
        "Alice tap last 0 0.2 0",
        "Bob tap last 0 0.2 0",
    ] {
        replay.step(line);
    }
    let [slot] = slots(&replay, entity::CUSHIONS)[..] else {
        panic!("one cushion to a block")
    };
    let cushion = replay.game.entities.cushion(slot);
    assert_eq!(cushion.pos, [8.5, 80., 8.5]);
    assert_eq!(cushion.colour_name(), "red");
    let id = cushion.id;
    let riding = |replay: &Replay| [0, 1].map(|i| replay.game.players[i].controls.vehicle);
    assert_eq!(replay.game.players[0].inventory.main_hand().count(), 1);
    assert_eq!(riding(&replay), [id, 0]);

    replay.step("cmd setblock 8 79 8 air");
    replay.step("tick 102");
    assert!(slots(&replay, entity::CUSHIONS).is_empty());
    assert_eq!(riding(&replay), [0, 0]);
    assert_eq!(drops(&replay), ["minecraft:red_cushion"]);
}

#[test]
fn an_arrow_frees_what_a_frame_holds_before_the_frame_itself() {
    let mut replay = Replay::new();
    let shoot = |replay: &mut Replay| {
        replay.step("cmd summon arrow 8.5 81.5 11.5 {Motion:[0.0d,0.0d,-0.9d],NoGravity:1b}");
        replay.step("tick 6");
    };
    for line in [
        "plot frame",
        "cmd fill 6 80 7 10 83 7 stone",
        r#"cmd summon item_frame 8 81 8 {Facing:3b,block_pos:[I;8,81,8],Item:{id:"diamond"}}"#,
        "tick 1",
    ] {
        replay.step(line);
    }
    shoot(&mut replay);
    let [frame] = slots(&replay, entity::FRAMES)[..] else {
        panic!("the frame should still hang")
    };
    assert!(replay.game.entities.frame(frame).item.is_empty());
    assert_eq!(drops(&replay), ["minecraft:diamond"]);
    shoot(&mut replay);
    assert!(slots(&replay, entity::FRAMES).is_empty());
    assert_eq!(
        drops(&replay),
        ["minecraft:diamond", "minecraft:item_frame"]
    );
}

#[test]
fn a_saved_cushion_comes_back_the_same() {
    let nbt = probe_tag(
        r#"{id:"minecraft:cushion",UUID:[I;1,2,3,4],Motion:[0.0d,0.0d,0.0d],Pos:[8.5d,80.0d,8.5d],Rotation:[45.0f,0.0f],block_pos:[I;8,80,8],color:"lime",CustomName:"Bert",Tags:["a"]}"#,
    );
    let game = Replay::new().game;
    let read = |nbt| {
        let registry = game.world.mob_registry();
        let stored = StoredEntity::read_counting(nbt, registry, &mut Default::default());
        let stored = stored.ok().unwrap();
        assert!(matches!(stored, StoredEntity::Cushion(_)));
        stored.into_nbt().unwrap()
    };
    let once = read(nbt.clone());
    for (key, value) in nbt.iter() {
        assert_eq!(once.get(key), Some(value), "{key}");
    }
    assert_eq!(once, read(once.clone()));
}

#[test]
fn a_painting_from_a_data_pack_is_left_as_it_was_saved() {
    let nbt = probe_tag(
        r#"{id:"minecraft:painting",UUID:[I;1,2,3,4],Pos:[8.5d,81.5d,8.03125d],block_pos:[I;8,81,8],facing:0b,variant:"mod:sunset"}"#,
    );
    let game = Replay::new().game;
    let registry = game.world.mob_registry();
    let stored = StoredEntity::read_counting(nbt.clone(), registry, &mut Default::default());
    let stored = stored.ok().unwrap();
    assert!(matches!(stored, StoredEntity::Raw(_)));
    assert_eq!(stored.into_nbt().unwrap(), nbt);
}
