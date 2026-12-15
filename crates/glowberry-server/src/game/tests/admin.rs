use super::*;
use glowberry_data::packets::play::clientbound as out;
use glowberry_protocol::Reader;

fn messages(rx: &mut OutboundReceiver, id: i32) -> Vec<bytes::Bytes> {
    std::iter::from_fn(|| rx.try_recv().ok())
        .filter(|p| Reader::new(p).varint().unwrap() == id)
        .collect()
}

#[test]
fn administration_reaches_the_nether_and_preserves_operator_exemptions() {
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
    assert_eq!(game.online(), 2);
    std::fs::write(dir.0.join("whitelist.json"), "[]").unwrap();
    commands::console(&mut game, "whitelist reload");
    assert_eq!(game.online(), 1);
    let reason = messages(&mut bob, out::DISCONNECT);
    assert_eq!(reason.len(), 1);
    assert!(String::from_utf8_lossy(&reason[0]).contains("multiplayer.disconnect.not_whitelisted"));
    commands::console(&mut game, "deop alice");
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
    for line in ["say hello", "msg bob private", "kick bob goodbye"] {
        commands::console(&mut game, line);
    }
    let packets: Vec<_> = std::iter::from_fn(|| bob.try_recv().ok()).collect();
    for (id, text) in [
        (out::SYSTEM_CHAT, "chat.type.announcement"),
        (out::SYSTEM_CHAT, "commands.message.display.incoming"),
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
