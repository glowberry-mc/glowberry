use crate::world::wait::Wait;
use std::{fs, path::Path};

use crate::net::{OutboundReceiver, play_channel};
use bytes::Bytes;
use glowberry_data::packets::play::clientbound;
use glowberry_protocol::{Reader, packets::play};
use uuid::Uuid;

use super::{cache::install_test_module, *};
use crate::game::{
    Joining,
    entity_chunks::tests::{TestWorld, open_game},
};

const CHAT_PLUGIN: &str = r#"
    (module
        (import "glowberry" "send_message" (func $send (param i32 i32 i32) (result i32)))
        (memory (export "memory") 1)
        (data (i32.const 64) "Filtered")
        (func (export "glowberry_abi") (result i32) i32.const 1)
        (func (export "glowberry_buffer") (param i32) (result i32) i32.const 0)
        (func (export "on_chat") (param $player i32) (param $text i32) (param $len i32) (result i32)
            local.get $len i32.const 4 i32.eq
            local.get $text i32.load8_u i32.const 109 i32.eq
            i32.and
            if (result i32)
                local.get $player i32.const 64 i32.const 8 call $send drop
                i32.const 1
            else
                i32.const 0
            end))
"#;

fn command_plugin(name: &str, x: f64, extra: &str) -> String {
    format!(
        r#"
        (module
            (import "glowberry" "register_command" (func $register (param i32 i32 i32 i32) (result i32)))
            (import "glowberry" "teleport" (func $teleport (param i32 f64 f64 f64 i32) (result i32)))
            (memory (export "memory") 1)
            (data (i32.const 0) "{name}")
            (func (export "glowberry_abi") (result i32) i32.const 1)
            (func (export "glowberry_init")
                i32.const 0 i32.const {length} i32.const 2 i32.const 7
                call $register if unreachable end)
            (func (export "glowberry_command") (param i32) (param i32)
                local.get 1 i32.const 7 i32.ne if unreachable end
                local.get 0 f64.const {x} f64.const 150 f64.const -3.5 i32.const 1
                call $teleport if unreachable end
                {extra}))
        "#,
        length = name.len(),
    )
}

fn scratch() -> TestWorld {
    TestWorld(std::env::temp_dir().join(format!("glowberry-plugins-{}", Uuid::new_v4())))
}

fn load(dir: &Path) -> Game {
    let mut game = open_game(dir);
    game.plugins = Host::load(&dir.join("plugins"));
    game.sync_plugins();
    game
}

fn join(game: &mut Game, name: &str, op: bool) -> OutboundReceiver {
    let uuid = Uuid::new_v4();
    if op {
        game.shared.admin.write().unwrap().op(uuid, name.to_owned());
    }
    let (out, mut messages) = play_channel();
    game.join(
        Joining {
            conn: game.players.len() as u64,
            ip: "127.0.0.1".parse().unwrap(),
            uuid,
            name: name.to_owned(),
            properties: Vec::new(),
            client: Default::default(),
            out,
        },
        Ok(None),
    );
    drain(&mut messages);
    messages
}

fn drain(messages: &mut OutboundReceiver) -> Vec<(i32, Bytes)> {
    let mut packets = Vec::new();
    while let Ok(bytes) = messages.try_recv() {
        let id = Reader::new(&bytes).varint().unwrap();
        packets.push((id, bytes));
    }
    packets
}

fn run(game: &mut Game, source: usize, command: &str) {
    game.handle_packet(source, play::Serverbound::ChatCommand(command.to_owned()));
}

#[test]
fn empty_or_missing_directory_needs_no_runtime_or_cache() {
    let dir = scratch();
    let engines = cache::ENGINE_CREATIONS.get();
    assert!(Host::load(&dir.0).is_none());
    fs::create_dir(&dir.0).unwrap();
    // Compiled artifacts dropped in the plugin folder are never candidates.
    fs::write(dir.0.join("alien.cwasm"), b"not trusted").unwrap();
    assert!(Host::load(&dir.0).is_none());
    assert!(!dir.0.join(".cache").exists());
    assert_eq!(cache::ENGINE_CREATIONS.get(), engines);
}

#[test]
fn loads_a_cached_plugin_and_executes_its_op_command() {
    let dir = scratch();
    install_test_module(
        &dir.0.join("plugins"),
        "jump",
        &command_plugin("jump", 12.5, ""),
    );
    let mut game = load(&dir.0);
    let mut out = join(&mut game, "alice", true);
    let _bob = join(&mut game, "bob", false);
    let before = game.players[1].position;
    run(&mut game, 1, "jump");
    assert_eq!(game.players[1].position, before);
    drain(&mut out);

    game.players[0].yaw = 33.0;
    game.players[0].pitch = -17.0;
    run(&mut game, 0, "jump:jump");
    assert_eq!(game.players[0].position, [12.5, 150.0, -3.5]);
    assert_eq!((game.players[0].yaw, game.players[0].pitch), (33.0, -17.0));

    let packets = drain(&mut out);
    let (teleport, _) = packets.first().unwrap();
    assert_eq!(*teleport, clientbound::PLAYER_POSITION);
    assert!(packets.iter().any(|(id, packet)| {
        *id == clientbound::SYSTEM_CHAT
            && packet
                .windows(b"commands.teleport.success.location.single".len())
                .any(|bytes| bytes == b"commands.teleport.success.location.single")
    }));
}

#[test]
fn a_chat_handler_can_cancel_the_relay_and_send_feedback() {
    let dir = scratch();
    install_test_module(&dir.0.join("plugins"), "filter", CHAT_PLUGIN);
    let mut game = load(&dir.0);
    let mut alice = join(&mut game, "alice", false);
    let mut bob = join(&mut game, "bob", false);
    drain(&mut alice);

    game.handle_packet(
        0,
        play::Serverbound::Chat(Box::new(play::ChatInput {
            text: "mute".into(),
            ..Default::default()
        })),
    );
    let packets = drain(&mut alice);
    assert_eq!(packets.len(), 1);
    assert_eq!(packets[0].0, clientbound::SYSTEM_CHAT);
    assert!(packets[0].1.windows(8).any(|bytes| bytes == b"Filtered"));
    assert!(drain(&mut bob).is_empty());

    game.handle_packet(
        0,
        play::Serverbound::Chat(Box::new(play::ChatInput {
            text: "hello".into(),
            ..Default::default()
        })),
    );
    assert_eq!(drain(&mut alice)[0].0, clientbound::PLAYER_CHAT);
    assert_eq!(drain(&mut bob)[0].0, clientbound::PLAYER_CHAT);
}

#[test]
fn fuel_and_memory_traps_discard_actions_and_unload_the_offender() {
    let dir = scratch();
    let plugins = dir.0.join("plugins");
    install_test_module(
        &plugins,
        "busy",
        &command_plugin("busy", 12.5, "(loop br 0)"),
    );
    install_test_module(
        &plugins,
        "grow",
        &command_plugin("grow", 23.5, "i32.const 128 memory.grow drop"),
    );
    let mut game = load(&dir.0);
    let mut out = join(&mut game, "alice", true);
    let before = game.players[0].position;

    run(&mut game, 0, "busy");
    assert_eq!(game.players[0].position, before);
    assert_eq!(game.plugins.as_ref().unwrap().plugins[0].name, "grow");
    run(&mut game, 0, "grow");
    assert_eq!(game.players[0].position, before);
    assert!(game.plugins.is_none());
    let packets = drain(&mut out);
    assert!(
        packets
            .iter()
            .all(|(id, _)| *id != clientbound::PLAYER_POSITION)
    );

    run(&mut game, 0, "list");
    assert_eq!(drain(&mut out)[0].0, clientbound::SYSTEM_CHAT);
}

fn reload(game: &mut Game, dir: &Path, name: &str) {
    let player = game.players[0].entity_id;
    let engine = game
        .plugins
        .as_ref()
        .and_then(|host| host.engine())
        .cloned();
    game.plugin_reload =
        Some(Reload::start(dir.to_owned(), name.to_owned(), player, engine).unwrap());
    let wait = Wait::new("the plugin to reload");
    while game.plugin_reload.is_some() {
        wait.on_thread();
        game.finish_plugin_reload();
    }
}

#[test]
fn reload_replaces_commands_only_after_a_successful_load() {
    let dir = scratch();
    let plugins = dir.0.join("plugins");
    install_test_module(&plugins, "travel", &command_plugin("first", 12.5, ""));
    let mut game = load(&dir.0);
    let mut out = join(&mut game, "alice", true);

    install_test_module(&plugins, "travel", "(module)");
    reload(&mut game, &plugins, "travel");
    assert!(
        drain(&mut out)
            .iter()
            .all(|(id, _)| *id != clientbound::COMMANDS)
    );
    run(&mut game, 0, "first");
    assert_eq!(game.players[0].position[0], 12.5);
    drain(&mut out);

    install_test_module(&plugins, "travel", &command_plugin("second", 23.5, ""));
    reload(&mut game, &plugins, "travel");
    assert!(
        drain(&mut out)
            .iter()
            .any(|(id, _)| *id == clientbound::COMMANDS)
    );
    run(&mut game, 0, "first");
    assert_eq!(game.players[0].position[0], 12.5);
    run(&mut game, 0, "second");
    assert_eq!(game.players[0].position[0], 23.5);

    fs::remove_file(plugins.join("travel.wasm")).unwrap();
    reload(&mut game, &plugins, "travel");
    assert!(game.plugins.is_none());
    run(&mut game, 0, "second");
    assert_eq!(game.players[0].position[0], 23.5);
}

#[test]
fn empty_client_updates_need_no_memory_and_failed_visits_refuse_writes() {
    use glowberry_mod_api::{ClientAction, ClientEvent};
    for observes in [false, true] {
        let dir = scratch();
        let callback = if observes {
            r#"(memory (export "memory") 1)
               (func (export "glowberry_client_buffer") (result i32) i32.const 0)
               (func (export "on_client") (param i32 i32 i32 i32)
                   local.get 0 call $switch i32.eqz if unreachable end)"#
        } else {
            ""
        };
        let wat = format!(
            r#"(module
            (import "glowberry" "client_update" (func $update (param i32 i32 i32 i32 i32 i32) (result i32)))
            (func (export "glowberry_abi") (result i32) i32.const 1)
            (func $switch (param i32) (result i32)
                local.get 0 i32.const 6 i32.const 0 i32.const 0 i32.const 0 i32.const 0 call $update)
            (func (export "glowberry_command") (param i32 i32)
                local.get 0 call $switch if unreachable end)
            {callback})"#
        );
        install_test_module(&dir.0, "visit", &wat);
        let mut host = Host::load(&dir.0).unwrap();
        let dispatch = host.command(0, 1, 0);
        let [Action::Client(id, ClientAction::Reconfigure)] = dispatch.actions[..] else {
            panic!("switch refused");
        };
        if observes {
            let event = ClientEvent::Cookie {
                key: "test:key",
                value: None,
            };
            let reply = host.reply(id, 1, false, event);
            assert!(!reply.unloaded && reply.actions.is_empty());
        }
    }
}
