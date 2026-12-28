use super::*;
use crate::world::wait::Wait;
use glowberry_data::packets::play::{clientbound as out, serverbound as input};
use glowberry_protocol::{
    Reader, WriteExt,
    packets::config::{ResetChat, Visibility},
};

fn capture(label: &str) -> Vec<u8> {
    // The default inputs are synthetic RSA test vectors, signed with OpenSSL.
    // An external recording replaces the whole conversation, including its authority.
    let recorded =
        std::env::var_os("GLOWBERRY_CHAT_PROBE").map(|path| std::fs::read_to_string(path).unwrap());
    let data = recorded
        .as_deref()
        .filter(|_| !label.starts_with("visit-"))
        .unwrap_or(include_str!("chat-inputs.tsv"))
        .lines()
        .find(|line| line.split('\t').next() == Some(label))
        .unwrap();
    let hex = data.split_once('\t').map_or("", |(_, s)| s);
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

fn packet(id: i32, label: &str) -> play::Serverbound {
    let mut buf = Vec::new();
    buf.put_varint(id);
    buf.extend(capture(label));
    play::Serverbound::decode(&buf).unwrap()
}

fn next(rx: &mut OutboundReceiver, id: i32) -> Vec<u8> {
    while let Ok(body) = rx.try_recv() {
        let mut r = Reader::new(&body);
        if r.varint().unwrap() == id {
            return r.bytes(r.remaining()).unwrap().to_vec();
        }
    }
    panic!("missing packet {id}")
}

fn online() -> (TestWorld, Game, OutboundReceiver, OutboundReceiver) {
    let (dir, mut game, mut alice) = joined_game();
    game.players[0].uuid = Uuid::from_u128(1);
    let mut bob = join_reader(&mut game, 2, "bob");
    let config = &mut Arc::get_mut(&mut game.shared).unwrap().config;
    config.online_mode = true;
    config.certificate_keys = vec![capture("authority")];
    assert!(config.secure_chat());
    while alice.try_recv().is_ok() {}
    while bob.try_recv().is_ok() {}
    (dir, game, alice, bob)
}

#[test]
fn two_clients_replay_signed_chat_and_command() {
    if std::env::var_os("GLOWBERRY_CHAT_PROBE").is_none() {
        return;
    }
    let (_dir, mut game, mut alice, mut bob) = online();
    game.handle_packet(0, packet(input::CHAT_SESSION_UPDATE, "session"));
    for rx in [&mut alice, &mut bob] {
        assert_eq!(next(rx, out::PLAYER_INFO_UPDATE), capture("update"));
    }
    let chat = packet(input::CHAT, "chat");
    let play::Serverbound::Chat(data) = &chat else {
        unreachable!()
    };
    let mut buf = bytes::BytesMut::new();
    play::DeleteChat(&data.signatures[0].1).write(&mut buf);
    assert_eq!(buf.as_ref(), capture("delete"));
    buf.clear();
    ResetChat.write(&mut buf);
    assert_eq!(buf.as_ref(), capture("reset"));
    game.handle_packet(0, chat);
    game.handle_packet(0, packet(input::CHAT_COMMAND_SIGNED, "command"));
    for rx in [&mut alice, &mut bob] {
        for label in ["relay0", "relay1"] {
            let expected = capture(label);
            let actual = next(rx, out::PLAYER_CHAT);
            // The final name compound uses Java hash map order. Compare the
            // entire signed prefix as bytes and the name as network NBT.
            let mut name = Vec::new();
            commands::display_name(game.world.board(), &game.players[0])
                .to_nbt()
                .write_network(&mut name);
            let start = expected.len() - name.len() - 1;
            assert_eq!(actual[..start], expected[..start]);
            let decode = |bytes: &[u8]| {
                let mut tail = &bytes[start..];
                let tag =
                    glowberry_nbt::read_network_slice(&mut tail, glowberry_nbt::Limits::network())
                        .unwrap();
                assert_eq!(tail, [0]);
                tag
            };
            assert_eq!(decode(&actual), decode(&expected));
        }
    }
    game.handle_packet(1, packet(input::CHAT_ACK, "ack"));
    assert_eq!(game.online(), 2);
    game.handle_packet(1, packet(input::CHAT_ACK, "ack"));
    assert_eq!(game.online(), 1);
    assert!(
        String::from_utf8_lossy(&next(&mut bob, out::DISCONNECT))
            .contains("chat_validation_failed")
    );
}

#[test]
fn keys_bind_the_account_and_replays_break_the_chain() {
    let (_dir, mut game, mut alice, mut bob) = online();
    game.handle_packet(1, packet(input::CHAT_SESSION_UPDATE, "session"));
    assert!(
        String::from_utf8_lossy(&next(&mut bob, out::DISCONNECT))
            .contains("invalid_public_key_signature")
    );
    while alice.try_recv().is_ok() {}
    game.handle_packet(0, packet(input::CHAT, "chat"));
    game.handle_packet(0, play::Serverbound::ChatCommand("me waves".into()));
    game.handle_packet(0, packet(input::CHAT_SESSION_UPDATE, "session"));
    game.handle_packet(0, packet(input::CHAT, "chat"));
    game.handle_packet(0, packet(input::CHAT, "chat"));
    game.handle_packet(0, packet(input::CHAT_SESSION_UPDATE, "session"));
    game.handle_packet(0, packet(input::CHAT, "chat"));
    for key in [
        "missingProfileKey",
        "invalid_command_signature",
        "invalid_signature",
        "chain_broken",
    ] {
        assert!(
            String::from_utf8_lossy(&next(&mut alice, out::SYSTEM_CHAT)).contains(key),
            "{key}"
        );
    }
}

#[test]
fn hidden_chat_does_not_silence_the_options_warning() {
    let (_dir, mut game, mut alice) = joined_game();
    while alice.try_recv().is_ok() {}
    game.players[0].client.visibility = Visibility::Hidden;
    game.handle_packet(0, packet(input::CHAT, "chat"));
    assert!(
        String::from_utf8_lossy(&next(&mut alice, out::SYSTEM_CHAT))
            .contains("chat.disabled.options")
    );
    game.handle_packet(0, play::Serverbound::ChatCommand("list".into()));
    assert!(alice.try_recv().is_err());
}

#[test]
fn suggestions_selectors_and_whispers_reach_the_other_dimension() {
    let (_dir, mut game, mut alice) = joined_game();
    let mut bob = join_reader(&mut game, 2, "bob");
    game.shared
        .admin
        .write()
        .unwrap()
        .op(game.players[0].uuid, "alice".into());
    game.change_dimension(1, Dimension::Nether, [0.5, 70.0, 0.5], None, false);
    game.enter(Dimension::Overworld);
    while alice.try_recv().is_ok() {}
    while bob.try_recv().is_ok() {}
    game.handle_packet(
        0,
        play::Serverbound::CommandSuggestion {
            id: 1,
            command: "/msg bo".into(),
        },
    );
    assert!(
        next(&mut alice, out::COMMAND_SUGGESTIONS)
            .windows(3)
            .any(|w| w == b"bob")
    );
    commands::execute(&mut game, 0, "team add unused");
    commands::execute(&mut game, 0, "team add red");
    commands::execute(&mut game, 0, "team join red @a");
    commands::execute(&mut game, 0, "team remove unused");
    commands::execute(&mut game, 0, "team modify red prefix '[Red]'");
    commands::execute(
        &mut game,
        0,
        "scoreboard objectives add kills totalKillCount",
    );
    for (input, expected) in [
        ("/team join re", "red"),
        ("/scoreboard players set bo", "bob"),
        ("/scoreboard players set bob ki", "kills"),
        (
            "/scoreboard objectives add jumps minecraft.custom:minecraft.ju",
            "minecraft.custom:minecraft.jump",
        ),
    ] {
        commands::complete(&mut game, 0, 1, input);
        let body = next(&mut alice, out::COMMAND_SUGGESTIONS);
        assert!(
            body.windows(expected.len())
                .any(|window| window == expected.as_bytes()),
            "{input}"
        );
    }
    for command in [
        "say @a",
        "me @a",
        "msg bob @a",
        "tell bob @a",
        "w bob @a",
        "teammsg @a",
        "tm @a",
    ] {
        game.handle_packet(0, play::Serverbound::ChatCommand(command.into()));
        for rx in [&mut alice, &mut bob] {
            let body = next(rx, out::PLAYER_CHAT);
            assert!(body.windows(3).any(|w| w == b"bob"), "{command}");
            assert!(body.windows(5).any(|w| w == b"[Red]"), "{command}");
        }
    }
}

#[test]
fn zero_limits_allow_bursts_and_filters_only_hide_other_players_messages() {
    let (_dir, mut game, mut alice) = joined_game();
    let mut bob = join_reader(&mut game, 2, "bob");
    let config = &mut Arc::get_mut(&mut game.shared).unwrap().config;
    config.chat_spam_threshold_seconds = 0;
    config.command_spam_threshold_seconds = 0;
    game.players[1].client.text_filtering = true;
    while bob.try_recv().is_ok() {}
    while alice.try_recv().is_ok() {}
    for _ in 0..12 {
        game.masks = Some(vec![filter::Mask::Hide]);
        game.handle_packet(0, packet(input::CHAT, "chat"));
        game.handle_packet(0, play::Serverbound::ChatCommand("list".into()));
        next(&mut alice, out::PLAYER_CHAT);
        assert!(
            String::from_utf8_lossy(&next(&mut alice, out::SYSTEM_CHAT))
                .contains("chat.filtered_full")
        );
    }
    assert!(bob.try_recv().is_err());
    assert_eq!(game.online(), 2);
}

#[test]
fn renewal_resets_the_chain_but_keeps_recipient_indices_and_pending_messages() {
    let (_dir, mut game, _alice, mut bob) = online();
    for (session, message) in [("session", "chat"), ("renewal", "renewed")] {
        game.handle_packet(0, packet(input::CHAT_SESSION_UPDATE, session));
        game.handle_packet(0, packet(input::CHAT, message));
        let body = next(&mut bob, out::PLAYER_CHAT);
        let mut reader = Reader::new(&body);
        assert_eq!(reader.varint().unwrap(), i32::from(session == "renewal"));
        assert_eq!(reader.uuid().unwrap(), Uuid::from_u128(1));
        assert_eq!(reader.varint().unwrap(), 0);
    }
    game.handle_packet(1, play::Serverbound::ChatAck(2));
    assert_eq!(game.online(), 2);
    game.handle_packet(0, packet(input::CHAT_SESSION_UPDATE, "session"));
    assert_eq!(game.online(), 1);
}

#[test]
fn filter_worker_preserves_sender_echo_and_hides_the_message_from_a_filtered_reader() {
    use std::io::{BufRead, BufReader, Read, Write};
    let (_dir, mut game, mut alice) = joined_game();
    let mut bob = join_reader(&mut game, 2, "bob");
    game.players[1].client.text_filtering = true;
    let service = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let config = &mut Arc::get_mut(&mut game.shared).unwrap().config;
    config.text_filtering_config = serde_json::json!({
        "apiServer": format!("http://{}/ignored", service.local_addr().unwrap()),
        "apiKey": "test"
    })
    .to_string();
    game.filter = filter::Worker::new(config);
    while alice.try_recv().is_ok() {}
    while bob.try_recv().is_ok() {}
    game.handle(Event::Packet {
        conn: 1,
        packet: packet(input::CHAT, "chat"),
        permit: alice.try_admit(300).unwrap(),
    });
    service.set_nonblocking(true).unwrap();
    let wait = Wait::new("the filter");
    let mut socket = loop {
        match service.accept() {
            Ok((stream, _)) => {
                stream
                    .set_read_timeout(Some(Duration::from_secs(600)))
                    .unwrap();
                break BufReader::new(stream);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => wait.on_thread(),
            Err(e) => panic!("{e}"),
        }
    };
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        assert_ne!(socket.read_line(&mut headers).unwrap(), 0);
    }
    assert!(headers.starts_with("POST /v1/chat "));
    let headers = headers.to_ascii_lowercase();
    let len = headers
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .unwrap()
        .parse()
        .unwrap();
    let mut body = vec![0; len];
    socket.read_exact(&mut body).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body).unwrap()["text"],
        "hello"
    );
    socket
        .get_mut()
        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
        .unwrap();

    while game.players[0].chat_index == 0 {
        wait.on_thread();
        game.filtered();
    }
    next(&mut alice, out::PLAYER_CHAT);
    assert!(
        String::from_utf8_lossy(&next(&mut alice, out::SYSTEM_CHAT)).contains("chat.filtered_full")
    );
    assert!(bob.try_recv().is_err());
}

#[test]
fn refused_whispers_count_towards_command_spam() {
    let (_dir, mut game, mut alice, _bob) = online();
    let burst: Vec<_> = (0..12)
        .map(|_| Event::Packet {
            conn: 1,
            packet: play::Serverbound::ChatCommand("msg bob hi".into()),
            permit: alice.try_admit(32).unwrap(),
        })
        .collect();
    for (i, event) in burst.into_iter().enumerate() {
        game.handle(event);
        assert_eq!(game.online(), if i < 9 { 2 } else { 1 });
    }
    for _ in 0..10 {
        assert!(
            String::from_utf8_lossy(&next(&mut alice, out::SYSTEM_CHAT))
                .contains("chat.disabled.invalid_command_signature")
        );
    }
    assert!(
        String::from_utf8_lossy(&next(&mut alice, out::DISCONNECT)).contains("disconnect.spam")
    );
}

#[test]
fn stalled_filter_preserves_order_without_blocking_another_players_commands() {
    let (_dir, mut game, mut alice) = joined_game();
    let mut bob = join_reader(&mut game, 2, "bob");
    game.players[1].client.text_filtering = true;
    // Leave the listening socket unanswered until after the queue overflows.
    let service = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let config = &mut Arc::get_mut(&mut game.shared).unwrap().config;
    config.command_spam_threshold_seconds = 0;
    config.text_filtering_config = serde_json::json!({
        "apiServer": format!("http://{}", service.local_addr().unwrap()),
        "apiKey": "test"
    })
    .to_string();
    game.filter = filter::Worker::new(config);
    while alice.try_recv().is_ok() {}
    while bob.try_recv().is_ok() {}
    let command = |conn, rx: &OutboundReceiver, cmd: &str| Event::Packet {
        conn,
        packet: play::Serverbound::ChatCommand(cmd.into()),
        permit: rx.try_admit(64).unwrap(),
    };
    game.handle(command(1, &alice, "me first"));
    game.handle(command(1, &alice, "list"));
    game.handle(command(2, &bob, "list"));
    assert!(
        String::from_utf8_lossy(&next(&mut bob, out::SYSTEM_CHAT))
            .contains("commands.list.players")
    );
    assert!(alice.try_recv().is_err());
    for i in 0..40 {
        game.handle(command(1, &alice, &format!("me later{i}")));
    }
    assert_eq!(game.online(), 2);
    assert!(String::from_utf8_lossy(&next(&mut alice, out::PLAYER_CHAT)).contains("first"));
    assert!(
        String::from_utf8_lossy(&next(&mut alice, out::SYSTEM_CHAT)).contains("chat.filtered_full")
    );
    assert!(
        String::from_utf8_lossy(&next(&mut alice, out::SYSTEM_CHAT))
            .contains("commands.list.players")
    );
    assert!(String::from_utf8_lossy(&next(&mut alice, out::PLAYER_CHAT)).contains("later0"));
    assert!(bob.try_recv().is_err());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn reconfiguration_keeps_the_snapshot_but_starts_a_fresh_chat_session() {
    use glowberry_mod_api::ClientAction;
    let (_dir, mut game, mut old) = joined_game();
    let uuid = Uuid::from_u128(1);
    game.players[0].uuid = uuid;
    let config = &mut Arc::get_mut(&mut game.shared).unwrap().config;
    config.online_mode = true;
    config.certificate_keys = vec![capture("visit-authority")];
    game.handle_packet(0, packet(input::CHAT_SESSION_UPDATE, "visit-session"));
    for label in ["visit-first", "visit-acknowledged"] {
        game.handle_packet(0, packet(input::CHAT, label));
        next(&mut old, out::PLAYER_CHAT);
    }
    let spam = game.players[0].chat_spam;
    assert!(spam > 0);
    commands::console(&mut game, "item replace entity alice hotbar.0 with stone 3");
    assert!(game.client_action(0, client::Owner::Native(0), ClientAction::Reconfigure));
    game.finish_input();
    assert_eq!(game.online(), 0);

    let (Event::Join(mut joining), mut returned) = queued_join(2, uuid, "alice") else {
        unreachable!()
    };
    joining.out.returning = Some(old.visit().unwrap());
    game.handle(Event::Join(joining));
    finish_join(&mut game, 2);
    game.handle(Event::Packet {
        conn: 1,
        packet: play::Serverbound::AcceptTeleportation(1),
        permit: old.try_admit(32).unwrap(),
    });
    let player = &game.players[0];
    assert_eq!(game.online(), 1);
    assert_eq!(player.chat_spam, spam);
    assert_eq!(player.inventory.main_hand().count(), 3);
    assert_eq!(player.awaiting_teleport, Some(1));

    // Same signed profile key, new session UUID and empty last-seen window.
    let play::Serverbound::ChatSession(mut session) =
        packet(input::CHAT_SESSION_UPDATE, "visit-session")
    else {
        unreachable!()
    };
    session.id = Uuid::from_u128(10);
    game.handle_packet(0, play::Serverbound::ChatSession(session));
    game.handle_packet(0, packet(input::CHAT, "visit-returned"));
    let body = next(&mut returned, out::PLAYER_CHAT);
    let mut reader = Reader::new(&body);
    assert_eq!(reader.varint().unwrap(), 0);
    assert_eq!(reader.uuid().unwrap(), uuid);
    assert_eq!(reader.varint().unwrap(), 0);
    assert!(reader.bool().unwrap());
}
