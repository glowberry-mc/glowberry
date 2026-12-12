//! Use only the public host API. In particular, neither building nor digging
//! reaches inside the game to edit a block or a player's inventory.
#![cfg(feature = "embedded")]

use std::{path::Path, time::Duration};

use bytes::{BufMut, Bytes, BytesMut};
use glowberry_bake::{DirSource, Source};
use glowberry_data::{
    block,
    packets::play::{clientbound, serverbound},
};
use glowberry_nbt::{Limits, read_disk_gzip, read_network_slice};
use glowberry_protocol::{
    Reader, Text, WriteExt, encode,
    packets::block::{BlockChangedAck, BlockPos, BlockUpdate},
    packets::play::SystemChat,
};
use glowberry_server::embedded::{
    Content, Embedded, GameMode, LevelType, MemorySource, RuleValue, Settings,
};

fn content() -> Content {
    let dir = DirSource::new(Path::new(env!("GLOWBERRY_DATA_DIR"))).unwrap();
    let resources = dir.list("data").unwrap().into_iter().map(|name| {
        let path = format!("data/{name}");
        let bytes = dir.read(&path).unwrap();
        (path, bytes)
    });
    Content::open(&MemorySource::new(resources)).unwrap()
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

#[test]
fn play_packets_commands_and_anvil_round_trip() {
    let content = content();
    let settings = || {
        let mut settings = Settings::new(42, 123, || Duration::from_secs(100));
        settings.level_type = LevelType::Flat;
        settings.view_distance = 2;
        settings.simulation_distance = 2;
        settings.game_mode = GameMode::Creative;
        settings
            .game_rules
            .push(("spawn_mobs".into(), RuleValue::Bool(false)));
        settings
    };
    let mut host = Embedded::open(content, settings()).unwrap();
    let player = host.join("Builder", true).unwrap();
    let login = host.drain(player).unwrap();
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
    host.command(player, "/time query daytime").unwrap();
    host.command(player, "/give @s stone").unwrap();
    host.command(player, "/help").unwrap();
    assert!(host.tick());
    let responses = host.drain(player).unwrap();
    let query = packets(&responses, clientbound::SYSTEM_CHAT).find_map(|mut reader| {
        let mut input = reader.bytes(reader.remaining()).unwrap();
        let tag = read_network_slice(&mut input, Limits::network()).unwrap();
        let text = tag.as_compound()?;
        (text.str("translate")? == "commands.time.query")
            .then(|| text.list("with").unwrap()[0].as_int().unwrap())
    });
    assert_eq!(query, Some(1000));
    assert!(responses.contains(&encode(&SystemChat {
        text: &Text::plain("/stop"),
        overlay: false,
    })));

    host.tick();
    let chunks = host.drain(player).unwrap();
    assert!(
        packets(&chunks, clientbound::LEVEL_CHUNK_WITH_LIGHT)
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
    host.command(player, "save-all flush").unwrap();
    for _ in 0..100 {
        assert!(host.tick());
        host.drain(player).unwrap();
    }

    let files = host.finish().unwrap();
    let (_, level) = read_disk_gzip(
        files[Path::new("level.dat")].as_slice(),
        Limits::level_data(),
    )
    .unwrap();
    let data = level.as_compound().unwrap().compound("Data").unwrap();
    assert_eq!(data.long("Time"), Some(104));
    assert_eq!(data.long("LastPlayed"), Some(100_000));
    let world = Path::new("dimensions/minecraft/overworld");
    assert!(files.contains_key(&world.join("region/r.0.0.mca")));
    assert!(files.contains_key(&world.join("entities/r.0.0.mca")));
    let mut reopened = Embedded::restore(content, settings(), files).unwrap();
    let player = reopened.join("Builder", true).unwrap();
    reopened.tick();
    reopened.tick();
    // Entity tracking runs before the chunk send phase. A player can
    // first see the pig on the tick after receiving its chunk.
    reopened.tick();
    let packets_after_save = reopened.drain(player).unwrap();
    assert!(
        packets(&packets_after_save, clientbound::ADD_ENTITY)
            .next()
            .is_some()
    );
    reopened.command(player, "/stop").unwrap();
    assert!(!reopened.tick());
    reopened.finish().unwrap();
}
