//! Plays back what `tools/datapack-probe/functions.py` recorded on vanilla.
//! `GLOWBERRY_FUNCTION_TRACE` names the folder with a recording of each mode.

use std::path::{Path, PathBuf};

use glowberry_nbt::Tag;

use super::super::{
    replay::{Replay, hex, json, plain},
    *,
};

fn traces() -> Option<PathBuf> {
    std::env::var_os("GLOWBERRY_FUNCTION_TRACE").map(PathBuf::from)
}

fn copy(from: &Path, to: &Path) {
    if from.is_file() {
        std::fs::copy(from, to).unwrap();
        return;
    }
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        copy(&entry.path(), &to.join(entry.file_name()));
    }
}

/// A chat line without what depends on when the recording was made.
fn timeless(tag: &Tag) -> String {
    let line = plain(tag);
    let mut last = "";
    let words = line
        .split(' ')
        .map(|word| match std::mem::replace(&mut last, word) {
            "gametime" => "time",
            _ if word.starts_with("day=") => "day",
            "value" if word.starts_with('-') => "time",
            _ => word,
        });
    words.collect::<Vec<_>>().join(" ")
}

/// Broken SNBT, which is refused at the same place in other words.
const REWORDED: [&str; 4] = [
    "function t:number {v:run function t:five}",
    "function t:show {v:1",
    "function t:show v",
    "function t:command {v:\"tellraw @a \"ok\"\"}",
];

/// Differences that aren't in functions.
fn known(command: &str) -> bool {
    // Content images are shared by every test, so no pack can add to them.
    command.starts_with("advancement grant")
        // An untouched barrel has no `Items` here and an empty list in
        // vanilla. Either is refused.
        || command.ends_with("block 3 -60 7 Items")
        // How many it drops depends on which commands shared a tick.
        || command == "schedule clear t:late"
        || REWORDED.contains(&command)
}

fn cells(row: &str) -> Vec<&str> {
    row.split('\t').collect()
}

fn replay(mode: &str) {
    let Some(dir) = traces() else {
        return;
    };
    let dir = dir.join(mode);
    let trace = std::fs::read_to_string(dir.join(format!("{mode}.tsv"))).unwrap();
    let mut rows = trace.lines().map(cells).peekable();
    // Kept between two servers on the same world.
    let mut world = None;
    let mut open: Option<Replay> = None;
    let mut completions = 0;
    let mut signs = 0;
    let mut failures = Vec::new();
    let mut check = |what: String, ours: String, theirs: String| {
        if ours != theirs {
            failures.push(format!("{what}\n   ours: {ours}\n theirs: {theirs}"));
        }
    };
    while let Some(row) = rows.next() {
        let mut spoken = |kind: &str| {
            let mut lines = Vec::new();
            while let Some(row) = rows.next_if(|row| row[0] == kind) {
                let mut body = &hex(row[1])[..];
                let limits = glowberry_protocol::nbt::Limits::network();
                let tag = glowberry_protocol::nbt::read_network_slice(&mut body, limits).unwrap();
                lines.push(timeless(&tag));
            }
            lines.join(" | ")
        };
        let ours = |lines: Vec<Tag>| lines.iter().map(timeless).collect::<Vec<_>>().join(" | ");
        match row[0] {
            "log" | "level" | "tick" => continue,
            "world" => {
                let new = tempfile::tempdir().unwrap();
                copy(
                    &dir.join("packs").join(row[1]),
                    &new.path().join("datapacks"),
                );
                world = Some(new);
                continue;
            }
            "start" => {
                if let Some(last) = open.take() {
                    last.game.shutdown();
                }
                open = Some(Replay::open(world.take().unwrap(), row[1]));
                continue;
            }
            _ => {}
        }
        let replay = open.as_mut().unwrap();
        match row[0] {
            "join" => {
                replay.tick();
                replay.join(row[1]);
                replay.arrive();
                replay.chat();
            }
            "do" => {
                replay.run(row[1]);
                if row[1].starts_with("tp ") {
                    replay.arrive();
                }
            }
            "command" => {
                let said = replay.run(row[1]);
                let expected = spoken("reply");
                if known(row[1]) {
                    continue;
                }
                check(row[1].into(), ours(said), expected);
            }
            "value" => {
                let (said, outcome) = replay.value(row[1]);
                let replies = spoken("reply");
                let expected = rows.next().unwrap();
                assert_eq!(expected[0], "outcome");
                if known(row[1]) {
                    continue;
                }
                check(format!("value {}", row[1]), ours(said), replies);
                // A schedule's result is the time it runs.
                let from = usize::from(!row[1].starts_with("schedule function"));
                check(
                    format!("outcome of {}", row[1]),
                    outcome[..=from].join(","),
                    expected[1..=1 + from].join(","),
                );
            }
            "storage" => {
                let data = super::super::probe_tag(row[2]);
                replay.game.world.store_command_data(row[1], data);
            }
            "listen" | "wait" => {
                replay.wait(row[1].parse().unwrap());
                if row[0] == "listen" {
                    check("listening".into(), ours(replay.chat()), spoken("heard"));
                }
            }
            "at" => {
                // The packs' advancements aren't loaded in tests, `/tp` leaves
                // mobs where they are and one without AI still falls.
                if !matches!(
                    (row[1], row[2]),
                    ("reward", _) | ("moved", "Rotation") | ("sign", "Pos")
                ) {
                    let found = replay.field("entity @e[tag=where,limit=1]", row[2]);
                    check(format!("{} {}", row[1], row[2]), found, row[3].into());
                }
            }
            "complete" => {
                completions += 1;
                let line = format!("/{}", row[1]);
                complete(&mut replay.game, 0, completions, &line);
                check(
                    format!("complete {:?}", row[1]),
                    replay.suggestions(),
                    row[2].into(),
                );
            }
            "console" => console(&mut replay.game, row[1]),
            "rcon" => {
                let answer = remote::answer(&mut replay.game, row[1]);
                let expected = rows.next().unwrap();
                let expected: String = serde_json::from_str(expected[1]).unwrap();
                let time = |text: &str| text.split(" at gametime").next().unwrap().to_owned();
                check(format!("rcon {}", row[1]), time(&answer), time(&expected));
            }
            "sign" => {
                let pos = glowberry_protocol::packets::block::BlockPos::new(2 * signs, -60, 2);
                signs += 1;
                sign_command(&mut replay.game, 0, pos, row[1]);
            }
            "file" => {
                let last = open.take().unwrap();
                last.game.shutdown();
                let path = last.dir.path().join(row[1]);
                let saved = glowberry_anvil::world_state::read_saved_data(&path);
                let (data, _) = saved.unwrap().unwrap();
                let expected: serde_json::Value = serde_json::from_str(row[3]).unwrap();
                check(
                    row[1].into(),
                    events(json(&Tag::compound(data))),
                    events(expected["data"].clone()),
                );
                let gone = "datapacks/ticks/data/t/function/gone.mcfunction";
                std::fs::remove_file(last.dir.path().join(gone)).unwrap();
                world = Some(last.dir);
            }
            // There is no `/reload` yet.
            "reload" => break,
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

/// The saved schedule, with times counted from the first.
fn events(mut data: serde_json::Value) -> String {
    let first = data["events"][0]["trigger_time"].as_i64().unwrap();
    for event in data["events"].as_array_mut().unwrap() {
        let time = event["trigger_time"].as_i64().unwrap() - first;
        event["trigger_time"] = time.into();
    }
    data.to_string()
}

macro_rules! modes {
    ($($test:ident: $mode:literal,)*) => {$(
        #[test]
        fn $test() {
            replay($mode);
        }
    )*};
}

modes! {
    functions_run_as_vanilla: "run",
    macros_match_vanilla: "macros",
    command_limits_match_vanilla: "limits",
    recursion_stops_where_vanilla_does: "depth",
    fork_limits_match_vanilla: "forks",
    functions_tick_when_vanillas_do: "ticks",
    functions_load_as_vanilla: "loading",
    functions_heed_their_permission_level: "levels",
    high_permission_levels_match_vanilla: "high_levels",
    a_negative_permission_level_is_zero: "bad_levels",
    contexts_match_vanilla: "contexts",
}

/// The trees sent at each permission level.
#[test]
fn trees_match_vanilla() {
    let Some(dir) = traces() else {
        return;
    };
    let trace = std::fs::read_to_string(dir.join("trees/vanilla.tsv")).unwrap();
    let trees = trace.lines().filter_map(|row| row.strip_prefix("tree\t"));
    let mut compared = 0;
    for row in trees {
        let [level, name, expected] = cells(row)[..] else {
            panic!("{row}");
        };
        let mut only = Dispatcher::new();
        super::register(&mut only);
        let kept = only.nodes[ROOT].children.iter().copied();
        let kept = kept
            .filter(
                |&node| matches!(&only.nodes[node].kind, NodeKind::Literal(found) if found == name),
            )
            .collect();
        only.nodes[ROOT].children = kept;
        let nodes = only.visible_nodes(level.parse().unwrap());
        let tree = encode(&DeclareCommands {
            nodes: &nodes,
            root: 0,
        });
        let expected = hex(expected);
        if name == "return" && nodes.len() > 1 {
            // `run` leads to every command, which vanilla's tree lists after
            // these nodes.
            let own = &tree[2..tree.len() - 6];
            assert!(expected[2..].starts_with(own), "{name} at {level}");
        } else {
            assert_eq!(tree[1..], expected, "{name} at {level}");
        }
        compared += 1;
    }
    assert_eq!(compared, 15);
}

/// Even from a command that moves or kills whoever ran it.
#[test]
fn commands_in_a_function_say_nothing() {
    let (dir, game) = world(&[(
        "data/t/function/quiet.mcfunction",
        "advancement grant @a everything\ntp @a 0 -60 0\nkill @a",
    )]);
    game.shutdown();
    let mut replay = Replay::open(dir, "minecraft:flat");
    replay.join("Alice");
    replay.arrive();
    let said = replay.run("execute in the_nether run function t:quiet");
    let said: Vec<_> = said.iter().map(plain).collect();
    assert_eq!(said[0], "Running function t:quiet");
    assert!(
        !said.iter().any(|line| line.contains("Teleported")
            || line.contains("Granted")
            || line.contains("Killed")),
        "{said:?}"
    );
    replay.game.shutdown();
}

#[test]
fn the_same_schedule_twice_in_a_tick_is_one() {
    let (_dir, mut game) = world(&[
        (
            "data/t/function/main.mcfunction",
            "schedule function t:late 5t\nschedule function t:late 5t append\n\
             schedule function t:late 9t append\n\
             execute store result score dropped o run schedule clear t:late",
        ),
        ("data/t/function/late.mcfunction", ""),
    ]);
    console(&mut game, "function t:main");
    assert_eq!(score(&game, "dropped"), Some(2));
    game.shutdown();
}

const TICKS: &str = "scoreboard players add ticks o 1";

/// A flat world whose only pack holds these files.
fn world(files: &[(&str, &str)]) -> (tempfile::TempDir, Game) {
    let dir = tempfile::tempdir().unwrap();
    let pack = dir.path().join("datapacks/test");
    let major = glowberry_data::DATA_PACK_VERSION.0;
    let meta =
        format!(r#"{{"pack":{{"description":"","min_format":{major},"max_format":{major}}}}}"#);
    for (path, text) in files.iter().chain(&[("pack.mcmeta", meta.as_str())]) {
        let path = pack.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let mut game = crate::game::entity_chunks::tests::open_game(dir.path());
    console(&mut game, "scoreboard objectives add o dummy");
    (dir, game)
}

fn score(game: &Game, name: &str) -> Option<i32> {
    let board = game.world.board();
    let objective = board.objective("o").unwrap();
    board.score(name, objective).map(|score| score.value)
}

#[test]
fn a_world_without_functions_keeps_nothing() {
    let (_dir, mut game) = world(&[]);
    assert!(game.functions.library.is_none());
    console(&mut game, "function t:missing");
    game.tick();
    assert!(game.functions.library.is_none());
    game.shutdown();
}

#[test]
fn functions_nest_return_and_fill_macros() {
    let (_dir, mut game) = world(&[
        (
            "data/t/function/add.mcfunction",
            "$scoreboard players add $(name) o $(by)\nreturn 2",
        ),
        (
            "data/t/function/main.mcfunction",
            "function t:add {name:a,by:1}\n\
             execute store result score got o run function t:add {name:a,by:4}\n\
             execute if function t:void run scoreboard players set wrong o 1\n\
             execute unless function t:void run scoreboard players set right o 1\n\
             return run function #t:sum\n\
             scoreboard players set wrong o 1",
        ),
        ("data/t/function/void.mcfunction", "# nothing"),
        ("data/t/function/three.mcfunction", "return 3"),
        ("data/t/function/four.mcfunction", "return 4"),
        (
            "data/t/tags/function/sum.json",
            r#"{"values":["t:void","t:three","t:four"]}"#,
        ),
    ]);
    console(
        &mut game,
        "execute store result score all o run function t:main",
    );
    let scores = ["a", "got", "right", "wrong", "all"].map(|name| score(&game, name));
    // `return run` takes the first function that returns.
    assert_eq!(scores, [Some(5), Some(2), Some(1), None, Some(3)]);
    console(
        &mut game,
        "execute store result score all o run function #t:sum",
    );
    assert_eq!(score(&game, "all"), Some(7));
    game.shutdown();
}

#[test]
fn endless_recursion_stops_at_the_game_rule() {
    let (_dir, mut game) = world(&[(
        "data/t/function/round.mcfunction",
        "scoreboard players add n o 1\nexecute if function t:round run say never\nsay after",
    )]);
    console(&mut game, "function t:round");
    // As vanilla: a count and a call each time round.
    assert_eq!(score(&game, "n"), Some(32768));
    game.shutdown();
}

#[test]
fn a_function_waits_for_a_slow_command_and_keeps_its_order() {
    let (_dir, mut game) = world(&[(
        "data/t/function/find.mcfunction",
        "execute store result score found o run locate poi minecraft:lodestone\n\
         scoreboard players operation after o = found o\n\
         return 5",
    )]);
    console(
        &mut game,
        "execute store result score all o run function t:find",
    );
    assert_eq!(score(&game, "after"), None);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !game.later.is_empty() {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(1));
        game.tick();
    }
    assert_eq!(
        ["found", "after", "all"].map(|name| score(&game, name)),
        [Some(0), Some(0), Some(5)]
    );
    game.shutdown();
}

#[test]
fn tags_tick_and_a_schedule_survives_a_restart() {
    let (dir, mut game) = world(&[
        (
            "data/minecraft/tags/function/tick.json",
            r#"{"values":["t:tick"]}"#,
        ),
        ("data/t/function/tick.mcfunction", TICKS),
        (
            "data/t/function/late.mcfunction",
            "scoreboard players set late o 1",
        ),
    ]);
    game.tick();
    game.tick();
    assert_eq!(score(&game, "ticks"), Some(2));
    console(&mut game, "schedule function t:late 3t");
    game.tick();
    game.shutdown();
    let mut game = crate::game::entity_chunks::tests::open_game(dir.path());
    game.tick();
    assert_eq!(score(&game, "late"), None);
    game.tick();
    assert_eq!(score(&game, "late"), Some(1));
    game.shutdown();
}

/// Text once, and eight bytes a line.
#[test]
fn a_big_pack_stays_small() {
    let files: Vec<_> = (0..1000)
        .map(|n| crate::packs::FunctionFile {
            id: format!("t:folder/function_{n:04}"),
            pack: "file/big".into(),
            bytes: (0..20)
                .map(|line| format!("execute as @e[tag=t{n}] at @s if block ~ ~-1 ~ stone run scoreboard players add s{line} o {n}\n"))
                .collect::<String>()
                .into_bytes(),
        })
        .collect();
    let text: usize = files
        .iter()
        .map(|file| file.id.len() + file.bytes.len())
        .sum();
    let files = crate::packs::FunctionFiles {
        functions: files,
        tags: Vec::new(),
    };
    let commands = Commands::load(|_| true);
    let began = std::time::Instant::now();
    let library = super::Library::load(&files, &commands.dispatcher, 2).unwrap();
    println!(
        "{} bytes of heap for {text} of text, {:?}",
        library.heap(),
        began.elapsed()
    );
    assert!(library.heap() <= text + 20_000 * 8 + 1000 * 24);
}
