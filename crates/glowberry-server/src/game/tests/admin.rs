use super::*;
use glowberry_data::packets::play::clientbound as out;
use glowberry_protocol::Reader;

fn messages(rx: &mut OutboundReceiver, id: i32) -> Vec<bytes::Bytes> {
    std::iter::from_fn(|| rx.try_recv().ok())
        .filter(|p| Reader::new(p).varint().unwrap() == id)
        .collect()
}

#[test]
fn unchanged_difficulty_uses_the_translated_name() {
    let (_dir, mut game, mut alice) = joined_game();
    commands::console(&mut game, "op alice");
    let names = ["Peaceful", "Easy", "Normal", "Hard"];
    let log = crate::test_log::capture(|| {
        for name in names {
            let mode = name.to_lowercase();
            let line = format!("difficulty {mode}");
            commands::console(&mut game, &line);
            commands::console(&mut game, &line);
            while alice.try_recv().is_ok() {}
            game.handle_packet(0, play::Serverbound::ChatCommand(line));
            let packets = messages(&mut alice, out::SYSTEM_CHAT);
            let reply = String::from_utf8_lossy(&packets[0]);
            assert!(reply.contains("commands.difficulty.failure"));
            assert!(
                reply.contains(&format!("options.difficulty.{mode}")),
                "{reply}"
            );
        }
    });
    for name in names {
        assert!(log.contains(&format!("already set to {name}")), "{log}");
    }
    game.shutdown();
}

#[test]
fn public_announcements_reach_the_log_once() {
    let (_dir, mut game, _alice) = joined_game();
    let log = crate::test_log::capture(|| {
        let _bob = join_reader(&mut game, 2, "bob");
        game.acknowledge_spawn(1);
        commands::console(&mut game, r#"tellraw bob "PrivateMarker""#);
        commands::console(&mut game, "advancement grant bob only story/mine_stone");
        commands::console(&mut game, "kill bob");
        game.leave(2, None);
    });
    for line in [
        "bob joined the game",
        "bob has made the advancement [Stone Age]",
        "bob was killed",
        "bob left the game",
    ] {
        assert_eq!(
            log.matches(&format!("System chat: {line}")).count(),
            1,
            "{log}"
        );
    }
    assert!(!log.contains("PrivateMarker"));
    game.shutdown();
}

#[test]
fn join_announcement_precedes_the_new_tab_entry_for_observers() {
    let (_dir, mut game, mut alice) = joined_game();
    while alice.try_recv().is_ok() {}
    let mut bob = join_reader(&mut game, 2, "bob");
    for player in &mut game.players {
        player.position = [0.5, 64., 0.5];
        player.chunks.sent.insert(ChunkPos { x: 0, z: 0 });
    }
    game.sync_peers();
    let arrival = |rx: &mut OutboundReceiver| {
        std::iter::from_fn(|| rx.try_recv().ok())
            .filter_map(|packet| {
                let id = Reader::new(&packet).varint().unwrap();
                (matches!(
                    id,
                    out::PLAYER_INFO_UPDATE | out::PLAYER_POSITION | out::ADD_ENTITY
                ) || id == out::SYSTEM_CHAT
                    && String::from_utf8_lossy(&packet).contains("multiplayer.player.joined"))
                .then_some(id)
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        arrival(&mut alice),
        [out::SYSTEM_CHAT, out::PLAYER_INFO_UPDATE, out::ADD_ENTITY]
    );
    assert_eq!(
        arrival(&mut bob),
        [
            out::PLAYER_POSITION,
            out::PLAYER_INFO_UPDATE,
            out::PLAYER_INFO_UPDATE,
            out::ADD_ENTITY
        ]
    );
    game.shutdown();
}

#[test]
fn console_grant_logs_the_advancement_title() {
    let (_dir, mut game, _alice) = joined_game();
    let log = crate::test_log::capture(|| {
        commands::console(
            &mut game,
            "advancement grant alice only minecraft:story/mine_stone",
        );
    });
    assert!(
        log.contains("System chat: Granted the advancement [Stone Age] to alice"),
        "{log}"
    );
    game.shutdown();
}

#[test]
fn whitelist_enforcement_reaches_the_nether_and_kicks_unlisted_operators() {
    let (dir, mut game, mut alice) = joined_game();
    let config = &mut Arc::get_mut(&mut game.shared).unwrap().config;
    config.enforce_whitelist.set(true);
    config.op_permission_level.set(2);
    let mut bob = join_reader(&mut game, 2, "bob");
    game.change_dimension(1, Dimension::Nether, [0., 70., 0.], None, false);
    while bob.try_recv().is_ok() {}
    while alice.try_recv().is_ok() {}
    commands::console(&mut game, "op @a");
    assert_eq!(game.dimension(), Dimension::Overworld);
    assert_eq!(messages(&mut bob, out::COMMANDS).len(), 1);
    commands::console(&mut game, "fetchprofile entity bob");
    commands::console(&mut game, "whitelist add bob");
    commands::console(&mut game, "whitelist on");
    commands::console(&mut game, "deop bob");
    assert_eq!(messages(&mut bob, out::COMMANDS).len(), 1);
    assert_eq!(game.online(), 1);
    let kick = messages(&mut alice, out::DISCONNECT);
    assert_eq!(kick.len(), 1);
    assert!(String::from_utf8_lossy(&kick[0]).contains("multiplayer.disconnect.not_whitelisted"));
    std::fs::write(dir.0.join("whitelist.json"), "[]").unwrap();
    commands::console(&mut game, "whitelist reload");
    let reason = messages(&mut bob, out::DISCONNECT);
    assert_eq!(reason.len(), 1);
    assert!(String::from_utf8_lossy(&reason[0]).contains("multiplayer.disconnect.not_whitelisted"));
    assert_eq!(game.online(), 0);
    game.shutdown();
}

#[test]
fn console_chat_and_moderation_use_the_remote_connection() {
    let (_dir, mut game, mut alice) = joined_game();
    let mut bob = join_reader(&mut game, 2, "bob");
    game.change_dimension(1, Dimension::Nether, [0., 70., 0.], None, false);
    while bob.try_recv().is_ok() {}
    while alice.try_recv().is_ok() {}
    game.enter(Dimension::Overworld);
    game.players[0].client.visibility = glowberry_protocol::packets::config::Visibility::Commands;
    for line in [
        "say hello",
        "me waves",
        "msg bob private",
        "msg alice quiet",
        "kick bob goodbye",
    ] {
        commands::console(&mut game, line);
    }
    assert!(messages(&mut alice, out::DISGUISED_CHAT).is_empty());
    let packets: Vec<_> = std::iter::from_fn(|| bob.try_recv().ok()).collect();
    if let Some(dir) = std::env::var_os("GLOWBERRY_ADMIN_PROBE") {
        let trace = std::fs::read_to_string(std::path::Path::new(&dir).join("kick.log")).unwrap();
        let recorded: Vec<_> = trace
            .lines()
            .filter_map(|line| {
                line.split_once("Reading packet with bytes: ")
                    .map(|(_, packet)| packet)
            })
            .filter_map(|packet| serde_json::from_str::<Vec<u8>>(packet).ok())
            .filter(|p| Reader::new(p).varint().ok() == Some(out::DISGUISED_CHAT))
            .collect();
        let sent: Vec<_> = packets
            .iter()
            .filter(|p| Reader::new(p).varint().unwrap() == out::DISGUISED_CHAT)
            .map(|p| p.to_vec())
            .collect();
        assert_eq!(sent, recorded);
    }
    for (id, text) in [
        (out::DISGUISED_CHAT, "hello"),
        (out::DISGUISED_CHAT, "waves"),
        (out::DISGUISED_CHAT, "private"),
        (out::DISCONNECT, "goodbye"),
    ] {
        assert!(
            packets
                .iter()
                .any(|p| Reader::new(p).varint().unwrap() == id
                    && String::from_utf8_lossy(p).contains(text)),
            "{text}"
        );
    }
    assert_eq!(game.online(), 1);
    commands::console(&mut game, "tp alice ~ ~ ~");
    assert_eq!(
        game.players[0].position,
        game.world.spawn().pos.map(f64::from)
    );
    commands::console(&mut game, "ban-ip alice");
    assert_eq!(game.online(), 0);
    assert_eq!(messages(&mut alice, out::DISCONNECT).len(), 1);
    commands::console(&mut game, "pardon-ip 127.0.0.1");
    assert!(game.shared.admin.write().unwrap().banned_ips().is_empty());
    game.shutdown();
}

#[test]
fn slot_bypass_is_separate_from_operator_permission() {
    let dir = tempfile::tempdir().unwrap();
    let ops = serde_json::json!([
        {"name":"bob","uuid":Uuid::from_u128(2).to_string(),"level":4,"bypassesPlayerLimit":false},
        {"name":"eve","uuid":Uuid::from_u128(3).to_string(),"level":1,"bypassesPlayerLimit":true}
    ]);
    std::fs::write(dir.path().join("ops.json"), ops.to_string()).unwrap();
    let mut game = open_game(dir.path());
    game.shared.config.max_players.set(1);
    let _alice = join_reader(&mut game, 1, "alice");
    game.change_dimension(0, Dimension::Nether, [0., 70., 0.], None, false);
    game.enter(Dimension::Overworld);
    let mut bob = join_reader(&mut game, 2, "bob");
    let rejected = messages(&mut bob, out::DISCONNECT);
    assert_eq!(rejected.len(), 1);
    assert!(String::from_utf8_lossy(&rejected[0]).contains("multiplayer.disconnect.server_full"));
    let _eve = join_reader(&mut game, 3, "eve");
    assert_eq!(game.online(), 2);
    game.shutdown();
}

#[test]
fn console_feedback_obeys_both_broadcast_switches() {
    let (_dir, mut game, mut alice) = joined_game();
    commands::console(&mut game, "op alice");
    while alice.try_recv().is_ok() {}
    let mut next_tick = 1_000;
    let mut broadcasts = |game: &mut Game| {
        commands::console(game, &format!("time set {next_tick}"));
        next_tick += 1_000;
        messages(&mut alice, out::SYSTEM_CHAT)
            .iter()
            .filter(|p| String::from_utf8_lossy(p).contains("chat.type.admin"))
            .count()
    };
    assert_eq!(broadcasts(&mut game), 1);
    Arc::get_mut(&mut game.shared)
        .unwrap()
        .config
        .broadcast_console_to_ops = false;
    assert_eq!(broadcasts(&mut game), 0);
    commands::console(&mut game, "gamerule send_command_feedback false");
    Arc::get_mut(&mut game.shared)
        .unwrap()
        .config
        .broadcast_console_to_ops = true;
    assert_eq!(broadcasts(&mut game), 0);
    game.shutdown();
}

#[test]
fn forced_default_reaches_other_dimensions_but_players_cannot_override_it() {
    let (_dir, mut game, _alice) = joined_game();
    game.shared.config.force_game_mode.set(true);
    let _bob = join_reader(&mut game, 2, "bob");
    game.change_dimension(1, Dimension::Nether, [0., 70., 0.], None, false);
    commands::console(&mut game, "defaultgamemode adventure");
    assert_eq!(game.dimension(), Dimension::Overworld);
    game.handle_packet(0, play::Serverbound::ChangeGameMode(GameMode::Creative));
    game.handle_packet(0, play::Serverbound::LockDifficulty(true));
    assert!(!game.world.difficulty_locked());
    assert_eq!(game.online(), 2);
    assert!(
        game.all_players()
            .all(|p| p.game_mode == GameMode::Adventure)
    );
    game.shutdown();
}

#[test]
fn difficulty_command_updates_level_without_rewriting_server_properties() {
    let (dir, mut game, _alice) = joined_game();
    let properties = dir.0.join("server.properties");
    std::fs::write(&properties, "difficulty=easy\n").unwrap();
    let config = crate::config::Config::load_for_test(&properties, true).unwrap();
    Arc::get_mut(&mut game.shared).unwrap().config = config;

    commands::console(&mut game, "difficulty hard");
    assert_eq!(game.world.difficulty(), glowberry_anvil::Difficulty::Hard);
    let on_disk = std::fs::read_to_string(&properties).unwrap();
    assert!(on_disk.contains("difficulty=easy"));
    assert!(!on_disk.contains("difficulty=hard"));
    game.shutdown();
}

#[test]
fn on_ground_follows_server_gravity_sweep_across_height_band_and_rejoin() {
    let (_dir, mut game, _alice) = joined_game();
    let sign = glowberry_data::BlockId::from_name("minecraft:oak_sign")
        .unwrap()
        .default_state();
    let stick = glowberry_data::ItemId::from_name("minecraft:stick").unwrap();
    game.players[0].inventory.set_slot(
        crate::inventory::HOTBAR.start,
        ItemStack::new(stick, 1, None),
    );
    commands::console(&mut game, "effect give alice haste infinite 255 true");

    // Fresh join onto the flat floor starts airborne on tick 0 while gravity
    // builds to -0.0784, then settles to grounded on tick 1 once loaded.
    let floor = game.players[0].position;
    entity_chunks::tests::load(&mut game, ChunkPos::containing(floor[0], floor[2]));
    game.tick_dimension();
    assert!(!game.players[0].on_ground);
    game.tick_dimension();
    assert!(game.players[0].on_ground);
    assert!(game.dig_progress(0, sign) >= 1.0);

    // Sample the tick-by-tick ground sequence after an accepted teleport at
    // each height. Break speed and saved OnGround always agree with the same
    // ground state.
    let mut sequence = |height: f64, ticks: usize| -> Vec<bool> {
        game.teleport_player(
            0,
            [floor[0], floor[1] + height, floor[2]],
            [0.0; 2],
            [false; 5],
        );
        let id = game.players[0].awaiting_teleport.unwrap();
        game.handle_packet(0, play::Serverbound::AcceptTeleportation(id));
        (0..ticks)
            .map(|_| {
                game.tick_dimension();
                let grounded = game.players[0].on_ground;
                assert_eq!(game.dig_progress(0, sign) >= 1.0, grounded);
                let mut player = game.players.remove(0);
                game.save_player(&mut player);
                let saved = player.data.as_ref().and_then(|d| d.data.bool("OnGround"));
                game.players.insert(0, player);
                assert_eq!(saved, Some(grounded));
                grounded
            })
            .collect()
    };

    // Up to one tick of gravity from rest (0.0784): grounded from tick 1 on.
    for h in [0.0, 0.05, 0.075, 0.0784] {
        assert_eq!(
            sequence(h, 6),
            [false, true, true, true, true, true],
            "h={h}"
        );
    }
    // Between 0.0784 and 0.155232 (two ticks of gravity): alternates every tick.
    for h in [0.0785, 0.09, 0.12, 0.15] {
        assert_eq!(
            sequence(h, 6),
            [false, false, true, false, true, false],
            "h={h}"
        );
    }
    // Between 0.155232 and 0.230527 (three ticks of gravity): period 3.
    for h in [0.16, 0.20] {
        assert_eq!(
            sequence(h, 7),
            [false, false, false, true, false, false, true],
            "h={h}"
        );
    }
    // Between 0.230527 and 0.304317 (four ticks of gravity): period 4.
    assert_eq!(
        sequence(0.30, 9),
        [false, false, false, false, true, false, false, false, true]
    );
    // Above terminal velocity (3.92 blocks/tick): airborne indefinitely.
    assert!(sequence(4.0, 40).into_iter().all(|g| !g));

    // Removing the floor under a stationary player clears on_ground on the next tick.
    game.teleport_player(0, floor, [0.0; 2], [false; 5]);
    let id = game.players[0].awaiting_teleport.unwrap();
    game.handle_packet(0, play::Serverbound::AcceptTeleportation(id));
    game.tick_dimension();
    game.tick_dimension();
    assert!(game.players[0].on_ground);
    let under = BlockPos::new(
        floor[0].floor() as i32,
        floor[1].floor() as i32 - 1,
        floor[2].floor() as i32,
    );
    let saved_block = game.world.block(under);
    game.world.set_block(under, glowberry_data::block::AIR);
    game.tick_dimension();
    assert!(!game.players[0].on_ground);
    game.world.set_block(under, saved_block);
    game.tick_dimension();
    assert!(game.players[0].on_ground);

    // Rejoining restores saved OnGround immediately (including through the
    // initial login position ack), then sweeps from there.
    let air = [floor[0], floor[1] + 4.0, floor[2]];
    let mut saved_air = glowberry_anvil::PlayerData::new(2, WORLD_VERSION);
    saved_air.set_pos(air);
    saved_air.data.insert("OnGround", false);
    let (out, _rx) = play_channel();
    game.join(
        Joining {
            conn: 2,
            ip: std::net::Ipv4Addr::LOCALHOST.into(),
            uuid: Uuid::from_u128(2),
            name: "bob".into(),
            properties: Vec::new(),
            client: ClientInformation::default(),
            out,
        },
        Ok(Some(saved_air)),
    );
    let mut saved_floor = glowberry_anvil::PlayerData::new(3, WORLD_VERSION);
    saved_floor.set_pos(floor);
    saved_floor.data.insert("OnGround", true);
    let (out, _rx) = play_channel();
    game.join(
        Joining {
            conn: 3,
            ip: std::net::Ipv4Addr::LOCALHOST.into(),
            uuid: Uuid::from_u128(3),
            name: "carol".into(),
            properties: Vec::new(),
            client: ClientInformation::default(),
            out,
        },
        Ok(Some(saved_floor)),
    );
    assert!(!game.players[1].on_ground);
    assert!(game.players[2].on_ground);
    let id = game.players[2].awaiting_teleport.unwrap();
    game.handle_packet(2, play::Serverbound::AcceptTeleportation(id));
    assert!(game.players[2].on_ground);
    game.tick_dimension();
    game.tick_dimension();
    assert!(!game.players[1].on_ground);
    assert!(game.players[2].on_ground);

    // Teleporting onto an unloaded chunk stays airborne until that chunk loads.
    let distant = [floor[0] + 512.0, floor[1], floor[2] + 512.0];
    let distant_chunk = ChunkPos::containing(distant[0], distant[2]);
    assert!(game.world.loaded(distant_chunk).is_none());
    game.teleport_player(0, distant, [0.0; 2], [false; 5]);
    let id = game.players[0].awaiting_teleport.unwrap();
    game.handle_packet(0, play::Serverbound::AcceptTeleportation(id));
    game.tick_dimension();
    game.tick_dimension();
    assert!(!game.players[0].on_ground);
    entity_chunks::tests::load(&mut game, distant_chunk);
    game.tick_dimension();
    game.tick_dimension();
    assert!(game.players[0].on_ground);
    game.shutdown();
}

#[test]
fn status_only_and_rotation_only_packets_follow_vanilla_sweep() {
    let (_dir, mut game, _alice) = joined_game();
    let sign = glowberry_data::BlockId::from_name("minecraft:oak_sign")
        .unwrap()
        .default_state();
    let stick = glowberry_data::ItemId::from_name("minecraft:stick").unwrap();
    game.players[0].inventory.set_slot(
        crate::inventory::HOTBAR.start,
        ItemStack::new(stick, 1, None),
    );
    commands::console(&mut game, "effect give alice haste infinite 255 true");

    let floor = game.players[0].position;
    entity_chunks::tests::load(&mut game, ChunkPos::containing(floor[0], floor[2]));
    game.players[0].awaiting_teleport = None;
    game.tick_dimension();
    game.tick_dimension();
    assert!(game.players[0].on_ground);

    // Grounded player sending status-only or rotation-only air applies the flag
    // for the rest of that packet pass, then the tick sweep restores ground.
    for rotation in [None, Some([15.0, 5.0])] {
        game.handle_packet(
            0,
            play::Serverbound::MovePlayer(play::MovePlayer {
                position: None,
                rotation,
                on_ground: false,
            }),
        );
        assert!(!game.players[0].on_ground);
        assert!(game.dig_progress(0, sign) < 1.0);
        game.tick_dimension();
        assert!(game.players[0].on_ground);
        assert!(game.dig_progress(0, sign) >= 1.0);
    }

    // Standing on magma still hurts even if the client sends status-only air,
    // because tick_movement restores on_ground before footing runs.
    let under = BlockPos::new(
        floor[0].floor() as i32,
        floor[1].floor() as i32 - 1,
        floor[2].floor() as i32,
    );
    game.world
        .set_block(under, glowberry_data::block::MAGMA_BLOCK);
    game.players[0].spawn_protection = 0;
    let health_before = game.players[0].vitals.health;
    game.handle_packet(
        0,
        play::Serverbound::MovePlayer(play::MovePlayer {
            position: None,
            rotation: None,
            on_ground: false,
        }),
    );
    game.tick_dimension();
    assert!(game.players[0].vitals.health < health_before);

    // Airborne player sending status-only or rotation-only ground lands for
    // that packet pass (applying fall damage and clearing fall distance), then
    // the tick sweep returns them to air.
    let air = [floor[0], floor[1] + 5.0, floor[2]];
    game.teleport_player(0, air, [0.0; 2], [false; 5]);
    let id = game.players[0].awaiting_teleport.unwrap();
    game.handle_packet(0, play::Serverbound::AcceptTeleportation(id));
    game.tick_dimension();
    game.tick_dimension();
    for rotation in [None, Some([30.0, -10.0])] {
        game.players[0].vitals.health = 20.0;
        game.players[0].vitals.invulnerable_ticks = 0;
        game.players[0].vitals.fall_distance = 6.0;
        game.handle_packet(
            0,
            play::Serverbound::MovePlayer(play::MovePlayer {
                position: None,
                rotation,
                on_ground: true,
            }),
        );
        assert!(game.players[0].on_ground);
        assert_eq!(game.players[0].vitals.fall_distance, 0.0);
        assert_eq!(game.players[0].vitals.health, 17.0);
        game.tick_dimension();
        assert!(!game.players[0].on_ground);
        assert!(game.dig_progress(0, sign) < 1.0);
        assert_eq!(game.players[0].vitals.fall_distance, 0.0);
    }
    game.shutdown();
}

#[test]
fn rcon_output_returns_to_the_client_and_reaches_operators() {
    let (_dir, mut game, mut alice) = joined_game();
    commands::console(&mut game, "op alice");
    while alice.try_recv().is_ok() {}
    let (sender, mut requests) = tokio::sync::mpsc::channel(4);
    let mut run = |game: &mut Game, line: &str| {
        let (reply, output) = tokio::sync::oneshot::channel();
        let line = line.to_owned();
        let request = crate::remote::Request::Command { line, reply };
        assert!(sender.try_send(request).is_ok());
        commands::remote::poll(game, &mut requests);
        let output = output.blocking_recv().unwrap();
        (output, messages(&mut alice, out::SYSTEM_CHAT))
    };
    for (broadcast, line) in [
        (true, "/time set 1000"),
        (false, "execute run time set 2000"),
    ] {
        let config = &mut Arc::get_mut(&mut game.shared).unwrap().config;
        config.broadcast_rcon_to_ops = broadcast;
        config.broadcast_console_to_ops = !broadcast;
        let (output, seen) = run(&mut game, line);
        let ticks = line.split(' ').next_back().unwrap();
        assert_eq!(
            output,
            format!("Set minecraft:overworld to {ticks} tick(s)")
        );
        assert_eq!(seen.len(), usize::from(broadcast));
        assert!(
            seen.iter()
                .all(|p| String::from_utf8_lossy(p).contains("Rcon"))
        );
    }
    assert_eq!(run(&mut game, "say hello").0, "");
    // The console is itself again afterwards.
    commands::console(&mut game, "ban-ip 192.0.2.9");
    let (output, _) = run(&mut game, "banlist ips");
    assert!(
        output.contains("192.0.2.9 was banned by Server"),
        "{output}"
    );
    game.shutdown();
}

#[test]
fn management_waits_for_unknown_players_and_changes_the_view() {
    use crate::remote::{Call, Outcome, Request};
    let (_dir, mut game, mut alice) = joined_game();
    let config = &mut Arc::get_mut(&mut game.shared).unwrap().config;
    config.online_mode = true;
    game.players[0].client.view_distance = 32;
    while alice.try_recv().is_ok() {}
    let (sender, mut requests) = tokio::sync::mpsc::channel(4);
    let mut run = |game: &mut Game, calls: Vec<Call>, profiles| {
        let (reply, outcome) = tokio::sync::oneshot::channel();
        let request = Request::Management {
            calls,
            profiles,
            reply,
        };
        assert!(sender.try_send(request).is_ok());
        commands::remote::poll(game, &mut requests);
        outcome.blocking_recv().unwrap()
    };
    let call = |name, param| Call {
        method: management::METHODS.iter().find(|m| m.name == name).unwrap(),
        param,
    };

    let people = serde_json::json!([{ "player": { "name": "Bob" } }]);
    let calls = vec![
        call("operators/add", people),
        call("serversettings/view_distance/set", 3.into()),
        call("serversettings/view_distance/set", 100.into()),
    ];
    let Outcome::Unknown(calls, unknown, joins) = run(&mut game, calls, None) else {
        panic!("Bob should need a lookup");
    };
    assert_eq!(unknown.len(), 1);
    assert_eq!(
        game.shared.config.view_distance.get(),
        10,
        "nothing ran yet"
    );

    let bob = Uuid::from_u128(2);
    let found = Some((joins, vec![(bob, "Bob".to_owned())]));
    let Outcome::Done(results) = run(&mut game, calls, found) else {
        panic!("a second lookup would never end");
    };
    assert_eq!(
        results[0].as_ref().unwrap()[0]["player"]["id"],
        bob.to_string()
    );
    assert!(game.shared.admin.read().unwrap().is_operator(bob));
    assert_eq!(results[1], Ok(3.into()));
    assert!(results[2].is_err());
    assert_eq!(game.players[0].view.radius, 3);
    assert_eq!(messages(&mut alice, out::SET_CHUNK_CACHE_RADIUS).len(), 1);

    let calls = vec![call("allowlist/add", serde_json::json!([{"name":"Pear"}]))];
    let Outcome::Unknown(calls, _, joins) = run(&mut game, calls, None) else {
        panic!("Pear should need a lookup");
    };
    let _peer = join_reader(&mut game, 3, "Pear");
    game.leave(3, None);
    let stale = Some((joins, vec![(Uuid::from_u128(4), "Pear".into())]));
    assert!(matches!(run(&mut game, calls, stale), Outcome::Done(_)));
    assert_eq!(
        game.shared.admin.read().unwrap().whitelist()[0].uuid,
        Uuid::from_u128(3)
    );
    game.shutdown();
}

#[test]
fn peers_follow_each_view_and_retry_a_busy_connection() {
    use glowberry_data::packets::play::clientbound as packet;
    use glowberry_protocol::Reader;

    let (_dir, mut game, mut alice) = joined_game();
    let mut bob = join_reader(&mut game, 2, "bob");
    let drain = |rx: &mut OutboundReceiver| {
        std::iter::from_fn(|| rx.try_recv().ok())
            .map(|body| Reader::new(&body).varint().unwrap())
            .collect::<Vec<_>>()
    };
    drain(&mut alice);
    drain(&mut bob);
    for player in &mut game.players {
        player.inventory.set_slot(
            36,
            glowberry_protocol::item::ItemStack::new(
                glowberry_data::ItemId::from_name("minecraft:stick").unwrap(),
                1,
                None,
            ),
        );
        player.view.radius = 2;
        player.chunks.sent.insert(ChunkPos { x: 0, z: 0 });
        player.chunks.sent.insert(ChunkPos { x: 2, z: 0 });
    }
    game.players[0].position = [0., 64., 0.];
    game.players[1].position = [33., 64., 0.];
    game.sync_peers();
    assert!(drain(&mut alice).is_empty());
    assert!(drain(&mut bob).is_empty());

    // Only Bob moves. Alice's queue cannot accept a spawn yet.
    game.players[1].position[0] = 32.;
    while game.players[0].out.can_send_bulk() {
        game.players[0].send(&play::RemoveEntities(&[123]));
    }
    game.sync_peers();
    assert!(!drain(&mut alice).contains(&packet::ADD_ENTITY));
    let pairing = drain(&mut bob);
    assert_eq!(pairing.first(), Some(&packet::BUNDLE_DELIMITER));
    assert_eq!(pairing[1], packet::ADD_ENTITY);
    assert_eq!(pairing.last(), Some(&packet::BUNDLE_DELIMITER));
    assert!(pairing.contains(&packet::SET_ENTITY_DATA));
    assert!(pairing.contains(&packet::SET_EQUIPMENT));
    game.sync_peers();
    assert_eq!(drain(&mut alice), pairing);
    assert!(drain(&mut bob).is_empty());

    let view = View {
        center: ChunkPos { x: -5, z: 0 },
        radius: 2,
    };
    game.set_view(0, view);
    drain(&mut alice);
    game.sync_peers();
    assert_eq!(drain(&mut alice), [packet::REMOVE_ENTITIES]);
    assert!(drain(&mut bob).is_empty());
    game.players[1].position[0] = 500.;
    game.sync_peers();
    assert!(drain(&mut alice).is_empty());
    assert_eq!(drain(&mut bob), [packet::REMOVE_ENTITIES]);
    game.players[1].view.radius = 32;
    game.sync_peers();
    assert_eq!(drain(&mut bob), pairing);
    game.leave(1, None);
    let left = drain(&mut bob);
    assert!(left.contains(&packet::REMOVE_ENTITIES));
    assert!(left.contains(&packet::PLAYER_INFO_REMOVE));
    game.shutdown();
}

#[test]
fn paired_players_can_lose_sight_within_a_chunk_or_across_its_edge() {
    let (_dir, mut game, mut alice) = joined_game();
    let mut bob = join_reader(&mut game, 2, "bob");
    for player in &mut game.players {
        player.view.radius = 2;
        player.chunks.sent.insert(ChunkPos { x: 0, z: 0 });
        player.chunks.sent.insert(ChunkPos { x: 2, z: 0 });
    }
    game.players[0].position = [8., 64., 0.];
    game.players[1].position = [40., 64., 0.];
    game.sync_peers();
    assert_eq!(messages(&mut alice, out::ADD_ENTITY).len(), 1);
    assert_eq!(messages(&mut bob, out::ADD_ENTITY).len(), 1);

    // Both axes still fit the radius separately. The diagonal no longer does.
    game.players[1].position[2] = 1.;
    game.sync_peers();
    assert_eq!(messages(&mut alice, out::REMOVE_ENTITIES).len(), 1);
    assert_eq!(messages(&mut bob, out::REMOVE_ENTITIES).len(), 1);

    game.players[1].position[0] = 32.;
    game.sync_peers();
    assert_eq!(messages(&mut alice, out::ADD_ENTITY).len(), 1);
    assert_eq!(messages(&mut bob, out::ADD_ENTITY).len(), 1);
    // Bob steps closer, into a chunk Alice has yet to receive.
    game.players[1].position[0] = 31.;
    game.sync_peers();
    assert_eq!(messages(&mut alice, out::REMOVE_ENTITIES).len(), 1);
    assert!(messages(&mut bob, out::REMOVE_ENTITIES).is_empty());
    game.shutdown();
}

#[test]
fn loading_on_join_and_respawn_blocks_even_kill_until_loaded_or_sixty_ticks() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    let (join, _alice) = queued_join(1, Uuid::new_v4(), "alice");
    game.handle(join);
    let mut wait = crate::world::wait::Wait::new("joining mid-tick");
    while game.players.is_empty() {
        wait.on_world(&game.world);
        game.tick();
    }
    game.apply_packet(0, play::Serverbound::AcceptTeleportation(1));
    for _ in 0..59 {
        game.tick();
    }
    assert!(!game.hurt_from(0, crate::vitals::DamageKind::EnderPearl, 5., None));
    game.kill(0);
    assert!(!game.players[0].vitals.is_dead());
    game.tick();
    game.kill(0);
    assert!(game.players[0].vitals.is_dead());

    game.finish_respawn(0, Dimension::Overworld, [0.5, -60., 0.5], [0.; 2]);
    game.kill(0);
    assert!(!game.players[0].vitals.is_dead());
    game.apply_packet(0, play::Serverbound::PlayerLoaded);
    game.kill(0);
    assert!(game.players[0].vitals.is_dead());
}

#[test]
fn loading_another_dimension_waits_for_the_current_teleport() {
    let (_dir, mut game, alice) = joined_game();
    game.apply_packet(0, play::Serverbound::PlayerLoaded);
    game.change_dimension(0, Dimension::Nether, [0.5, 130., 0.5], [0.; 2], false);
    game.apply_packet(0, play::Serverbound::PlayerLoaded);
    for _ in 0..61 {
        game.tick_dimension();
    }
    let id = game.players[0].awaiting_teleport.unwrap();
    game.apply_packet(0, play::Serverbound::AcceptTeleportation(id - 1));
    assert!(game.hurt_from(0, crate::vitals::DamageKind::EnderPearl, 5., None));
    game.kill(0);
    assert!(!game.players[0].vitals.is_dead());
    // A command can overtake the confirmation waiting in the input queue.
    game.receive(Event::Packet {
        conn: 1,
        packet: play::Serverbound::AcceptTeleportation(id),
        permit: alice.try_admit(64).unwrap(),
    });
    commands::console(&mut game, "kill alice");
    let index = game.locate(1).unwrap();
    assert!(!game.players[index].vitals.is_dead());
    game.finish_input();
    commands::console(&mut game, "kill alice");
    let index = game.locate(1).unwrap();
    assert!(game.players[index].vitals.is_dead());
}
