//! Plays back what `tools/datapack-probe/functions.py` recorded on vanilla.
//! `GLOWBERRY_FUNCTION_TRACE` names the folder with a recording of each mode.

use crate::world::wait::Wait;
use std::path::{Path, PathBuf};

use glowberry_nbt::Tag;

use super::super::{
    replay::{Replay, hex, json, plain},
    *,
};

fn traces() -> Option<PathBuf> {
    std::env::var_os("GLOWBERRY_FUNCTION_TRACE").map(PathBuf::from)
}

pub(in super::super) fn copy(from: &Path, to: &Path) {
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

/// What the `queues` mode does with advancements, whose order
/// `rewards_run_before_what_earned_them` checks, and what counts ticks.
fn unearned(command: &str) -> bool {
    [
        "advancement",
        "t:grants",
        "t:returns",
        "t:round",
        " n o",
        " tick_",
    ]
    .iter()
    .any(|part| command.contains(part))
}

/// Differences that aren't in functions.
fn known(mode: &str, command: &str) -> bool {
    // Content images are shared by every test, so no pack can add to them.
    command.starts_with("advancement grant")
        || mode == "queues" && unearned(command)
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
    // The packs' tables belong to the process.
    if !crate::packs::tests::alone() {
        return;
    }
    let dir = dir.join(mode);
    let trace = std::fs::read_to_string(dir.join(format!("{mode}.tsv"))).unwrap();
    let mut rows = trace.lines().map(cells).peekable();
    // Kept between two servers on the same world.
    let mut world = None;
    let mut open: Option<Replay> = None;
    let mut completions = 0;
    let mut signs = 0;
    let mut failures = Vec::new();
    let mut compared = 0;
    let mut check = |what: String, ours: String, theirs: String| {
        compared += 1;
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
                if known(mode, row[1]) {
                    continue;
                }
                check(row[1].into(), ours(said), expected);
            }
            "value" => {
                let (said, outcome) = replay.value(row[1]);
                let replies = spoken("reply");
                let expected = rows.next().unwrap();
                assert_eq!(expected[0], "outcome");
                if known(mode, row[1]) {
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
            // What the recorder did to the pack first isn't in the recording.
            "reload" => {
                let folder = replay.dir.path().join("datapacks/a/data/l/function");
                let say = |line: &str| format!("tellraw @a \"{line}\"");
                std::fs::write(folder.join("new.mcfunction"), say("new")).unwrap();
                std::fs::write(folder.join("good.mcfunction"), say("changed")).unwrap();
                std::fs::remove_file(folder.join("overridden.mcfunction")).unwrap();
                replay.run("reload");
            }
            _ => panic!("{row:?}"),
        }
    }
    if compared == 0 {
        crate::checks::incomplete_recording(&format!("{mode}: nothing was recorded"));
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
    functions_no_command_asked_for_match_vanilla: "queues",
    branches_read_their_arguments_first: "pending",
    overlong_macro_lines_match_vanilla: "long",
    waiting_calls_stop_where_vanillas_do: "overflow_calls",
    waiting_lines_stop_where_vanillas_do: "overflow_lines",
    waiting_tags_stop_where_vanillas_do: "overflow_tags",
    waiting_conditions_stop_where_vanillas_do: "overflow_ifs",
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

/// Vanilla sends the time after the tick functions and before the level's own
/// tick, every 20 ticks of the server, which a freeze doesn't hold up.
#[test]
fn the_time_goes_out_between_tick_and_scheduled_functions() {
    use glowberry_data::packets::play::clientbound as id;
    let (_dir, mut game) = world(&[
        (
            "data/minecraft/tags/function/tick.json",
            r#"{"values":["t:tick"]}"#,
        ),
        (
            "data/t/function/tick.mcfunction",
            "tellraw @a \"tick\"\nschedule function t:late 1t",
        ),
        ("data/t/function/late.mcfunction", "tellraw @a \"late\""),
    ]);
    let mut packets = alice(&mut game);
    let mut kinds = |game: &mut Game| {
        while packets.try_recv().is_ok() {}
        game.tick();
        std::iter::from_fn(|| packets.try_recv().ok())
            .filter_map(|body| {
                let mut r = glowberry_protocol::Reader::new(&body);
                match r.varint().unwrap() {
                    id::SYSTEM_CHAT => Some(None),
                    id::SET_TIME => Some(Some(r.i64().unwrap())),
                    _ => None,
                }
            })
            .collect::<Vec<_>>()
    };
    kinds(&mut game);
    // Put the two counters out of step.
    console(&mut game, "tick freeze");
    for _ in 0..7 {
        kinds(&mut game);
    }
    console(&mut game, "tick unfreeze");
    for _ in 0..20 {
        let before = game.world.game_time();
        let sent = kinds(&mut game);
        if game.ticks.is_multiple_of(20) {
            assert_eq!(sent, [None, Some(before), None]);
        } else {
            assert_eq!(sent, [None, None]);
        }
    }
    // The functions stop for a freeze. The time doesn't.
    console(&mut game, "tick freeze");
    let held = game.world.game_time();
    for _ in 0..20 {
        let sent = kinds(&mut game);
        let due = game.ticks.is_multiple_of(20);
        assert_eq!(sent, due.then_some(Some(held)).as_slice());
    }
    game.shutdown();
}

/// Runs until nothing waits.
fn finish(game: &mut Game) {
    let mut wait = Wait::new("the functions");
    while !game.later.is_empty() {
        wait.on_world(&game.world);
        game.tick();
    }
}

/// A search for something there is none of has to read chunks from disk.
const WAIT: &str = "locate poi minecraft:lodestone\n";

const COUNT: &str = "scoreboard players add n o 1\n";

fn pigs(game: &mut Game, count: usize) {
    let pos = crate::world::chunk::ChunkPos { x: 0, z: 0 };
    crate::game::entity_chunks::tests::load(game, pos);
    for _ in 0..count {
        console(game, "summon pig 8 -60 8 {NoAI:1b}");
    }
}

/// The most a run of `function` holds, and how often it counted.
fn peak(game: &mut Game, function: &str) -> (i32, usize) {
    run::PEAK.set(0);
    console(game, "scoreboard players set n o 0");
    console(game, &format!("function t:{function}"));
    (score(game, "n").unwrap(), run::PEAK.get())
}

/// A score store names everyone it writes to, for each branch.
#[test]
fn what_stores_name_counts_towards_the_limit() {
    let (_dir, mut game) = world(&[
        (
            "data/t/function/store.mcfunction",
            "scoreboard players add n o 1\nexecute if score n o matches ..50 \\\n \
             positioned ~ ~1 ~ store result score * o run function t:store",
        ),
        (
            "data/t/function/deep.mcfunction",
            "scoreboard players add n o 1\nexecute positioned ~ ~1 ~ \\\n \
             store result score * o run function t:deep",
        ),
    ]);
    for holder in 0..400 {
        console(&mut game, &format!("scoreboard players set h{holder} o 0"));
    }
    let (times, held) = peak(&mut game, "store");
    assert_eq!(times, 51);
    assert!(held > 50 * 400 * size_of::<String>(), "{held} bytes");
    // Nothing is left over to count against the next.
    assert_eq!(peak(&mut game, "store").1, held);

    let (times, held) = peak(&mut game, "deep");
    assert!((1000..10_000).contains(&times), "{times}");
    assert!(held < 65 << 20, "{held} bytes");
}

/// Each different set of arguments makes room for the tag's every member.
#[test]
fn a_large_tag_with_a_macro_is_bounded() {
    const MEMBERS: usize = 3000;
    let mut files = vec![(
        "data/t/function/m.mcfunction".to_owned(),
        "$scoreboard players add $(UUID) o 1".to_owned(),
    )];
    let mut members = vec!["\"t:m\"".to_owned()];
    for n in 1..MEMBERS {
        files.push((format!("data/t/function/f{n}.mcfunction"), COUNT.to_owned()));
        members.push(format!("\"t:f{n}\""));
    }
    let tag = format!("{{\"values\":[{}]}}", members.join(","));
    files.push(("data/t/tags/function/all.json".to_owned(), tag));
    let files: Vec<_> = files.iter().map(|(a, b)| (&**a, &**b)).collect();
    let (_dir, mut game) = world(&files);
    console(&mut game, "scoreboard players set n o 0");
    pigs(&mut game, 1500);
    // 1,500 plans of 3,000 slots don't fit, so none of them runs.
    console(
        &mut game,
        "execute as @e[type=pig] run function #t:all with entity @s",
    );
    assert_eq!(score(&game, "n"), Some(0));
    console(
        &mut game,
        "execute as @e[type=pig,limit=2] run function #t:all with entity @s",
    );
    assert_eq!(score(&game, "n"), Some(2 * (MEMBERS as i32 - 1)));
}

#[test]
fn a_function_that_forks_into_itself_stays_small() {
    let (_dir, mut game) = world(&[
        (
            "data/t/function/loop.mcfunction",
            "scoreboard players add n o 1\nexecute as @e run function t:loop",
        ),
        // No two calls have the same branches.
        (
            "data/t/function/climb.mcfunction",
            "scoreboard players add n o 1\nexecute as @e positioned ~ ~1 ~ run function t:climb",
        ),
    ]);
    pigs(&mut game, 100);
    let mut run = |function: &str| {
        run::PEAK.set(0);
        console(&mut game, "scoreboard players set n o 0");
        console(&mut game, &format!("function t:{function}"));
        (score(&game, "n").unwrap(), run::PEAK.get())
    };
    // As vanilla: a count, a step and a call each time round, with two
    // million branches left waiting.
    let (times, peak) = run("loop");
    assert_eq!(times, 21845);
    assert!(peak < 6 << 20, "{peak} bytes");
    let (times, peak) = run("climb");
    assert!(times > 4000, "{times}");
    assert!(peak <= 64 << 20, "{peak} bytes");
    game.shutdown();
}

#[test]
fn filled_in_lines_count_before_any_runs() {
    // Each pig's own, and most of what a line can hold.
    let body = "$(UUID)".repeat(35_000);
    let body = format!("$tellraw @a[tag=nobody] \"{body}\"\n{COUNT}");
    let (_dir, mut game) = world(&[("data/t/function/fill.mcfunction", &body)]);
    pigs(&mut game, 60);
    run::PEAK.set(0);
    console(
        &mut game,
        "execute as @e run function t:fill with entity @s",
    );
    assert_eq!(score(&game, "n"), None);
    assert!(run::PEAK.get() <= 64 << 20);
    console(
        &mut game,
        "execute as @e[limit=5] run function t:fill with entity @s",
    );
    assert_eq!(score(&game, "n"), Some(5));
    game.shutdown();
}

/// Alice, who is no operator.
fn alice(game: &mut Game) -> crate::net::OutboundReceiver {
    let packets = crate::game::entity_chunks::tests::join_probe(game, [8.5, -60., 8.5]);
    let uuid = game.players[0].uuid;
    game.shared.admin.write().unwrap().deop(uuid);
    packets
}

#[test]
fn a_reward_that_waits_finishes_for_anyone() {
    let body = format!("{WAIT}{COUNT}{WAIT}{COUNT}");
    let (_dir, mut game) = world(&[
        ("data/t/function/reward.mcfunction", &body),
        (
            "data/t/function/own.mcfunction",
            "function t:first\nscoreboard players set after o 1",
        ),
        (
            "data/t/function/first.mcfunction",
            "scoreboard players set first o 1",
        ),
    ]);
    let _packets = alice(&mut game);
    super::reward(&mut game, 0, "t:reward");
    super::run_rewards(&mut game);
    assert_eq!(game.later.len(), 1);
    assert_eq!(score(&game, "n"), None);
    finish(&mut game);
    assert_eq!(score(&game, "n"), Some(2));

    // One earned by a function she may no longer run finishes without it.
    let uuid = game.players[0].uuid;
    let op = |game: &Game| {
        let mut admin = game.shared.admin.write().unwrap();
        admin.op(uuid, "Alice".to_owned());
    };
    op(&game);
    super::reward(&mut game, 0, "t:reward");
    dispatch(&mut game, Sender::Player(0), "function t:own", 4);
    assert_eq!(game.later.len(), 1);
    game.shared.admin.write().unwrap().deop(uuid);
    finish(&mut game);
    assert_eq!(score(&game, "n"), Some(4));
    assert_eq!(score(&game, "after"), None);

    // Her own command still stops where it waits.
    op(&game);
    dispatch(&mut game, Sender::Player(0), "function t:reward", 4);
    assert_eq!(game.later.len(), 1);
    game.shared.admin.write().unwrap().deop(uuid);
    finish(&mut game);
    assert_eq!(score(&game, "n"), Some(4));
    game.shutdown();
}

/// The order vanilla's `queues` recording has, which needs advancements of
/// its own.
#[test]
fn rewards_run_before_what_earned_them() {
    let (_dir, mut game) = world(&[]);
    let mut packets = alice(&mut game);
    fn earn(game: &mut Game, sender: Sender, context: &Context<'_>) -> Result<i32, CommandError> {
        functions::reward(game, sender.player()?, context.word("name"));
        Ok(1)
    }
    let name = Builder::argument("name", CommandArgument::ResourceId).executes(earn);
    let command = Builder::literal("earn").requires(2).then(name);
    Arc::make_mut(&mut game.commands.dispatcher).register(command);
    let files = files(&[
        ("t:grants", "earn t:outer\ntellraw @s \"after the grant\""),
        ("t:inner", "tellraw @s \"inner\""),
        (
            "t:outer",
            "tellraw @s \"outer\"\nearn t:inner\ntellraw @s \"outer ends\"",
        ),
    ]);
    let library = super::Library::load(&files, &game.commands.dispatcher, 2);
    game.functions.library = library.map(std::rc::Rc::new);
    super::super::chain::tests::chat_messages(&mut packets);
    dispatch(&mut game, Sender::Player(0), "function t:grants", 4);
    let said = super::super::chain::tests::chat_messages(&mut packets);
    assert_eq!(
        said,
        [
            "Running function t:grants",
            "outer",
            "inner",
            "outer ends",
            "after the grant"
        ]
    );
    game.shutdown();
}

/// A server killed after a save has lost what waited, but not the schedule.
#[test]
fn a_schedule_is_saved_until_its_function_ends() {
    let late = format!("{WAIT}{COUNT}");
    let (dir, mut game) = world(&[("data/t/function/late.mcfunction", &late)]);
    let killed = |game: &mut Game| {
        game.save_and_flush();
        let left = tempfile::tempdir().unwrap();
        for part in ["data", "datapacks", "level.dat"] {
            copy(&dir.path().join(part), &left.path().join(part));
        }
        crate::game::entity_chunks::tests::open_game(left.path())
    };
    console(&mut game, "schedule function t:late 1t");
    game.tick();
    assert_eq!(game.later.len(), 1);
    let mut again = killed(&mut game);
    again.tick();
    finish(&mut again);
    assert_eq!(score(&again, "n"), Some(1));
    again.shutdown();

    finish(&mut game);
    let mut after = killed(&mut game);
    after.tick();
    assert!(after.later.is_empty());
    assert_eq!(score(&after, "n"), Some(1));
    after.shutdown();
    game.shutdown();
}

fn files(functions: &[(&str, &str)]) -> crate::packs::FunctionFiles {
    let file = |&(id, text): &(&str, &str)| crate::packs::FunctionFile {
        id: id.into(),
        pack: "file/test".into(),
        bytes: text.into(),
    };
    crate::packs::FunctionFiles {
        functions: functions.iter().map(file).collect(),
        tags: Vec::new(),
    }
}

fn library(functions: &[(&str, &str)]) -> Option<super::Library> {
    let commands = Commands::load(|_| true);
    super::Library::load(&files(functions), &commands.dispatcher, 2)
}

#[test]
fn functions_accept_snbt_text_and_reject_invalid_components() {
    let commands = library(&[
        (
            "t:valid",
            "tellraw @a [hi,{text:' there',bold:1b}]\ntitle @a title Welcome",
        ),
        ("t:invalid", "tellraw @a []"),
    ])
    .unwrap();
    assert!(commands.function("t:valid").is_some());
    assert!(commands.function("t:invalid").is_none());
}

#[test]
fn invalid_arguments_discard_the_function_before_it_can_run() {
    let commands = library(&[
        ("t:colour", "waypoint modify Alice color hex gggggg"),
        ("t:criteria", "scoreboard objectives add x missing"),
        ("t:height", "execute positioned over bad run list"),
        ("t:type", "say hi\nsummon unknown"),
        ("t:valid", "summon player"),
    ])
    .unwrap();
    assert!(commands.function("t:valid").is_some());
    for id in ["t:type", "t:criteria", "t:colour", "t:height"] {
        assert!(commands.function(id).is_none(), "{id}");
    }
}

#[test]
fn a_refused_function_leaves_nothing_behind() {
    let good = ("t:good", "say hi\n$say $(v)");
    let alone = library(&[good]).unwrap();
    let beside = library(&[("t:bad", "say something else\nnonsense"), good]).unwrap();
    assert_eq!(beside.heap(), alone.heap());
    assert_eq!(beside.function("t:bad"), None);
}

/// Slow enough to notice if each piece copied those before it.
#[test]
fn many_pieces_make_one_command() {
    let piece = "abcdefgh\\\n";
    let command = |pieces| format!("tellraw @a \"\\\n{}\"", piece.repeat(pieces));
    let library = |pieces| library(&[("t:long", &command(pieces))]);
    let fits = library(240_000).unwrap();
    assert_eq!(fits.len(0), 1);
    assert!(fits.line(0, 0).ends_with("efgh\""));
    assert!(library(260_000).is_none());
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
fn return_run_keeps_the_value_separate_from_the_block_success_count() {
    let (_dir, mut game) = world(&[("data/t/function/count.mcfunction", "return run team list")]);
    for count in 0..=2 {
        let post = voice::Post {
            name: Text::plain("@"),
            track: false,
            pos: [0.5, 0.5, 0.5],
            rot: [0.0; 2],
            entity_id: None,
        };
        let voice = voice::perform(
            &mut game,
            post,
            "execute store result score block o run function t:count",
        );
        assert_eq!(voice.successes(), 1);
        assert_eq!(score(&game, "block"), Some(count));
        remote::answer(
            &mut game,
            "execute store result score console o run function t:count",
        );
        assert_eq!(score(&game, "console"), Some(count));
        console(&mut game, &format!("team add t{count}"));
    }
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
    finish(&mut game);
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

#[test]
fn failed_store_ends_nested_functions_even_after_a_wait() {
    let (_dir, mut game) = world(&[
        (
            "data/t/function/outer.mcfunction",
            "function t:inner\nscoreboard players set outer o 1",
        ),
        (
            "data/t/function/inner.mcfunction",
            "execute store result score a hp run locate poi minecraft:lodestone\nscoreboard players set inner o 1\nreturn 4",
        ),
    ]);
    console(&mut game, "scoreboard objectives add hp health");
    let mut packets = crate::game::entity_chunks::tests::join_probe(&mut game, [8.5, -60., 8.5]);
    let uuid = game.players[0].uuid;
    game.shared
        .admin
        .write()
        .unwrap()
        .op(uuid, "ZombieProbe".into());
    chain::tests::chat_messages(&mut packets);
    dispatch(
        &mut game,
        Sender::Player(0),
        "execute store result score result o run function t:outer",
        4,
    );
    assert_eq!(game.later.len(), 1);
    finish(&mut game);
    let messages = chain::tests::chat_messages(&mut packets);
    assert_eq!(messages.len(), 2, "{messages:?}");
    assert_eq!(
        ["inner", "outer", "result"].map(|name| score(&game, name)),
        [None; 3]
    );
    game.shutdown();
}

#[test]
fn console_and_server_functions_start_in_the_spawn_dimension() {
    let (_dir, mut game) = world(&[
        (
            "data/minecraft/tags/function/tick.json",
            r#"{"values":["t:tick"]}"#,
        ),
        (
            "data/t/function/tick.mcfunction",
            "execute if dimension the_end run scoreboard players set automatic o 1",
        ),
        (
            "data/t/function/later.mcfunction",
            "execute if dimension the_end run scoreboard players set later o 1",
        ),
    ]);
    console(&mut game, "execute in the_end run setworldspawn 8 140 8");
    console(
        &mut game,
        "execute if dimension the_end run scoreboard players set console o 1",
    );
    console(&mut game, "schedule function t:later 1t");
    game.tick();
    game.tick();
    for name in ["automatic", "later", "console"] {
        assert_eq!(score(&game, name), Some(1), "{name}");
    }
    game.shutdown();
}
