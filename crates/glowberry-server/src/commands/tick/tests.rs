//! Plays back what `tools/admin-probe/tick.py` recorded on vanilla.
//! `GLOWBERRY_TICK_TRACE` names the folder with a recording of each mode, and
//! `trees` from the scoreboard probe's `ticks` mode.

use std::{collections::HashMap, path::PathBuf};

use glowberry_data::packets::play::clientbound as id;
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    Reader,
    packets::block::{BlockHit, BlockPos, Hand, UseItem, UseItemOn},
};

use super::super::{
    functions::tests::copy,
    replay::{Replay, component, hex, json, plain},
    *,
};

fn traces() -> Option<PathBuf> {
    std::env::var_os("GLOWBERRY_TICK_TRACE").map(PathBuf::from)
}

fn cells(row: &str) -> Vec<&str> {
    row.split('\t').collect()
}

/// A line without what differs from run to run.
fn timeless(tag: &Tag, command: &str) -> String {
    let mut line = plain(tag);
    // Vanilla lags on a busy machine.
    if line.contains("can't keep up with") {
        line = "The game is running normally".into();
    }
    let mut measured = vec![
        "Average time per tick: ",
        "P50: ",
        "P95: ",
        "P99: ",
        "completed with ",
        "second, or ",
        "has run for ",
    ];
    if is_unnamed(command) {
        measured.extend(["value: ", "rolled "]);
    }
    let mut masked = false;
    for marker in measured {
        if let Some(at) = line.find(marker) {
            let start = at + marker.len();
            let tail = &line[start..];
            let end = tail.find(|c: char| !(c.is_ascii_digit() || "-.".contains(c)));
            let end = start + end.unwrap_or(tail.len());
            line.replace_range(start..end, "#");
            masked = true;
        }
    }
    // Errors are quoted with the whole command, which the probe wraps.
    let exact = [
        "hover_event",
        "click_event",
        "\"red\"",
        "status.running",
        "status.lagging",
    ];
    let shown = json(tag).to_string();
    if masked || exact.iter().any(|part| shown.contains(part)) {
        line
    } else {
        shown
    }
}

/// Draws from the world's own numbers rather than a sequence.
fn is_unnamed(command: &str) -> bool {
    let words: Vec<_> = command.split(' ').collect();
    matches!(words[..], ["random", "value" | "roll", _])
}

/// What a player was sent that a recording also has.
fn packets(replay: &mut Replay, command: &str) -> HashMap<String, Vec<String>> {
    let mut found = HashMap::<_, Vec<_>>::new();
    replay.receive();
    for (name, packet) in replay.seen.replace(Vec::new()).unwrap() {
        let mut r = Reader::new(&packet);
        let kind = r.varint().unwrap();
        let body = r.bytes(r.remaining()).unwrap();
        let shown = match kind {
            id::TICKING_STATE => show("ticking_state", body, command),
            id::TICKING_STEP => show("ticking_step", body, command),
            id::SYSTEM_CHAT => show("system_chat", body, command),
            _ => None,
        };
        found.entry(name).or_default().extend(shown);
    }
    found.retain(|_, sent| !sent.is_empty());
    found
}

fn show(kind: &str, body: &[u8], command: &str) -> Option<String> {
    Some(match kind {
        "system_chat" => {
            let message = component(body)?;
            let shown = json(&message).to_string();
            // Joins and the like aren't recorded.
            let ours = ["tick", "stopwatch", "random"];
            if !ours
                .iter()
                .any(|name| shown.contains(&format!("commands.{name}.")))
            {
                return None;
            }
            format!("chat {}", timeless(&message, command))
        }
        // How many of a day's steps are left when someone joins.
        "ticking_step" if body.len() == 3 => "ticking_step many".into(),
        _ => format!("{kind} {body:02x?}"),
    })
}

fn replay(mode: &str) {
    let Some(dir) = traces() else {
        return;
    };
    let dir = dir.join(mode);
    let trace = std::fs::read_to_string(dir.join(format!("{mode}.tsv"))).unwrap();
    let mut rows = trace.lines().map(cells).peekable();
    let mut world = Some(tempfile::tempdir().unwrap());
    let mut open: Option<Replay> = None;
    let mut failures = Vec::new();
    let mut check = |what: String, ours: String, theirs: String| {
        if ours != theirs {
            failures.push(format!("{what}\n   ours: {ours}\n theirs: {theirs}"));
        }
    };
    let mut command = "";
    while let Some(row) = rows.next() {
        match row[0] {
            "world" => {
                let packs = dir.join("packs").join(row[1]);
                copy(&packs, &world.as_ref().unwrap().path().join("datapacks"));
                continue;
            }
            "start" => {
                open = Some(Replay::open(world.take().unwrap(), row[1]));
                open.as_mut().unwrap().seen = Some(Vec::new());
                continue;
            }
            // What it saved comes next, then perhaps another start.
            "console" if row[1] == "stop" => {
                let last = open.take().unwrap();
                last.game.shutdown();
                world = Some(last.dir);
                continue;
            }
            "file" => {
                // Only what was saved last is compared.
                if let Some(world) = &world {
                    let [ours, theirs] = saved(&world.path().join(row[1]), row[2]);
                    check(row[1].into(), ours, theirs);
                }
                continue;
            }
            _ => {}
        }
        let Some(replay) = &mut open else {
            // What else it saved, and packets that came as it was stopping.
            assert!(matches!(row[0], "files" | "sent"), "{row:?}");
            continue;
        };
        match row[0] {
            "join" => {
                command = "";
                replay.join(row[1]);
                replay.arrive();
                replay.chat();
                if row[1] == "Alice" {
                    // Not recorded.
                    replay.seen = Some(Vec::new());
                }
            }
            "leave" => {
                replay.leave(row[1]);
                replay.tick();
            }
            "do" => {
                replay.run(row[1]);
            }
            "console" => {
                command = row[1];
                console(&mut replay.game, row[1]);
            }
            "bob" => {
                command = row[1];
                replay.say(1, row[1], 0);
            }
            "command" | "value" => {
                command = row[1];
                let (said, outcome) = if row[0] == "value" {
                    let (said, outcome) = replay.value(command);
                    (said, Some(outcome))
                } else {
                    (replay.run(command), None)
                };
                let mut expected = Vec::new();
                while let Some(row) = rows.next_if(|row| row[0] == "reply") {
                    expected.extend(component(&with_overlay(row[1])));
                }
                let lines = |said: &[Tag]| {
                    let lines = said.iter().map(|tag| timeless(tag, command));
                    lines.collect::<Vec<_>>().join(" | ")
                };
                check(command.into(), lines(&said), lines(&expected));
                if let Some(ours) = outcome {
                    let theirs = rows.next().unwrap();
                    // One that took time or was drawn differs.
                    let varies = command.starts_with("stopwatch query") || is_unnamed(command);
                    let cells = if varies && theirs[2] != "0" { 1 } else { 2 };
                    check(
                        format!("outcome of {command}"),
                        ours[..cells].join(","),
                        theirs[1..=cells].join(","),
                    );
                }
            }
            "sent" => {
                let mut expected = HashMap::<_, Vec<_>>::new();
                let mut row = Some(row);
                while let Some(sent) = row {
                    let shown = show(sent[2], &hex(sent[3]), command);
                    expected
                        .entry(sent[1].to_owned())
                        .or_default()
                        .extend(shown);
                    row = rows.next_if(|row| row[0] == "sent");
                }
                let ours = packets(replay, command);
                let sorted = |sent: HashMap<String, Vec<String>>| {
                    let mut sent: Vec<_> = sent.into_iter().collect();
                    sent.sort();
                    format!("{sent:#?}")
                };
                check(
                    format!("sent after {command}"),
                    sorted(ours),
                    sorted(expected),
                );
            }
            "wait" => replay.wait(row[1].parse().unwrap()),
            "heard" => {
                let expected = timeless(&component(&with_overlay(row[1])).unwrap(), command);
                let heard = (0..500).find_map(|_| {
                    replay.tick();
                    replay.chat().first().map(|tag| timeless(tag, command))
                });
                check(
                    format!("heard after {command}"),
                    heard.unwrap_or_default(),
                    expected,
                );
            }
            "complete" => {
                complete(&mut replay.game, 0, 1, &format!("/{}", row[1]));
                // The first byte is the id, which the probe counts up.
                check(
                    format!("complete {:?}", row[1]),
                    replay.suggestions()[2..].into(),
                    row[2][2..].into(),
                );
            }
            // So a range is asked about at the same reading.
            "elapsed" => {
                let seconds = row[1].parse().unwrap();
                replay.game.world.stopwatches_mut().wind("a:b", seconds);
            }
            _ => panic!("{row:?}"),
        }
    }
    assert!(
        failures.is_empty(),
        "{} differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// A saved file next to the recording's.
fn saved(path: &std::path::Path, expected: &str) -> [String; 2] {
    let saved = glowberry_anvil::world_state::read_saved_data(path);
    let (data, _) = saved.unwrap().unwrap();
    let expected: serde_json::Value = serde_json::from_str(expected).unwrap();
    [json(&Tag::compound(data)), expected["data"].clone()].map(|mut data| {
        // Only the stopwatches' names are certain.
        for (_, elapsed) in data["stopwatches"].as_object_mut().into_iter().flatten() {
            *elapsed = elapsed.is_i64().into();
        }
        data.to_string()
    })
}

/// A recorded message, which leaves out the last byte of the packet.
fn with_overlay(text: &str) -> Vec<u8> {
    let mut body = hex(text);
    body.push(0);
    body
}

#[test]
fn tick_replies_match_vanilla() {
    replay("replies");
}

#[test]
fn stopwatches_match_vanilla() {
    replay("stopwatch");
}

#[test]
fn random_matches_vanilla() {
    replay("random");
}

/// The trees sent at each permission level.
#[test]
fn trees_match_vanilla() {
    let Some(dir) = traces() else {
        return;
    };
    let trace = std::fs::read_to_string(dir.join("trees/vanilla.tsv")).unwrap();
    let mut compared = 0;
    for row in trace.lines().filter_map(|row| row.strip_prefix("tree\t")) {
        let [level, name, expected] = cells(row)[..] else {
            panic!("{row}");
        };
        let level = level.parse().unwrap();
        // The probe leaves in what a player below level 2 isn't sent.
        if name == "random" && level < 2 {
            continue;
        }
        let mut only = Dispatcher::new();
        super::super::vanilla::register(&mut only, &|_| false);
        let commands = only.nodes[ROOT].children.iter().copied();
        let kept = commands.filter(
            |&node| matches!(&only.nodes[node].kind, NodeKind::Literal(found) if found == name),
        );
        only.nodes[ROOT].children = kept.collect();
        let tree = encode(&DeclareCommands {
            nodes: &only.visible_nodes(level),
            root: 0,
        });
        assert_eq!(tree[1..], hex(expected), "{name} at {level}");
        compared += 1;
    }
    assert_eq!(compared, 23);
}

/// What a recording's sampler stores. There is no `/data modify` yet, so
/// those lines are read here.
fn sample(replay: &mut Replay, sampler: &str) -> Compound {
    const STORAGE: &str = "probe:s";
    let mut copied = Vec::new();
    // Nor can a selector look at `nbt`.
    let sampler = sampler
        .replace(
            r#"if entity @a[nbt={Dimension:"minecraft:the_nether"}]"#,
            "in minecraft:the_nether if entity @a[distance=0..]",
        )
        .replace(
            r#"nbt={Item:{id:"minecraft:porkchop"}}"#,
            "tag=!item,tag=!old",
        );
    for line in sampler.lines() {
        let Some(copy) = line.strip_prefix("data modify storage probe:s v") else {
            replay.say(0, line, 4);
            continue;
        };
        if let Some((key, from)) = copy.split_once(" set from block ") {
            let words: Vec<_> = from.split(' ').collect();
            let [x, y, z] = [0, 1, 2].map(|word| words[word].parse().unwrap());
            let pos = BlockPos::new(x, y, z);
            let world = &replay.game.world;
            let Some(block) = world.block_entity(pos) else {
                continue;
            };
            let data = Tag::compound(block.data.save_nbt(pos, world.game_time()));
            let path = chain::nbt::Path::parse(&mut Cursor::new(words[3], 0))
                .ok()
                .unwrap();
            if let Ok(value) = path.only(&data) {
                copied.push((key[1..].to_owned(), value.into_owned()));
            }
            continue;
        }
        let Some((key, from)) = copy.split_once(" set from entity ") else {
            replay
                .game
                .world
                .store_command_data(STORAGE, Compound::new());
            continue;
        };
        replay.chat();
        replay.say(0, &format!("data get entity {from}"), 4);
        let shown = plain(&replay.chat()[0]);
        // Nothing to copy is no error here.
        if let Some((_, value)) = shown.split_once("entity data: ") {
            let value = super::super::probe_tag(&format!("{{v:{value}}}"));
            copied.push((key[1..].to_owned(), value.get("v").unwrap().clone()));
        }
    }
    let stored = replay.game.world.command_storage(STORAGE);
    let mut all = stored
        .and_then(|stored| stored.compound("v").cloned())
        .unwrap_or_default();
    for (key, value) in copied {
        all.insert(key, value);
    }
    all
}

/// Plays a recording where every sample says how many ticks Alice has had,
/// so both servers are asked at the same moment.
fn in_step(mode: &str, unsettled: &[(&str, &str)]) {
    let Some(dir) = traces() else {
        return;
    };
    let dir = dir.join(mode);
    let trace = std::fs::read_to_string(dir.join(format!("{mode}.tsv"))).unwrap();
    let world = tempfile::tempdir().unwrap();
    copy(&dir.join("packs/server"), &world.path().join("datapacks"));
    let samplers = dir.join("packs/server/tick/data/probe/function");
    let mut rows = trace.lines().map(cells).skip(1).peekable();
    let mut replay = Replay::open(world, rows.next().unwrap()[1]);
    let mut failures = Vec::new();
    // Vanilla took a while to be frozen.
    let mut frozen = false;
    let first = trace
        .lines()
        .find(|row| row.starts_with("sample\t"))
        .unwrap();
    let starts = super::super::probe_tag(cells(first)[2])
        .long("game")
        .unwrap();
    while let Some(row) = rows.next() {
        // These came right before the next sample, not after the last one.
        if (row[0] == "do" && row[1].starts_with("ride Alice mount")) || row == ["throw", "2"] {
            let next = super::super::probe_tag(rows.peek().unwrap()[2]);
            let play = "execute store result storage probe:s v.play int 1 run scoreboard players get Alice play";
            while sample(&mut replay, play).int("play") < next.int("play") {
                replay.tick();
            }
        }
        match row[0] {
            "join" => {
                replay.join(row[1]);
                replay.arrive();
            }
            "scene" if row[1] == "portal" => {
                // Trips wait for chunks, which take real time to generate.
                let forced = "execute in minecraft:the_nether run forceload add -48 -48 48 48";
                replay.say(0, forced, 4);
                replay.wait(0.0);
            }
            // Nor is there an `/item`.
            "do" if row[1].starts_with("item replace") => {
                replay.say(0, "give Alice cooked_beef 5", 4);
                replay.act(play::Serverbound::SetCarriedItem(1));
            }
            // There is no `/ride` yet.
            "do" if row[1].starts_with("ride Alice ") => {
                let vehicle = row[1]
                    .split_once("tag=")
                    .map(|(_, tag)| tag.split(',').next());
                replay.ride(vehicle.flatten());
            }
            "do" => {
                if row[1] == "tick freeze" && !frozen {
                    frozen = true;
                    while replay.game.world.game_time() < starts {
                        replay.tick();
                    }
                }
                replay.say(0, row[1], 4);
                // It had run out by the first sample.
                if row[1].starts_with("effect give Alice hunger") {
                    replay.wait(5.5);
                }
                if row[1].starts_with("tp ") || row[1].contains(" run tp ") {
                    replay.arrive();
                }
            }
            "scene" => {}
            "use" => {
                let [x, y, z] = [1, 2, 3].map(|cell| row[cell].parse().unwrap());
                let hit = BlockHit {
                    pos: BlockPos::new(x, y, z),
                    face: glowberry_data::property::Direction::Up,
                    cursor: [0.5; 3],
                    inside: false,
                    world_border: false,
                };
                replay.act(play::Serverbound::UseItemOn(UseItemOn {
                    hand: Hand::Main,
                    hit,
                    sequence: 1,
                }));
            }
            "throw" => replay.act(play::Serverbound::UseItem(UseItem {
                hand: Hand::Main,
                sequence: 2,
                yaw: 0.0,
                pitch: -80.0,
            })),
            // The mining replays cover how long that takes.
            "dig" => {}
            // `play` says how long to wait, and Alice is an operator already.
            "wait" | "console" | "leave" => {}
            "sample" => {
                let expected = super::super::probe_tag(row[2]);
                let play = expected.int("play");
                let sampler = samplers.join(format!("sample_{}.mcfunction", row[1]));
                let sampler = std::fs::read_to_string(sampler).unwrap();
                let mut waited = 0;
                let ours = loop {
                    let ours = sample(&mut replay, &sampler);
                    if ours.int("play") >= play {
                        break ours;
                    }
                    waited += 1;
                    assert!(waited < 3000, "{row:?} never comes: {ours:?}");
                    replay.tick();
                    replay.settle();
                };
                for (key, theirs) in expected.iter() {
                    let ours = ours.get(key);
                    // A ride starts on its sample's tick or the one before.
                    let ride = matches!(row[1], "ridden" | "shared" | "stacked")
                        && matches!(key, "pig_age" | "camel_age");
                    let near = ride
                        && ours
                            .and_then(Tag::as_long)
                            .zip(theirs.as_long())
                            .is_some_and(|(ours, theirs)| ours.abs_diff(theirs) <= 1);
                    if ours != Some(theirs) && !near && !unsettled.contains(&(row[1], key)) {
                        failures.push(format!(
                            "{} {key} at {play:?}: {ours:?}, vanilla has {theirs:?}",
                            row[1]
                        ));
                    }
                }
            }
            _ => panic!("{row:?}"),
        }
    }
    assert!(
        failures.is_empty(),
        "{} differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn a_frozen_world_stands_still_as_vanillas() {
    // Babies carry their riders lower on vanilla, and chance decides when
    // leaves go.
    let unsettled = [
        ("ridden", "alice_y"),
        ("shared", "pig_y"),
        ("blocks", "leaves"),
    ];
    in_step("frozen", &unsettled);
}

#[test]
fn players_live_on_in_a_frozen_world() {
    // Vanilla keeps the chunks a thrown pearl loaded while it is frozen, and
    // what spawns is up to chance. `/data` can't read a pearl here.
    let unsettled = [
        ("sleep", "timer"),
        ("actions", "pearl"),
        ("far", "back"),
        ("far", "pig"),
        ("spawns", "mobs"),
        ("spawns", "game"),
        ("spawns", "day"),
    ];
    in_step("living", &unsettled);
}

fn flat_world() -> Replay {
    let mut replay = Replay::open(tempfile::tempdir().unwrap(), "minecraft:flat");
    replay.join("Alice");
    replay.arrive();
    replay
}

/// Java rounds the float a rate is kept as, and ties away from zero.
#[test]
fn rates_round_as_in_java() {
    for (rate, shown) in [
        (1.25_f32, "1.3"),
        (10.95, "10.9"),
        (20.05, "20.0"),
        (2.45, "2.5"),
        (9999.95, "10000.0"),
    ] {
        assert_eq!(super::decimal(f64::from(rate), 1), shown);
    }
}

#[test]
fn only_players_and_their_mounts_move_in_a_frozen_world() {
    let mut replay = flat_world();
    for command in [
        "tick freeze",
        "summon pig 3.5 -60 3.5 {NoAI:1b,Age:-1000,Tags:[free]}",
        "summon pig 5.5 -60 3.5 {NoAI:1b,Age:-1000,Tags:[ridden]}",
    ] {
        replay.say(0, command, 4);
    }
    replay.ride(Some("ridden"));
    let mut ages = |ticks: usize| {
        for _ in 0..ticks {
            replay.tick();
        }
        ["free", "ridden"].map(|tag| {
            let command = format!("data get entity @e[tag={tag},limit=1] Age");
            replay.chat();
            replay.say(0, &command, 4);
            let said = plain(&replay.chat()[0]);
            said.rsplit(' ').next().unwrap().parse::<i32>().unwrap()
        })
    };
    assert_eq!(ages(10), [-1000, -990]);
    assert_eq!(ages(0), [-1000, -990]);
    replay.say(0, "tick step 4", 4);
    let game_time = replay.game.world.game_time();
    for _ in 0..10 {
        replay.tick();
    }
    assert_eq!(replay.game.world.game_time(), game_time + 4);
    replay.game.shutdown();
}

#[test]
fn a_sprint_reports_and_leaves_the_world_frozen_again() {
    let mut replay = flat_world();
    replay.say(0, "tick freeze", 4);
    replay.say(0, "tick sprint 5", 4);
    replay.chat();
    let began = replay.game.world.game_time();
    for _ in 0..5 {
        replay.tick();
    }
    assert!(replay.chat().is_empty());
    for _ in 0..3 {
        replay.tick();
    }
    assert_eq!(replay.game.world.game_time(), began + 5);
    assert!(plain(&replay.chat()[0]).contains("Sprint completed with"));
    replay.game.shutdown();
}

#[test]
fn a_slower_rate_brings_the_next_save_closer() {
    let mut replay = flat_world();
    let first = replay.game.next_autosave;
    replay.game.set_tick_rate(100.0);
    assert_eq!(replay.game.next_autosave, first);
    replay.game.set_tick_rate(1.0);
    assert_eq!(replay.game.next_autosave, replay.game.ticks + 300);
    replay.game.shutdown();
}

/// A save during a sprint is timed for the sprint's speed.
#[test]
fn the_end_of_a_sprint_brings_the_next_save_closer() {
    for (sprint, end) in [
        ("tick sprint 2", ""),
        ("tick sprint 1d", "tick sprint stop"),
        ("tick sprint 1d", "tick freeze"),
    ] {
        let mut replay = flat_world();
        for _ in 0..crate::game::stats::SAMPLE {
            replay
                .game
                .record_tick(std::time::Duration::from_micros(100));
        }
        replay.game.next_autosave = replay.game.ticks + 1;
        replay.say(0, sprint, 4);
        replay.tick();
        assert!(replay.game.next_autosave > replay.game.ticks + 1_000_000);
        if end.is_empty() {
            replay.tick();
            replay.tick();
        } else {
            replay.say(0, end, 4);
        }
        assert!(!replay.game.pace.sprinting());
        assert_eq!(replay.game.next_autosave, replay.game.ticks + 6000, "{end}");
        replay.game.shutdown();
    }
}

/// What the mobs and the two music blocks would save.
fn stored(replay: &mut Replay) -> Vec<Compound> {
    let entities = &mut replay.game.entities;
    let slots: Vec<_> = entities.mob_slots().collect();
    let mut stored: Vec<_> = slots
        .into_iter()
        .map(|slot| entities.snapshot(slot).unwrap().into_nbt().unwrap())
        .collect();
    let world = &replay.game.world;
    for pos in [JUKEBOX, NOTE_BLOCK] {
        if let Some(block) = world.block_entity(pos) {
            stored.push(block.data.save_nbt(pos, world.game_time()));
        }
    }
    stored
}

const JUKEBOX: BlockPos = BlockPos::new(6, -60, 4);
const NOTE_BLOCK: BlockPos = BlockPos::new(4, -60, 12);

#[test]
fn an_allay_with_a_tune_on_its_way_stands_still_in_a_freeze() {
    let mut replay = flat_world();
    for command in [
        "gamerule spawn_mobs false",
        "setblock 4 -60 12 note_block",
        "setblock 6 -60 4 jukebox{RecordItem:{id:\"minecraft:music_disc_cat\",count:1}}",
        "summon allay 4.5 -59 4.5 {equipment:{mainhand:{id:\"minecraft:diamond\",count:1}}}",
        "summon item 7.5 -60 6.5 {Item:{id:\"minecraft:diamond\",count:1}}",
    ] {
        replay.say(0, command, 4);
    }
    replay.tick();
    replay.say(0, "setblock 5 -60 12 redstone_block", 4);
    for _ in 0..3 {
        replay.tick();
    }
    replay.say(0, "tick freeze", 4);
    replay.tick();
    let before = stored(&mut replay);
    let flight = before[0].compound("listener").unwrap().compound("event");
    assert!(flight.is_some(), "{before:?}");
    for _ in 0..80 {
        replay.tick();
    }
    assert_eq!(stored(&mut replay), before);
    replay.say(0, "tick step 20", 4);
    for _ in 0..20 {
        replay.tick();
    }
    let after = stored(&mut replay);
    assert_ne!(after[0].list("Pos"), before[0].list("Pos"));
    let flight = after[0]
        .compound("listener")
        .and_then(|l| l.compound("event"));
    assert!(flight.is_none(), "{after:?}");
    replay.game.shutdown();
}

#[test]
fn only_the_work_counts_as_handling_time() {
    use std::time::Duration;
    let mut replay = flat_world();
    let (send, events) = std::sync::mpsc::channel();
    let mut handling = Duration::ZERO;
    let mut next = |wait| crate::game::handle_next(&mut replay.game, &events, wait, &mut handling);
    assert!(next(Duration::from_millis(5)));
    assert_eq!(handling, Duration::ZERO);
    send.send(crate::game::Event::Leave { conn: 9 }).unwrap();
    let mut next = |wait| crate::game::handle_next(&mut replay.game, &events, wait, &mut handling);
    assert!(next(Duration::from_secs(60)));
    assert!(handling > Duration::ZERO);
    drop(send);
    assert!(!crate::game::handle_next(
        &mut replay.game,
        &events,
        Duration::from_secs(60),
        &mut handling
    ));
    replay.game.shutdown();
}

/// The draw is vanilla's, which gives every sequence the same one here.
#[test]
fn sequences_can_leave_out_the_seed_and_their_name() {
    let mut replay = flat_world();
    replay.say(0, "random reset * 7 false false", 4);
    for id in ["a:b", "z:one"] {
        replay.chat();
        replay.say(0, &format!("random value 1..100 {id}"), 4);
        assert_eq!(plain(&replay.chat()[0]), "Randomized value: 71");
    }
    replay.game.shutdown();
}
