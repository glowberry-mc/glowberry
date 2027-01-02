//! Plays back what `tools/admin-probe/world_edit.py` recorded on vanilla.
//! `GLOWBERRY_WORLD_EDIT_TRACE` names the folder with a recording of each
//! mode.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::PathBuf,
};

use glowberry_data::{EntityTypeId, packets::play::clientbound as id};
use glowberry_nbt::Tag;
use glowberry_protocol::{
    Reader,
    nbt::{Limits, read_network_slice},
};

use super::super::{
    replay::{Replay, completions, component, hex, json, trees},
    *,
};
use crate::world::{chunk::ChunkPos, packet_test::container, wait::Wait};

fn trace(mode: &str) -> Option<String> {
    let dir = PathBuf::from(std::env::var_os("GLOWBERRY_WORLD_EDIT_TRACE")?);
    let path = dir.join(mode).join(format!("{mode}.tsv"));
    Some(std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())))
}

/// What each client was told about the world, as the recording prints it.
type Seen = BTreeMap<(String, String), Vec<String>>;

fn packed(at: i64) -> [i64; 3] {
    [at >> 38, at << 52 >> 52, at << 26 >> 38]
}

fn int(r: &mut Reader<'_>) -> i32 {
    i32::from_be_bytes(r.bytes(4).unwrap().try_into().unwrap())
}

fn long(r: &mut Reader<'_>) -> i64 {
    let mut value = 0;
    for shift in (0..).step_by(7) {
        let byte = r.u8().unwrap();
        value |= i64::from(byte & 127) << shift;
        if byte < 128 {
            break;
        }
    }
    value
}

fn seen(packets: &[(String, bytes::Bytes)]) -> Seen {
    let mut seen = Seen::new();
    let mut blocks: HashMap<&str, BTreeMap<[i64; 3], i32>> = HashMap::new();
    for (name, packet) in packets {
        let mut r = Reader::new(packet);
        let kind = r.varint().unwrap();
        let blocks = blocks.entry(name).or_default();
        let mut row = |kind: &str, line: String| {
            let rows = seen.entry((name.clone(), kind.to_owned())).or_default();
            rows.push(line);
        };
        match kind {
            id::BLOCK_UPDATE => {
                let at = packed(r.i64().unwrap());
                blocks.insert(at, r.varint().unwrap());
            }
            id::SECTION_BLOCKS_UPDATE => {
                let section = r.i64().unwrap();
                let [x, z, y] = [section >> 42, section << 22 >> 42, section << 44 >> 44];
                for _ in 0..r.varint().unwrap() {
                    let entry = long(&mut r);
                    let [dx, dz, dy] = [8, 4, 0].map(|shift| entry >> shift & 15);
                    let at = [x * 16 + dx, y * 16 + dy, z * 16 + dz];
                    blocks.insert(at, (entry >> 12) as i32);
                }
            }
            id::BLOCK_ENTITY_DATA => {
                let [x, y, z] = packed(r.i64().unwrap());
                let kind = r.varint().unwrap();
                let mut rest = r.bytes(r.remaining()).unwrap();
                let shown = match rest[0] {
                    0 => serde_json::Value::Null,
                    _ => json(&read_network_slice(&mut rest, Limits::network()).unwrap()),
                };
                row("data", format!("{x} {y} {z} {kind} {}", self::shown(shown)));
            }
            id::LEVEL_EVENT => {
                let event = int(&mut r);
                let [x, y, z] = packed(r.i64().unwrap());
                let value = int(&mut r);
                row("event", format!("{event} {x} {y} {z} {value}"));
            }
            id::CHUNKS_BIOMES => {
                for line in painted(r.bytes(r.remaining()).unwrap()) {
                    row("biomes", line);
                }
            }
            id::ADD_ENTITY => {
                r.varint().unwrap();
                r.bytes(16).unwrap();
                let kind = r.varint().unwrap();
                let at = [0; 3].map(|_| r.f64().unwrap());
                row("entity", entity(kind, at));
            }
            _ => {}
        }
    }
    for (name, blocks) in blocks {
        if !blocks.is_empty() {
            let line = |([x, y, z], state): (&[i64; 3], &i32)| format!("{x},{y},{z}={state}");
            let rows = blocks.iter().map(line).collect();
            seen.insert((name.to_owned(), "blocks".into()), rows);
        }
    }
    seen
}

/// Sorts what each client saw, without what says nothing: data with no more
/// than its defaults, and how many orbs some experience came as.
fn settle(seen: &mut Seen) {
    let kind = |name| EntityTypeId::from_name(name).unwrap().0;
    let orb = kind("minecraft:experience_orb");
    for ((_, kind), rows) in seen.iter_mut() {
        rows.sort();
        match kind.as_str() {
            "data" => rows.retain(|row| !row.ends_with(" {}")),
            "entity" => {
                rows.dedup_by(|a, b| a == b && a.starts_with(&format!("{orb} ")));
            }
            _ => {}
        }
    }
    seen.retain(|_, rows| !rows.is_empty());
}

/// The biomes a packet gives each section of its chunks. How many bits they
/// take can differ: vanilla keeps room for ones that have gone.
fn painted(body: &[u8]) -> Vec<String> {
    let mut r = Reader::new(body);
    let mut rows = Vec::new();
    for _ in 0..r.varint().unwrap() {
        let [z, x] = [0; 2].map(|_| int(&mut r));
        let len = r.varint().unwrap() as usize;
        let mut data = r.bytes(len).unwrap();
        for section in 0.. {
            if data.is_empty() {
                break;
            }
            let (_, ids) = container(&mut data);
            let mut runs: Vec<(u32, usize)> = Vec::new();
            for id in ids {
                match runs.last_mut() {
                    Some((last, count)) if *last == id => *count += 1,
                    _ => runs.push((id, 1)),
                }
            }
            rows.push(format!("{x} {z} {section} {runs:?}"));
        }
    }
    rows
}

/// Where a dropped item or orb lands in its block is a matter of luck.
fn entity(kind: i32, at: [f64; 3]) -> String {
    let named = |name| EntityTypeId::from_name(name).is_some_and(|id| i32::from(id.0) == kind);
    if named("minecraft:item") || named("minecraft:experience_orb") {
        let [x, y, z] = at.map(f64::floor);
        return format!("{kind} {x} {y} {z}");
    }
    let [x, y, z] = at;
    format!("{kind} {x:.4} {y:.4} {z:.4}")
}

/// Block entity data without what the two servers write differently for the
/// same thing: defaults, plain text and sign text the filter left alone.
fn shown(value: serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    const DEFAULTS: [(&str, i64); 10] = [
        ("Delay", 20),
        ("MaxNearbyEntities", 6),
        ("MaxSpawnDelay", 800),
        ("MinSpawnDelay", 200),
        ("RequiredPlayerRange", 16),
        ("SpawnCount", 4),
        ("SpawnRange", 4),
        ("placement_priority", 0),
        ("selection_priority", 0),
        ("strict", 0),
    ];
    match value {
        Value::Object(fields) if fields.len() == 1 && fields.contains_key("text") => {
            fields["text"].clone()
        }
        Value::Object(fields) => {
            let fields = fields.into_iter();
            let fields = fields.filter(|(key, value)| {
                key != "filtered_messages" && !DEFAULTS.iter().any(|(k, v)| k == key && value == v)
            });
            Value::Object(fields.map(|(key, value)| (key, shown(value))).collect())
        }
        Value::Array(values) => Value::Array(values.into_iter().map(shown).collect()),
        value => value,
    }
}

/// What `/data get` printed, in any order, and without the fields vanilla
/// drops or picks at random.
fn printed(reply: &Tag) -> Option<serde_json::Value> {
    let with = reply.as_compound()?.list("with")?;
    let text = plain(with.get(with.len().checked_sub(1)?)?);
    let mut tag = snbt::parse(&mut arguments::Cursor::new(&text, 0)).ok()?;
    if let Tag::Compound(data) = &mut tag {
        for key in ["foo", "UUID", "components", "keepPacked"] {
            data.remove(key);
        }
    }
    Some(shown(json(&tag)))
}

/// One `saw` row, after the client's name.
fn told(row: &[&str]) -> Vec<String> {
    match row {
        ["blocks", blocks] => blocks.split(' ').map(str::to_owned).collect(),
        ["data", at @ .., shown] => {
            let shown = self::shown(serde_json::from_str(shown).unwrap());
            vec![format!("{} {shown}", at.join(" "))]
        }
        ["entity", kind, x, y, z] => {
            let at = [x, y, z].map(|n| n.parse().unwrap());
            vec![entity(kind.parse().unwrap(), at)]
        }
        ["biomes", body] => painted(&hex(body)),
        [_, rest @ ..] => vec![rest.join(" ")],
        [] => unreachable!("an empty row"),
    }
}

/// Waits for a corner to corner load and for every client to have it all.
pub(super) fn load(replay: &mut Replay, dimension: Dimension, corners: [i32; 4]) {
    let [x1, z1, x2, z2] = corners.map(|n| n >> 4);
    let mut wait = Wait::new("the area");
    loop {
        replay.tick();
        let mut players = replay.game.players.iter();
        let clients = players.all(|player| player.chunks.pending.is_empty());
        replay.game.enter(dimension);
        let world = &mut replay.game.world;
        // The two rings round them are there in the recording too.
        let loaded = (x1 - 2..=x2 + 2)
            .all(|x| (z1 - 2..=z2 + 2).all(|z| world.chunk(ChunkPos { x, z }).is_some()));
        replay.game.enter(Dimension::Overworld);
        if loaded && clients {
            break;
        }
        wait.on_world(&replay.game.world);
    }
    for _ in 0..20 {
        replay.tick();
    }
    replay.seen = Some(Vec::new());
}

/// What a reply and what clients see of it depend on besides the command.
#[derive(Clone, Copy, PartialEq)]
enum Chance {
    /// Nothing: every block has to match.
    None,
    Well,
    Chest,
    /// The whole layout is in view. Loot and item drops vary.
    Blocks,
    /// Blocks, data and entities come from the level's own random.
    Draws,
    /// So does whether it works at all.
    Fails,
}

/// The feature plots start on bare grass. The second placement can replace
/// the first, so compare what the client now sees, including unchanged cells.
type Layout = BTreeMap<[i32; 3], u16>;

fn updates(seen: &mut Seen) -> Layout {
    seen.remove(&("Alice".into(), "blocks".into()))
        .unwrap_or_default()
        .iter()
        .map(|row| {
            let (at, state) = row.split_once('=').unwrap();
            let mut coords = at.split(',');
            let pos = std::array::from_fn(|_| coords.next().unwrap().parse().unwrap());
            (pos, state.parse().unwrap())
        })
        .collect()
}

/// Each of the two layers under the water has one independently chosen
/// brushable block. Restore its substrate for an exact comparison of the well.
fn well(mut blocks: Layout, [cx, y, cz]: [i32; 3]) -> Layout {
    use glowberry_data::block;
    for (depth, base) in [(1, block::SAND), (2, block::SANDSTONE)] {
        let mut found = 0;
        for (&[x, h, z], state) in &mut blocks {
            if h == y - depth && *state == block::SUSPICIOUS_SAND.0 {
                assert!((x - cx).abs() + (z - cz).abs() <= 1, "sand at {x} {h} {z}");
                *state = base.0;
                found += 1;
            }
        }
        assert_eq!(found, 1, "brushable blocks at depth {depth}");
    }
    assert!(!blocks.values().any(|&id| id == block::SUSPICIOUS_SAND.0));
    blocks
}

/// Only the automatic spawn chest stays a block inside the chunk, as its
/// neighbours may be unloaded. The command holds them and can use every column.
fn chest(previous: &mut Layout, changes: Layout, [cx, _, cz]: [i32; 3]) {
    use glowberry_data::block;
    let centres: Vec<_> = changes
        .iter()
        .filter_map(|(&pos, &id)| (id == block::CHEST.0).then_some(pos))
        .collect();
    let &[[x, y, z]] = centres.as_slice() else {
        panic!("expected one chest: {changes:?}")
    };
    assert_eq!([x >> 4, z >> 4], [cx >> 4, cz >> 4]);
    let mut height = -60;
    while previous.get(&[x, height, z]) == Some(&block::CHEST.0) {
        height += 1;
    }
    assert_eq!(y, height);
    let mut expected = previous.clone();
    expected.insert([x, y, z], block::CHEST.0);
    if y == -60 {
        for (dx, dz) in [(0, 1), (0, -1), (1, 0), (-1, 0)] {
            expected.insert([x + dx, y, z + dz], block::TORCH.0);
        }
    }
    previous.extend(changes);
    assert_eq!(*previous, expected);
}

fn open(settings: &str) -> Replay {
    let mut replay = Replay::open(tempfile::tempdir().unwrap(), settings);
    let properties: serde_json::Value = serde_json::from_str(settings).unwrap();
    // The server holds chunks beyond the ones the client asks to see.
    let config = &replay.game.shared.config;
    replay.view = serde_json::from_value(properties["view-distance"].clone()).unwrap();
    config.view_distance.set(replay.view);
    config
        .simulation_distance
        .set(serde_json::from_value(properties["simulation-distance"].clone()).unwrap());
    replay
}

#[test]
fn world_edit_replay_respects_the_recorded_chunk_border() {
    let mut replay = open(
        r#"{"level-type":"minecraft:flat","generate-structures":"false","view-distance":5,"simulation-distance":5}"#,
    );
    replay.join("Alice");
    replay.run("tick freeze");
    replay.run("tp Alice 0.5 -60 0.5");
    replay.tick();
    replay.game.world.wait_for_chunks();
    assert_eq!(replay.value("setblock 127 -60 4 stone").1, ["1", "1"]);
    assert_eq!(replay.value("setblock 128 -60 4 stone").1, ["0", "0"]);
}

/// Glowberry digs this well two layers deeper than vanilla, through the bedrock.
const DEEP_WELL: &str = "place jigsaw village/plains/town_centers bottom 1 127 -60 127";

/// Takes out what a client saw of the two layers under that well.
fn under_the_well(seen: &mut Seen) -> Vec<String> {
    let Some(rows) = seen.get_mut(&("Alice".into(), "blocks".into())) else {
        return Vec::new();
    };
    let under = |row: &mut String| {
        let mut at = row.split([',', '=']).map(|n| n.parse::<i32>().unwrap());
        let [x, y, z] = std::array::from_fn(|_| at.next().unwrap());
        (131..=134).contains(&x) && (-64..=-63).contains(&y) && (126..=129).contains(&z)
    };
    rows.extract_if(.., under).collect()
}

/// Checks everything but the blocks under the deep well, and gives those back,
/// ours then vanilla's, for a test of their own.
fn replay(mode: &str, chance: impl Fn(&str) -> Chance) -> Option<[Vec<String>; 2]> {
    let trace = trace(mode)?;
    let mut under = None;
    let rows: Vec<Vec<&str>> = trace.lines().map(|row| row.split('\t').collect()).collect();
    let mut rows = rows.iter().peekable();
    let start = rows.next().unwrap();
    let mut replay = open(start[1]);
    let (mut wrong, mut compared) = (Vec::new(), 0);
    let mut settled = true;
    // The blocks vanilla told each client of since the world was last reset.
    let mut known: BTreeSet<(String, String)> = BTreeSet::new();
    let mut layouts = [Layout::new(), Layout::new()];
    let mut last_well = None;
    while let Some(row) = rows.next() {
        match row[0] {
            "join" => {
                replay.join(row[1]);
                if row[1] == "Alice" {
                    for line in [
                        "tick freeze",
                        "gamerule mob_drops false",
                        "gamerule spawn_mobs false",
                        "difficulty easy",
                    ] {
                        replay.run(line);
                    }
                }
            }
            "do" => {
                replay.run(row[1]);
                known.clear();
                layouts.iter_mut().for_each(Layout::clear);
                settled = false;
            }
            "loaded" => {
                let dimension = Dimension::from_id(&format!("minecraft:{}", row[1])).unwrap();
                let corners = [2, 3, 4, 5].map(|n| row[n].parse().unwrap());
                load(&mut replay, dimension, corners);
            }
            // The probe asks until chunks are in.
            "test" if row[1].starts_with("in ") => {}
            "test" => {
                let got = replay.test(row[1]);
                compared += 1;
                if got != (row[2] == "True") {
                    wrong.push(format!("{}: ours {got}", row[1]));
                }
            }
            "command" => {
                if !std::mem::replace(&mut settled, true) {
                    replay.tick();
                }
                replay.chat();
                replay.seen = Some(Vec::new());
                let (replies, got) = replay.value(row[1]);
                replay.tick();
                replay.chat();
                let mut ours = seen(&replay.seen.replace(Vec::new()).unwrap());
                settle(&mut ours);
                let mut expected = Vec::new();
                while let Some(reply) = rows.next_if(|row| row[0] == "reply") {
                    expected.extend(component(&hex(reply[1])));
                }
                let outcome = rows.next_if(|row| row[0] == "outcome").unwrap();
                let mut theirs = Seen::new();
                while let Some(row) = rows.next_if(|row| row[0] == "saw") {
                    let kind = (row[1].to_owned(), row[2].to_owned());
                    theirs.entry(kind).or_default().extend(told(&row[2..]));
                }
                settle(&mut theirs);
                // The wide strip fits the block limit but exceeds our cap on
                // chunks held at once. Check both the refusal and the untouched
                // midpoint after the probe loads it.
                if mode == "wide" && !row[1].starts_with("execute if loaded") {
                    assert_eq!(outcome[1], "1");
                    assert_eq!(got[0], "0");
                    if row[1].starts_with("fill ") {
                        assert_eq!(super::super::replay::plain(&replies[0]), super::TOO_FAR);
                        assert!(ours.is_empty());
                    }
                    compared += 1;
                    continue;
                }
                // Neither what Glowberry says it can't place yet nor a world
                // that isn't open here has anything to compare.
                let refused = replies
                    .iter()
                    .any(|reply| json(reply).to_string().contains("Glowberry can't place"));
                // A chunk stays a while after a command that loaded it.
                let lingers = row[1].starts_with("execute if loaded");
                if refused || lingers {
                    continue;
                }
                compared += 1;
                if chance(row[1]) == Chance::Fails {
                    continue;
                }
                if got != outcome[1..3] {
                    wrong.push(format!("{}: {got:?}, not {:?}", row[1], &outcome[1..3]));
                }
                let data = |tags: &[Tag]| tags.iter().map(printed).collect::<Option<Vec<_>>>();
                let same = row[1].contains("data get") && {
                    let ours = data(&replies);
                    ours.is_some() && ours == data(&expected)
                };
                if replies != expected && !same {
                    let [replies, expected] = [&replies, &expected]
                        .map(|tags| tags.iter().map(|t| json(t).to_string()).collect::<String>());
                    wrong.push(format!("{}: said {replies}, not {expected}", row[1]));
                }
                let feature = chance(row[1]);
                if matches!(feature, Chance::Well | Chance::Chest) {
                    let mut coords = row[1].split_whitespace().skip(3);
                    let at = std::array::from_fn(|_| coords.next().unwrap().parse().unwrap());
                    if feature == Chance::Well && last_well.replace(at) != Some(at) {
                        layouts.iter_mut().for_each(Layout::clear);
                    }
                    for (layout, seen) in layouts.iter_mut().zip([&mut ours, &mut theirs]) {
                        if feature == Chance::Well {
                            layout.extend(updates(seen));
                        } else {
                            chest(layout, updates(seen), at);
                        }
                    }
                    if feature == Chance::Well {
                        assert_eq!(
                            well(layouts[0].clone(), at),
                            well(layouts[1].clone(), at),
                            "{}",
                            row[1]
                        );
                    }
                }
                if feature == Chance::Blocks {
                    for seen in [&mut ours, &mut theirs] {
                        seen.retain(|(_, kind), _| kind == "blocks");
                    }
                    if ours != theirs {
                        wrong.push(format!("{}: different trial chamber blocks", row[1]));
                    }
                    continue;
                }
                if feature == Chance::Draws {
                    let blocks = |seen: &Seen| seen.keys().any(|(_, kind)| kind == "blocks");
                    if blocks(&ours) != blocks(&theirs) {
                        wrong.push(format!("{}: ours changed {}", row[1], blocks(&ours)));
                    }
                    continue;
                }
                if row[1] == DEEP_WELL {
                    under = Some([&mut ours, &mut theirs].map(under_the_well));
                }
                let kinds: BTreeSet<_> = ours.keys().chain(theirs.keys()).collect();
                for kind in kinds {
                    // Now and then a ruin's drowned rides a nautilus, or a
                    // second bonus chest replaces the first and spills it.
                    let varies = feature == Chance::Chest || row[1].contains("ocean_ruin");
                    if kind.1 == "entity" && varies {
                        continue;
                    }
                    let none = Vec::new();
                    let [ours, theirs] =
                        [&ours, &theirs].map(|seen| seen.get(kind).unwrap_or(&none));
                    // A viewer only hears about the chunks it was sent.
                    let mut players = replay.game.players.iter();
                    let view = players.find(|player| player.name == kind.0).unwrap().view;
                    let near = |row: &&String| {
                        let mut at = row.split([',', ' ', '=']).map(|n| n.parse::<i32>());
                        let (Some(Ok(x)), Some(Ok(y)), Some(Ok(z))) =
                            (at.next(), at.next(), at.next())
                        else {
                            return true;
                        };
                        view.sends(match kind.1.as_str() {
                            "blocks" | "data" => ChunkPos {
                                x: x >> 4,
                                z: z >> 4,
                            },
                            "biomes" => ChunkPos { x, z: y },
                            _ => return true,
                        })
                    };
                    // It also tells them again of blocks it changed and changed
                    // back, which Glowberry only does for some.
                    let news = |row: &&String| {
                        ours.contains(row) || !known.contains(&(kind.0.clone(), (*row).clone()))
                    };
                    let theirs: &Vec<_> =
                        &theirs.iter().filter(near).filter(news).cloned().collect();
                    let cell = |row: &str| row.split('=').next().unwrap_or_default().to_owned();
                    if kind.1 == "blocks" {
                        let cells: BTreeSet<_> = theirs.iter().map(|row| cell(row)).collect();
                        known.retain(|(name, row)| *name != kind.0 || !cells.contains(&cell(row)));
                        known.extend(theirs.iter().map(|row| (kind.0.clone(), row.clone())));
                    }
                    if ours == theirs {
                        continue;
                    }
                    let only = |a: &[String], b: &[String]| {
                        let left: Vec<_> = a.iter().filter(|line| !b.contains(line)).collect();
                        let shown: Vec<_> = left.iter().take(4).collect();
                        format!("{} of {} {shown:.200?}", left.len(), a.len())
                    };
                    wrong.push(format!(
                        "{}: {} {}: ours {}, vanilla {}",
                        row[1],
                        kind.0,
                        kind.1,
                        only(ours, theirs),
                        only(theirs, ours)
                    ));
                }
            }
            "leave" | "keys" | "saved" => {}
            other => panic!("{other}"),
        }
    }
    if compared == 0 {
        crate::checks::incomplete_recording("nothing was recorded");
    }
    assert!(
        wrong.is_empty(),
        "{} differences in {compared}\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    under
}

#[test]
fn jigsaw_wells_stop_above_the_bedrock() {
    if trace("jigsaw").is_some() {
        let [ours, theirs] = replay("jigsaw", unseeded).expect("the well wasn't recorded");
        assert_eq!(ours, theirs);
    }
}

macro_rules! replays {
    ($($name:ident $mode:literal $(by $chance:path)?,)*) => {$(
        #[test]
        fn $name() {
            let chance: &[fn(&str) -> Chance] = &[$($chance)?];
            replay($mode, |command| chance.first().map_or(Chance::None, |f| f(command)));
        }
    )*};
}

/// Integrity without a seed picks one, and so do pools below the first.
fn unseeded(command: &str) -> Chance {
    let drawn = ["0.5 0", "0.5", "bottom 3 24 -60 24", "building_entrance 1"];
    match drawn.iter().any(|end| command.ends_with(end)) {
        true => Chance::Draws,
        false => Chance::None,
    }
}

/// Features that come out differently every time.
fn grown(command: &str) -> Chance {
    let name = command.split(' ').nth(2).unwrap_or_default();
    match name {
        "desert_well" => Chance::Well,
        "bonus_chest" => Chance::Chest,
        "bamboo_no_podzol" | "oak" | "acacia" | "basalt_pillar" | "weeping_vines" | "fancy_oak"
        | "cherry" | "huge_red_mushroom" | "sulfur_spring" | "glowstone_extra" => Chance::Draws,
        // Vanilla only says something changed where the last one left room.
        "end_island"
        | "trees_plains"
        | "fallen_oak_tree"
        | "flower_plain"
        | "iceberg_packed"
        | "mangrove"
        | "warm_ocean_vegetation"
        | "forest_rock"
        | "disk_sand"
        | "sculk_patch_deep_dark"
        | "seagrass_short"
        | "patch_fire" => Chance::Fails,
        _ => Chance::None,
    }
}

/// Structures that nothing wears or decorates come out the same each time.
fn worn(command: &str) -> Chance {
    const PLAIN: [&str; 13] = [
        "abandoned_camp_snowy_taiga",
        "abandoned_camp_windswept_forest",
        "abandoned_camp_sparse_jungle",
        "abandoned_camp_wooded_badlands",
        "abandoned_camp_meadow",
        "abandoned_camp_swamp",
        "ocean_ruin_warm",
        "ocean_ruin_cold",
        "swamp_hut",
        "pillager_outpost",
        "shipwreck",
        "nether_fossil",
        "ruined_portal_desert",
    ];
    let name = command.split(' ').nth(2).unwrap_or_default();
    if name == "trial_chambers" {
        return Chance::Blocks;
    }
    match command.starts_with("place structure") && !PLAIN.contains(&name) {
        true => Chance::Draws,
        false => Chance::None,
    }
}

replays! {
    setblock "setblock",
    fill "fill",
    clone "clone",
    dimensions "dimensions",
    biomes "biomes",
    gaps "gaps",
    wide "wide",
    overhangs "overhangs" by worn,
    template "template" by unseeded,
    jigsaw "jigsaw" by unseeded,
    features_first "features-0" by grown,
    features_second "features-1" by grown,
    structures_first "structures-0" by worn,
    structures_second "structures-1" by worn,
    structures_third "structures-2" by worn,
    structures_fourth "structures-3" by worn,
}

#[test]
fn completions_match() {
    if let Some(trace) = trace("complete") {
        completions(&trace);
    }
}

#[test]
fn trees_match() {
    let Some(dir) = std::env::var_os("GLOWBERRY_WORLD_EDIT_TRACE") else {
        return;
    };
    let register = |name: &str| -> Option<fn(&mut Dispatcher)> {
        Some(match name {
            "setblock" | "fill" | "clone" => super::register,
            "fillbiome" => biomes::register,
            "place" => place::register,
            _ => return None,
        })
    };
    assert_eq!(trees(&PathBuf::from(dir), register), 25);
}
