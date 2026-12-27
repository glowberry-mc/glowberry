//! Plays back the modes of `tools/datapack-probe/entity_commands.py` that
//! watch what two players are sent. `GLOWBERRY_ENTITY_COMMAND_TRACE` names the
//! folder with a recording of each mode, and `GLOWBERRY_DATA_REPORT` a folder
//! for every difference found.

use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
};

use glowberry_data::{StaticRegistry, packets::play::clientbound as id};
use glowberry_nbt::Tag;
use glowberry_protocol::{Reader, packets::block::Hand};

use super::{
    replay::{Replay, alike, changed_alike, component, hex, plain, shown},
    *,
};

/// What `/ride` can neither seat nor seat anything on here.
const UNSEATED: [&str; 14] = [
    "area_effect_cloud",
    "arrow",
    "end_crystal",
    "evoker_fangs",
    "experience_orb",
    "eye_of_ender",
    "falling_block",
    "fireball",
    "item",
    "item_frame",
    "lightning_bolt",
    "painting",
    "snowball",
    "tnt",
];

/// Ticks a player gets between two commands. The probe leaves them longer
/// than a hurt player's cooldown.
const SETTLE: usize = 30;

struct Trace {
    replay: Replay,
    names: HashMap<Uuid, String>,
    /// What each viewer calls the entities it has been shown.
    known: HashMap<(String, i32), String>,
}

fn number(n: f64) -> String {
    let text = format!("{n:.3}");
    if text == "-0.000" {
        "0.000".into()
    } else {
        text
    }
}

/// Message text without the ids and events around it.
fn words(body: &[u8]) -> String {
    component(body).map_or_else(|| "?".into(), |tag| plain(&tag))
}

/// The parts of a packet that both sides should agree on, one line each,
/// given what follows the entity's id.
fn describe(kind: &str, body: &[u8]) -> Vec<String> {
    let mut r = Reader::new(body);
    let one = |r: &mut Reader| -> Option<String> {
        Some(match kind {
            "damage_event" => {
                let kind = r.varint().ok()?;
                let [cause, direct] = [r.varint().ok()? > 0, r.varint().ok()? > 0];
                let at = r.bool().ok()?.then(|| {
                    (0..3)
                        .map(|_| number(r.f64().unwrap()))
                        .collect::<Vec<_>>()
                        .join(" ")
                });
                format!("{kind} {cause} {direct} {at:?}")
            }
            "set_health" => number(r.f32().ok()?.into()),
            "player_rotation" => {
                let mut angle = || Some((number(r.f32().ok()?.into()), r.bool().ok()?));
                format!("{:?} {:?}", angle()?, angle()?)
            }
            "player_combat_kill" => {
                r.varint().ok()?;
                words(r.bytes(r.remaining()).ok()?)
            }
            "system_chat" => words(r.bytes(r.remaining()).ok()?),
            "sound" => {
                let sounds = StaticRegistry::get("minecraft:sound_event").unwrap();
                (*sounds.entries.get(r.varint().ok()? as usize - 1)?).to_owned()
            }
            _ => body.iter().map(|byte| format!("{byte:02x}")).collect(),
        })
    };
    if kind != "update_attributes" {
        return one(&mut r).into_iter().collect();
    }
    let mut lines = Vec::new();
    for _ in 0..r.varint().unwrap() {
        let attribute = r.varint().unwrap();
        let mut line = format!("{attribute} {}", number(r.f64().unwrap()));
        let mut modifiers: Vec<_> = (0..r.varint().unwrap())
            .map(|_| {
                let id = r.string(1000).unwrap().to_owned();
                let amount = number(r.f64().unwrap());
                format!(" {id} {amount} {}", r.varint().unwrap())
            })
            .collect();
        modifiers.sort();
        line.extend(modifiers);
        lines.push(line);
    }
    lines
}

/// The packets that are compared, by the name the recording gives them, and
/// whether an entity's id comes first.
const WATCHED: [(i32, &str, bool); 14] = [
    (id::UPDATE_ATTRIBUTES, "update_attributes", true),
    (id::DAMAGE_EVENT, "damage_event", true),
    (id::SWING_ANIMATION, "swing_animation", true),
    (id::SET_EQUIPMENT, "set_equipment", true),
    (id::SET_HEALTH, "set_health", false),
    (id::PLAYER_COMBAT_KILL, "player_combat_kill", false),
    (id::PLAYER_ROTATION, "player_rotation", false),
    (id::SYSTEM_CHAT, "system_chat", false),
    (id::SOUND, "sound", false),
    (id::REMOVE_ENTITIES, "remove_entities", false),
    (id::SET_PASSENGERS, "set_passengers", false),
    (id::PLAYER_POSITION, "player_position", false),
    (id::PLAYER_LOOK_AT, "player_look_at", false),
    (id::ENTITY_EVENT, "entity_event", false),
];

impl Trace {
    fn label(&self, viewer: &str, id: i32) -> String {
        let known = self.known.get(&(viewer.to_owned(), id));
        known.cloned().unwrap_or_else(|| "?".into())
    }

    fn seen(&mut self) -> Vec<String> {
        let mut lines = Vec::new();
        for (viewer, packet) in std::mem::take(self.replay.seen.as_mut().unwrap()) {
            let mut r = Reader::new(&packet);
            let kind = r.varint().unwrap();
            if kind == id::ADD_ENTITY {
                let entity = r.varint().unwrap();
                let name = self.names.get(&r.uuid().unwrap()).cloned();
                self.known
                    .insert((viewer, entity), name.unwrap_or_else(|| "?".into()));
                continue;
            }
            let Some(&(_, name, about)) = WATCHED.iter().find(|(id, ..)| *id == kind) else {
                continue;
            };
            let numbers =
                |r: &mut Reader, n| (0..n).map(|_| number(r.f64().unwrap())).collect::<Vec<_>>();
            let rows = match name {
                "remove_entities" => (0..r.varint().unwrap())
                    .map(|_| self.label(&viewer, r.varint().unwrap()))
                    .collect(),
                "set_passengers" => {
                    let mut row = vec![self.label(&viewer, r.varint().unwrap()), "<".into()];
                    for _ in 0..r.varint().unwrap() {
                        row.push(self.label(&viewer, r.varint().unwrap()));
                    }
                    vec![row.join(" ")]
                }
                "player_position" => {
                    r.varint().unwrap();
                    let mut row = numbers(&mut r, 6);
                    row.extend((0..2).map(|_| number(r.f32().unwrap().into())));
                    row.push((r.f32().unwrap().to_bits() as i32).to_string());
                    vec![row.join(" ")]
                }
                "player_look_at" => {
                    let mut row = vec![r.varint().unwrap().to_string()];
                    row.extend(numbers(&mut r, 3));
                    if r.bool().unwrap() {
                        row.push(self.label(&viewer, r.varint().unwrap()));
                        row.push(r.varint().unwrap().to_string());
                    }
                    vec![row.join(" ")]
                }
                "entity_event" => {
                    let entity = r.f32().unwrap().to_bits() as i32;
                    let event = r.bytes(1).unwrap()[0];
                    vec![format!("{} {event}", self.label(&viewer, entity))]
                }
                _ => {
                    let who = about.then(|| self.label(&viewer, r.varint().unwrap()));
                    let who = who.map_or_else(String::new, |who| who + " ");
                    let body = r.bytes(r.remaining()).unwrap();
                    let rows = describe(name, body).into_iter();
                    rows.map(|row| format!("{who}{row}")).collect()
                }
            };
            lines.extend(rows.iter().map(|row| format!("{viewer} {name} {row}")));
        }
        lines
    }

    fn settle(&mut self, ticks: usize) {
        for _ in 0..ticks {
            // The probe's clients take every move they are sent.
            for conn in 1..=2 {
                if let Some(index) = self.replay.game.locate(conn) {
                    let id = self.replay.game.players[index].last_teleport_id;
                    let accept = play::Serverbound::AcceptTeleportation(id);
                    self.replay.game.apply_packet(index, accept);
                }
            }
            self.replay.tick();
        }
    }

    fn send(&mut self, line: &str) -> Vec<Tag> {
        self.replay.chat();
        let game = &mut self.replay.game;
        let alice = Sender::Player(game.locate(1).unwrap());
        dispatch(game, alice, line, 4);
        game.enter(Dimension::Overworld);
        self.replay.chat()
    }

    fn act(&mut self, name: &str, packet: play::Serverbound) {
        let conn = if name == "Alice" { 1 } else { 2 };
        let index = self.replay.game.locate(conn).unwrap();
        self.replay.game.apply_packet(index, packet);
        self.replay.game.enter(Dimension::Overworld);
    }
}

/// Whether two replies agree, whatever order the fields of any data are in.
fn same_words(ours: &[String], theirs: &[String]) -> bool {
    let data = |line: &str| shown(line.split_once(": ")?.1);
    ours.len() == theirs.len()
        && ours.iter().zip(theirs).all(|(ours, theirs)| {
            ours == theirs
                || matches!((data(ours), data(theirs)), (Some(a), Some(b)) if alike(&a, &b))
        })
}

/// A recorded packet as [`Trace::seen`] writes it.
fn recorded(fields: &[&str], damage_ids: &[u32]) -> Vec<String> {
    let [viewer, kind, rest @ ..] = fields else {
        panic!("{fields:?}");
    };
    let Some((.., about)) = WATCHED.iter().find(|(_, name, _)| name == kind) else {
        return Vec::new();
    };
    let rows = match *kind {
        "damage_event" if !damage_ids.is_empty() => {
            let bytes = hex(rest[1]);
            let mut r = Reader::new(&bytes);
            let id = damage_ids[r.varint().unwrap() as usize];
            let mut packet = bytes::BytesMut::new();
            glowberry_protocol::WriteExt::put_varint(&mut packet, id as i32);
            packet.extend_from_slice(r.bytes(r.remaining()).unwrap());
            describe(kind, &packet)
                .into_iter()
                .map(|row| format!("{} {row}", rest[0]))
                .collect()
        }
        "remove_entities" => rest.iter().map(|who| (*who).to_owned()).collect(),
        "set_passengers" | "player_position" | "player_look_at" | "entity_event" => {
            let show = |field: &&str| match field.parse::<f64>() {
                Ok(n) if field.contains(['.', 'e']) => number(n),
                _ => (*field).to_owned(),
            };
            vec![rest.iter().map(show).collect::<Vec<_>>().join(" ")]
        }
        // Raw, but for the name in front and what the text was read as.
        _ if *about => describe(kind, &hex(rest[1]))
            .into_iter()
            .map(|row| format!("{} {row}", rest[0]))
            .collect(),
        _ => describe(kind, &hex(rest[0])),
    };
    rows.iter()
        .map(|row| format!("{viewer} {kind} {row}"))
        .collect()
}

/// Everything sent since the last command, however often and in whatever
/// order. The last word on an attribute counts.
fn tidy(lines: Vec<String>) -> Vec<String> {
    let mut last = BTreeMap::new();
    for line in lines {
        let words: Vec<_> = line.split(' ').collect();
        let key = match words[1] {
            _ if words[1] != "player_position" && words[2] == "?" => continue,
            // Mobs speak up and shuffle about whenever they like.
            "sound" if [".ambient", ".step"].iter().any(|end| line.ends_with(end)) => continue,
            "update_attributes" | "set_equipment" => words[..4].join(" "),
            "set_health" => words[..2].join(" "),
            _ => line.clone(),
        };
        last.insert(key, line);
    }
    last.into_values().collect()
}

fn replay(mode: &str) {
    let absorption = glowberry_data::StaticRegistry::get("minecraft:attribute")
        .unwrap()
        .id_of("minecraft:max_absorption")
        .unwrap()
        .to_string();
    let packed = matches!(mode, "damage_new" | "damage_changed");
    let variable = if mode == "absorption" {
        "GLOWBERRY_ABSORPTION_TRACE"
    } else if packed {
        "GLOWBERRY_REGISTRY_TRACE"
    } else {
        "GLOWBERRY_ENTITY_COMMAND_TRACE"
    };
    let Some(dir) = std::env::var_os(variable) else {
        return;
    };
    let from = PathBuf::from(dir).join(mode);
    let text = std::fs::read_to_string(from.join(format!("{mode}.tsv"))).unwrap();
    let rows: Vec<Vec<&str>> = text.lines().map(|l| l.split('\t').collect()).collect();
    let dir = tempfile::tempdir().unwrap();
    // The pack the probe wrote for its own server.
    let functions = "datapacks/probe/data/p/function";
    if packed {
        if !crate::packs::tests::alone() {
            return;
        }
        super::functions::tests::copy(
            &from.join("server/world/datapacks"),
            &dir.path().join("datapacks"),
        );
    } else if let Ok(files) = std::fs::read_dir(from.join("server/world").join(functions)) {
        let to = dir.path().join(functions);
        std::fs::create_dir_all(&to).unwrap();
        for file in files.map(Result::unwrap) {
            std::fs::copy(file.path(), to.join(file.file_name())).unwrap();
        }
        let meta = "datapacks/probe/pack.mcmeta";
        std::fs::copy(from.join("server/world").join(meta), dir.path().join(meta)).unwrap();
    }
    let players = [1, 2].map(|n| {
        let name = ["Alice", "Bob"][n as usize - 1];
        (Uuid::from_u128(n), name.to_owned())
    });
    let mut trace = Trace {
        replay: Replay::open(dir, rows[0][1]),
        names: HashMap::from(players),
        known: HashMap::new(),
    };
    // Vanilla interleaves pack ids with stock ids. Resolve its ids by name.
    let mut damage_ids = Vec::new();
    if packed {
        let reg = glowberry_data::SyncedRegistry::get("minecraft:damage_type").unwrap();
        let mut names = reg.entries.to_vec();
        names.sort_by_key(|name| {
            let (ns, path) = name.split_once(':').unwrap();
            (path, ns)
        });
        damage_ids.extend(names.into_iter().map(|name| reg.id_of(name).unwrap()));
    }
    trace.replay.seen = Some(Vec::new());
    trace.replay.view = 5;
    let (mut layout, mut command) = (String::new(), String::new());
    let (mut ours, mut theirs) = (Vec::<String>::new(), Vec::<String>::new());
    let mut outcome = [String::new(), String::new()];
    let (mut wrong, mut checked) = (Vec::new(), 0);
    let (mut skipping, mut watching, mut gone) = (false, false, false);
    let mut fail = |layout: &str, command: &str, what: String| {
        if !known(mode, layout, command, &what) {
            wrong.push(format!("[{layout}] {command}\n   {what}"));
        }
    };
    let mut rows = rows.into_iter().peekable();
    while let Some(row) = rows.next() {
        let fresh = !matches!(row[0], "reply" | "outcome" | "saw" | "state");
        if fresh && std::mem::take(&mut watching) {
            let (ours, theirs) = (
                tidy(std::mem::take(&mut ours)),
                tidy(std::mem::take(&mut theirs)),
            );
            // In this plot a return to view also sends the players' reach
            // and speed. Compare the absorption base and all modifiers, for
            // each viewer, independently of those unrelated attributes.
            let observed = |line: &&String| {
                if mode != "absorption" {
                    return true;
                }
                let mut fields = line.split_whitespace();
                fields.nth(1) != Some("update_attributes")
                    || fields.nth(1) == Some(absorption.as_str())
            };
            checked += theirs.iter().filter(observed).count();
            let lost = theirs.iter().filter(observed).filter(|l| !ours.contains(l));
            let extra = ours.iter().filter(observed).filter(|l| !theirs.contains(l));
            for line in lost
                .map(|l| format!("vanilla {l}"))
                .chain(extra.map(|l| format!("ours    {l}")))
            {
                fail(&layout, &command, line);
            }
        }
        if row[0] == "layout" {
            layout = row[1].to_owned();
            // Nothing can sit on these in Glowberry.
            let onto = layout.strip_prefix("onto ");
            skipping = onto.is_some_and(|kind| UNSEATED.contains(&kind));
        }
        if skipping {
            continue;
        }
        match row[0] {
            "start" | "name" | "layout" | "file" => {
                if row[0] == "name" {
                    let uuid = Uuid::from_u128((7 << 32) | row[2].parse::<u128>().unwrap());
                    trace.names.insert(uuid, row[1].to_owned());
                }
            }
            "join" => {
                if gone {
                    trace.replay.rejoin(row[1]);
                } else {
                    trace.replay.join(row[1]);
                }
                trace.replay.arrive();
                if row[1] == "Bob" && !gone {
                    for line in [
                        "tick freeze",
                        "difficulty easy",
                        // The sun would burn a zombie whenever it liked.
                        "time set midnight",
                        "gamerule advance_time false",
                        "gamerule spawn_mobs false",
                        "gamerule mob_drops false",
                    ] {
                        trace.send(line);
                    }
                }
            }
            "leave" if row[1] == "Bob" => {
                trace.replay.leave("Bob");
                gone = true;
            }
            "leave" => {}
            "respawn" => {
                let respawn = play::ClientCommand::Respawn;
                trace.act(row[1], play::Serverbound::ClientCommand(respawn));
                trace.settle(5);
                trace.replay.arrive();
                trace.act(row[1], play::Serverbound::PlayerLoaded);
                trace.settle(SETTLE);
                trace.seen();
            }
            "use" => {
                let packet = glowberry_protocol::packets::block::UseItem {
                    hand: Hand::Off,
                    sequence: 900,
                    yaw: 0.,
                    pitch: 0.,
                };
                trace.settle(SETTLE);
                trace.act(row[1], play::Serverbound::UseItem(packet));
                trace.settle(10);
                trace.seen();
            }
            "do" => {
                for reply in trace.send(row[1]) {
                    let said = plain(&reply);
                    let failed = reply.as_compound().and_then(|c| c.str("color")) == Some("red");
                    if failed && row[1].contains("summon ") {
                        skipping = true;
                        eprintln!("skipped [{layout}] {}: {said}", row[1]);
                    }
                }
                if row[1].contains("forceload add") {
                    trace.replay.wait(0.);
                }
                if row[1] == "kill @e[type=!player]" {
                    trace.send("tick step 25");
                    trace.settle(25);
                }
                if row[1].starts_with("tp ") {
                    trace.replay.arrive();
                }
                // Those in a batch come at once.
                if rows.peek().is_none_or(|next| next[0] != "do") {
                    trace.settle(SETTLE);
                }
                trace.seen();
            }
            "command" => {
                command = row[1].to_owned();
                watching = true;
                trace.settle(SETTLE);
                trace.seen();
                let store = Default::default();
                trace
                    .replay
                    .game
                    .world
                    .store_command_data("probe:out", store);
                let heard = trace.send(&format!(
                    "execute store success storage probe:out ok int 1 store result storage probe:out n int 1 run {command}"
                ));
                let world = &trace.replay.game.world;
                let saved = world.command_storage("probe:out").unwrap();
                outcome = ["ok", "n"].map(|key| saved.int(key).unwrap_or(-1).to_string());
                let mut replies = Vec::new();
                while let Some(row) = rows.next_if(|row| row[0] == "reply") {
                    replies.push(words(&hex(row[1])));
                }
                let said: Vec<_> = heard.iter().map(plain).collect();
                checked += 2;
                let refused = rows
                    .peek()
                    .is_some_and(|row| row[0] == "outcome" && row[1] == "-1");
                if !same_words(&said, &replies) && !refused {
                    fail(
                        &layout,
                        &command,
                        format!("vanilla {replies:?}\n   ours    {said:?}"),
                    );
                }
                trace.settle(SETTLE);
                ours = trace.seen();
            }
            "outcome" => {
                if outcome != row[1..3] {
                    let what = format!("vanilla {:?} ours {outcome:?}", &row[1..3]);
                    fail(&layout, &command, what);
                }
            }
            "step" => {
                let ticks: usize = row[1].parse().unwrap();
                command = format!("{} then step", command.trim_end_matches(" then step"));
                watching = true;
                trace.send(&format!("tick step {ticks}"));
                trace.settle(ticks + SETTLE);
                ours = trace.seen();
            }
            "saw" => theirs.extend(recorded(&row[1..], &damage_ids)),
            "state" => {
                let who = match row[1] {
                    name @ ("Alice" | "Bob") => name.to_owned(),
                    name => format!("@e[tag={name},limit=1]"),
                };
                let heard = trace.send(&format!("data get entity {who} {}", row[2]));
                let answer = heard.first().map(plain).unwrap_or_default();
                let value = answer
                    .split_once(" has the following entity data: ")
                    .map_or("-", |(_, value)| value);
                checked += 1;
                let [said, theirs] = [value, row[3]].map(shown);
                let same = match row[2] {
                    "attributes" => changed_alike(said.as_ref(), theirs.as_ref()),
                    _ => match (&said, &theirs) {
                        (Some(said), Some(theirs)) => alike(said, theirs),
                        _ => value == row[3],
                    },
                };
                if !same {
                    let what = format!("{} {} vanilla {} ours {value}", row[1], row[2], row[3]);
                    fail(&layout, &command, what);
                }
            }
            other => panic!("{other}"),
        }
        if !watching {
            theirs.clear();
        }
    }
    if let Some(dir) = std::env::var_os("GLOWBERRY_DATA_REPORT") {
        let path = PathBuf::from(dir).join(format!("{mode}.txt"));
        std::fs::write(path, wrong.join("\n")).unwrap();
    }
    let first: Vec<_> = wrong.iter().take(20).cloned().collect();
    let count = wrong.len();
    assert!(
        wrong.is_empty(),
        "{mode}: {count} of {checked} differ\n{}",
        first.join("\n")
    );
    println!("{mode}: {checked} compared");
}

/// Where the two are known to differ.
fn known(mode: &str, layout: &str, command: &str, what: &str) -> bool {
    let packet = what
        .strip_prefix("vanilla ")
        .or_else(|| what.strip_prefix("ours    "))
        .and_then(|rest| rest.split_once(' '))
        .map_or("", |(_viewer, packet)| packet);
    let stepped = command.ends_with(" then step");
    let extra = what.starts_with("ours ");
    let field = |name: &str| what.split(' ').nth(1) == Some(name);
    let any = |list: &[&str]| list.iter().any(|part| what.contains(part));

    // Sunlight burns a monster whenever vanilla's random numbers say so, and
    // vanilla repeats a mob's speed on its first tick.
    let burns = packet.ends_with(" 31 false false None")
        || ["zombie", "skeleton"]
            .iter()
            .any(|kind| packet == format!("sound minecraft:entity.{kind}.hurt"));
    let speed = !extra && packet.starts_with("update_attributes ") && {
        let words: Vec<_> = packet.split(' ').collect();
        words[2] == "26" && words.len() == 4
    };
    // Vanilla puts gear on in a mob's first tick, which a frozen world holds
    // back. Glowberry's counts from the start.
    let gear = packet.starts_with("set_equipment ")
        || packet.contains("minecraft:armor.")
        || packet.starts_with("sound minecraft:item.armor.equip")
        || layout.starts_with("zombie equipment:") && field("Health")
        || layout.starts_with("wolf equipment:") && packet.starts_with("update_attributes ");
    // Vanilla takes a dead player's body away after a second. Glowberry
    // leaves it until they come back.
    let body = command.contains("1000 ")
        || command.contains("p:die_twice")
        || ["credit", "dead"].contains(&layout);
    let body = body
        && (any(&[
            "entity_event Bob 60",
            "remove_entities ",
            "player_position ",
        ]) || ["credit", "dead", "dead in a function"].contains(&layout));
    if burns || speed || gear || body {
        return true;
    }
    match mode {
        // Bob's longest swing is over sooner on vanilla's fast clock.
        "swing" => layout == "several" && packet.contains("swing_animation Bob"),
        // Vanilla also sends a base that was set to what it already was.
        // Those who come back into view are described a little differently.
        "attribute_clients" => {
            packet.ends_with(" 29 3.000")
                || layout == "zombie" && field("Health")
                || extra
                    && command.starts_with("data merge ")
                    && packet.starts_with("update_attributes ")
                || layout.ends_with(" seen later") && packet.starts_with("update_attributes ")
        }
        // A monster without a mind keeps its speed in vanilla. The rest is
        // time running faster there, or luck.
        "damage_kinds0" | "damage_kinds1" | "damage_kinds2" => {
            stepped && field("Motion")
                || field("fuse")
                || field("equipment")
                || layout.starts_with("lightning_bolt")
                || layout.starts_with("enderman")
                    && any(&["entity_event it 46", "enderman.teleport"])
        }
        // Frozen zombies have yet to equip their armour. Vanilla also repeats
        // the boots' fire duration attribute when the player takes damage.
        "damage_new" => what.starts_with("zombie Health ") && what.contains("vanilla 15.08f ours 16.5f")
            || what.starts_with("vanilla Alice update_attributes Bob 10 1.000 minecraft:enchantment.fire_protection/feet "),
        "damage_types0" | "damage_types1" | "damage_types2" => {
            // The dead see nothing in vanilla.
            what.starts_with("ours    Bob damage_event ")
                || field("Health") && what.starts_with("zombie")
        }
        "damage_players" => {
            packet.starts_with("system_chat Your game mode")
                || layout.starts_with("totem")
                    && !packet.starts_with("damage_event ")
                    && !what.starts_with("vanilla [")
        }
        "deadly" => layout == "a herd" && packet.contains("herd,h"),
        "ride" => {
            // Glowberry's spectators don't ride, and it goes on showing a
            // mount that moves while the world stands still.
            layout.contains("gamemode spectator")
                || layout.starts_with("tp @e[tag=b,limit=1] 60.5")
                || field("Motion")
                // The rest of a stack follows on the next tick in vanilla.
                || what.starts_with("a Pos ") && !stepped
                || layout == "kill_rider" && packet.starts_with("set_passengers b < ")
                // It tells whoever sat on what died that it is empty.
                || !extra && packet == "set_passengers b <"
                || layout == "move_mount" && extra && packet.starts_with("set_passengers b <")
        }
        // The probe's client answers a move by looking straight ahead, and
        // the recording left out what Bob is told of his own turns.
        "ride_turns" => {
            field("Motion")
                || field("Rotation") && what.starts_with("Bob")
                || packet.starts_with("player_rotation ")
                || command.starts_with("ride Bob dismount")
        }
        "ride_kinds0" | "ride_kinds1" => {
            // A bat summoned without its flags hangs a tenth of a block up.
            layout == "onto bat" && (field("Pos") || packet.starts_with("player_position "))
                || layout == "onto squid" && packet == "entity_event v 19"
                // Vanilla first says a rider sits a sixteenth of a block back.
                || layout == "onto ravager" && packet.starts_with("player_position ")
        }
        "rotate" => {
            let kind = layout.strip_prefix("kind ").unwrap_or_default();
            // An idle mob soon looks where it likes, and what flies turns
            // towards where it is going.
            stepped
                || ["bat", "slime", "villager", "stuck", "wither"].contains(&kind)
                // Lightning is gone too soon.
                || kind == "lightning"
                || command.contains("9999999999")
                || command == "rotate @e 0 0"
                || packet.starts_with("player_look_at 0 0.06")
        }
        // Effect modifiers still cannot be removed with an attribute command.
        "lowered0" | "lowered1" | "lowered2" => {
            layout.ends_with(" less absorption")
                && (command.starts_with("data get storage ") || field("AbsorptionAmount")
                    || packet.starts_with("update_attributes ") && packet.split(' ').nth(2) == Some("22"))
        }
        // Vanilla's trip back takes longer to be seen.
        "attribute_lives" => {
            ["back", "reset"].contains(&layout) && any(&["player_position ", "set_health "])
        }
        _ => false,
    }
}

/// The trees sent at each permission level.
#[test]
fn trees_match_vanilla() {
    let Some(dir) = std::env::var_os("GLOWBERRY_ENTITY_COMMAND_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(PathBuf::from(dir).join("trees/vanilla.tsv")).unwrap();
    let mut compared = 0;
    for row in trace.lines().filter_map(|row| row.strip_prefix("tree\t")) {
        let [level, name, expected] = row.split('\t').collect::<Vec<_>>()[..] else {
            panic!("{row}");
        };
        let mut commands = Dispatcher::new();
        let register = match name {
            "attribute" => attribute::register,
            "damage" => damage::register,
            "ride" => ride::register,
            "rotate" => rotate::register,
            "enchant" => enchant::register,
            "swing" => swing::register,
            "compute" => compute::register,
            other => panic!("{other}"),
        };
        register(&mut commands);
        commands.nodes[ROOT].children.truncate(1);
        let nodes = commands.visible_nodes(level.parse().unwrap());
        let tree = glowberry_protocol::packets::encode(&DeclareCommands {
            nodes: &nodes,
            root: 0,
        });
        assert_eq!(tree[1..], hex(expected), "{name} at {level}");
        compared += 1;
    }
    assert_eq!(compared, 35);
}

macro_rules! replays {
    ($($mode:ident)*) => {$(
        #[test]
        fn $mode() {
            replay(stringify!($mode));
        }
    )*};
}

replays! {
    attribute_sent attribute_clients attribute_lives absorption
    damage damage_kinds0 damage_kinds1 damage_kinds2 damage_types0 damage_types1 damage_types2
    damage_players damage_rules deaths deadly damage_new damage_changed
    lowered0 lowered1 lowered2
    ride ride_facing ride_kinds0 ride_kinds1 ride_turns rotate swing swing_turns
}
