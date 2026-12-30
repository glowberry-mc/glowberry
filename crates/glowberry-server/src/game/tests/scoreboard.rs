use super::*;
use glowberry_data::{custom_stat, packets::play::clientbound as out};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::Reader;

fn op(game: &mut Game) {
    let uuid = game.players[0].uuid;
    game.shared.admin.write().unwrap().op(uuid, "alice".into());
}
fn run(game: &mut Game, commands: &[&str]) {
    for command in commands {
        commands::execute(game, 0, command)
    }
}
fn packet(rx: &mut OutboundReceiver, id: i32) -> String {
    while let Ok(body) = rx.try_recv() {
        let mut r = Reader::new(&body);
        if r.varint().unwrap() == id {
            return r
                .bytes(r.remaining())
                .unwrap()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
        }
    }
    panic!("missing packet {id}")
}

#[test]
fn two_viewers_match_scoreboard_probe() {
    let (_dir, mut game, mut alice) = joined_game();
    game.players[0].uuid = Uuid::from_u128(1);
    op(&mut game);
    let mut bob = join_reader(&mut game, 2, "witness");
    run(
        &mut game,
        &[
            "scoreboard objectives add kills totalKillCount",
            "scoreboard objectives setdisplay sidebar kills",
            "scoreboard players set alice kills 2",
            "scoreboard objectives modify kills numberformat blank",
            "scoreboard players reset alice kills",
            "team add red",
            "bossbar add test 'Test'",
            "bossbar set test players alice",
            "bossbar set test value 45",
        ],
    );
    let recording = recording();
    for (name, rx) in [("alice", &mut alice), ("witness", &mut bob)] {
        let mut packets = recording
            .as_deref()
            .unwrap_or_default()
            .lines()
            .filter_map(|line| {
                let (viewer, rest) = line.split_once('\t')?;
                let (kind, body) = rest.split_once('\t')?;
                (viewer == name
                    && matches!(
                        kind,
                        "clientbound/minecraft:set_objective"
                            | "clientbound/minecraft:set_display_objective"
                            | "clientbound/minecraft:set_score"
                            | "clientbound/minecraft:reset_score"
                            | "clientbound/minecraft:set_player_team"
                            | "clientbound/minecraft:boss_event"
                    ))
                .then_some(body)
            });
        for (id, fallback) in [
            (out::SET_OBJECTIVE, "056b696c6c73000800056b696c6c730000"),
            (out::SET_DISPLAY_OBJECTIVE, "01056b696c6c73"),
            (out::SET_SCORE, "05616c696365056b696c6c73020000"),
            (out::SET_OBJECTIVE, "056b696c6c73020800056b696c6c73000100"),
            (out::RESET_SCORE, "05616c69636500"),
            (
                out::SET_PLAYER_TEAM,
                "03726564000800037265640800000800000000000300",
            ),
            (
                out::SET_PLAYER_TEAM,
                "037265640208000372656408000008000000000003",
            ),
        ] {
            let expected = if recording.is_some() {
                packets.next().unwrap()
            } else {
                fallback
            };
            assert_eq!(packet(rx, id), expected);
        }
    }
    let mut bars = recording
        .as_deref()
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.strip_prefix("alice\tclientbound/minecraft:boss_event\t"));
    let mut uuid = None;
    for fallback in ["000800045465737400000000060000", "023ee66666"] {
        let body = packet(&mut alice, out::BOSS_EVENT);
        assert_eq!(
            &body[..32],
            uuid.get_or_insert_with(|| body[..32].to_owned())
        );
        let expected = if recording.is_some() {
            &bars.next().unwrap()[32..]
        } else {
            fallback
        };
        assert_eq!(&body[32..], expected);
    }
    game.players[1].position = [0.5, 140., 2.5];
    game.players[0].position = [1.5, 140., 2.5];
    game.track_waypoints();
    let add = packet(&mut bob, out::WAYPOINT);
    let mut markers = recording
        .as_deref()
        .unwrap_or_default()
        .lines()
        .skip_while(|l| !l.starts_with("command\titem replace"))
        .filter_map(|l| l.strip_prefix("witness\tclientbound/minecraft:waypoint\t"));
    for item in ["carved_pumpkin", "air", "zombie_head", "air"] {
        let stack = if item == "air" {
            ItemStack::EMPTY
        } else {
            ItemStack::new(glowberry_data::ItemId::from_name(item).unwrap(), 1, None)
        };
        game.players[0].inventory.set_slot(5, stack);
        game.tick_player_use(0);
        game.track_waypoints();
        let expected = if recording.is_some() {
            markers.next().unwrap()
        } else if item == "air" {
            &add
        } else {
            "010100000000000000000000000000000001116d696e6563726166743a64656661756c740000"
        };
        assert_eq!(packet(&mut bob, out::WAYPOINT), expected, "{item}");
    }
}

fn recording() -> Option<String> {
    let path = std::path::PathBuf::from(std::env::var_os("GLOWBERRY_SCOREBOARD_WORLD")?);
    Some(std::fs::read_to_string(path.join("../../vanilla.tsv")).unwrap())
}

#[test]
fn operation_signs_and_zero() {
    let (_dir, mut game, _alice) = joined_game();
    op(&mut game);
    commands::execute(&mut game, 0, "scoreboard objectives add calc dummy");
    let trace = recording();
    for (a, b, expected) in [
        (5, 3, 2),
        (5, -3, -1),
        (5, 0, 5),
        (-5, 3, 1),
        (-5, -3, -2),
        (-5, 0, -5),
        (0, 3, 0),
        (0, -3, 0),
        (0, 0, 0),
    ] {
        if let Some(trace) = &trace {
            let key = format!("operation\t{a}\t{b}\nfeedback\t");
            let feedback = trace
                .split_once(&key)
                .unwrap()
                .1
                .split('\t')
                .next()
                .unwrap();
            if b == 0 {
                assert_eq!(feedback, "Cannot divide by zero")
            } else {
                assert_eq!(feedback, format!("Set [calc] for a to {expected}"))
            }
        }
        run(
            &mut game,
            &[
                &format!("scoreboard players set a calc {a}"),
                &format!("scoreboard players set b calc {b}"),
                "scoreboard players operation a calc %= b calc",
            ],
        );
        assert_eq!(game.world.board().score("a", 0).unwrap().value, expected);
    }
}

#[test]
fn trigger_locks_and_scores_filter_before_selector_limit() {
    let (_dir, mut game, _alice) = joined_game();
    op(&mut game);
    let _bob = join_reader(&mut game, 2, "bob");
    run(
        &mut game,
        &[
            "scoreboard objectives add a dummy",
            "scoreboard objectives add t trigger",
            "scoreboard players enable bob t",
        ],
    );
    commands::execute(&mut game, 1, "trigger t add 3");
    commands::execute(&mut game, 1, "trigger t set 42");
    run(
        &mut game,
        &[
            "team add blue",
            "team join blue bob",
            "scoreboard players set @a[scores={t=2..4},team=blue,limit=1] a -7",
            "scoreboard players operation bob a /= bob t",
        ],
    );
    let b = game.world.board();
    assert_eq!(b.score("bob", 1).unwrap().value, 3);
    assert_eq!(b.score("bob", 0).unwrap().value, -3);
    assert!(b.score("alice", 0).is_none());
}
#[test]
fn vanilla_saved_data_keeps_unknown_fields_and_score_formats() {
    let Some(world) = std::env::var_os("GLOWBERRY_SCOREBOARD_WORLD") else {
        return;
    };
    let world = std::path::PathBuf::from(world);
    let mut b = crate::world::scoreboard::Board::load(|path| {
        glowberry_anvil::world_state::read_saved_data(&world.join(path))
            .map(|n| n.map(|(data, _)| data))
    });
    assert_eq!(
        b.score("alice", b.objective("hp").unwrap()).unwrap().value,
        17
    );
    assert_eq!(
        b.score("alice", b.objective("jumps").unwrap())
            .unwrap()
            .value,
        1
    );
    assert_eq!(
        b.score("witness", b.objective("deaths").unwrap())
            .unwrap()
            .value,
        1
    );
    assert!(b.bars["minecraft:test"].shown(Uuid::from_u128(1)));
    assert!(
        !b.team("alice")
            .unwrap()
            .data
            .bool("AllowFriendlyFire")
            .unwrap()
    );
    let id = b.objective("kills").unwrap();
    let score = b.score_mut("alice", id);
    assert_eq!(score.value, 2);
    score
        .extra
        .get_or_insert_default()
        .insert("example:extra", 42);
    let saved = std::cell::Cell::new(false);
    b.save(|path, data| {
        if path.ends_with("scoreboard.dat") {
            saved.set(true);
            let scores = data.list("PlayerScores").unwrap();
            assert!(
                scores
                    .iter()
                    .filter_map(Tag::as_compound)
                    .any(|n| n.int("example:extra") == Some(42) && n.compound("format").is_some())
            );
        }
    });
    assert!(saved.get(), "scoreboard.dat was never written");
}
#[test]
fn statistic_criteria_count_awards_after_registration() {
    let (_dir, mut game, _alice) = joined_game();
    op(&mut game);
    game.players[0].statistics.custom(custom_stat::JUMP);
    run(
        &mut game,
        &[
            "scoreboard objectives add jumps minecraft.custom:minecraft.jump",
            "scoreboard objectives add hp health",
        ],
    );
    game.players[0].statistics.custom(custom_stat::JUMP);
    game.players[0].vitals.health = 16.5;
    game.flush_scores();
    let b = game.world.board();
    assert_eq!(b.score("alice", 0).unwrap().value, 1);
    assert_eq!(b.score("alice", 1).unwrap().value, 17);
}

const _: () = assert!(size_of::<crate::world::scoreboard::Score>() <= 24);

#[test]
fn joining_after_a_save_gets_the_board_and_only_assigned_bars() {
    let (dir, mut game, _alice) = joined_game();
    op(&mut game);
    let _bob = join_reader(&mut game, 2, "bob");
    run(
        &mut game,
        &[
            "scoreboard objectives add count dummy",
            "scoreboard objectives setdisplay sidebar count",
            "scoreboard players set bob count 4",
            "team add red",
            "team join red bob",
            "bossbar add example 'Assigned'",
            "bossbar set example players bob",
        ],
    );
    game.save();
    run(
        &mut game,
        &[
            "scoreboard players add bob count 3",
            "team modify red friendlyFire false",
        ],
    );
    game.save_and_flush();
    game.shutdown();
    let mut game = open_game(&dir.0);
    let mut bob = join_reader(&mut game, 2, "bob");
    assert_eq!(
        packet(&mut bob, out::SET_PLAYER_TEAM),
        "0372656400080003726564080000080000000000020103626f62"
    );
    assert_eq!(
        packet(&mut bob, out::SET_DISPLAY_OBJECTIVE),
        "0105636f756e74"
    );
    assert_eq!(
        packet(&mut bob, out::SET_SCORE),
        "03626f6205636f756e74070000"
    );
    assert_eq!(
        &packet(&mut bob, out::BOSS_EVENT)[32..],
        "0008000841737369676e656400000000060000"
    );
    let mut eve = join_reader(&mut game, 3, "eve");
    while let Ok(body) = eve.try_recv() {
        assert_ne!(Reader::new(&body).varint().unwrap(), out::BOSS_EVENT)
    }
}

#[test]
fn locator_bands_match_probe() {
    let Some(trace) = recording() else { return };
    let (_dir, mut game, mut alice) = joined_game();
    game.players[0].uuid = Uuid::from_u128(1);
    let mut bob = join_reader(&mut game, 2, "witness");
    game.players[1].position = [0.5, 140., 2.5];
    game.players[1].view.center = ChunkPos { x: 0, z: 0 };
    let mut distance = None;
    for line in trace.lines() {
        if let Some(view) = line.strip_prefix("view\t") {
            game.players[1].view.radius = view.parse().unwrap();
        } else if line == "reset" {
            distance = None;
        } else if let Some(d) = line.strip_prefix("distance\t") {
            distance = Some(d.parse::<f64>().unwrap());
        } else if let Some(d) = distance
            && let Some(body) = line.strip_prefix("witness\tclientbound/minecraft:waypoint\t")
        {
            game.players[0].beacon = Default::default();
            game.players[0].position = [0.5 + d, 140., 2.5];
            game.track_waypoints();
            let actual = packet(&mut bob, out::WAYPOINT);
            // Compare the position payload. The probe moves from the opposite
            // side between samples, so an azimuth can be a move instead of an add.
            assert_eq!(
                &actual[2..],
                &body[2..],
                "view {} at {d}",
                game.players[1].view.radius
            );
            while alice.try_recv().is_ok() {}
        }
    }
}

#[test]
fn missing_objective_or_holder_does_not_prevent_saving_other_scores() {
    let data = Compound::new()
        .with(
            "Objectives",
            vec![Tag::compound(Compound::new().with("Name", "kills"))],
        )
        .with(
            "PlayerScores",
            vec![
                Tag::compound(
                    Compound::new()
                        .with("Name", "orphan")
                        .with("Objective", "missing")
                        .with("Score", 9),
                ),
                Tag::compound(Compound::new().with("Objective", "kills").with("Score", 4)),
            ],
        );
    let mut board = crate::world::scoreboard::Board::load(|path| {
        Ok::<_, String>(path.ends_with("scoreboard.dat").then(|| data.clone()))
    });
    board.score_mut("alice", 0).value = 7;
    let saved = std::cell::OnceCell::new();
    board.save(|_, data| saved.set(data).unwrap());
    let scores = saved.get().unwrap().list("PlayerScores").unwrap();
    assert_eq!(scores.len(), 3);
    assert_eq!(&scores[1..], data.list("PlayerScores").unwrap());
    let score = scores[0].as_compound().unwrap();
    assert_eq!(score.str("Name"), Some("alice"));
    assert_eq!(score.int("Score"), Some(7));
}

fn saved_score(name: &str, value: i32) -> Tag {
    Tag::compound(
        Compound::new()
            .with("Name", name)
            .with("Objective", "kills")
            .with("Score", value),
    )
}

fn read_scores(data: &Compound) -> crate::world::scoreboard::Board {
    crate::world::scoreboard::Board::load(|path| {
        Ok::<_, String>(path.ends_with("scoreboard.dat").then(|| data.clone()))
    })
}

#[test]
fn a_returning_objective_restores_other_scores_without_overwriting_a_new_one() {
    let (_dir, mut game, _packets) = joined_game();
    op(&mut game);
    let data = Compound::new().with(
        "PlayerScores",
        vec![saved_score("alice", 9), saved_score("bob", 4)],
    );
    *game.world.board_mut() = read_scores(&data);
    run(
        &mut game,
        &[
            "scoreboard objectives add kills dummy",
            "scoreboard players set alice kills 7",
        ],
    );
    let board = game.world.board();
    let saved = std::cell::OnceCell::new();
    board.save(|_, data| saved.set(data).unwrap());
    let saved = saved.get().unwrap();
    assert_eq!(saved.list("PlayerScores").unwrap().len(), 2);
    assert_eq!(board.score("bob", 0).unwrap().value, 4);
    let loaded = read_scores(saved);
    assert_eq!(loaded.score("alice", 0).unwrap().value, 7);
    assert_eq!(loaded.score("bob", 0).unwrap().value, 4);
    game.shutdown();
}

#[test]
fn duplicate_saved_scores_keep_the_live_value_once() {
    let data = Compound::new()
        .with(
            "Objectives",
            vec![Tag::compound(Compound::new().with("Name", "kills"))],
        )
        .with(
            "PlayerScores",
            vec![saved_score("alice", 7), saved_score("alice", 9)],
        );
    let board = read_scores(&data);
    assert_eq!(board.holders["alice"].len(), 1);
    assert_eq!(board.score("alice", 0).unwrap().value, 7);
}

#[test]
fn locator_walk_matches_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_LOCATOR_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game, mut alice) = joined_game();
    entity_chunks::tests::load(&mut game, ChunkPos { x: 0, z: 0 });
    game.players[0].uuid = Uuid::from_u128(1);
    op(&mut game);
    let mut bob = join_reader(&mut game, 2, "witness");
    game.players[1].view.center = ChunkPos { x: 0, z: 0 };
    game.players[1].position = [0.5, 140., 2.5];
    let mut rows = trace
        .lines()
        .skip_while(|l| !l.starts_with("view\t"))
        .peekable();
    let mut failures = Vec::new();
    // The first reset precedes the players' first tracker update.
    let mut started = false;
    while let Some(row) = rows.next() {
        if row == "start" {
            started = true;
            continue;
        }
        if row.starts_with("command\t") {
            break;
        }
        if let Some(view) = row.strip_prefix("view\t") {
            game.players[1].view.radius = view.parse().unwrap();
            continue;
        }
        if let Some(wall) = row.strip_prefix("wall\t") {
            use glowberry_data::block;
            let state = if wall.contains("stone") {
                block::STONE
            } else {
                block::AIR
            };
            for y in 139..145 {
                game.world.set_block(BlockPos::new(4, y, 2), state);
            }
            continue;
        }
        if !started {
            continue;
        }
        let (x, z) = if row == "reset" {
            (-2048., 0.)
        } else if let Some(walk) = row.strip_prefix("walk\t") {
            let (x, z) = walk.split_once('\t').unwrap_or((walk, "0"));
            (x.parse::<f64>().unwrap(), z.parse::<f64>().unwrap())
        } else {
            continue;
        };
        game.players[0].position = [0.5 + x, 140., 2.5 + z];
        game.track_waypoints();
        while alice.try_recv().is_ok() {}
        let mut actual = Vec::new();
        while let Ok(body) = bob.try_recv() {
            let mut r = Reader::new(&body);
            if r.varint().unwrap() == out::WAYPOINT {
                actual.push(stands::hex(r.bytes(r.remaining()).unwrap()));
            }
        }
        let mut expected = vec![];
        while let Some(packet) = rows.next_if(|l| l.contains("\tclientbound/")) {
            expected.extend(packet.strip_prefix("witness\tclientbound/minecraft:waypoint\t"));
        }
        if actual != expected {
            failures.push(format!(
                "view {} {row} got {actual:?} expected {expected:?}",
                game.players[1].view.radius
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} differences\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn scoreboard_components_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_LOCATOR_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game, mut alice) = joined_game();
    entity_chunks::tests::load(&mut game, ChunkPos { x: 0, z: 0 });
    game.players[0].uuid = Uuid::from_u128(1);
    game.players[0].position = [3.5, 140., 2.5];
    op(&mut game);
    let mut bob = join_reader(&mut game, 2, "witness");
    let nbt = |body: &[u8]| {
        glowberry_nbt::read_network_slice(&mut &body[..], glowberry_nbt::Limits::network()).unwrap()
    };
    let mut failures = Vec::new();
    for batch in trace.split("\ncommand\t").skip(1) {
        let mut lines = batch.lines();
        let command = lines.next().unwrap();
        while alice.try_recv().is_ok() {}
        while bob.try_recv().is_ok() {}
        run(&mut game, &[command]);
        for line in lines {
            if let Some(expected) = line.strip_prefix("packet\t") {
                let actual = nbt(&storage::bytes(&packet(&mut alice, out::SYSTEM_CHAT)));
                let expected = nbt(&storage::bytes(expected));
                if actual != expected {
                    failures.push(format!(
                        "{command}\nactual {actual:?}\nexpected {expected:?}"
                    ));
                }
            }
            if let Some(expected) = line.strip_prefix("witness\tclientbound/minecraft:set_score\t")
            {
                let score = |body: &[u8]| {
                    let mut r = Reader::new(body);
                    let holder = r.string(64).unwrap().to_owned();
                    let objective = r.string(64).unwrap().to_owned();
                    let value = r.varint().unwrap();
                    let display = r
                        .bool()
                        .unwrap()
                        .then(|| nbt(r.bytes(r.remaining()).unwrap()));
                    (holder, objective, value, display)
                };
                let actual = score(&storage::bytes(&packet(&mut bob, out::SET_SCORE)));
                let expected = score(&storage::bytes(expected));
                if actual != expected {
                    failures.push(format!(
                        "{command}\nactual {actual:?}\nexpected {expected:?}"
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn scoreboard_operation_keeps_changes_before_division_by_zero() {
    let (_dir, mut game, mut alice) = joined_game();
    op(&mut game);
    let mut bob = join_reader(&mut game, 2, "bob");
    run(
        &mut game,
        &[
            "scoreboard objectives add x dummy",
            "scoreboard objectives setdisplay sidebar x",
            "scoreboard players set alice x 4",
            "scoreboard players set bob x 0",
            "scoreboard players set output x 17",
        ],
    );
    for rx in [&mut alice, &mut bob] {
        while rx.try_recv().is_ok() {}
    }
    game.players[0].position = [0., 64., 0.];
    game.players[1].position = [3., 64., 0.];
    run(
        &mut game,
        &["scoreboard players operation output x /= @a[sort=nearest] x"],
    );
    assert_eq!(game.world.board().score("output", 0).unwrap().value, 4);
    for rx in [&mut alice, &mut bob] {
        assert_eq!(packet(rx, out::SET_SCORE), "066f75747075740178040000");
    }
}

#[test]
fn scoreboard_swap_stops_before_writing_a_read_only_score() {
    let (_dir, mut game, _alice) = joined_game();
    op(&mut game);
    run(
        &mut game,
        &[
            "scoreboard objectives add x dummy",
            "scoreboard objectives add hp health",
            "scoreboard players set alice x 7",
            "scoreboard players set result x 9",
            "execute store result score result x run scoreboard players operation alice x >< alice hp",
        ],
    );
    let board = game.world.board();
    assert_eq!(board.score("alice", 0).unwrap().value, 0);
    assert_eq!(board.score("alice", 1).unwrap().value, 0);
    assert_eq!(board.score("result", 0).unwrap().value, 9);
}

#[test]
fn scoreboard_swap_refreshes_both_displays_once() {
    let (_dir, mut game, mut alice) = joined_game();
    op(&mut game);
    let mut bob = join_reader(&mut game, 2, "bob");
    run(
        &mut game,
        &[
            "scoreboard objectives add x dummy",
            "scoreboard objectives setdisplay sidebar x",
            "scoreboard objectives modify x displayautoupdate true",
            "team add t",
            "team join t @a",
            "scoreboard players set @a x 4",
            "team modify t color blue",
        ],
    );
    for rx in [&mut alice, &mut bob] {
        while rx.try_recv().is_ok() {}
    }
    let line = "scoreboard players operation alice x >< bob x";
    run(&mut game, &[line, line]);
    for rx in [&mut alice, &mut bob] {
        let mut names = Vec::new();
        while let Ok(body) = rx.try_recv() {
            let mut r = Reader::new(&body);
            if r.varint().unwrap() == out::SET_SCORE {
                names.push(r.string(40).unwrap().to_owned());
                assert!(body.windows(4).any(|w| w == b"blue"));
            }
        }
        assert_eq!(names, ["alice", "bob"]);
    }
}
