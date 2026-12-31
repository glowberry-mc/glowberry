//! Plays back what `tools/admin-probe/teleport.py` recorded on vanilla.
//! `GLOWBERRY_TELEPORT_TRACE` names the folder with a recording of each mode.

use std::collections::{HashMap, HashSet};

use glowberry_data::packets::play::clientbound as id;
use glowberry_protocol::Reader;

use super::super::replay::{Replay, component, hex, json, plain};
use super::*;

/// What Glowberry can't summon or select yet.
const MISSING: [&str; 2] = ["crystal", "eye"];

/// A cart in the Nether sends something to the overworld.
const LATE: [&str; 2] = ["the_nether sends one home", "the_nether cart goes home"];

/// These turn to face the way they fly, keep to the wall they hang on or
/// have no sides, whatever a command says.
const TURNING: [&str; 10] = [
    "cloud",
    "fangs",
    "ominous",
    "frame",
    "glow_frame",
    "painting",
    "snowball",
    "pearl",
    "fireball",
    "wind_charge",
];

/// These don't remember whether they were on the ground.
const AIRBORNE: [&str; 3] = ["frame", "glow_frame", "painting"];

/// Everything that rides in a layout. Glowberry seats riders as the command
/// runs. Vanilla does it on the next tick, before anyone is told.
const RIDERS: [&str; 4] = ["rider", "mid", "top", "side"];

/// The modes with a loose entity of every kind.
const STRAYS: [&str; 4] = ["mobs", "flying", "placed", "others"];

struct Trace {
    replay: Replay,
    names: HashMap<Uuid, String>,
    /// What each viewer calls the entities it has been shown.
    known: HashMap<(String, i32), String>,
    /// Who can see what.
    shown: HashSet<[String; 2]>,
}

/// Drops the lines that are bound to differ, and the order viewers and
/// entities come in.
fn settle(lines: &mut Vec<String>, layout: &str, command: &str) {
    // Each server picks its own spots.
    if command.starts_with("spreadplayers") {
        lines.clear();
    }
    // Vanilla introduces what comes back into view where it last was, then
    // sends the way it went since. It introduces riders before they are seated.
    let comes_back = [
        "mob",
        "item",
        "boat",
        "cart",
        "arrow",
        "tnt",
        "orb",
        "cloud",
        "riders come back",
    ];
    if comes_back.contains(&layout) || layout == "40.5 -60 8.5" {
        for line in lines.iter_mut().filter(|l| l.contains(" add_entity ")) {
            let name = line.split(' ').take(3).collect::<Vec<_>>().join(" ");
            *line = name;
        }
    }
    // Vanilla takes a rider's mount away and shows it again on the way.
    if layout.ends_with("tp {m} 60.5 -60 9.5") {
        lines.retain(|l| !l.starts_with("Bob remove_entities"));
    }
    // The overworld's viewers have been told of their tick by the time the
    // Nether has its own. Vanilla introduces an entity as it is added.
    if LATE.contains(&layout) {
        lines.retain(|l| !l.contains(" add_entity "));
    }
    // Glowberry empties the seats first. Vanilla only takes the cart away.
    if layout == "the cart ends itself" {
        lines.retain(|l| !l.contains(" set_passengers cart <"));
    }
    // Bob's client starts a new world. All that counts is where it ends up.
    if command.contains("the_nether") || layout.starts_with("Bob") {
        lines.retain(|l| !l.starts_with("Bob") || l.contains(" player_position "));
        let last = lines.iter().rfind(|l| l.starts_with("Bob")).cloned();
        lines.retain(|l| !l.starts_with("Bob"));
        lines.extend(last.map(|l| l.split(' ').take(5).collect::<Vec<_>>().join(" ")));
    }
    lines.sort();
    lines.dedup();
}

/// Whether Glowberry is known to show something else there, for a reason that
/// has nothing to do with the move.
fn differs(layout: &str, command: &str, name: &str, key: &str) -> bool {
    let stepped = command.ends_with(" then step");
    if name == "Bob" {
        // The probe's client doesn't work out relative places or which way
        // it is told to look, and answers with what it made of them.
        let lost = command.contains(['~', '^']) || command.contains("facing");
        return !matches!(key, "Pos" | "Rotation") || lost || layout == "cart: tp {m} Bob";
    }
    match key {
        // Vanilla's sinks into the ground it is sent to.
        "Pos" if layout == "cart: tp {m} Bob" => true,
        // A cart with a player in it moves even while the world is frozen.
        "Rotation" if layout == "player turns" => name == "cart",

        "Rotation" => TURNING.contains(&name) || stepped,
        // The pig has been wandering about by then.
        "OnGround" => AIRBORNE.contains(&name) || stepped || layout == "pig: tp {m} Bob",
        "Motion" | "fall_distance" => stepped,
        // An unsupported shell picks a random new resting place on its next tick.
        "Pos" if stepped && layout == "shulker" => true,
        "Pos" => RIDERS.contains(&name) || (stepped && layout == "tnt"),
        _ => false,
    }
}

fn number(n: f64) -> String {
    let text = format!("{n:.3}");
    if text == "-0.000" {
        "0.000".into()
    } else {
        text
    }
}

impl Trace {
    fn label(&self, viewer: &str, id: i32) -> String {
        let known = self.known.get(&(viewer.to_owned(), id));
        known.cloned().unwrap_or_else(|| "?".into())
    }

    /// The packets that say who is where, one line each.
    fn seen(&mut self) -> Vec<String> {
        let mut lines = Vec::new();
        for (viewer, packet) in std::mem::take(self.replay.seen.as_mut().unwrap()) {
            let mut r = Reader::new(&packet);
            let kind = r.varint().unwrap();
            let numbers =
                |r: &mut Reader, n| (0..n).map(|_| number(r.f64().unwrap())).collect::<Vec<_>>();
            let row: Vec<String> = if kind == id::ADD_ENTITY {
                let entity = r.varint().unwrap();
                let name = self.names.get(&r.uuid().unwrap()).cloned();
                let name = name.unwrap_or_else(|| "?".into());
                self.known.insert((viewer.clone(), entity), name.clone());
                r.varint().unwrap();
                let frame = name.ends_with("frame");
                let mut row = vec!["add_entity".to_owned(), name];
                row.extend((0..3).map(|_| {
                    let n = r.f64().unwrap();
                    number(if frame { n.floor() } else { n })
                }));
                self.shown.insert([viewer.clone(), row[1].clone()]);
                row
            } else if kind == id::REMOVE_ENTITIES {
                for _ in 0..r.varint().unwrap() {
                    let name = self.label(&viewer, r.varint().unwrap());
                    self.shown.remove(&[viewer.clone(), name.clone()]);
                    lines.push([&viewer, "remove_entities", &name].join(" "));
                }
                continue;
            } else if kind == id::SET_PASSENGERS {
                let mount = self.label(&viewer, r.varint().unwrap());
                let mut row = vec!["set_passengers".to_owned(), mount, "<".into()];
                for _ in 0..r.varint().unwrap() {
                    row.push(self.label(&viewer, r.varint().unwrap()));
                }
                row
            } else if kind == id::SET_ENTITY_LINK {
                let mut end = || match r.f32().unwrap().to_bits() as i32 {
                    0 => "-".into(),
                    id => self.label(&viewer, id),
                };
                vec!["set_entity_link".to_owned(), end(), end()]
            } else if kind == id::TELEPORT_ENTITY {
                let mut row = vec!["teleport_entity".to_owned()];
                row.push(self.label(&viewer, r.varint().unwrap()));
                row.extend(numbers(&mut r, 6));
                row.extend((0..2).map(|_| number(r.f32().unwrap().into())));
                row
            } else if kind == id::PLAYER_POSITION {
                r.varint().unwrap();
                let mut row = vec!["player_position".to_owned()];
                row.extend(numbers(&mut r, 6));
                row.extend((0..2).map(|_| number(r.f32().unwrap().into())));
                row.push((r.f32().unwrap().to_bits() as i32).to_string());
                row
            } else if kind == id::PLAYER_LOOK_AT {
                let mut row = vec!["player_look_at".to_owned(), r.varint().unwrap().to_string()];
                row.extend(numbers(&mut r, 3));
                if r.bool().unwrap() {
                    row.push(self.label(&viewer, r.varint().unwrap()));
                    row.push(r.varint().unwrap().to_string());
                }
                row
            } else {
                continue;
            };
            lines.push(format!("{viewer} {}", row.join(" ")));
        }
        tidy(lines)
    }

    /// Sends out what changed without a tick passing, as a frozen vanilla
    /// server does.
    fn sync(&mut self) {
        for dimension in Dimension::ALL {
            if self.replay.game.is_open(dimension) {
                self.replay.game.enter(dimension);
                self.replay.game.sync_entities();
            }
        }
        self.replay.game.enter(Dimension::Overworld);
    }

    /// Seats Bob as `/ride` would.
    fn ride(&mut self, mount: &str) {
        let game = &mut self.replay.game;
        let index = game.locate(2).unwrap();
        let mount = self.names.iter().filter(|(_, name)| *name == mount);
        let mount = mount.filter_map(|(uuid, _)| {
            let mut slots = (0..game.entities.len()).map(|i| game.entities.at(i));
            let slot = slots.find(|&s| game.entities.identity(s).1 == uuid.as_u128())?;
            Some(game.entities.identity(slot).0)
        });
        let mount = mount.last().unwrap();
        game.board_player(index, mount);
        // The probe's client answers with this whatever it is told.
        let bob = &mut game.players[index];
        [bob.yaw, bob.pitch] = [0.; 2];
    }

    fn send(&mut self, line: &str) -> Vec<glowberry_nbt::Tag> {
        self.replay.chat();
        let game = &mut self.replay.game;
        let alice = Sender::Player(game.locate(1).unwrap());
        dispatch(game, alice, line, 4);
        game.enter(Dimension::Overworld);
        self.replay.chat()
    }
}

/// Drops what the comparison doesn't need.
fn tidy(lines: Vec<String>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for line in lines {
        let words: Vec<_> = line.split(' ').collect();
        let (kind, subject) = (words[1], words[2]);
        let own = kind.starts_with("player_");
        if !own && matches!(subject, "?" | "Alice" | "Bob") {
            continue;
        }
        if kind == "teleport_entity" && TURNING.contains(&subject) {
            kept.push(words[..6].join(" "));
            continue;
        }
        if kind == "set_passengers" {
            let start = words[..4].join(" ");
            kept.retain(|other| !other.starts_with(&start));
        }
        kept.push(line);
    }
    kept
}

/// A recorded packet as [`Trace::seen`] writes it.
fn recorded(fields: &[&str]) -> Vec<String> {
    let [viewer, kind, rest @ ..] = fields else {
        panic!("{fields:?}");
    };
    let show = |field: &&str| match field.parse::<f64>() {
        Ok(n) if field.contains(['.', 'e']) => number(n),
        _ => (*field).to_owned(),
    };
    let rest: Vec<_> = rest.iter().map(show).collect();
    let row = match *kind {
        // A frame's packet names its cell, which can be anywhere inside.
        "add_entity" if rest[0].ends_with("frame") => {
            let cell = |n: &String| number(n.parse::<f64>().unwrap().floor());
            let cell: Vec<_> = rest[2..5].iter().map(cell).collect();
            [&rest[..1], &cell].concat()
        }
        "add_entity" => [&rest[..1], &rest[2..5]].concat(),
        "remove_entities" => {
            return rest
                .iter()
                .map(|n| format!("{viewer} {kind} {n}"))
                .collect();
        }
        "set_passengers" | "set_entity_link" | "player_position" | "player_look_at" => rest,
        "teleport_entity" => rest[..9].to_vec(),
        _ => return Vec::new(),
    };
    vec![format!("{viewer} {kind} {}", row.join(" "))]
}

/// Whether two values `data get` shows are the same, give or take `slack`.
fn alike(ours: &str, theirs: &str, slack: f64) -> bool {
    let parts = |text: &str| -> Vec<String> {
        let split = text.split([',', '[', ']', ' ', ';', '{', '}']);
        split.map(str::to_owned).collect()
    };
    let (ours, theirs) = (parts(ours), parts(theirs));
    let value = |part: &str| {
        part.trim_end_matches(['d', 'f', 'b', 's', 'L'])
            .parse::<f64>()
            .ok()
    };
    ours.len() == theirs.len()
        && ours
            .iter()
            .zip(&theirs)
            .all(|(a, b)| match (value(a), value(b)) {
                (Some(a), Some(b)) => (a - b).abs() < slack,
                _ => a == b,
            })
}

/// Replays a mode and returns every difference.
fn replay(mode: &str) -> Vec<String> {
    let Some(dir) = std::env::var_os("GLOWBERRY_TELEPORT_TRACE") else {
        eprintln!("GLOWBERRY_TELEPORT_TRACE isn't set");
        return Vec::new();
    };
    let path = std::path::Path::new(&dir).join(format!("{mode}/{mode}.tsv"));
    let text = crate::checks::read_recording(&path);
    if !text.lines().any(|line| line.starts_with("command\t")) {
        crate::checks::incomplete_recording(&format!("no commands in {mode}/{mode}.tsv"));
    }
    replay_lines(mode, &text)
}

#[test]
fn a_teleport_beyond_two_chunks_takes_the_mob_out_of_view() {
    let wrong = replay_lines(
        "mobs",
        "start\tminecraft:flat\n\
         join\tAlice\n\
         do\ttp Alice 0.5 -60 0.5\n\
         do\tforceload add 0 0 47 15\n\
         name\tpig\t1\n\
         do\tsummon pig 4.5 -60 4.5 {UUID:[I;0,0,7,1],Tags:[pig],NoAI:1b}\n\
         command\ttp @e[tag=pig,limit=1] 40.25 -58 6.75\n\
         saw\tAlice\tremove_entities\tpig\n\
         step\t1",
    );
    assert!(wrong.is_empty(), "{wrong:?}");
}

#[test]
fn an_arrow_teleported_out_of_range_leaves_before_the_next_step() {
    let wrong = replay_lines(
        "flying",
        "start\tminecraft:flat\n\
         join\tAlice\n\
         do\ttp Alice 0.5 -60 0.5\n\
         do\tforceload add 0 0 47 15\n\
         name\tarrow\t1\n\
         do\tsummon arrow 4.5 -58 4.5 {UUID:[I;0,0,7,1],Tags:[arrow],NoGravity:1b}\n\
         command\ttp @e[tag=arrow,limit=1] 40.25 -58 6.75\n\
         saw\tAlice\tteleport_entity\tarrow\t40.25\t-58.0\t6.75\t0.0\t0.0\t0.0\t0.0\t0.0\n\
         saw\tAlice\tremove_entities\tarrow\n\
         step\t1",
    );
    assert!(wrong.is_empty(), "{wrong:?}");
}

fn replay_lines(mode: &str, text: &str) -> Vec<String> {
    let rows: Vec<Vec<&str>> = text.lines().map(|l| l.split('\t').collect()).collect();
    let dir = tempfile::tempdir().unwrap();
    pack(dir.path());
    let mut trace = Trace {
        replay: Replay::open(dir, rows[0][1]),
        names: HashMap::from([1, 2].map(|n| {
            (
                Uuid::from_u128(n),
                ["Alice", "Bob"][n as usize - 1].to_owned(),
            )
        })),
        known: HashMap::new(),
        shown: HashSet::new(),
    };
    trace.replay.seen = Some(Vec::new());
    let mut wrong = Vec::new();
    let (mut layout, mut command) = (String::new(), String::new());
    let mut replies = Vec::new().into_iter();
    let mut outcome = [String::new(), String::new()];
    let (mut ours, mut theirs) = (Vec::<String>::new(), Vec::<String>::new());
    let mut skipping = false;
    // Nothing is compared until a layout has been built.
    let mut watching = false;
    let mut before = HashMap::new();
    let mut knot_ids = HashMap::new();
    for (index, row) in rows.iter().enumerate() {
        let missing = |line: &str| {
            MISSING
                .iter()
                .any(|n| line.contains(&format!("tag={n},")) || line.contains(&format!("[{n}]")))
        };
        match row[0] {
            "layout" => skipping = false,
            "do" | "command" => {
                skipping = missing(row[1]) || MISSING.contains(&&*layout);
            }
            _ => {}
        }
        let fresh = matches!(row[0], "do" | "command" | "step" | "layout" | "leave");
        if fresh {
            for lines in [&mut ours, &mut theirs] {
                settle(lines, &layout, &command);
            }
            // Bob's client can be slow to read what a layout sent it.
            theirs.retain(|line| {
                let words: Vec<_> = line.split(' ').collect();
                let known = ["Bob", words[2]].map(str::to_owned);
                ours.contains(line)
                    || words[..2] != ["Bob", "add_entity"]
                    || !trace.shown.contains(&known)
            });
        }
        if fresh && watching && ours != theirs {
            let gone = theirs.iter().filter(|l| !ours.contains(l));
            let extra = ours.iter().filter(|l| !theirs.contains(l));
            for (sign, line) in gone
                .map(|l| ("vanilla", l))
                .chain(extra.map(|l| ("ours", l)))
            {
                wrong.push(format!("{index} [{layout}] {command}: {sign} {line}"));
            }
        }
        if fresh {
            (ours, theirs) = (Vec::new(), Vec::new());
        }
        match row[0] {
            "do" => watching = false,
            "command" => watching = true,
            "name" => {
                let uuid = uuid(row[2].parse().unwrap());
                trace.names.insert(uuid, row[1].to_owned());
            }
            _ => {}
        }
        if skipping {
            continue;
        }
        match row[0] {
            "join" => {
                trace.replay.join(row[1]);
                trace.replay.arrive();
                if row[1] == "Alice" {
                    for line in [
                        "difficulty easy",
                        "gamerule spawn_mobs false",
                        "gamerule mob_drops false",
                    ] {
                        trace.send(line);
                    }
                }
            }
            "layout" => layout = row[1].to_owned(),
            "do" => {
                let line = row[1];
                match line.strip_prefix("ride Bob mount @e[tag=") {
                    Some(rest) => trace.ride(rest.split_once(',').unwrap().0),
                    None => {
                        for reply in trace.send(line) {
                            let reply = json(&reply);
                            if line.contains("summon") && reply["color"] == "red" {
                                wrong.push(format!("{index} {line}: {reply}"));
                            }
                        }
                    }
                }
                if row[1].contains("forceload add") {
                    trace.replay.wait(0.);
                } else if row[1].contains("tp ")
                    && row[1].contains("the_nether")
                    && !row[1].contains("summon")
                {
                    trace.replay.arrive();
                }
                trace.sync();
                trace.replay.chat();
                trace.seen();
            }
            "command" => {
                command = row[1].to_owned();
                let world = &mut trace.replay.game.world;
                world.store_command_data("probe:out", Default::default());
                let line = format!(
                    "execute store success storage probe:out ok int 1 store result storage probe:out n int 1 run {command}"
                );
                let mut heard = trace.send(&line);
                // Vanilla waits for the rider's destination. Without its chunk
                // the next /data selector cannot find the mount.
                let game = &mut trace.replay.game;
                for index in 0..game.players.len() {
                    let [x, _, z] = game.players[index].position;
                    let pos = crate::world::chunk::ChunkPos::containing(x, z);
                    if game.world.loaded(pos).is_none() {
                        crate::game::entity_chunks::tests::load(game, pos);
                    }
                }
                let saved = trace
                    .replay
                    .game
                    .world
                    .command_storage("probe:out")
                    .unwrap();
                outcome = ["ok", "n"].map(|key| saved.int(key).unwrap_or(-1).to_string());
                // What a player rides ticks in a frozen world as well.
                if layout.starts_with("Bob") {
                    trace.replay.game.tick_player_mounts();
                    trace.replay.game.enter(Dimension::Overworld);
                    // A ridden command cart can answer while Alice is still
                    // collecting the replies to the command powering its rail.
                    heard.extend(trace.replay.chat());
                }
                replies = heard.into_iter();
                trace.sync();
                trace.replay.chat();
                ours = trace.seen();
            }
            "reply" => {
                let Some(expected) = component(&hex(row[1])) else {
                    continue;
                };
                // Vanilla puts empty pieces between the parts of a value.
                if command.starts_with("data get") {
                    let got = replies.next().map(|tag| plain(&tag));
                    if got.as_ref() != Some(&plain(&expected)) {
                        wrong.push(format!("{index} [{layout}] {got:?}, not {expected:?}"));
                    }
                    continue;
                }
                let mut expected = json(&expected);
                // A fence tie creates a fresh UUID in each world. Bind it once
                // so both teleports must still address the very same knot.
                if mode == "leads"
                    && command.starts_with("tp @e[type=leash_knot]")
                    && let Some(knot) = trace.replay.game.entities.knots().next()
                {
                    let name = &mut expected["with"][0];
                    let original = Uuid::parse_str(name["insertion"].as_str().unwrap()).unwrap();
                    let id = *knot_ids.entry(original).or_insert(knot.uuid);
                    name["insertion"] = Uuid::from_u128(id).to_string().into();
                    name["hover_event"]["uuid"] =
                        [96, 64, 32, 0].map(|shift| (id >> shift) as i32).into();
                }
                let expected = expected.to_string();
                let expected = (1..=2).fold(expected, |text, n| {
                    let theirs = crate::net::offline_uuid(["Alice", "Bob"][n as usize - 1]);
                    let halves = |uuid: Uuid| {
                        let n = uuid.as_u128();
                        [96, 64, 32, 0]
                            .map(|shift| ((n >> shift) as i32).to_string())
                            .join(",")
                    };
                    text.replace(&halves(theirs), &halves(Uuid::from_u128(n)))
                });
                let got = replies.next().map(|tag| json(&tag).to_string());
                if got.as_deref() != Some(&expected) && !command.starts_with("spreadplayers") {
                    wrong.push(format!(
                        "{index} {command}: vanilla said {expected}, ours {got:?}"
                    ));
                }
            }
            "outcome" => {
                if outcome != row[1..3] {
                    wrong.push(format!(
                        "{index} {command}: vanilla {:?}, ours {outcome:?}",
                        &row[1..3]
                    ));
                }
            }
            "step" => {
                command = format!("{} then step", command.trim_end_matches(" then step"));
                for _ in 0..row[1].parse().unwrap() {
                    trace.replay.tick();
                }
                ours = trace.seen();
            }
            "saw" => {
                theirs.extend(recorded(&row[1..]));
                theirs = tidy(theirs);
            }
            "state" => {
                let who = match row[1] {
                    name @ ("Alice" | "Bob") => name.to_owned(),
                    name => format!("@e[tag={name},limit=1]"),
                };
                let heard = trace.send(&format!("data get entity {who} {}", row[2]));
                let shown = heard.first().map(plain);
                let value = match shown
                    .as_deref()
                    .and_then(|s| s.split_once(" has the following entity data: "))
                {
                    // The recording has how long ago it was, and whether
                    // there was anything, as each message has the time in it.
                    Some((_, at)) if row[2] == "LastExecution" => {
                        let at: i64 = at.trim_end_matches('L').parse().unwrap();
                        (at - trace.replay.game.world.game_time()).to_string()
                    }
                    Some(_) if row[2] == "LastOutput" => "set".to_owned(),
                    Some((_, value)) => value.to_owned(),
                    None => "-".to_owned(),
                };
                let now = (value.clone(), row[3]);
                let last = before.insert((row[1], row[2]), now.clone());
                // A stray wanders its own way. What matters is what a command
                // leaves alone.
                let kept = last == Some(now);
                let stepped = command.ends_with(" then step");
                // It shuffles its feet once it is up.
                let slack = if row[1] == "sleeper" { 0.2 } else { 1e-3 };
                if !alike(&value, row[3], slack)
                    && !(stepped && STRAYS.contains(&mode))
                    && (stepped || !kept)
                    && !differs(&layout, &command, row[1], row[2])
                {
                    wrong.push(format!(
                        "{index} [{layout}] {command}: {} {} vanilla {}, ours {value}",
                        row[1], row[2], row[3]
                    ));
                }
            }
            _ => {}
        }
    }
    wrong
}

/// The data pack the probe installs.
fn pack(world: &std::path::Path) {
    let pack = world.join("datapacks/probe");
    let functions = pack.join("data/probe/function");
    std::fs::create_dir_all(&functions).unwrap();
    let meta = r#"{"pack": {"description": "", "min_format": [120, 0], "max_format": 1000}}"#;
    std::fs::write(pack.join("pack.mcmeta"), meta).unwrap();
    let there = "tp @e[tag=spun] 9.5 -59";
    let back = "tp @e[tag=spun] 4.5 -59 4.5";
    for (name, lines) in [
        (
            "spin",
            "execute as @e[tag=spun] at @s run tp @s ~0.05 ~ ~ ~5 ~".to_owned(),
        ),
        ("twice", format!("{there} 9.5\n{back}")),
        ("away", format!("{there} 300.5\n{back}")),
        (
            "cross",
            format!(
                "execute in minecraft:the_nether run tp @e[tag=spun] 8.5 104 8.5\n\
                 execute in minecraft:overworld run {back}"
            ),
        ),
    ] {
        std::fs::write(functions.join(format!("{name}.mcfunction")), lines).unwrap();
    }
    let away = "execute in minecraft:the_nether run tp";
    for (name, at) in [
        ("early", "8.5 -59 4.5"),
        ("late", "8.5 -59 8.5"),
        ("cart", "4.5 -60 4.5"),
        ("b", "4.5 -60 8.5"),
    ] {
        let lines = format!("{away} @e[tag={name}] 12.5 104 4.5\ntp @e[tag={name}] {at}");
        std::fs::write(functions.join(format!("{name}_and_back.mcfunction")), lines).unwrap();
    }
    let swap = format!(
        "{away} @s 12.5 104 4.5\n\
         summon command_block_minecart 4.5 -60 4.5 {{Tags:[fresh]}}\n\
         summon tnt 8.5 -59 12.5 {{Tags:[fresh],fuse:500}}"
    );
    std::fs::write(functions.join("swap.mcfunction"), swap).unwrap();
}

/// The UUID the probe gives its `n`th entity.
fn uuid(n: u128) -> Uuid {
    Uuid::from_u128((7 << 32) | n)
}

macro_rules! replays {
    ($($mode:ident)*) => {$(
        #[test]
        fn $mode() {
            let wrong = replay(stringify!($mode));
            assert!(wrong.is_empty(), "{} differences\n{}", wrong.len(), wrong.join("\n"));
        }
    )*};
}

replays!(
    forms mobs flying placed others riders players leads sleepers crossings turns views many far
    carts cart_trips cart_riders cart_seats cart_order
);
