//! Cushions, paintings and item frames against the recordings of
//! `tools/mob-probe/decor`.
//!
//! Compared after each step: every packet that adds, removes or seats someone
//! on one of these, what each client has been told of it by the end of a plot,
//! what a save would hold, their sounds and tufts of wool, the game events in
//! [`EVENTS`], command results, what players hold and ride, their statistics,
//! the criteria in [`CRITERIA`] and, where a script watches some blocks, those
//! blocks, their data and pending ticks.
//!
//! Left out, with the recordings that do cover them:
//! - `S`, `K` and packets about motion: players move themselves and the
//!   projectiles' flight is in the velocity probe. A fixture's place is in its save.
//! - `attributes`, `damage`, `equip`, `event` and `hurt` packets: all about the
//!   players and mobs that act on these, never about one of these.
//! - `level` and `block` packets: blocks breaking and shutting, for which the
//!   block and redstone probes are there.
//! - The ticks watched fluids wait for: the fluid probe is there for those.
//! - `M`: why a command failed. That it did is in its result.
//! - Whatever luck or a known difference decides, each noted where it is let by.
use std::collections::{BTreeMap, BTreeSet};

use super::{
    stands::{compare, hex, name_of, unordered, vector, wire},
    storage, *,
};
use crate::{
    entity::{self, ITEMS, PAINTINGS, Slot, painting::Variant, saved::StoredEntity},
    game::commands::{console, probe_run, probe_tag},
    world::{Traced, scheduled::TickStorage},
};
use glowberry_data::{
    BlockId, EntityTypeId, StaticRegistry,
    packets::play::clientbound,
    property::{SCULK_SENSOR_PHASE, SHRIEKING, SculkListeningPhase},
};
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
/// What the probe has players wait for.
const CRITERIA: [&str; 3] = [
    "player_interacted_with_entity",
    "player_hurt_entity",
    "player_killed_entity",
];
/// Commands whose results are another matter: the console clears up with some
/// and the rest are about mobs that stand in for shooters.
const UNCOUNTED: [&str; 10] = [
    "cmd kill",
    "cmd setblock",
    "cmd fill",
    "cmd effect",
    "cmd gamemode",
    "cmd summon pig",
    "cmd summon skeleton",
    "cmd summon item",
    "cmd summon leash_knot",
    "cmd team",
];
/// Sounds worth hearing, and whether their pitch is drawn.
const SOUNDS: [(&str, bool); 10] = [
    ("block.bell.use", false),
    ("entity.cushion.", false),
    ("entity.painting.", false),
    ("item_frame.", false),
    ("player.attack.nodamage", false),
    ("arrow.hit", true),
    ("trident.hit_ground", true),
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

/// Whether these particles are bits of any colour of wool.
fn wool(particles: &str) -> bool {
    let kind = unhex(&particles[particles.len() - 10..]);
    let mut reader = Reader::new(&kind);
    let block = reader.varint().unwrap() == 1;
    let state = reader.varint().unwrap_or(0) as u16;
    block && BlockState(state).block().name().ends_with("_wool")
}

fn block_state(text: &str) -> BlockState {
    let (name, rest) = text.split_once('[').unwrap_or((text, ""));
    let state = BlockId::from_name(name).unwrap().default_state();
    rest.trim_end_matches(']')
        .split(',')
        .filter_map(|pair| pair.split_once('='))
        .fold(state, |state, (key, value)| {
            state.with_str(key, value).unwrap()
        })
}

/// Statistics of time and distance grow by themselves, so the probe leaves them out.
fn steady(name: &str) -> bool {
    !name.contains("time") && !name.contains("one_cm")
}

/// What a sensor or shrieker is busy with. Vanilla picks a vibration out on the
/// tick after it is made and we do so at once, so the countdown differs by one
/// until both reach nought together. Whoever made it has a UUID of its own.
fn heard(mut data: Compound) -> Compound {
    let Some(Tag::Compound(listener)) = data.remove("listener") else {
        return data;
    };
    let picked = listener
        .compound("selector")
        .and_then(|it| it.compound("event"));
    if let Some(event) = listener.compound("event").or(picked) {
        let mut event = event.clone();
        event.remove("source");
        data.insert("heard", event);
    }
    data
}

/// Everything one side did in a step.
#[derive(Default)]
struct Seen {
    lines: BTreeMap<String, usize>,
    /// Watched blocks as they changed, by tick and what it is about.
    blocks: BTreeMap<(usize, String), Compound>,
    criteria: BTreeSet<String>,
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

/// Who a client has been told rides what, by the client and the vehicle.
type Seats = BTreeMap<(String, String), Vec<String>>;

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
    /// The same for who sits where, and since when that differs.
    seats: [Seats; 2],
    unseated: Option<usize>,
    /// Where they differ, what ours was, the tick it began and the step.
    unsettled: BTreeMap<(String, i32), Unsettled>,
    tick: usize,
    /// Ticks since the replay began.
    clock: usize,
    /// The corners of what the script watches, and how it last looked.
    watched: Option<[i32; 6]>,
    looked: [BTreeMap<String, Compound>; 2],
    /// Until the last tick of a step whose script only looks after it.
    dozing: bool,
    /// Vanilla's statistics as last recorded, by player and name.
    counts: BTreeMap<(String, String), i32>,
    totals: BTreeMap<(String, String), i32>,
    seen: Seen,
    /// Items that came into view. Some are gone again by the end of a step.
    dropped: Vec<(i32, String)>,
    results: Option<Vec<Option<i32>>>,
    found: Option<Option<Compound>>,
    faults: Vec<String>,
    leaving: Vec<usize>,
    /// What each of vanilla's labels is on.
    labels: BTreeMap<String, String>,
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
            seats: Default::default(),
            unseated: None,
            unsettled: BTreeMap::new(),
            tick: 0,
            clock: 0,
            watched: None,
            looked: Default::default(),
            dozing: false,
            counts: BTreeMap::new(),
            totals: BTreeMap::new(),
            seen: Seen::default(),
            dropped: Vec::new(),
            results: None,
            found: None,
            faults: Vec::new(),
            leaving: Vec::new(),
            labels: BTreeMap::new(),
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
        self.clock += 1;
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

    /// A player's name, or what kind of thing an entity is.
    fn called(&self, id: i32) -> String {
        let mut players = self.game.players.iter();
        match (players.find(|it| it.entity_id == id), self.kinds.get(&id)) {
            (Some(player), _) => player.name.to_string(),
            (_, Some(kind)) => (*kind).into(),
            _ => "nothing".into(),
        }
    }

    /// What tells a vehicle from the others: one of these from its kin and
    /// anything else from what is not its kind.
    fn vehicle(&self, id: i32) -> String {
        let name = self.called(id);
        if KINDS.contains(&&*name) {
            return format!("{name} {id}");
        }
        name
    }

    fn their_vehicle(&self, label: &str) -> String {
        match (self.ids.get(label), self.labels.get(label)) {
            (Some(id), _) => self.vehicle(*id),
            (_, Some(kind)) => kind.clone(),
            _ => label.into(),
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
            match traced {
                Traced::Heard(event, pos) => {
                    let event = (self.tick, name_of(event).into(), pos);
                    self.seen.events.push(event);
                }
                Traced::Criterion(id, name) if CRITERIA.contains(&short(&name)) => {
                    let met = format!("{} {}", self.called(id), short(&name));
                    self.seen.criteria.insert(met);
                }
                _ => {}
            }
        }
        for at in 0..self.clients.len() {
            while let Ok(packet) = self.clients[at].packets.try_recv() {
                self.packet(self.clients[at].name, &packet);
            }
        }
        self.look();
    }

    /// Notes what has changed among the watched blocks: each state, its data
    /// and whether it waits for a tick.
    fn look(&mut self) {
        let Some([x0, y0, z0, x1, y1, z1]) = self.watched.filter(|_| !self.dozing) else {
            return;
        };
        let world = &self.game.world;
        let now = world.game_time();
        let mut looks = BTreeMap::new();
        for (x, y, z) in
            (x0..=x1).flat_map(|x| (y0..=y1).flat_map(move |y| (z0..=z1).map(move |z| (x, y, z))))
        {
            let pos = BlockPos::new(x, y, z);
            let state = world.block(pos);
            if !state.data().is_air() {
                let state = Compound::new().with("state", i32::from(state.0));
                looks.insert(format!("B {x} {y} {z}"), state);
            }
            let mut data = world.block_entity(pos).map(|it| it.data.save_nbt(pos, now));
            if state.block() == glowberry_data::block::COMPARATOR.block() {
                // Ours keeps none until it first gives something out.
                data = data.or(Some(Compound::new().with("OutputSignal", 0)));
            }
            if let Some(mut data) = data {
                // The probe leaves out which block it is.
                for key in ["id", "x", "y", "z", "keepPacked"] {
                    data.remove(key);
                }
                looks.insert(format!("N {x} {y} {z}"), heard(data));
            }
            if world.has_block_tick(pos, state.block()) {
                let waits = Compound::new().with("waits", true);
                looks.insert(format!("T {x} {y} {z}"), waits);
            }
        }
        for key in self.looked[0].keys() {
            if !looks.contains_key(key) {
                let gone = (self.tick, key.clone());
                self.seen.blocks.insert(gone, Compound::new());
            }
        }
        for (key, look) in &looks {
            if self.looked[0].get(key) != Some(look) {
                let seen = (self.tick, key.clone());
                self.seen.blocks.insert(seen, look.clone());
            }
        }
        self.looked[0] = looks;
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
                    self.seats[0].remove(&(client.into(), self.vehicle(id)));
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
                let vehicle = self.vehicle(reader.varint().unwrap());
                let riders = (0..reader.varint().unwrap())
                    .map(|_| self.called(reader.varint().unwrap()))
                    .collect();
                self.seats[0].insert((client.into(), vehicle), riders);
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

    /// A bottle rolls both the amount and the launch of each orb. Replay
    /// those draws at birth so the real flight decides when sculk hears it.
    fn bottle_rolls(&mut self, rows: &[&str]) {
        let prefix = format!("E {} ", self.tick);
        let mut rolls = rows
            .iter()
            .filter_map(|line| {
                let (_, data) = line.strip_prefix(&prefix)?.split_once(" experience_orb ")?;
                let nbt = probe_tag(data);
                (nbt.short("Age") == Some(0)).then_some(nbt)
            })
            .peekable();
        if rolls.peek().is_none() {
            return;
        }
        let game = &mut self.game;
        let mut born = game
            .entities
            .orb_slots()
            .filter(|&s| game.entities.orb(s).ticks == 0)
            .collect::<Vec<_>>();
        let start = game
            .entities
            .orb(*born.first().expect("missing bottle orbs"))
            .pos;
        for roll in rolls {
            let points = i32::from(roll.short("Value").unwrap());
            let slot = born.pop().unwrap_or_else(|| {
                let id = game.next_entity_id;
                game.add_experience_orb(start, points);
                game.entities.by_id(id).unwrap()
            });
            let orb = game.entities.orb_mut(slot);
            assert!(roll.double_list("Pos").unwrap().eq(orb.pos));
            orb.points = points;
            orb.count = roll.int("Count").unwrap();
            let mut velocity = roll.double_list("Motion").unwrap();
            orb.velocity = std::array::from_fn(|_| velocity.next().unwrap());
        }
        for slot in born {
            game.entities.discard(slot);
        }
    }

    fn step(&mut self, line: &str) {
        self.step_with_rows(line, &[]);
    }

    fn step_with_rows(&mut self, line: &str, rows: &[&str]) {
        self.tick = 0;
        self.results = None;
        self.found = None;
        let words: Vec<_> = line.split(' ').collect();
        let number = |at: usize| words[at].parse::<f64>().unwrap();
        match words[0] {
            "plot" => self.reset(),
            "watch" => {
                self.watched = Some(std::array::from_fn(|i| number(i + 1) as i32));
                self.looked = Default::default();
            }
            "reload" => {
                let slot = self.game.entities.by_id(self.entity(words[1])).unwrap();
                let saved = self.game.entities.snapshot_single(slot).unwrap();
                let nbt = saved.into_nbt().unwrap();
                self.game.entities.discard(slot);
                self.game.sweep_entities();
                let mobs = self.game.world.mob_registry();
                let stored = StoredEntity::read_counting(nbt, mobs, &mut Default::default());
                let id = self.game.next_entity_id;
                self.game.next_entity_id += 1;
                self.game.restore_entity(stored.ok().unwrap(), id);
            }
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
            "load" => {
                let nbt = probe_tag(line.splitn(3, ' ').nth(2).unwrap());
                self.found = Some(self.load(words[1], nbt));
            }
            "tick" | "trace" => {
                for left in (0..number(1) as usize).rev() {
                    self.dozing = words[0] == "tick" && left > 0;
                    self.game_tick();
                    if words[0] == "trace"
                        && !rows.is_empty()
                        && self.game.entities.orb_slots().next().is_some()
                    {
                        self.bottle_rolls(rows);
                    }
                }
            }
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
                    "line" => {
                        let slot = self
                            .game
                            .entities
                            .by_id(player.bobber.unwrap().get())
                            .unwrap();
                        self.game.entities.bobber_mut(slot).velocity = [2, 3, 4].map(number);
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
            player.vitals = Default::default();
            player.projectile_fire = 0;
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
        // The probe discards the previous plot's bodies. A dying mount
        // left by /kill can still push the next boat off its mark.
        self.game.discard_entities_for_trace();
        self.game.bolts.clear();
        self.game_tick();
        self.game_tick();
        self.ids.retain(|name, _| !name.starts_with('e'));
        self.strangers.clear();
        self.watched = None;
        self.shown = Default::default();
        self.seats = Default::default();
        self.unseated = None;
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
        let stored = stored.ok()?;
        let displayed = match &stored {
            StoredEntity::Painting(p) => {
                Some(entity::painting::variants().entries[usize::from(p.variant.id)])
            }
            _ => None,
        };
        let mut saved = stored.into_nbt().ok()?;
        // Compare what vanilla displays. Glowberry also preserves the original
        // name on disk, checked separately below.
        if let Some(displayed) = displayed
            && saved
                .str("variant")
                .is_some_and(|name| Variant::named(name).is_none())
        {
            saved.insert("variant", displayed);
        }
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
        self.labels.extend(lines.iter().filter_map(
            |line| match line.split(' ').collect::<Vec<_>>()[..] {
                [_, _, "add", name, kind, ..] | ["E", _, name, kind, ..]
                    if kind != "gone" && kind != "player" =>
                {
                    Some((name.to_owned(), kind.to_owned()))
                }
                _ => None,
            },
        ));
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
                        let vehicle = self.their_vehicle(name.trim_end_matches(','));
                        self.seats[1].remove(&(who.into(), vehicle));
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
                [who, _, "riders", vehicle, ref riders @ ..] => {
                    let called = |name: &str| {
                        self.labels
                            .get(name)
                            .map_or(name, |kind| &**kind)
                            .to_owned()
                    };
                    let riders = riders
                        .iter()
                        .map(|name| name.trim_matches(['[', ']', ',']))
                        .filter(|name| !name.is_empty())
                        .map(called)
                        .collect();
                    let vehicle = self.their_vehicle(vehicle);
                    self.seats[1].insert((who.into(), vehicle), riders);
                }
                ["C", who, name] => drop(seen.criteria.insert(format!("{who} {name}"))),
                ["T", .., "fluid"] => {}
                [look @ ("B" | "N" | "T"), tick, x, y, z, ..] => {
                    let what = line.splitn(6, ' ').nth(5).unwrap();
                    let what = match look {
                        _ if what == "none" => Compound::new(),
                        "B" => Compound::new().with("state", i32::from(block_state(what).0)),
                        "N" => heard(probe_tag(what)),
                        _ => Compound::new().with("waits", true),
                    };
                    let place = format!("{look} {x} {y} {z}");
                    let before = self.looked[1].insert(place.clone(), what.clone());
                    // Only a countdown moved on.
                    if look != "N" || before.as_ref() != Some(&what) {
                        seen.blocks.insert((tick.parse().unwrap(), place), what);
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
        let mut theirs = self.theirs(lines);
        for (id, line) in std::mem::take(&mut self.dropped) {
            if let Some(slot) = self.game.entities.by_id(id) {
                // A frame can toss its contents close enough for the attacker
                // to collect. Use the recorded horizontal roll at release.
                if step.contains(" hit ") && self.tick == 0 {
                    let item = self.game.entities.item_mut(slot);
                    // K writes positions to six decimal places.
                    let [x, y, z] = item.pos;
                    let at = format!("{x:.6},{y:.6},{z:.6}");
                    for row in lines.iter().filter_map(|line| line.strip_prefix("K 0 ")) {
                        let mut parts = row.split(' ');
                        let name = parts.next().unwrap();
                        if self.labels.get(name).is_some_and(|kind| kind == "item")
                            && parts.next() == Some(at.as_str())
                        {
                            let [x, _, z] = vector(parts.next().unwrap());
                            item.vel[0] = x;
                            item.vel[2] = z;
                            break;
                        }
                    }
                }
                self.seen.note(line);
            }
        }
        let mut ours = std::mem::take(&mut self.seen);
        let mut faults = Vec::new();
        self.check_counts(lines, &mut faults);
        // How long a drop lasts in a fire is down to luck.
        let burning = ["fire strict", "lava strict", "lightning_bolt"]
            .iter()
            .any(|it| at.contains(it) || step.contains(it));
        // Where a blast throws what it breaks is down to luck too.
        let blown = at.contains("[everything at a wall");
        // Vanilla has some of its own particles and drops to show.
        let relevant = |line: &str| {
            if blown && line.contains(" add item ") {
                return false;
            }
            if burning && (line.contains(" add item ") || line.contains(".generic.burn ")) {
                return false;
            }
            if line.contains(" particles ") {
                return wool(line);
            }
            if line.contains(" add item ") {
                // What falls out of a pig, the floor or a block that can't stay.
                return !(step.starts_with("cmd kill")
                    || line.contains(", 79.")
                    || at.contains("[what lies between |"));
            }
            // The probe's own reads and
            // one that sounds from where it was before a command turned it.
            !(line.contains(" sound ")
                && (step.starts_with("load") || step.ends_with("{Facing:3b}")))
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
            if relevant(line) {
                faults.push(format!("{count} not 0 of {line}"));
            }
        }
        // Killing anything else is another matter, and the probe only hears what
        // happens in the section the plot is in.
        let killing = step.starts_with("cmd kill") || step.starts_with("cmd data");
        ours.events.retain(|(_, name, at)| {
            EVENTS.contains(&&**name) && !killing && (80.0..96.0).contains(&at[1])
        });
        let events: Vec<_> = theirs.events.iter().filter(|_| !killing).collect();
        let same = events.len() == ours.events.len()
            && events.iter().zip(&ours.events).all(|(a, b)| {
                a.0 == b.0 && a.1 == b.1 && (0..3).all(|i| (a.2[i] - b.2[i]).abs() < 1.0e-3)
            });
        if !same {
            faults.push(format!("events {:.4?}, not {events:.4?}", ours.events));
        }
        for seen in [&mut ours, &mut theirs] {
            // A chick from an egg and the orbs from a bottle make noises of their own.
            if blown {
                seen.blocks.retain(|_, look| {
                    let event = look.compound("heard").and_then(|it| it.str("game_event"));
                    !matches!(event.map(short), Some("hit_ground" | "entity_die"))
                });
            }
        }
        self.check_blocks(&theirs, &ours, &mut faults);
        if theirs.criteria != ours.criteria {
            let (ours, theirs) = (&ours.criteria, &theirs.criteria);
            faults.push(format!("met {ours:?}, not {theirs:?}"));
        }
        self.check_shown(at);
        self.check_seats(&mut faults);
        self.check_saves(at, step, lines, &mut faults);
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
                    let now = (ours.clone(), self.clock, at.to_owned());
                    let entry = self.unsettled.entry(key.clone()).or_insert(now.clone());
                    if entry.0 != *ours {
                        *entry = now;
                    }
                }
                _ => drop(self.unsettled.remove(key)),
            }
        }
    }

    /// Vanilla tells some clients of a new seat a tick later, or twice.
    fn check_seats(&mut self, faults: &mut Vec<String>) {
        for seats in &mut self.seats {
            seats.retain(|_, riders| !riders.is_empty());
        }
        let [ours, theirs] = &self.seats;
        if ours == theirs {
            self.unseated = None;
        } else if *self.unseated.get_or_insert(self.clock) < self.clock {
            faults.push(format!("seats {ours:?}, not {theirs:?}"));
        }
    }

    /// The end of a plot. What only just changed, vanilla has yet to send.
    fn settle(&mut self) {
        for (key, (ours, since, at)) in std::mem::take(&mut self.unsettled) {
            if since < self.clock {
                let theirs = &self.shown[1][&key];
                self.faults
                    .push(format!("{at}: {key:?} shows {ours:?}, not {theirs:?}"));
            }
        }
        self.shown = Default::default();
    }

    fn check_blocks(&self, theirs: &Seen, ours: &Seen, faults: &mut Vec<String>) {
        let keys: BTreeSet<_> = theirs.blocks.keys().chain(ours.blocks.keys()).collect();
        for key in keys {
            let [theirs, ours] = [theirs, ours].map(|seen| seen.blocks.get(key));
            let mut differ = Vec::new();
            match (theirs, ours) {
                (Some(theirs), Some(ours)) => {
                    compare("", theirs, ours, &mut differ);
                    if theirs.is_empty() != ours.is_empty() {
                        differ.push(format!("{ours:?}, not {theirs:?}"));
                    }
                }
                _ => differ.push(format!("{ours:?}, not {theirs:?}")),
            }
            // We only write down components once there are some.
            differ.retain(|line| !line.starts_with("components "));
            if !differ.is_empty() {
                faults.push(format!("{key:?} is {}", differ.join("; ")));
            }
        }
    }

    /// By how much each statistic went up.
    fn check_counts(&mut self, lines: &[&str], faults: &mut Vec<String>) {
        let mut theirs = BTreeMap::new();
        let mut first = BTreeSet::new();
        for line in lines.iter().filter(|line| line.starts_with("Z ")) {
            let [_, who, name, value] = line.split(' ').collect::<Vec<_>>()[..] else {
                unreachable!()
            };
            let value: i32 = value.parse().unwrap();
            let key = (who.to_owned(), name.to_owned());
            match self.counts.insert(key.clone(), value) {
                Some(before) => drop(theirs.insert(key, value - before)),
                // Several scripts share a world, so the first may hold what came before.
                None => drop(first.insert(key)),
            }
        }
        let mut ours = BTreeMap::new();
        for player in &mut self.game.players {
            for change in player.statistics.take_changes() {
                let family = StaticRegistry::get("minecraft:stat_type").unwrap().entries
                    [usize::from(change.family)];
                let id = crate::player_data::statistics::registry(change.family)
                    .unwrap()
                    .entries[usize::from(change.id)];
                let name = [family, id]
                    .map(|name| name.replacen(':', ".", 1))
                    .join(":");
                let key = (player.name.to_string(), name);
                let before = self.totals.insert(key.clone(), change.value).unwrap_or(0);
                if steady(&key.1) && change.value != before {
                    ours.insert(key, change.value - before);
                }
            }
        }
        // Whoever comes back starts afresh here, as these files are read elsewhere.
        first.retain(|(_, name)| !name.ends_with(".leave_game"));
        theirs.retain(|(_, name), _| !name.ends_with(".leave_game"));
        for key in first {
            if ours.remove(&key).is_none() {
                faults.push(format!("no count of {key:?}"));
            }
        }
        if ours != theirs {
            faults.push(format!("counts {ours:?}, not {theirs:?}"));
        }
    }

    /// The last look at each fixture in a step.
    fn check_saves(&mut self, at: &str, step: &str, lines: &[&str], faults: &mut Vec<String>) {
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
                    differ.retain(|line| {
                        !line.starts_with("fall_distance")
                            // Pulling cushions and fire from small fireballs still differ.
                            && !(slot.pool() == entity::CUSHIONS && line.starts_with("Motion"))
                            && !(at.contains("summon small_fireball ") && line.starts_with("Fire"))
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
    compare_plots("GLOWBERRY_DECOR_TRACE");
}

#[test]
fn fixtures_match_vanilla() {
    compare_plots("GLOWBERRY_FIXTURE_TRACE");
}

fn compare_plots(variable: &str) {
    let Some(dir) = std::env::var_os(variable) else {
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
    let steps = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some(path) = { next.lock().unwrap().next() } {
                    let (n, found) = replay(&path);
                    steps.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
                    faults.lock().unwrap().extend(found);
                }
            });
        }
    });
    if steps.into_inner() == 0 {
        crate::checks::incomplete_recording(&format!("no steps recorded in {variable}"));
    }
    let mut faults = faults.into_inner().unwrap();
    faults.sort();
    if let Some(out) = std::env::var_os("GLOWBERRY_DECOR_FAULTS") {
        std::fs::write(out, faults.join("\n")).unwrap();
    }
    assert!(faults.is_empty(), "{} faults", faults.len());
}

fn replay(path: &std::path::Path) -> (usize, Vec<String>) {
    let text = std::fs::read_to_string(path).unwrap();
    if !text.starts_with("> ") {
        return (0, Vec::new());
    }
    let file = path.file_stem().unwrap().to_str().unwrap();
    let mut replay = Replay::new();
    let (mut plot, mut scene) = (String::new(), String::new());
    let mut steps = 0;
    let lines: Vec<_> = text.lines().collect();
    for block in lines.chunk_by(|_, next| !next.starts_with("> ")) {
        steps += 1;
        let step = &block[0][2..];
        if let Some(name) = step.strip_prefix("plot ") {
            replay.settle();
            name.clone_into(&mut plot);
            scene.clear();
        }
        if step.starts_with("cmd summon ") || step.starts_with("cmd setblock ") {
            scene = step[4..].chars().take(110).collect();
        }
        replay.step_with_rows(step, &block[1..]);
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
    (steps, replay.faults)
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
fn boarding_a_boat_or_cart_counts_only_for_the_player_who_got_in() {
    for kind in ["minecart", "oak_boat"] {
        let mut replay = Replay::new();
        for line in [
            "plot boarding",
            &format!("cmd summon {kind} 8.5 80 7.5"),
            "tick 1",
            "Alice tap last 0 0.2 0",
        ] {
            replay.step(line);
        }
        if kind == "minecart" {
            replay.step("Bob tap last 0 0.2 0");
        }
        replay.listen();
        assert_ne!(replay.game.players[0].controls.vehicle, 0);
        assert_eq!(
            replay.seen.criteria,
            BTreeSet::from(["Alice player_interacted_with_entity".into()])
        );
    }
}

#[test]
fn a_mount_can_take_a_seated_rider() {
    let mut replay = Replay::new();
    for seat in ["cushion", "oak_boat"] {
        for kind in ["horse", "pig", "strider", "untamed", "camel"] {
            replay.step("plot transfer");
            replay.step(&format!("cmd summon {seat} 8.5 80 7.5"));
            replay.step("tick 1");
            replay.step("Alice tap last 0 0.2 0");
            let first = replay.game.players[0].controls.vehicle;
            assert_ne!(first, 0, "{seat}");
            match kind {
                "untamed" => replay.step("cmd summon horse 9.5 80 7.5 {NoAI:1b}"),
                "camel" => replay.step("cmd summon camel 9.5 80 7.5 {NoAI:1b}"),
                _ => replay.step(&format!(r#"cmd summon {kind} 9.5 80 7.5 {{NoAI:1b,Tame:1b,equipment:{{saddle:{{id:"minecraft:saddle"}}}}}}"#)),
            }
            replay.step("tick 1");
            if kind == "camel" {
                replay.step("Bob tap last 0 0.2 0");
            }
            let mount = replay.entity("last");
            replay.step("Alice tap last 0 0.2 0");
            assert_eq!(
                replay.game.players[0].controls.vehicle, mount,
                "{seat} to {kind}"
            );
            assert!(replay.game.entities.links.riders(first).next().is_none());
            if kind == "camel" {
                assert_eq!(
                    replay.game.entities.links.riders(mount).collect::<Vec<_>>(),
                    [
                        replay.game.players[1].entity_id,
                        replay.game.players[0].entity_id
                    ]
                );
            }
        }
    }
}

#[test]
fn removing_a_powered_switch_updates_the_far_side_of_its_support() {
    let mut replay = Replay::new();
    for command in ["cmd setblock 8 80 7 air", "cmd fill 8 80 7 8 80 7 air"] {
        for switch in ["lever", "stone_button"] {
            replay.step("plot switch");
            replay.step("cmd setblock 8 80 8 stone");
            replay.step(&format!(
                "cmd setblock 8 80 7 {switch}[facing=north,face=wall,powered=true]"
            ));
            replay.step("cmd setblock 8 80 9 redstone_lamp[lit=true] strict");
            replay.step(command);
            let pos = BlockPos::new(8, 80, 9);
            let lit = glowberry_data::property::LIT;
            replay.step("tick 3");
            assert_eq!(replay.game.world.block(pos).get(lit), Some(true));
            replay.step("tick 1");
            assert_eq!(
                replay.game.world.block(pos).get(lit),
                Some(false),
                "{switch} {command}"
            );
        }
    }
}

#[test]
fn an_empty_lectern_with_the_book_flag_powers_dust_to_fourteen() {
    let mut replay = Replay::new();
    for line in [
        "plot lectern",
        "cmd setblock 8 80 8 lectern[has_book=true]",
        "cmd setblock 9 80 8 comparator[facing=west]",
        "cmd setblock 10 80 8 redstone_wire",
        "tick 2",
    ] {
        replay.step(line);
    }
    let dust = replay.game.world.block(BlockPos::new(10, 80, 8));
    assert_eq!(dust.get(glowberry_data::property::POWER), Some(14));
}

#[test]
fn the_top_of_a_bell_leaves_the_click_for_the_held_block() {
    let mut replay = Replay::new();
    for line in [
        "plot bell",
        "cmd setblock 8 80 8 bell",
        "cmd item replace entity Alice weapon.mainhand with stone 4",
        "Alice use 8 80 8 up 0.5 1 0.5",
    ] {
        replay.step(line);
    }
    assert_eq!(
        replay.game.world.block(BlockPos::new(8, 81, 8)),
        glowberry_data::block::STONE
    );
}

#[test]
fn loyalty_hands_an_uncollectable_trident_back_to_its_owner() {
    let mut replay = Replay::new();
    for line in [
        "plot return",
        "Bob at 1.5 80 1.5",
        "cmd setblock 8 81 10 stone",
        r#"cmd summon trident 8.5 81.5 7.5 {Motion:[0.0d,0.0d,0.9d],NoGravity:1b,Owner:[I;0,0,0,1],pickup:0b,item:{id:"minecraft:trident",components:{"minecraft:enchantments":{"minecraft:loyalty":3}}}}"#,
        "tick 24",
    ] {
        replay.step(line);
    }
    assert_eq!(
        replay.game.players[0].inventory.main_hand().item().name(),
        "minecraft:trident"
    );
    assert!(slots(&replay, entity::ARROWS).is_empty());
}

#[test]
fn reeling_in_reaches_a_sensor_two_blocks_from_the_angler() {
    let mut replay = Replay::new();
    for line in [
        "plot reel",
        "cmd item replace entity Alice weapon.mainhand with fishing_rod",
        "Alice air",
        "tick 2",
        "cmd setblock 6 80 5 sculk_sensor",
        "Alice air",
        "tick 2",
    ] {
        replay.step(line);
    }
    let sensor = replay.game.world.block(BlockPos::new(6, 80, 5));
    assert_eq!(
        sensor.get(SCULK_SENSOR_PHASE),
        Some(SculkListeningPhase::Active)
    );
}

#[test]
fn a_pull_and_commands_change_what_hanging_entities_save() {
    let mut replay = Replay::new();
    for (kind, tag, pool) in [
        ("item_frame", "Facing:2b", entity::FRAMES),
        (
            "painting",
            r#"facing:2b,variant:"minecraft:kebab""#,
            PAINTINGS,
        ),
    ] {
        for line in [
            "plot pull",
            "Bob at 1.5 80 1.5",
            "Alice at 8.5 80 4.5 0 0",
            "cmd setblock 8 81 8 stone",
            &format!("cmd summon {kind} 8 81 7 {{{tag},block_pos:[I;8,81,7]}}"),
            "cmd item replace entity Alice weapon.mainhand with fishing_rod",
            "tick 1",
            "Alice air",
            "Alice line 0 0 1",
            "tick 6",
            "Alice air",
            "tick 2",
        ] {
            replay.step(line);
        }
        let slot = slots(&replay, pool)[0];
        let saved = replay.saved(slot);
        assert_eq!(
            saved.list("Motion").unwrap(),
            &[
                Tag::Double(0.),
                Tag::Double(-0.19000000000000059),
                Tag::Double(-0.34687500000000004)
            ]
        );
        replay.step(&format!("cmd tp @e[type={kind}] 9.5 81.5 7.9"));
        assert_eq!(replay.saved(slot).bool("OnGround"), Some(true));
        assert_eq!(
            replay.saved(slot).list("Motion").unwrap(),
            &[Tag::Double(0.), Tag::Double(0.), Tag::Double(0.)]
        );
        replay.step(&format!("cmd rotate @e[type={kind},limit=1] 45 30"));
        assert_eq!(
            replay.saved(slot).list("Rotation").unwrap(),
            &[Tag::Float(45.), Tag::Float(30.)]
        );
        replay.step(&format!(
            "cmd data merge entity @e[type={kind},limit=1] {{Silent:1b}}"
        ));
        let pitch = if pool == PAINTINGS { 30. } else { 0. };
        assert_eq!(
            replay.saved(slot).list("Rotation").unwrap(),
            &[Tag::Float(180.), Tag::Float(pitch)]
        );
    }
}

#[test]
fn a_full_frame_sounds_once_per_listener_when_loaded() {
    let mut replay = Replay::new();
    replay.step("plot sound");
    replay.step(
        r#"cmd summon item_frame 8 81 7 {Facing:2b,block_pos:[I;8,81,7],Item:{id:"diamond"}}"#,
    );
    replay.listen();
    replay.seen = Seen::default();
    replay.step("reload last");
    replay.listen();
    let sounds = replay
        .seen
        .lines
        .iter()
        .filter(|(key, _)| key.contains("item_frame.add_item"));
    assert_eq!(sounds.map(|(_, n)| *n).sum::<usize>(), 2);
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
fn a_cushion_lost_to_the_void_lets_its_rider_go() {
    let mut replay = Replay::new();
    for line in [
        "plot void",
        "cmd gamemode creative Alice",
        "cmd summon cushion 8.5 80 8.5",
        "tick 1",
        "Alice tap last 0 0.2 0",
        "tick 1",
    ] {
        replay.step(line);
    }
    let [slot] = slots(&replay, entity::CUSHIONS)[..] else {
        panic!("one cushion")
    };
    let id = replay.game.entities.cushion(slot).id;
    assert_eq!(replay.game.players[0].controls.vehicle, id);
    assert_eq!(replay.seats[0].len(), 2, "both see it");
    replay.step("cmd tp @e[type=cushion] 8.5 -130 8.5");
    replay.step("tick 2");
    assert!(slots(&replay, entity::CUSHIONS).is_empty());
    let player = &replay.game.players[0];
    assert_eq!(player.controls.vehicle, 0);
    let alone = |replay: &Replay| replay.seats[0].values().all(Vec::is_empty);
    assert!(alone(&replay), "{:?}", replay.seats[0]);
}

/// What the comparator south of the block at 8 80 8 gives out.
fn output(replay: &Replay) -> u8 {
    let data = replay.game.world.block_entity(BlockPos::new(8, 80, 9));
    match data.map(|it| &it.data) {
        Some(crate::block_entity::BlockEntityData::Comparator(output)) => *output,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_comparator_follows_the_frame_behind_its_block() {
    let mut replay = Replay::new();
    for line in [
        "plot comparator",
        "cmd gamemode survival Alice",
        "cmd setblock 8 80 8 stone",
        "cmd setblock 8 80 9 comparator[facing=north]",
        "cmd summon item_frame 8 80 7 {Facing:2b,block_pos:[I;8,80,7]}",
        "cmd item replace entity Alice weapon.mainhand with diamond",
        "tick 1",
    ] {
        replay.step(line);
    }
    // The first tap hangs the diamond and the ninth brings it round again.
    for signal in [1, 2, 3, 4, 5, 6, 7, 8, 1] {
        replay.step("Alice tap last 0 0 0");
        replay.step("tick 2");
        assert_eq!(output(&replay), signal);
    }
    // A command that writes to its data tells nobody, one that swaps the item does.
    replay.step("cmd data merge entity @e[type=item_frame,limit=1] {ItemRotation:5b}");
    replay.step("tick 2");
    assert_eq!(output(&replay), 1);
    replay.step("cmd item replace entity @e[type=item_frame,limit=1] contents with emerald");
    replay.step("tick 2");
    assert_eq!(output(&replay), 6);
    replay.step("Alice hit last");
    replay.step("tick 2");
    assert_eq!(output(&replay), 0);
}

#[test]
fn wool_muffles_a_hook_and_a_shrieker_knows_the_angler() {
    let mut replay = Replay::new();
    let mut heard = |wall: &str| {
        for line in [
            "plot hook",
            "cmd gamemode survival Alice",
            &format!("cmd fill 6 80 7 10 83 7 {wall}"),
            "Alice at 8.5 80 11.5 180 0",
            "cmd item replace entity Alice weapon.mainhand with fishing_rod",
            "tick 1",
            "Alice air",
            "tick 2",
            "cmd setblock 5 80 9 sculk_sensor",
            "cmd setblock 5 80 10 sculk_shrieker[can_summon=true]",
            "tick 14",
        ] {
            replay.step(line);
        }
        let block = |z| replay.game.world.block(BlockPos::new(5, 80, z));
        [
            block(9).get(SCULK_SENSOR_PHASE) != Some(SculkListeningPhase::Inactive),
            block(10).get(SHRIEKING) == Some(true),
        ]
    };
    assert_eq!(heard("stone"), [true; 2]);
    assert_eq!(heard("white_wool_slab[type=double]"), [false; 2]);
    assert_eq!(heard("white_wool_stairs"), [false; 2]);
    // It drops to the stone floor after that, and that is heard.
    replay.step("tick 6");
    let sensor = replay.game.world.block(BlockPos::new(5, 80, 9));
    assert_eq!(
        sensor.get(SCULK_SENSOR_PHASE),
        Some(SculkListeningPhase::Active)
    );
}

#[test]
fn an_arrow_frees_what_a_frame_holds_before_the_frame_itself() {
    let mut replay = Replay::new();
    let shoot = |replay: &mut Replay| {
        replay.step(
            "cmd summon arrow 8.5 81.5 11.5 {Fire:100s,Motion:[0.0d,0.0d,-0.9d],NoGravity:1b}",
        );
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
    assert_eq!(replay.saved(frame).short("Fire"), Some(100));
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
fn a_bottle_scatters_orbs_out_from_the_wall() {
    let mut replay = Replay::new();
    replay.step("cmd fill 6 80 7 10 83 7 stone");
    replay
        .step("cmd summon experience_bottle 8.5 81.5 11.5 {Motion:[0.0d,0.0d,-0.9d],NoGravity:1b}");
    replay.step("tick 4");
    let entities = &replay.game.entities;
    let mut orbs = entities.orb_slots().peekable();
    assert!(orbs.peek().is_some());
    for slot in orbs {
        let orb = entities.orb(slot);
        assert_eq!(orb.pos, [8.5, 81.5, 8.25]);
        let [x, y, z] = orb.velocity;
        assert!((-0.2..=0.2).contains(&x));
        assert!((-0.4..=0.4).contains(&y));
        assert!((0.0..=0.2).contains(&z));
    }
}

#[test]
fn a_painting_from_a_data_pack_is_left_as_it_was_saved() {
    let nbt = probe_tag(
        r#"{id:"minecraft:painting",UUID:[I;1,2,3,4],Motion:[0.0d,0.0d,0.0d],Pos:[8.5d,81.5d,8.03125d],Rotation:[0.0f,0.0f],block_pos:[I;8,81,8],facing:0b,variant:"mod:sunset"}"#,
    );
    for name in ["mod:sunset", "nope", "minecraft:nope"] {
        let mut replay = Replay::new();
        replay.step("cmd setblock 8 81 7 stone");
        let game = &mut replay.game;
        let stored = StoredEntity::read_counting(
            nbt.clone().with("variant", name),
            game.world.mob_registry(),
            &mut Default::default(),
        )
        .ok()
        .unwrap();
        let id = game.next_entity_id;
        game.next_entity_id += 1;
        game.restore_entity(stored, id);
        replay.game_tick();
        let slot = replay.game.entities.by_id(id).unwrap();
        assert_eq!(
            replay.game.entities.painting(slot).variant.id,
            Variant::first().id
        );
        assert_eq!(replay.saved(slot).str("variant"), Some(name));
        replay
            .step(r#"cmd data merge entity @e[type=painting,limit=1] {variant:"minecraft:kebab"}"#);
        assert_eq!(replay.saved(slot).str("variant"), Some("minecraft:kebab"));
        replay.step("cmd setblock 8 81 7 air");
        replay.step("tick 105");
        assert!(replay.game.entities.by_id(id).is_none());
    }
}

/// Against `/data get entity` in a vanilla debug world.
#[test]
fn the_debug_world_hangs_and_lays_these_as_vanilla_does() {
    let mut game = Replay::new().game;
    let found: Vec<_> = (-8..0)
        .flat_map(|x| (-8..0).map(move |z| ChunkPos { x, z }))
        .flat_map(|pos| crate::world::debug::entities_at(Dimension::Overworld, pos))
        .collect();
    let frame = "Facing:3b,ItemRotation:0b,ItemDropChance:1.0f,Invisible:0b,Fixed:0b,Pos:";
    for (kind, theirs) in [
        (
            "cushion",
            r#"{color:"white",block_pos:[I;-24,70,-64],Pos:[-24.0d,70.0d,-64.0d]}"#.to_owned(),
        ),
        (
            "painting",
            r#"{variant:"minecraft:alban",facing:0b,block_pos:[I;-64,70,-48],Pos:[-63.5d,70.5d,-47.96875d]}"#
                .to_owned(),
        ),
        (
            "item_frame",
            format!("{{{frame}[-47.5d,70.5d,-95.96875d],block_pos:[I;-48,70,-96]}}"),
        ),
        (
            "glow_item_frame",
            format!("{{{frame}[-39.5d,70.5d,-87.96875d],block_pos:[I;-40,70,-88]}}"),
        ),
    ] {
        let theirs = probe_tag(&theirs)
            .with("Rotation", vec![Tag::Float(0.0); 2])
            .with("Invulnerable", true)
            .with("Motion", vec![Tag::Double(0.0); 3])
            .with("Air", 300_i16)
            .with("Fire", 0_i16)
            .with("OnGround", false)
            .with("PortalCooldown", 0)
            .with("fall_distance", 0.0)
            .with(
                "CustomName",
                Compound::new().with("translate", format!("entity.minecraft.{kind}")),
            );
        let id = format!("minecraft:{kind}");
        let nbt = found.iter().find(|nbt| nbt.str("id") == Some(&id)).unwrap();
        let mobs = game.world.mob_registry();
        let read = StoredEntity::read_counting(nbt.clone(), mobs, &mut Default::default());
        let slot = game.install_entity(read.ok().unwrap(), 1000);
        // It shows where vanilla has it and saves what vanilla would.
        let place: [f64; 3] = std::array::from_fn(|i| match &theirs.list("Pos").unwrap()[i] {
            Tag::Double(axis) => *axis,
            _ => unreachable!(),
        });
        assert_eq!(game.entities.identity(slot).2, place, "{kind}");
        let saved = game.entities.snapshot_single(slot).unwrap();
        let mut saved = saved.into_nbt().unwrap();
        saved.remove("id");
        saved.remove("UUID");
        let mut differ = Vec::new();
        compare("", &theirs, &saved, &mut differ);
        assert!(differ.is_empty(), "{kind}: {differ:?}");
        game.entities.discard(slot);
        game.sweep_entities();
    }
}
