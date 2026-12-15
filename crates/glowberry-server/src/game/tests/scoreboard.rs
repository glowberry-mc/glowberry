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
    for rx in [&mut alice, &mut bob] {
        assert_eq!(
            packet(rx, out::SET_OBJECTIVE),
            "056b696c6c73000800056b696c6c730000"
        );
        assert_eq!(packet(rx, out::SET_DISPLAY_OBJECTIVE), "01056b696c6c73");
        assert_eq!(packet(rx, out::SET_SCORE), "05616c696365056b696c6c73020000");
        assert_eq!(
            packet(rx, out::SET_OBJECTIVE),
            "056b696c6c73020800056b696c6c73000100"
        );
        assert_eq!(packet(rx, out::RESET_SCORE), "05616c69636500");
        assert_eq!(
            packet(rx, out::SET_PLAYER_TEAM),
            "03726564000800037265640800000800000000000300"
        );
    }
    let add = packet(&mut alice, out::BOSS_EVENT);
    assert_eq!(&add[32..], "000800045465737400000000060000");
    assert_eq!(
        packet(&mut alice, out::BOSS_EVENT),
        format!("{}023ee66666", &add[..32])
    );
    game.players[1].position = [1., 139., 2.5];
    game.players[0].position = [0.5, 139., 2.5];
    game.track_waypoints();
    assert_eq!(
        packet(&mut bob, out::WAYPOINT),
        "000100000000000000000000000000000001116d696e6563726166743a64656661756c740001008b0102"
    );
    game.players[0].sneaking = true;
    game.track_waypoints();
    assert_eq!(
        packet(&mut bob, out::WAYPOINT),
        "010100000000000000000000000000000001116d696e6563726166743a64656661756c740000"
    );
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
    assert_eq!(score.value, 1);
    score
        .extra
        .get_or_insert_default()
        .insert("example:extra", 42);
    b.save(|path, data| {
        if path.ends_with("scoreboard.dat") {
            let scores = data.list("PlayerScores").unwrap();
            assert!(
                scores
                    .iter()
                    .filter_map(Tag::as_compound)
                    .any(|n| n.int("example:extra") == Some(42) && n.compound("format").is_some())
            );
        }
    });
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
#[test]
fn scoreboard_record_sizes() {
    use crate::world::scoreboard::Score;
    println!(
        "objective header {}, field {}, score {}, member {}",
        size_of::<Compound>(),
        size_of::<(Box<str>, Tag)>(),
        size_of::<Score>(),
        size_of::<Box<str>>()
    );
    assert!(size_of::<Score>() <= 24);
}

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
