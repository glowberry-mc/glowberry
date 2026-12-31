//! Plays back what `tools/admin-probe/locations.py` recorded on vanilla,
//! one row at a time, and compares every reply. `GLOWBERRY_LOCATE_TRACE`
//! names the folder with a recording of each mode.

use crate::world::wait::Wait;
use std::collections::HashMap;

use glowberry_data::{packets::play::clientbound as id, property::Direction};
use glowberry_nbt::Tag;
use glowberry_protocol::{
    Reader,
    nbt::{Limits, read_network_slice},
    packets::{
        block::{BlockHit, BlockPos, Hand, UseItemOn},
        config::ClientInformation,
        play,
    },
};

use super::*;
use crate::config::{Config, LevelType};
use crate::entity::mob::MobRegistry;
use crate::game::entity_chunks::tests::{open_as_configured, open_config};
use crate::net::OutboundReceiver;

/// Run each branch as the first player, including the usual feedback for a parse error.
pub(super) fn player_results(game: &mut Game, line: &str, level: u8) -> Vec<Option<i32>> {
    let parsed = game.commands.dispatcher.parse(line, 0, level);
    let sender = Sender::Player(0);
    let mut results = Vec::new();
    if let Some(execute) = parsed.execute.filter(|_| parsed.cursor == line.len()) {
        run::line(game, sender, line, &parsed.context, execute, |n| {
            results.push(n)
        });
    } else {
        parsed.error(line).send(game, sender, line);
    }
    results
}

/// A parse error has no result. A command that ran and failed has success zero.
pub(super) fn run_and_capture(game: &mut Game, line: &str) -> Option<(bool, i32)> {
    player_results(game, line, 4)
        .pop()
        .map(|n| (n.is_some(), n.unwrap_or(0)))
}

/// Unwrap heterogeneous NBT list element `{ "": v }` into `v`.
pub(super) fn unwrap_arg(tag: &Tag) -> &Tag {
    if let Some(c) = tag.as_compound()
        && c.len() == 1
        && let Some(v) = c.get("")
    {
        return v;
    }
    tag
}

pub(super) fn translation_key(tag: &Tag) -> Option<(&str, &[Tag])> {
    let c = tag.as_compound()?;
    if let Some(key) = c.str("translate") {
        return Some((key, c.list("with").unwrap_or(&[])));
    }
    if let Some(extra) = c.list("extra")
        && let Some(first) = extra.first()
    {
        return translation_key(first);
    }
    None
}

pub(super) fn trace(mode: &str) -> Option<String> {
    let dir = std::env::var_os("GLOWBERRY_LOCATE_TRACE")?;
    let path = std::path::Path::new(&dir).join(format!("{mode}/{mode}.tsv"));
    Some(crate::checks::read_recording(&path))
}

pub(super) fn hex(text: &str) -> Vec<u8> {
    let pairs = text.as_bytes().chunks(2);
    pairs
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

/// A chat message, unless it announces an advancement. Those carry a
/// player's UUID.
pub(super) fn component(mut body: &[u8]) -> Option<Tag> {
    let message = tidy(read_network_slice(&mut body, Limits::network()).unwrap());
    let key = message
        .as_compound()
        .and_then(|fields| fields.str("translate"));
    let advancement = key.is_some_and(|key| key.starts_with("chat.type.advancement."));
    (!advancement).then_some(message)
}

/// The two servers can write the same plain text as different tags.
fn tidy(tag: Tag) -> Tag {
    match tag {
        Tag::Compound(fields) if fields.len() == 1 && fields.str("text").is_some() => {
            Tag::string(fields.str("text").unwrap())
        }
        Tag::Compound(fields) => {
            let fields = fields.iter();
            Tag::compound(fields.map(|(key, tag)| (key, tidy(tag.clone()))).collect())
        }
        Tag::List(tags) => Tag::list(tags.into_iter().map(tidy).collect::<Vec<_>>()),
        other => other,
    }
}

pub(super) fn plain(tag: &Tag) -> String {
    names::plain(&Text::from_nbt(tag.clone()))
}

fn function_level(properties: &str) -> u8 {
    let properties: serde_json::Value = serde_json::from_str(properties).unwrap_or_default();
    let level = &properties["function-permission-level"];
    let level = level.as_i64().or_else(|| level.as_str()?.parse().ok());
    level.map_or(2, |level| level.clamp(0, 4) as u8)
}

/// Peaceful unless a recording needs more, so no slime joins in.
fn difficulty(properties: &str) -> glowberry_anvil::Difficulty {
    use glowberry_anvil::Difficulty;
    let properties: serde_json::Value = serde_json::from_str(properties).unwrap_or_default();
    match properties["difficulty"].as_str() {
        Some("easy") => Difficulty::Easy,
        Some("normal") => Difficulty::Normal,
        Some("hard") => Difficulty::Hard,
        _ => Difficulty::Peaceful,
    }
}

/// A command's success and result, as `execute store` leaves them.
pub(super) type Outcome = [String; 2];

pub(super) struct Replay {
    pub(super) game: Game,
    pub(super) players: Vec<(String, OutboundReceiver)>,
    /// Chat Alice was sent and nobody has read yet.
    heard: Vec<Tag>,
    /// How far everyone who joins asks to see.
    pub(super) view: u8,
    /// Everything everyone was sent but Alice's chat, if anything wants it.
    pub(super) seen: Option<Vec<(String, bytes::Bytes)>>,
    /// Entities stay as they are between commands, as after `/tick freeze`.
    pub(super) frozen: bool,
    /// Puts Alice's chat among the packets too, in the order she got them.
    pub(super) chat_seen: bool,
    pub(super) dir: tempfile::TempDir,
}

impl Replay {
    /// Opens a world with the properties the recording's server had.
    pub(super) fn open(dir: tempfile::TempDir, properties: &str) -> Self {
        Self::open_in(dir, properties, open_config)
    }

    /// The same with the world's real threads.
    pub(super) fn open_on_threads(dir: tempfile::TempDir, properties: &str) -> Self {
        Self::open_in(dir, properties, open_as_configured)
    }

    fn open_in(
        dir: tempfile::TempDir,
        properties: &str,
        open: fn(Config, MobRegistry) -> Game,
    ) -> Self {
        let level_type = match properties.contains("minecraft:flat") {
            true => LevelType::Flat,
            false => LevelType::Normal,
        };
        let config = Config {
            world: dir.path().to_owned(),
            level_type,
            generate_structures: !properties.contains(r#""generate-structures": "false""#),
            seed: Some(42),
            online_mode: false,
            difficulty: difficulty(properties),
            function_permission_level: function_level(properties),
            ..Config::default()
        };
        Self {
            game: open(config, MobRegistry::vanilla()),
            players: Vec::new(),
            heard: Vec::new(),
            view: 2,
            seen: None,
            frozen: false,
            chat_seen: false,
            dir,
        }
    }

    /// Saves everything and opens the world again, with nobody in it.
    pub(super) fn reopen(self, properties: &str) -> Self {
        let Self {
            mut game,
            dir,
            view,
            ..
        } = self;
        game.save_and_flush();
        drop(game);
        let mut replay = Self::open(dir, properties);
        replay.view = view;
        replay
    }

    pub(super) fn join(&mut self, name: &str) {
        let (joining, packets) = self.joining(name);
        self.game.join(joining, Ok(None));
        self.welcome(name, packets);
    }

    /// Joins with the file an earlier visit left.
    pub(super) fn rejoin(&mut self, name: &str) {
        let (joining, packets) = self.joining(name);
        let conn = joining.conn;
        self.game.begin_join(joining);
        let mut wait = Wait::new("the player's file");
        while self.game.locate(conn).is_none() {
            wait.on_world(&self.game.world);
            self.tick();
        }
        self.welcome(name, packets);
    }

    pub(super) fn joining(&self, name: &str) -> (crate::game::Joining, OutboundReceiver) {
        let (out, packets) = crate::net::play_channel();
        let joining = crate::game::Joining {
            conn: self.players.len() as u64 + 1,
            ip: std::net::Ipv4Addr::LOCALHOST.into(),
            uuid: uuid::Uuid::from_u128(self.players.len() as u128 + 1),
            name: name.to_owned(),
            properties: Vec::new(),
            client: ClientInformation {
                view_distance: self.view,
                ..Default::default()
            },
            out,
        };
        (joining, packets)
    }

    fn welcome(&mut self, name: &str, packets: OutboundReceiver) {
        if name == "Alice" {
            let uuid = uuid::Uuid::from_u128(1);
            let admin = &self.game.shared.admin;
            admin.write().unwrap().op(uuid, name.to_owned());
        }
        self.players.push((name.to_owned(), packets));
    }

    /// The chat Alice has been sent since the last time.
    pub(super) fn chat(&mut self) -> Vec<Tag> {
        self.receive();
        std::mem::take(&mut self.heard)
    }

    /// Reads every packet, so a long command can't fill a queue and
    /// disconnect someone.
    pub(super) fn receive(&mut self) {
        for (name, packets) in &mut self.players {
            while let Ok(packet) = packets.try_recv() {
                let mut r = Reader::new(&packet);
                if r.varint().unwrap() == id::SYSTEM_CHAT && name == "Alice" {
                    let body = r.bytes(r.remaining()).unwrap();
                    self.heard.extend(component(body));
                    if self.chat_seen
                        && let Some(seen) = &mut self.seen
                    {
                        seen.push((name.clone(), packet));
                    }
                } else if let Some(seen) = &mut self.seen {
                    seen.push((name.clone(), packet));
                }
            }
        }
    }

    fn settled(&mut self) -> bool {
        Dimension::ALL.into_iter().all(|dimension| {
            if !self.game.is_open(dimension) {
                return true;
            }
            self.game.enter(dimension);
            let world = &self.game.world;
            let forced = world.forced.chunks();
            forced.iter().all(|&pos| {
                (-2..=2).all(|dx| {
                    (-2..=2).all(|dz| {
                        let pos = crate::world::chunk::ChunkPos {
                            x: pos.x + dx,
                            z: pos.z + dz,
                        };
                        world.loaded(pos).is_some()
                    })
                })
            })
        })
    }

    pub(super) fn tick(&mut self) {
        self.game.tick();
        self.receive();
        // Nobody is here to answer, and a slow machine takes a while.
        for conn in 1..=self.players.len() as u64 {
            if let Some(player) = self.game.locate(conn) {
                let player = &mut self.game.players[player];
                player.keep_alive_pending = None;
                player.chunks.batches_in_flight = 0;
            }
        }
        self.game.enter(Dimension::Overworld);
    }

    /// Lets the world run on once its chunks are in. Loading them isn't
    /// counted.
    pub(super) fn wait(&mut self, seconds: f64) {
        let mut wait = Wait::new("the chunks");
        while !self.settled() {
            wait.on_world(&self.game.world);
            self.tick();
        }
        for _ in 0..(seconds * 20.) as u32 {
            self.tick();
        }
    }

    /// Lets the chunks around everyone load. Vanilla's `/tp` waits for them.
    pub(super) fn arrive(&mut self) {
        let mut wait = Wait::new("the chunks around everyone");
        loop {
            self.tick();
            let game = &self.game;
            let here = game.players.iter().all(|player| {
                let [x, _, z] = player.position.map(|n| n.floor() as i32 >> 4);
                (-1..=1).all(|dx| {
                    (-1..=1).all(|dz| {
                        let pos = crate::world::chunk::ChunkPos {
                            x: x + dx,
                            z: z + dz,
                        };
                        game.world.loaded(pos).is_some()
                    })
                })
            });
            if here {
                return;
            }
            wait.on_world(&self.game.world);
        }
    }

    /// The body of the suggestions Alice was sent, in hex.
    pub(super) fn suggestions(&mut self) -> String {
        let packets = &mut self.players[0].1;
        loop {
            let packet = packets.try_recv().expect("suggestions were sent");
            let mut r = Reader::new(&packet);
            if r.varint().unwrap() == id::COMMAND_SUGGESTIONS {
                let body = r.bytes(r.remaining()).unwrap();
                return body.iter().map(|byte| format!("{byte:02x}")).collect();
            }
        }
    }

    pub(super) fn leave(&mut self, name: &str) {
        let index = self.players.iter().position(|(n, _)| n == name).unwrap();
        self.players.remove(index);
        self.game.leave(index as u64 + 1, None);
    }

    /// Runs a command between ticks, as the player with this index.
    pub(super) fn say(&mut self, player: u64, command: &str, level: u8) {
        let index = self.game.locate(player + 1).unwrap();
        dispatch(&mut self.game, Sender::Player(index), command, level);
        self.game.enter(Dimension::Overworld);
    }

    /// Seats Alice on the entity with this tag, or takes her off, as `/ride`
    /// would.
    pub(super) fn ride(&mut self, tag: Option<&str>) {
        let index = self.game.locate(1).unwrap();
        let Some(tag) = tag else {
            return self.game.dismount(index);
        };
        let mount = self.game.entities.identity(self.tagged(tag)).0;
        self.game.board_player(index, mount);
    }

    /// The first entity here with this tag.
    pub(super) fn tagged(&self, tag: &str) -> crate::entity::Slot {
        let selector = format!("@e[tag={tag},limit=1]");
        let selector = Selector::parse(&mut Cursor::new(&selector, 0), true, false, false);
        let Ok(selector) = selector else {
            panic!("{tag}");
        };
        let origin = Sender::Console.origin(&self.game);
        let arguments::Target::Entity(_, slot) = selector.select_entities(&self.game, origin)[0]
        else {
            panic!("{tag} is a player");
        };
        slot
    }

    /// Has Alice's client accept where it was last put.
    pub(super) fn settle(&mut self) {
        let index = self.game.locate(1).unwrap();
        let id = self.game.players[index].last_teleport_id;
        self.game
            .apply_packet(index, play::Serverbound::AcceptTeleportation(id));
        self.game.enter(Dimension::Overworld);
    }

    /// Has Alice's client send a packet between ticks.
    pub(super) fn act(&mut self, packet: play::Serverbound) {
        self.settle();
        let index = self.game.locate(1).unwrap();
        self.game.apply_packet(index, packet);
    }

    /// Alice uses whatever she holds on the west side of a block.
    pub(super) fn click(&mut self, pos: BlockPos) {
        self.act(play::Serverbound::UseItemOn(UseItemOn {
            hand: Hand::Main,
            sequence: 1,
            hit: BlockHit {
                pos,
                face: Direction::West,
                cursor: [0., 0.5, 0.5],
                inside: false,
                world_border: false,
            },
        }));
    }

    pub(super) fn run(&mut self, command: &str) -> Vec<Tag> {
        self.chat();
        // A spread can take Alice to another dimension.
        let alice = match self.players.is_empty() {
            true => None,
            false => self.game.locate(1),
        };
        let source = alice.map_or(Sender::Console, Sender::Player);
        dispatch(&mut self.game, source, command, 4);
        // A list of packs or a profile comes from a thread of its own.
        let wait = Wait::new(command);
        while !self.game.later.is_empty() {
            wait.on_thread();
            self.tick();
        }
        self.game.enter(Dimension::Overworld);
        let messages = self.chat();
        if self.frozen {
            self.game.sync_entities();
            self.game.sweep_entities();
            self.receive();
        } else {
            self.tick();
        }
        messages
    }

    pub(super) fn field(&mut self, target: &str, path: &str) -> String {
        let replies = self.run(&format!("data get {target} {path}"));
        let [reply] = &replies[..] else {
            panic!("{target} {path}: {replies:?}");
        };
        let shown = plain(reply);
        let Some((_, value)) = shown.split_once(": ") else {
            panic!("{target} {path}: {shown}");
        };
        value.to_owned()
    }

    pub(super) fn value(&mut self, command: &str) -> (Vec<Tag>, Outcome) {
        self.game
            .world
            .store_command_data("probe:out", Default::default());
        let replies = self.run(&format!(
            "execute store success storage probe:out ok int 1 store result storage probe:out n int 1 run {command}"
        ));
        let saved = self.game.world.command_storage("probe:out").unwrap();
        // The recording starts both at -1 for a command that doesn't parse.
        let outcome = ["ok", "n"].map(|key| saved.int(key).unwrap_or(-1).to_string());
        (replies, outcome)
    }

    /// Whether a condition holds, asked as the console would.
    pub(super) fn test(&mut self, condition: &str) -> bool {
        let command = format!("execute {condition}");
        let parsed = self.game.commands.dispatcher.parse(&command, 0, 4);
        let run = parsed.execute.filter(|_| parsed.cursor == command.len());
        let run = run.unwrap_or_else(|| panic!("{command} doesn't parse"));
        let mut passed = false;
        let game = &mut self.game;
        let context = &parsed.context;
        run::line(game, Sender::Console, &command, context, run, |n| {
            passed |= n.is_some_and(|n| n > 0);
        });
        self.game.enter(Dimension::Overworld);
        passed
    }
}

/// Saved data as the recording prints it.
pub(super) fn json(tag: &Tag) -> serde_json::Value {
    match tag {
        Tag::Byte(n) => (*n).into(),
        Tag::Short(n) => (*n).into(),
        Tag::Int(n) => (*n).into(),
        Tag::Float(n) => (*n).into(),
        Tag::Double(n) => (*n).into(),
        Tag::Long(n) => (*n).into(),
        Tag::IntArray(numbers) => numbers.to_vec().into(),
        Tag::LongArray(numbers) => numbers.to_vec().into(),
        Tag::String(text) => (&**text).into(),
        Tag::List(tags) => tags.iter().map(json).collect(),
        Tag::Compound(fields) => {
            let fields = fields.iter().map(|(key, tag)| (key.to_owned(), json(tag)));
            serde_json::Value::Object(fields.collect())
        }
        other => panic!("{other:?}"),
    }
}

/// Where the entities a spread names ended up.
type Landings = Vec<(String, [f64; 3])>;

fn position(text: &str) -> [f64; 3] {
    let numbers = text.trim_matches(['[', ']']).split(", ");
    let numbers: Vec<f64> = numbers
        .map(|n| n.trim_end_matches('d').parse().unwrap())
        .collect();
    numbers.try_into().unwrap()
}

/// Takes the distance off a `/spreadplayers` reply, which chance decides,
/// and reads the number of groups.
fn take_distance(tag: &mut Tag) -> Option<(String, usize)> {
    let fields = tag.as_compound_mut()?;
    let spread = fields
        .str("translate")
        .is_some_and(|key| key.starts_with("commands.spreadplayers."));
    let list = if spread { "with" } else { "extra" };
    let mut parts = fields.remove(list)?.into_list()?.into_vec();
    let found = if !spread {
        parts.iter_mut().find_map(take_distance)
    } else if parts.len() == 4 {
        let groups = parts[0].as_int().unwrap() as usize;
        parts.pop().map(|last| (plain(&last), groups))
    } else {
        None
    };
    fields.insert(list, parts);
    found
}

/// Takes the distance off what `/locate` found.
fn take_blocks_away(tag: &mut Tag) -> Option<i32> {
    let mut parts = tag
        .as_compound_mut()?
        .remove("with")?
        .into_list()?
        .into_vec();
    let blocks = parts.pop()?.as_int();
    tag.as_compound_mut()?.insert("with", parts);
    blocks
}

/// The furthest vanilla can measure before the square overflows an integer.
const MEASURED: i32 = 46_340;

const EDGE: f64 = 3.0e7;

/// What has to hold after any successful spread, vanilla's or ours.
fn check_spread(command: &str, (distance, groups): &(String, usize), landings: &Landings) {
    let (_, tail) = command.split_once("spreadplayers ").unwrap();
    let words: Vec<&str> = tail.split(' ').collect();
    let number = |at: usize| words[at].parse::<f64>().unwrap();
    let middle = |at: usize| number(at) + if words[at].contains('.') { 0. } else { 0.5 };
    let (center, apart, range) = ([middle(0), middle(1)], number(2), number(3));
    let mut nearest = Vec::new();
    let mut clamped = false;
    for (tag, [x, _, z]) in landings {
        for (at, center) in [x, z].into_iter().zip(center) {
            // Whoever lands past the edge of the world is put back on it.
            if at.abs() >= EDGE - 1. {
                assert!(
                    center.abs() + range >= EDGE - 1. && at.abs() <= EDGE,
                    "{command}: {tag} at {at}"
                );
                clamped = true;
                continue;
            }
            assert_eq!(at.rem_euclid(1.), 0.5, "{command}: {tag}");
            let block = at.floor();
            let reach = (center - range).floor()..=(center + range).floor();
            assert!(reach.contains(&block), "{command}: {tag} at {at}");
        }
        let gaps = landings
            .iter()
            .map(|(_, [ox, _, oz])| (x - ox).hypot(z - oz))
            .filter(|&gap| gap > 0.);
        let gap = gaps.fold(f64::INFINITY, f64::min);
        // Both ends of a gap were rounded to the middle of a block.
        assert!(
            clamped || gap > apart - 2f64.sqrt(),
            "{command}: {tag} has {gap}"
        );
        nearest.push(gap);
    }
    // The distances are between the spots chosen, out past the edge.
    if clamped {
        return;
    }
    // The recording doesn't follow every entity of a crowd, nor what killed
    // pigs drop, and groups can share a spot when there is no least distance.
    let spots: std::collections::HashSet<_> = landings
        .iter()
        .map(|(_, at)| at.map(f64::to_bits))
        .collect();
    // Vanilla measures between the spots it chose, before they are rounded
    // to a block, so both ends can be off by half a diagonal.
    if spots.len() == *groups && !command.ends_with("@e") {
        let mean = nearest.iter().sum::<f64>() / nearest.len() as f64;
        let mean = if nearest.len() == 1 { 0. } else { mean };
        let shown: f64 = distance.replace("Infinity", "inf").parse().unwrap();
        assert!(
            shown == mean || (shown - mean).abs() <= 2f64.sqrt(),
            "{command}: {distance} apart, but landed {mean}"
        );
    }
}

fn replay(trace: &str) {
    let mut rows = trace.lines().peekable();
    let mut dir = Some(tempfile::tempdir().unwrap());
    let mut now: Option<Replay> = None;
    let mut world = None;
    let mut label = "";
    let mut landed: HashMap<String, [f64; 3]> = HashMap::new();
    let mut compared = 0;
    while let Some(row) = rows.next() {
        let (kind, rest) = row.split_once('\t').unwrap();
        if kind == "start" {
            if let Some(last) = now.take() {
                // The next server opens what this one saved, unless it is
                // for another world.
                last.game.shutdown();
                dir = Some(last.dir);
            }
            if world.is_some() {
                dir = Some(tempfile::tempdir().unwrap());
            }
            now = Some(Replay::open(dir.take().unwrap(), rest));
            continue;
        }
        let replay = now.as_mut().expect("a server");
        match kind {
            "world" => world = Some(rest),
            "layout" => label = rest,
            "join" => {
                replay.join(rest);
                replay.wait(0.5);
            }
            "leave" => {
                replay.players.clear();
                while let Some(player) = replay.game.players.first() {
                    replay.game.leave(player.conn, None);
                }
            }
            "wait" => replay.wait(rest.parse().unwrap()),
            "do" => {
                if rest.starts_with("summon ") {
                    landed.clear();
                }
                replay.run(rest);
                if rest.starts_with("tp ") {
                    replay.arrive();
                }
            }
            "test" => {
                let (condition, expected) = rest.split_once('\t').unwrap();
                assert_eq!(
                    replay.test(condition),
                    expected == "True",
                    "{label} {condition}"
                );
                compared += 1;
            }
            "command" => {
                let mut expected = Vec::new();
                while let Some(reply) = rows.next_if(|row| row.starts_with("reply\t")) {
                    expected.extend(component(&hex(reply.split('\t').nth(1).unwrap())));
                }
                let outcome = rows.next_if(|row| row.starts_with("outcome\t"));
                let (mut replies, got) = match outcome {
                    Some(_) => replay.value(rest),
                    None => (replay.run(rest), Outcome::default()),
                };
                let mut wanted = Outcome::default();
                if let Some(outcome) = outcome {
                    wanted = outcome["outcome\t".len()..]
                        .split('\t')
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                        .try_into()
                        .unwrap();
                }
                // Glowberry's flat worlds only build villages, so it has
                // nothing to find where vanilla has strongholds.
                if world == Some("flat villages") && rest.ends_with("stronghold") {
                    continue;
                }
                let shown = |replies: &[Tag]| -> Vec<_> { replies.iter().map(plain).collect() };
                let context = format!(
                    "{label} {rest}: {:?}, not {:?}",
                    shown(&replies),
                    shown(&expected)
                );
                assert_eq!(got, wanted, "{context}");
                // These two share a hash bucket, where vanilla remembers which
                // came first and a chunk doesn't.
                let twins = ["[3, ~, 4]", "[4, ~, 3]"];
                if label == "tie within a chunk"
                    && [&replies, &expected].iter().all(|replies| {
                        let reply = shown(replies).concat();
                        twins.iter().any(|twin| reply.contains(twin))
                    })
                {
                    continue;
                }
                if rest.contains(" run locate ") {
                    // Vanilla gives up on a village by the last integer.
                    if format!("{expected:?}").contains("command.failed") {
                        continue;
                    }
                    let blocks = replies.first().cloned().as_mut().and_then(take_blocks_away);
                    if blocks.is_some_and(|blocks| blocks > MEASURED) {
                        for tag in replies.iter_mut().chain(&mut expected) {
                            take_blocks_away(tag).expect(&context);
                        }
                    }
                }
                let distance = [&mut replies, &mut expected]
                    .map(|tags| tags.iter_mut().find_map(take_distance));
                assert_eq!(replies, expected, "{context}");
                compared += 1;
                let mut landings: [Landings; 2] = Default::default();
                while let Some(at) = rows.next_if(|row| row.starts_with("at\t")) {
                    let [_, name, tag, pos] = at.split('\t').collect::<Vec<_>>()[..] else {
                        panic!("{at}");
                    };
                    let mut expected = position(pos);
                    if tag.starts_with('@') {
                        // Vanilla leaves a mob past the edge of the world.
                        for n in [0, 2] {
                            expected[n] = expected[n].clamp(0.5 - EDGE, EDGE - 0.5);
                        }
                    }
                    let target = if tag == "Alice" { "@s" } else { tag };
                    let got = position(&replay.field(&format!("entity {target}"), "Pos"));
                    if name.starts_with("fresh ") || name.starts_with("gone ") {
                        // Vanilla moves a body in its first second. Here it
                        // stays from the start.
                        let there = [5.5, -60., 5.5];
                        assert_eq!(got, there, "{context}: {tag} moved");
                        assert!(expected == there || name.starts_with("fresh "));
                        continue;
                    }
                    let nether = rest.contains("the_nether");
                    // A mob without AI falls here and has had a tick to.
                    if !(-0.1..=0.).contains(&(got[1] - expected[1])) && !nether {
                        panic!("{context}: {tag} landed at {got:?}, not {expected:?}");
                    }
                    if wanted[0] == "0"
                        && let Some(before) = landed.get(tag)
                    {
                        assert_eq!(got, *before, "{context}: {tag} moved");
                    }
                    landed.insert(tag.to_owned(), got);
                    landings[0].push((tag.to_owned(), got));
                    landings[1].push((tag.to_owned(), expected));
                }
                if wanted[0] == "1" && !landings[0].is_empty() {
                    for (landings, distance) in landings.iter().zip(&distance) {
                        check_spread(rest, distance.as_ref().unwrap(), landings);
                    }
                    let [ours, theirs] = &landings;
                    // Two spots past the edge can both end up in a corner.
                    let edge = |at: &[f64; 3]| at.iter().any(|n| n.abs() >= EDGE - 1.);
                    let apart = |landings: &Landings, a: usize, b: usize| {
                        let [a, b] = [a, b].map(|n| landings[n].1);
                        a != b || edge(&a)
                    };
                    let spaced = !rest.contains("spreadplayers 1020 1020 0 ");
                    for a in 0..ours.len() {
                        for b in 0..a {
                            assert!(
                                !spaced || apart(ours, a, b) == apart(theirs, a, b),
                                "{context}: {} and {} are grouped differently",
                                ours[a].0,
                                ours[b].0
                            );
                        }
                    }
                }
            }
            "respawn" | "loaded" | "confirmed" => {
                let conn = replay
                    .players
                    .iter()
                    .position(|(name, _)| name == rest)
                    .unwrap() as u64
                    + 1;
                let game = &mut replay.game;
                let player = game.locate(conn).unwrap();
                match kind {
                    "respawn" => game.respawn(player),
                    "loaded" => game.apply_packet(player, play::Serverbound::PlayerLoaded),
                    _ => {
                        let id = game.players[player].awaiting_teleport.unwrap();
                        game.apply_packet(player, play::Serverbound::AcceptTeleportation(id));
                    }
                }
            }
            "health" => {
                let (name, expected) = rest.split_once('\t').unwrap();
                let got = replay.field(&format!("entity {name}"), "Health");
                assert_eq!(got, expected, "{label} {name}");
            }
            // What the client was told, for reading.
            "seen" | "in" => {}
            "files" => {
                let last = now.take().unwrap();
                last.game.shutdown();
                let files: serde_json::Value = serde_json::from_str(rest).unwrap();
                for (path, expected) in files.as_object().unwrap() {
                    let saved = last.dir.path().join(path);
                    let saved = glowberry_anvil::world_state::read_saved_data(&saved).unwrap();
                    // Vanilla also writes a file for a dimension with none.
                    let data = saved.map(|(data, _)| data).unwrap_or_default();
                    let [ours, theirs] = [json(&Tag::compound(data)), expected["data"].clone()]
                        .map(|data| {
                            let tickets = data["tickets"].as_array().into_iter().flatten();
                            let mut tickets: Vec<_> = tickets.map(|t| t.to_string()).collect();
                            tickets.sort();
                            tickets
                        });
                    assert_eq!(ours, theirs, "{path}");
                    compared += 1;
                }
                dir = Some(last.dir);
            }
            _ => panic!("{row}"),
        }
    }
    if compared == 0 {
        crate::checks::incomplete_recording("nothing was recorded");
    }
}

macro_rules! replays {
    ($($name:ident $mode:literal,)*) => {$(
        #[test]
        fn $name() {
            if let Some(trace) = trace($mode) {
                replay(&trace);
            }
        }
    )*};
}

replays! {
    forced_chunks_match_vanilla "force",
    points_of_interest_match_vanilla "poi",
    plain_worlds_match_vanilla "worlds",
    spread_surfaces_match_vanilla "surfaces",
    spread_heights_match_vanilla "heights",
    spread_spacing_matches_vanilla "spacing",
    spread_teams_match_vanilla "teams",
    spread_refusals_match_vanilla "refusals",
    spread_edges_match_vanilla "edges",
    spread_of_the_dead_matches_vanilla "dead",
    far_places_match_vanilla "far",
}

/// `world::locate` checks the biomes, several at a time.
#[test]
fn structures_match_vanilla() {
    let Some(trace) = trace("locate") else {
        return;
    };
    let mut wanted = true;
    let rows = trace.lines().filter(|row| {
        if let Some(command) = row.strip_prefix("command\t") {
            wanted = !command.contains(" run locate biome ");
        }
        wanted || row.starts_with("leave\t")
    });
    replay(&rows.collect::<Vec<_>>().join("\n"));
}

/// Compares the trees sent at each permission level for the commands
/// `register` knows, and says how many it compared.
pub(super) fn trees(
    dir: &std::path::Path,
    register: impl Fn(&str) -> Option<fn(&mut Dispatcher)>,
) -> usize {
    let trace = std::fs::read_to_string(dir.join("tree/vanilla.tsv")).unwrap();
    let mut compared = 0;
    for row in trace.lines().filter_map(|row| row.strip_prefix("tree\t")) {
        let [level, name, expected] = row.split('\t').collect::<Vec<_>>()[..] else {
            panic!("{row}");
        };
        let Some(register) = register(name) else {
            continue;
        };
        let mut commands = Dispatcher::new();
        register(&mut commands);
        let Dispatcher { nodes } = &mut commands;
        let mut roots = std::mem::take(&mut nodes[0].children);
        roots.retain(|&id| matches!(&nodes[id].kind, NodeKind::Literal(own) if own == name));
        nodes[0].children = roots;
        let nodes = commands.visible_nodes(level.parse().unwrap());
        let tree = encode(&DeclareCommands {
            nodes: &nodes,
            root: 0,
        });
        assert_eq!(tree[1..], hex(expected), "{name} at {level}");
        compared += 1;
    }
    compared
}

#[test]
fn trees_match_vanilla() {
    let Some(dir) = std::env::var_os("GLOWBERRY_LOCATE_TRACE") else {
        return;
    };
    let register = |name: &str| -> Option<fn(&mut Dispatcher)> {
        Some(match name {
            "forceload" => forceload::register,
            "locate" => locate::register,
            "spreadplayers" => spread::register,
            _ => return None,
        })
    };
    assert_eq!(trees(std::path::Path::new(&dir), register), 15);
}

#[test]
fn completions_match_vanilla() {
    if let Some(trace) = trace("complete") {
        completions(&trace);
    }
}

/// Compares what Alice is offered for every line a recording asked about.
pub(super) fn completions(trace: &str) {
    let mut replay = Replay::open(tempfile::tempdir().unwrap(), "minecraft:flat");
    replay.join("Alice");
    let uuid = replay.game.players[0].uuid;
    let admin = &replay.game.shared.admin;
    admin.write().unwrap().op(uuid, "Alice".into());
    let lines = trace
        .lines()
        .filter_map(|row| row.strip_prefix("complete\t"));
    for (n, line) in lines.enumerate() {
        let (input, expected) = line.split_once('\t').unwrap();
        while replay.players[0].1.try_recv().is_ok() {}
        complete(&mut replay.game, 0, n as i32 + 1, &format!("/{input}"));
        // The world's own templates come from the disk.
        let mut wait = Wait::new("the suggestions");
        while !replay.game.later.is_empty() {
            wait.on_world(&replay.game.world);
            replay.game.tick();
        }
        let packet = std::iter::from_fn(|| replay.players[0].1.try_recv().ok())
            .find(|packet| Reader::new(packet).varint().unwrap() == id::COMMAND_SUGGESTIONS)
            .unwrap();
        let mut r = Reader::new(&packet);
        r.varint().unwrap();
        assert_eq!(r.bytes(r.remaining()).unwrap(), hex(expected), "{input:?}");
    }
}

/// What `data get` shows, with nothing left of the order it came in. A stack
/// that was summoned without a count has one.
pub(super) fn shown(text: &str) -> Option<Tag> {
    let mut tag = snbt::parse(&mut Cursor::new(text, 0)).ok()?;
    count_stacks(&mut tag);
    Some(tag)
}

fn count_stacks(tag: &mut Tag) {
    let items = glowberry_data::StaticRegistry::get("minecraft:item").unwrap();
    match tag {
        Tag::Compound(fields) => {
            let item = fields.str("id").is_some_and(|id| items.id_of(id).is_some());
            if item && !fields.contains("count") && !fields.contains("base") {
                fields.insert("count", 1);
            }
            let keys: Vec<_> = fields.iter().map(|(key, _)| key.to_owned()).collect();
            for key in keys {
                count_stacks(fields.get_mut(&key).unwrap());
            }
        }
        Tag::List(list) => list.iter_mut().for_each(count_stacks),
        _ => {}
    }
}

/// Whether two values are the same, give or take a little.
pub(super) fn alike(ours: &Tag, theirs: &Tag) -> bool {
    match (ours, theirs) {
        (Tag::Compound(ours), Tag::Compound(theirs)) => {
            ours.len() == theirs.len()
                && ours
                    .iter()
                    .all(|(key, tag)| theirs.get(key).is_some_and(|other| alike(tag, other)))
        }
        (Tag::List(ours), Tag::List(theirs)) => {
            ours.len() == theirs.len() && ours.iter().zip(theirs.iter()).all(|(a, b)| alike(a, b))
        }
        _ => match (ours.as_double(), theirs.as_double()) {
            (Some(a), Some(b)) => (a - b).abs() < 2e-3 || a == b,
            _ => ours == theirs,
        },
    }
}

/// Whether a list of attributes says what vanilla's does about those that
/// were changed. Vanilla also lists the ones something has only looked at.
pub(super) fn changed_alike(ours: Option<&Tag>, theirs: Option<&Tag>) -> bool {
    let entries = |list: Option<&Tag>| list.and_then(Tag::as_list).unwrap_or_default().to_vec();
    let (ours, theirs) = (entries(ours), entries(theirs));
    let named = |list: &[Tag], entry: &Tag| {
        let id = entry.as_compound().and_then(|entry| entry.str("id"));
        list.iter()
            .find(|other| other.as_compound().and_then(|other| other.str("id")) == id)
            .cloned()
    };
    ours.iter()
        .all(|entry| named(&theirs, entry).is_some_and(|other| alike(entry, &other)))
        && theirs.iter().all(|entry| {
            let changed = entry.as_compound().is_some_and(|e| e.contains("modifiers"));
            !changed || named(&ours, entry).is_some()
        })
}

#[test]
fn feedback_names_only_the_players_changed() {
    let mut replay = Replay::open(tempfile::tempdir().unwrap(), "minecraft:flat");
    for name in ["Alice", "Bob", "Cal"] {
        replay.join(name);
    }
    replay.arrive();
    replay.run("give @a stone 3");
    for (command, key) in [
        ("clear TARGET stone", "commands.clear.success.single"),
        ("tag TARGET add test", "commands.tag.add.success.single"),
        (
            "recipe give TARGET stick",
            "commands.recipe.give.success.single",
        ),
        (
            "advancement grant TARGET only story/root",
            "commands.advancement.grant.one.to.one.success",
        ),
    ] {
        replay.run(&command.replace("TARGET", "Bob"));
        let replies = replay.run(&command.replace("TARGET", "@a[name=!Alice]"));
        let (actual, args) = translation_key(replies.last().unwrap()).unwrap();
        assert_eq!(actual, key, "{command}");
        assert_eq!(plain(unwrap_arg(args.last().unwrap())), "Cal");
    }
}

#[test]
fn operator_can_stop_tests_in_survival() {
    let mut replay = Replay::open(tempfile::tempdir().unwrap(), "minecraft:flat");
    replay.join("Alice");
    replay.arrive();
    assert_eq!(replay.value("test stop").1, ["1", "1"]);
}

#[test]
fn command_feedback_precedes_the_next_list() {
    let mut replay = Replay::open(tempfile::tempdir().unwrap(), "minecraft:flat");
    replay.join("Alice");
    replay.join("Bob");
    replay.arrive();
    replay.run("tp @a 0 -60 0");
    replay.chat();
    for line in [
        "place template igloo/top 5 -57 5",
        "list",
        "kick Bob",
        "list",
    ] {
        replay.game.receive(crate::game::Event::Packet {
            conn: 1,
            packet: play::Serverbound::ChatCommand(line.into()),
            permit: replay.players[0].1.try_admit(64).unwrap(),
        });
    }
    replay.game.finish_input();
    let wait = Wait::new("template feedback");
    while !replay.game.later.is_empty() {
        wait.on_thread();
        replay.tick();
        replay.game.finish_input();
    }
    let replies = replay.chat();
    let keys: Vec<_> = replies
        .iter()
        .filter_map(translation_key)
        .map(|(key, _)| key)
        .collect();
    assert_eq!(
        keys,
        [
            "commands.place.template.success",
            "commands.list.players",
            "commands.kick.success",
            "commands.list.players",
            "multiplayer.player.left",
        ]
    );
    assert_eq!(
        translation_key(&replies[3]).unwrap().1[0],
        translation_key(&replies[1]).unwrap().1[0]
    );
    assert_eq!(replay.game.online(), 1);
}

#[test]
fn only_bounded_searches_find_body_parts() {
    let mut replay = Replay::open(tempfile::tempdir().unwrap(), "minecraft:flat");
    replay.join("Alice");
    replay.arrive();
    replay.run("tp @s 0 -58 0");
    replay.run(r#"summon ender_dragon 0 10 0 {NoAI:1b,Tags:["root"]}"#);
    replay.tick();
    for (command, result) in [
        ("execute if entity @e[type=ender_dragon]", "1"),
        ("execute if entity @e[type=ender_dragon,distance=0..]", "1"),
        (
            "execute if entity @e[type=ender_dragon,distance=..100]",
            "9",
        ),
        (
            "tag @e[type=ender_dragon,distance=..100,tag=!root,limit=1] add wing",
            "1",
        ),
        (
            "execute as @e[tag=wing,distance=..100] run data get entity @s Tags",
            "1",
        ),
        ("kill @e[tag=wing,distance=..100]", "1"),
        (
            "execute if entity @e[type=ender_dragon,distance=..100]",
            "8",
        ),
    ] {
        assert_eq!(replay.value(command).1, ["1", result], "{command}");
    }
}

#[test]
fn waypoint_edits_store_success_with_a_zero_result() {
    let mut replay = Replay::open(tempfile::tempdir().unwrap(), "minecraft:flat");
    replay.join("Alice");
    replay.arrive();
    for edit in [
        "color hex aabbcc",
        "color red",
        "color reset",
        "style set p:test",
        "style reset",
    ] {
        assert_eq!(
            replay.value(&format!("waypoint modify Alice {edit}")).1,
            ["1", "0"],
            "{edit}"
        );
    }
}

#[test]
fn kick_all_confirms_together_and_disconnects_last() {
    let mut replay = Replay::open(tempfile::tempdir().unwrap(), "minecraft:flat");
    for name in ["Alice", "Bob", "Cal"] {
        replay.join(name);
    }
    replay.arrive();
    replay.run("op Bob");
    replay.chat_seen = true;
    replay.seen = Some(Vec::new());
    let mut replies = replay.run("kick @a[name=!Alice]");
    replay.game.finish_input();
    replies.extend(replay.chat());
    let keys: Vec<_> = replies
        .iter()
        .filter_map(translation_key)
        .map(|(key, _)| key)
        .collect();
    assert_eq!(
        keys,
        [
            "commands.kick.success",
            "commands.kick.success",
            "multiplayer.player.left",
            "multiplayer.player.left"
        ]
    );
    replay.run("kick Alice");
    replay.game.finish_input();
    replay.receive();
    for who in ["Alice", "Bob", "Cal"] {
        let (_, packet) = replay
            .seen
            .as_ref()
            .unwrap()
            .iter()
            .rev()
            .find(|(name, _)| name == who)
            .unwrap();
        assert_eq!(
            Reader::new(packet).varint().unwrap(),
            id::DISCONNECT,
            "{who}"
        );
    }
}

fn part_fixture() -> (Replay, i32) {
    let mut replay = Replay::open(tempfile::tempdir().unwrap(), "minecraft:flat");
    replay.join("Alice");
    replay.arrive();
    replay.run("gamemode creative");
    replay.run("tp @s 0 -58 0");
    replay.run(r#"summon ender_dragon 0 10 0 {NoAI:1b,Tags:["root"]}"#);
    replay.run("summon pig 1 -58 1 {NoAI:1b}");
    replay.run("tag @e[type=ender_dragon,distance=..100,tag=!root,limit=1] add part");
    let pool = &replay.game.entities;
    let owner = pool
        .all_slots()
        .find(|s| s.is_mob() && pool.mob(*s).ty.hooks.parts.is_some())
        .unwrap();
    let part = pool.identity(owner).0 + 1;
    (replay, part)
}

#[test]
fn part_passenger_uses_the_existing_client_body() {
    let (mut replay, part) = part_fixture();
    replay.seen = Some(Vec::new());
    replay.run("ride @n[tag=part,distance=..100] mount @n[type=pig]");
    replay.tick();
    let mut linked = false;
    for (_, packet) in replay.seen.unwrap() {
        let mut read = Reader::new(&packet);
        match read.varint().unwrap() {
            id::ADD_ENTITY => assert_ne!(read.varint().unwrap(), part),
            id::SET_PASSENGERS => {
                read.varint().unwrap();
                linked |= read.varint().unwrap() == 1 && read.varint().unwrap() == part;
            }
            _ => {}
        }
    }
    assert!(linked);
}

#[test]
fn part_camera_is_sent_to_the_viewer() {
    let (mut replay, part) = part_fixture();
    replay.run("gamemode spectator");
    replay.seen = Some(Vec::new());
    replay.run("spectate @n[tag=part,distance=..100]");
    assert!(replay.seen.unwrap().iter().any(|(_, packet)| {
        let mut read = Reader::new(packet);
        read.varint().unwrap() == id::SET_CAMERA && read.varint().unwrap() == part
    }));
}

#[test]
fn part_riders_survive_body_removal() {
    let (mut replay, part) = part_fixture();
    replay.run("ride Alice mount @n[tag=part,distance=..100]");
    replay.run("ride @n[type=pig] mount @n[tag=part,distance=..100]");
    assert_eq!(replay.game.players[0].controls.vehicle, part);
    let pig = replay
        .game
        .entities
        .links
        .riders(part)
        .find_map(|id| replay.game.entities.by_id(id))
        .unwrap();
    let uuid = replay
        .game
        .entities
        .identity(replay.game.entities.by_id(part).unwrap())
        .1;
    replay.run("kill @e[tag=root]");
    replay.tick();
    let seat = replay.game.players[0].controls.vehicle;
    assert_ne!(seat, 0);
    assert_eq!(replay.game.entities.parent(pig), Some(seat));
    assert!(replay.game.entities.by_id(part).is_none());
    replay.run("ride Alice dismount");
    assert_eq!(replay.game.players[0].controls.vehicle, 0);
    assert!(
        format!("{:?}", replay.run("ride @n[type=pig] dismount"))
            .contains(&uuid::Uuid::from_u128(uuid).to_string())
    );
    assert_eq!(replay.game.entities.parent(pig), None);
    assert!(replay.game.entities.seat_slot(seat).is_none());
    assert!(replay.game.entities.snapshot(pig).is_some());
}

#[test]
fn part_riders_stay_with_the_original_part_on_transfer() {
    let (mut replay, part) = part_fixture();
    replay.frozen = true;
    replay.run("ride Alice mount @n[tag=part,distance=..100]");
    replay.run("ride @n[type=pig] mount @n[tag=part,distance=..100]");
    let alice = replay.game.players[0].entity_id;
    let pig = replay
        .game
        .entities
        .links
        .riders(part)
        .find(|&id| id != alice)
        .unwrap();
    let original = replay.game.entities.by_id(part).unwrap();
    replay.run("execute in the_nether run tp @e[tag=root] 9.5 100 9.5 facing 0 0 0");
    assert!(replay.game.entities.by_id(part).is_none());
    let seat = replay.game.players[0].controls.vehicle;
    assert_eq!(replay.game.entities.seat_slot(seat), Some(original));
    replay.game.enter(Dimension::Nether);
    let pool = &replay.game.entities;
    let dragon = pool
        .all_slots()
        .find(|s| s.is_mob() && pool.mob(*s).ty.hooks.parts.is_some())
        .unwrap();
    let away = pool.identity(dragon).0;
    let returned = replay
        .game
        .move_entity(away, Dimension::Overworld, [0., 10., 0.])
        .unwrap();
    let back = replay.game.entities.identity(returned).0;
    assert!(away > part + 7 && back > away + 8);
    assert_eq!(replay.game.entities.seat_slot(seat), Some(original));
    replay.frozen = false;
    replay.seen = Some(Vec::new());
    replay.join("Bob");
    replay.arrive();
    replay.run("tp Bob 1 -58 0");
    replay.arrive();
    let (spawns, links) = bob_pairing(&mut replay);
    assert!(spawns.contains(&back) && spawns.contains(&alice) && spawns.contains(&pig));
    // Compare by role since the two servers allocate different starting ids.
    assert_eq!(links, [(part, vec![alice, pig]), (part, vec![alice, pig])]);
    if let Some(path) = std::env::var_os("GLOWBERRY_DRAGON_TRIP_TRACE") {
        let recording = std::fs::read_to_string(path).unwrap();
        let mut lines = recording.lines();
        let [first, second, third] = std::array::from_fn(|_| {
            let row = lines.next().unwrap();
            let id = row
                .split_whitespace()
                .nth(1)
                .unwrap()
                .parse::<i32>()
                .unwrap();
            let parts: Vec<_> = (id + 1..=id + 8).collect();
            assert_eq!(row, format!("ids {id} {parts:?}"));
            id
        });
        assert!(second > first + 8 && third > second + 8);
        assert_eq!(lines.next(), Some("old true true"));
        for _ in 0..4 {
            assert_eq!(lines.next(), Some("period 0 true"));
        }
        let seats = format!("pair seats {} [player, pig]", first + 1);
        assert!(lines.eq([
            "pair dragon",
            "pair player",
            &seats,
            "pair pig",
            &seats,
            "pair mounted true true",
            "player mounted false true",
            "pig mounted false false",
        ]));
    }
    for _ in 0..4 {
        assert!(replay.test("as @e[type=pig] if predicate {type:entity_properties,entity:this,predicate:{vehicle:{periodic_tick:2}}}"));
        replay.tick();
    }
    replay.seen = Some(Vec::new());
    replay.ride(None);
    replay.tick();
    assert_eq!(replay.game.players[0].controls.vehicle, 0);
    assert_eq!(replay.game.entities.links.vehicle(pig), Some(seat));
    replay.run("ride @n[type=pig] dismount");
    assert!(replay.game.entities.seat_slot(seat).is_none());
    assert!(replay.game.entities.passenger_packet(seat, &[]).is_none());
    assert!(bob_pairing(&mut replay).1.is_empty());
}

#[test]
fn part_riders_match_vanilla() {
    let (mut replay, part) = part_fixture();
    replay.run("ride Alice mount @n[tag=part,distance=..100]");
    replay.run("ride @n[type=pig] mount @n[tag=part,distance=..100]");
    let part_uuid = |game: &Game, id| {
        game.entities
            .seat_slot(id)
            .map(|slot| game.entities.identity(slot).1)
    };
    let head = part_uuid(&replay.game, part).unwrap();
    let pig = replay
        .game
        .entities
        .links
        .riders(part)
        .find_map(|id| replay.game.entities.by_id(id))
        .unwrap();
    let body = replay.game.entities.by_id(part - 1).unwrap();
    replay.game.entities.mob_mut(body).health = 0.;
    for _ in 0..210 {
        replay.tick();
    }
    assert!(replay.game.entities.by_id(part - 1).is_none());
    let player_seated =
        part_uuid(&replay.game, replay.game.players[0].controls.vehicle) == Some(head);
    let pig_seated = replay
        .game
        .entities
        .parent(pig)
        .and_then(|id| part_uuid(&replay.game, id))
        == Some(head);
    replay.run("ride Alice dismount");
    let seated = replay.game.players[0].controls.vehicle != 0;
    let mut trace = format!("death KILLED {player_seated} {pig_seated}\ndismount {seated}\n");

    let (mut replay, part) = part_fixture();
    replay.game.save_and_flush();
    replay.run("ride @n[type=pig] mount @n[tag=part,distance=..100]");
    let pig = replay.game.entities.links.riders(part).next().unwrap();
    let head = part_uuid(&replay.game, part).unwrap();
    let riding = |game: &Game| {
        game.entities
            .links
            .vehicle(pig)
            .and_then(|id| part_uuid(game, id))
            == Some(head)
    };
    replay.run("tp Alice 1032 -58 8");
    replay.arrive();
    replay.game.unload_chunks();
    assert!(replay.game.entities.by_id(part - 1).is_none());
    assert!(replay.game.entities.by_id(pig).is_some());
    trace.push_str(&format!(
        "unload UNLOADED_TO_CHUNK null {}\n",
        riding(&replay.game)
    ));
    replay.run("tp Alice 0 -58 0");
    replay.arrive();
    let dragon_back = replay.test("if entity @e[tag=root]");
    let same_pig = replay.game.entities.by_id(pig).is_some();
    trace.push_str(&format!(
        "reload {dragon_back} {same_pig} {}\n",
        riding(&replay.game)
    ));
    let expected = std::env::var_os("GLOWBERRY_DRAGON_RIDERS_TRACE")
        .map(|path| {
            let recording = std::fs::read_to_string(path).unwrap();
            // Pairing and damage have their own command fixtures below.
            let mut lifecycle = String::new();
            for line in recording.lines() {
                match line.split_whitespace().next().unwrap() {
                    "death" | "dismount" | "unload" | "reload" => {
                        lifecycle.push_str(line);
                        lifecycle.push('\n');
                    }
                    "seats" => assert_eq!(line, "seats [player, pig, hurt, zombie]"),
                    "spawn" => assert_eq!(line, "spawn pig"),
                    "ticks" => assert_eq!(line, "ticks 0 true 80"),
                    "kill" | "damage" => assert!(line.ends_with(" 0.0 false true true")),
                    "far" => assert_eq!(line, "far false true"),
                    "empty" => assert_eq!(line, "empty true true false false"),
                    _ => panic!("unexpected rider observation {line}"),
                }
            }
            lifecycle
        })
        .unwrap_or_else(|| "death KILLED true true\ndismount false\nunload UNLOADED_TO_CHUNK null true\nreload true true true\n".into());
    assert_eq!(trace, expected);

    // A save from before mounting must not bring the pig back.
    let mut restored = replay.reopen("minecraft:flat");
    restored.join("Alice");
    restored.arrive();
    assert!(restored.test("if entity @e[tag=root]"));
    assert!(!restored.test("if entity @e[type=pig]"));
}

#[test]
fn part_box_reaches_across_the_owners_section() {
    let (mut replay, _) = part_fixture();
    replay.run("tp @e[tag=root] -1 0 0");
    assert_eq!(
        replay
            .value(
                "execute if entity @e[type=ender_dragon,tag=!root,x=-3.25,y=0,z=0,dx=0,dy=0,dz=0]"
            )
            .1,
        ["1", "1"]
    );
}

#[test]
fn part_riders_pair_after_removal() {
    let (mut replay, part) = part_fixture();
    replay.run("ride Alice mount @n[tag=part,distance=..100]");
    replay.run("ride @n[type=pig] mount @n[tag=part,distance=..100]");
    let alice = replay.game.players[0].entity_id;
    let pig = replay
        .game
        .entities
        .links
        .riders(part)
        .find(|&id| id != alice)
        .unwrap();
    replay.run("kill @e[tag=root]");
    replay.seen = Some(Vec::new());
    replay.join("Bob");
    replay.arrive();
    replay.run("tp Bob 1 -58 0");
    replay.arrive();
    let (spawns, links) = bob_pairing(&mut replay);
    assert!(spawns.contains(&alice) && spawns.contains(&pig));
    assert!(!spawns.contains(&part));
    assert_eq!(links, [(part, vec![alice, pig]), (part, vec![alice, pig])]);
}

type PassengerList = (i32, Vec<i32>);

fn bob_pairing(replay: &mut Replay) -> (Vec<i32>, Vec<PassengerList>) {
    let mut spawns = Vec::new();
    let mut links = Vec::new();
    for (_, packet) in replay
        .seen
        .take()
        .unwrap()
        .into_iter()
        .filter(|(viewer, _)| viewer == "Bob")
    {
        let mut read = Reader::new(&packet);
        match read.varint().unwrap() {
            id::ADD_ENTITY => spawns.push(read.varint().unwrap()),
            id::SET_PASSENGERS => {
                let vehicle = read.varint().unwrap();
                let passengers: Vec<_> = (0..read.varint().unwrap())
                    .map(|_| read.varint().unwrap())
                    .collect();
                links.push((vehicle, passengers));
            }
            _ => {}
        }
    }
    (spawns, links)
}

#[test]
fn part_riders_after_lethal_damage() {
    for command in [
        "kill @n[type=pig]",
        "damage @n[type=pig] 100 minecraft:generic",
    ] {
        let (mut replay, part) = part_fixture();
        replay.run("ride @n[type=pig] mount @n[tag=part,distance=..100]");
        let pig = replay.game.entities.links.riders(part).next().unwrap();
        replay.run("kill @e[tag=root]");
        let pool = &mut replay.game.entities;
        let slot = pool.by_id(pig).unwrap();
        let seat = pool.parent(slot).unwrap();
        let mob = pool.mob_mut(slot);
        let (pos, ticks) = (mob.pos, mob.ticks);
        mob.fire = 80;
        mob.vel = [1.; 3];
        for _ in 0..45 {
            replay.tick();
        }
        let mob = replay.game.entities.mob(slot);
        assert_eq!((mob.pos, mob.ticks, mob.fire), (pos, ticks, 80));
        replay.run(command);
        for _ in 0..45 {
            replay.tick();
        }
        let pool = &replay.game.entities;
        assert_eq!(pool.by_id(pig), Some(slot));
        assert_eq!(pool.parent(slot), Some(seat));
        assert_eq!(pool.mob(slot).health, 0.);
        assert!(replay.test("if entity @e[type=item]"));
    }
}
