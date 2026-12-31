//! Use only the public host API. In particular, neither building nor digging
//! reaches inside the game to edit a block or a player's inventory.
#![cfg(feature = "embedded")]

use std::{cell::Cell, path::Path, rc::Rc, sync::OnceLock, time::Duration};

use bytes::{BufMut, BytesMut};
use glowberry_bake::DirSource;
use glowberry_data::{
    block,
    packets::play::{clientbound, serverbound},
};
use glowberry_nbt::{Limits, Tag, read_disk_gzip, read_network_slice, write_disk_gzip};
use glowberry_protocol::{
    Reader, Text, WriteExt, encode,
    frame::MAX_UNCOMPRESSED_LEN,
    packets::block::{BlockChangedAck, BlockPos, BlockUpdate},
    packets::play::SystemChat,
};
use glowberry_server::embedded::{
    Bytes, Content, Embedded, GameMode, LevelType, MemorySource, PlayerId, RuleValue, Settings,
    Source,
};

fn content() -> Content {
    static CONTENT: OnceLock<Content> = OnceLock::new();
    *CONTENT.get_or_init(|| {
        let dir = DirSource::new(Path::new(env!("GLOWBERRY_DATA_DIR"))).unwrap();
        let paths = dir
            .list("data")
            .unwrap()
            .into_iter()
            .map(|name| format!("data/{name}"))
            .chain(["assets/minecraft/lang/en_us.json".to_owned()]);
        let resources = paths.map(|path| {
            let bytes = dir.read(&path).unwrap();
            (path, bytes)
        });
        Content::open(&MemorySource::new(resources)).unwrap()
    })
}

fn body(id: i32, write: impl FnOnce(&mut BytesMut)) -> Bytes {
    let mut out = BytesMut::new();
    out.put_varint(id);
    write(&mut out);
    out.freeze()
}

fn packets(input: &[Bytes], id: i32) -> impl Iterator<Item = Reader<'_>> {
    input.iter().filter_map(move |body| {
        let mut reader = Reader::new(body);
        (reader.varint().unwrap() == id).then_some(reader)
    })
}

fn settings() -> Settings {
    let mut settings = Settings::new(42, 123, || Duration::from_secs(100));
    settings.level_type = LevelType::Flat;
    settings.view_distance = 2;
    settings.simulation_distance = 2;
    settings.game_mode = GameMode::Creative;
    settings
        .game_rules
        .push(("spawn_mobs".into(), RuleValue::Bool(false)));
    settings
}

fn login(host: &mut Embedded, player: PlayerId) -> (Vec<Bytes>, i64) {
    // Allow the usual 30 second login window at 20 ticks per second.
    for ticks in 0..=600 {
        let batch = host.drain(player).unwrap();
        if packets(&batch, clientbound::LOGIN).next().is_some() {
            return (batch, ticks);
        }
        assert!(host.tick());
    }
    panic!("login did not finish");
}

#[test]
fn play_packets_commands_and_anvil_round_trip() {
    let content = content();
    // Keep the builder within reach of the test block.
    let mut config = settings();
    config.generate_structures = false;
    config
        .game_rules
        .push(("respawn_radius".into(), RuleValue::Int(0)));
    let mut host = Embedded::open(content, config).unwrap();
    let player = host.join("Builder", true).unwrap();
    let (mut login, elapsed) = login(&mut host, player);
    assert_eq!(packets(&login, clientbound::LOGIN).count(), 1);
    let mut position = packets(&login, clientbound::PLAYER_POSITION)
        .next()
        .unwrap();
    let accept = body(serverbound::ACCEPT_TELEPORTATION, |out| {
        out.put_varint(position.varint().unwrap());
        out.extend_from_slice(position.bytes(24).unwrap());
        position.bytes(24).unwrap();
        out.extend_from_slice(position.bytes(8).unwrap());
    });
    host.packet(player, &accept).unwrap();
    host.command(player, "/time set 25000").unwrap();
    host.command(player, "/time query day").unwrap();
    host.command(player, "/give @s stone").unwrap();
    host.command(player, "/help").unwrap();
    assert!(host.tick());
    let responses = host.drain(player).unwrap();
    let query = packets(&responses, clientbound::SYSTEM_CHAT).find_map(|mut reader| {
        let mut input = reader.bytes(reader.remaining()).unwrap();
        let tag = read_network_slice(&mut input, Limits::network()).unwrap();
        let text = tag.as_compound()?;
        (text.str("translate")? == "commands.time.query.timeline").then(|| {
            let arg = &text.list("with").unwrap()[1];
            arg.as_compound()
                .and_then(|c| c.get(""))
                .unwrap_or(arg)
                .as_long()
                .unwrap()
        })
    });
    assert_eq!(query, Some(1000));
    assert!(responses.contains(&encode(&SystemChat {
        text: &Text::plain("/stop"),
        overlay: false,
    })));

    host.tick();
    login.extend(responses);
    login.extend(host.drain(player).unwrap());
    assert!(
        packets(&login, clientbound::LEVEL_CHUNK_WITH_LIGHT)
            .any(|mut r| r.bytes(8).unwrap() == [0; 8])
    );
    let pos = BlockPos::new(1, -60, 0);
    let place = body(serverbound::USE_ITEM_ON, |out| {
        out.put_varint(0);
        out.put_i64(BlockPos::new(pos.x, pos.y - 1, pos.z).packed());
        out.put_varint(1);
        out.put_f32(0.5);
        out.put_f32(1.0);
        out.put_f32(0.5);
        out.put_bool(false);
        out.put_bool(false);
        out.put_varint(7);
    });
    host.packet(player, &place).unwrap();
    host.tick();
    let placed = host.drain(player).unwrap();
    assert!(placed.contains(&encode(&BlockUpdate {
        pos,
        state: block::STONE
    })));
    assert!(placed.contains(&encode(&BlockChangedAck(7))));

    let dig = body(serverbound::PLAYER_ACTION, |out| {
        out.put_varint(0);
        out.put_i64(pos.packed());
        out.put_u8(1);
        out.put_varint(8);
    });
    host.command(player, "save-all").unwrap();
    host.packet(player, &dig).unwrap();
    host.tick();
    let broken = host.drain(player).unwrap();
    assert!(broken.contains(&encode(&BlockUpdate {
        pos,
        state: block::AIR
    })));
    assert!(broken.contains(&encode(&BlockChangedAck(8))));
    host.command(player, "summon pig 2 -60 2 {NoAI:1b}")
        .unwrap();
    host.command(player, "worldborder set 80").unwrap();
    host.command(player, "worldborder set 40 10s").unwrap();
    host.command(player, "save-all flush").unwrap();
    for _ in 0..100 {
        assert!(host.tick());
        host.drain(player).unwrap();
    }

    let files = host.finish().unwrap();
    let (_, level) = read_disk_gzip(files["level.dat"].as_slice(), Limits::level_data()).unwrap();
    let data = level.as_compound().unwrap().compound("Data").unwrap();
    assert_eq!(data.long("Time"), Some(104 + elapsed));
    assert_eq!(data.long("LastPlayed"), Some(100_000));
    assert!(files.contains_key("dimensions/minecraft/overworld/region/r.0.0.mca"));
    assert!(files.contains_key("dimensions/minecraft/overworld/entities/r.0.0.mca"));
    let mut restored = settings();
    restored.max_world_size = 128;
    let mut reopened = Embedded::restore(content, restored, files).unwrap();
    let player = reopened.join("Builder", true).unwrap();
    reopened.tick();
    reopened.tick();
    // Entity tracking runs before the chunk send phase. A player can
    // first see the pig on the tick after receiving its chunk.
    reopened.tick();
    let packets_after_save = reopened.drain(player).unwrap();
    // Five seconds of the ten second shrink elapsed before the save.
    assert!(packets_after_save.contains(&encode(
        &glowberry_protocol::packets::play::InitializeBorder {
            center: [0.; 2],
            size: 60.,
            target: 40.,
            ticks: 100,
            limit: 128,
            warning_blocks: 5,
            warning_time: 300,
        }
    )));
    assert!(
        packets(&packets_after_save, clientbound::ADD_ENTITY)
            .next()
            .is_some()
    );
    reopened.command(player, "/stop").unwrap();
    assert!(!reopened.tick());
    reopened.finish().unwrap();
}

#[test]
fn admission_uses_the_role_for_this_login() {
    let mut host = Embedded::open(content(), settings()).unwrap();
    let admin = host.join("Admin", true).unwrap();
    login(&mut host, admin);
    host.command(admin, "whitelist on").unwrap();
    let guest = host.join("Guest", true).unwrap();
    login(&mut host, guest);
    host.leave(guest);
    assert!(
        host.join("Guest", false)
            .unwrap_err()
            .contains("not_whitelisted")
    );
    host.command(admin, "whitelist add Guest").unwrap();
    let guest = host.join("Guest", false).unwrap();
    login(&mut host, guest);
    host.command(guest, "stop").unwrap();
    assert!(host.tick(), "the visitor retained operator privileges");
    host.command(admin, "ban Guest").unwrap();
    host.tick();
    assert!(host.join("Guest", true).unwrap_err().contains("banned"));
    host.command(admin, "pardon Guest").unwrap();
    host.command(admin, "op Guest").unwrap();
    host.tick();
    let replies = host.drain(admin).unwrap();
    assert!(
        packets(&replies, clientbound::SYSTEM_CHAT).any(|mut r| {
            let mut input = r.bytes(r.remaining()).unwrap();
            read_network_slice(&mut input, Limits::network())
                .unwrap()
                .as_compound()
                .and_then(|text| text.str("translate"))
                == Some("commands.op.success")
        }),
        "a banned login must not grant operator privileges"
    );
}

#[test]
fn local_packets_share_the_inbound_budget_and_closed_players_expire() {
    let mut config = settings();
    config.max_players = 2;
    let mut host = Embedded::open(content(), config).unwrap();
    assert!(host.join("Bad Name", false).is_err());
    let admin = host.join("Admin", true).unwrap();
    let guest = host.join("Guest", false).unwrap();
    assert!(host.join("Full", true).unwrap_err().contains("server_full"));
    login(&mut host, admin);
    login(&mut host, guest);
    assert!(host.packet(guest, &[]).is_err());
    assert_eq!(
        host.packet(guest, &vec![0; MAX_UNCOMPRESSED_LEN + 1])
            .unwrap_err(),
        "packet too large"
    );
    let loaded = body(serverbound::PLAYER_LOADED, |_| {});
    for _ in 0..256 {
        host.packet(guest, &loaded).unwrap();
    }
    assert_eq!(
        host.packet(guest, &loaded).unwrap_err(),
        "inbound queue full"
    );
    host.command(admin, "kick Guest").unwrap();
    host.tick();
    assert!(
        packets(&host.drain(guest).unwrap(), clientbound::DISCONNECT)
            .next()
            .is_some()
    );
    assert!(host.drain(guest).is_err());
    let guest = host.join("Guest", false).unwrap();
    host.leave(guest);
    assert!(host.packet(guest, &loaded).is_err());
    assert!(host.join("Next", false).is_ok());
}

#[test]
fn a_stalled_local_receiver_gets_five_seconds_on_the_host_clock() {
    let clock = Rc::new(Cell::new(Duration::ZERO));
    let mut config = settings();
    let now = clock.clone();
    config.clock = Box::new(move || now.get());
    let mut host = Embedded::open(content(), config).unwrap();
    let admin = host.join("Admin", true).unwrap();
    login(&mut host, admin);
    for seconds in [4, 5] {
        // One system chat reply per query. Cross the soft limit of 2,048
        // packets without hitting the hard limit of 8,192.
        for _ in 0..9 {
            for _ in 0..256 {
                host.command(admin, "time query day").unwrap();
            }
            host.tick();
        }
        clock.set(clock.get() + Duration::from_secs(seconds));
        let result = host.drain(admin);
        if seconds == 4 {
            assert!(result.unwrap().len() > 2048);
        } else {
            assert_eq!(result.unwrap_err(), "outbound queue full");
            assert!(host.drain(admin).is_err());
        }
    }
}

#[test]
fn restore_defaults_optional_files_and_checks_the_saved_features() {
    let mut files = Embedded::open(content(), settings())
        .unwrap()
        .finish()
        .unwrap();
    for name in ["game_rules", "world_clocks", "weather"] {
        files.remove(&format!("data/minecraft/{name}.dat")).unwrap();
    }
    let mut server = Embedded::restore(content(), settings(), files).unwrap();
    let mut files = server.snapshot().unwrap();
    let bytes = files.get_mut("level.dat").unwrap();
    let (_, mut level) = read_disk_gzip(bytes.as_slice(), Limits::level_data()).unwrap();
    level
        .as_compound_mut()
        .unwrap()
        .compound_mut("Data")
        .unwrap()
        .insert(
            "enabled_features",
            vec![Tag::string("minecraft:trade_rebalance")],
        );
    bytes.clear();
    write_disk_gzip(bytes, "", &level).unwrap();
    let error = Embedded::restore(content(), settings(), files)
        .err()
        .unwrap();
    assert!(error.contains("minecraft:trade_rebalance"));
}

#[test]
fn invalid_settings_and_incomplete_saves_are_rejected() {
    let mut config = settings();
    config.view_distance = 1;
    assert!(Embedded::open(content(), config).is_err());
    let mut config = settings();
    config
        .game_rules
        .push(("spawn_mobs".into(), RuleValue::Int(1)));
    assert!(Embedded::open(content(), config).is_err());
    let mut files = Embedded::open(content(), settings())
        .unwrap()
        .finish()
        .unwrap();
    files
        .remove("data/minecraft/world_gen_settings.dat")
        .unwrap();
    assert!(Embedded::restore(content(), settings(), files).is_err());
}
