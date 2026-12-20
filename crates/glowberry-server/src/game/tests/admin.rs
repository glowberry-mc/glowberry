use super::*;
use glowberry_data::packets::play::clientbound as out;
use glowberry_protocol::Reader;

fn messages(rx: &mut OutboundReceiver, id: i32) -> Vec<bytes::Bytes> {
    std::iter::from_fn(|| rx.try_recv().ok())
        .filter(|p| Reader::new(p).varint().unwrap() == id)
        .collect()
}

#[test]
fn console_grant_logs_the_advancement_title() {
    let (dir, mut game, _alice) = joined_game();
    let path = dir.0.join("console.log");
    let subscriber = tracing_subscriber::fmt()
        .with_writer(std::fs::File::create(&path).unwrap())
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        commands::console(
            &mut game,
            "advancement grant alice only minecraft:story/mine_stone",
        );
    });
    let log = std::fs::read_to_string(path).unwrap();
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
    config.enforce_whitelist = true;
    config.op_permission_level = 2;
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
    Arc::get_mut(&mut game.shared).unwrap().config.max_players = 1;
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
    let mut broadcasts = |game: &mut Game| {
        commands::console(game, "time set day");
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
    Arc::get_mut(&mut game.shared)
        .unwrap()
        .config
        .force_game_mode = true;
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
fn starting_on_ground_follows_collision_across_join_teleport_and_rejoin() {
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

    // Fresh join onto the flat floor settles to grounded once its chunk loads
    // and breaks the sign instantly.
    let floor = game.players[0].position;
    entity_chunks::tests::load(&mut game, ChunkPos::containing(floor[0], floor[2]));
    game.tick_dimension();
    assert!(game.players[0].on_ground);
    assert!(game.dig_progress(0, sign) >= 1.0);

    // Teleporting into the air clears on_ground without waiting for a movement packet.
    let air = [floor[0], floor[1] + 1.0, floor[2]];
    game.teleport_player(0, air, [0.0; 2], [false; 5]);
    assert!(!game.players[0].on_ground);
    assert!(game.dig_progress(0, sign) < 1.0);

    // Small gaps below vanilla's one-tick gravity step stay grounded; 0.08+ is airborne.
    game.teleport_player(
        0,
        [floor[0], floor[1] + 0.05, floor[2]],
        [0.0; 2],
        [false; 5],
    );
    assert!(game.players[0].on_ground);
    assert!(game.dig_progress(0, sign) >= 1.0);
    game.teleport_player(
        0,
        [floor[0], floor[1] + 0.08, floor[2]],
        [0.0; 2],
        [false; 5],
    );
    assert!(!game.players[0].on_ground);
    assert!(game.dig_progress(0, sign) < 1.0);

    // Teleporting back onto the floor restores on_ground immediately.
    game.teleport_player(0, floor, [0.0; 2], [false; 5]);
    assert!(game.players[0].on_ground);
    assert!(game.dig_progress(0, sign) >= 1.0);

    // Rejoining saved in the air starts airborne; saved on the floor starts grounded.
    let mut saved_air = glowberry_anvil::PlayerData::new(2, WORLD_VERSION);
    saved_air.set_pos(air);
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
    assert!(!game.players[1].on_ground);

    let mut saved_floor = glowberry_anvil::PlayerData::new(3, WORLD_VERSION);
    saved_floor.set_pos(floor);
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
    assert!(game.players[2].on_ground);

    // Teleporting onto an unloaded chunk's floor settles once that chunk loads.
    let distant = [floor[0] + 512.0, floor[1], floor[2] + 512.0];
    let distant_chunk = ChunkPos::containing(distant[0], distant[2]);
    assert!(game.world.loaded(distant_chunk).is_none());
    game.teleport_player(0, distant, [0.0; 2], [false; 5]);
    assert!(!game.players[0].on_ground);
    assert!(game.players[0].ground_unchecked);
    entity_chunks::tests::load(&mut game, distant_chunk);
    game.tick_dimension();
    assert!(game.players[0].on_ground);
    assert!(!game.players[0].ground_unchecked);
    game.shutdown();
}
