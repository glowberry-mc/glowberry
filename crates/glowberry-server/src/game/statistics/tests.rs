use crate::{
    game::{
        Game, Joining, commands,
        entity_chunks::tests::{join_probe, load, open_game},
    },
    net::{OutboundReceiver, play_channel},
    player_data::Statistics,
    world::chunk::ChunkPos,
};
use glowberry_data::{ItemId, block};
use glowberry_protocol::{
    Clientbound, Reader,
    item::{Component, ComponentType, ItemStack},
    packets::{
        block::{BlockPos, Hand},
        play,
    },
};
use std::time::{Duration, Instant};

fn counters(bytes: &[u8]) -> Vec<(i32, i32, i32)> {
    let mut input = Reader::new(bytes);
    let mut entries: Vec<_> = (0..input.varint().unwrap())
        .map(|_| {
            (
                input.varint().unwrap(),
                input.varint().unwrap(),
                input.varint().unwrap(),
            )
        })
        .collect();
    assert_eq!(input.remaining(), 0);
    entries.sort_unstable();
    entries
}

fn compare_packet(game: &mut Game, packets: &mut OutboundReceiver, hex: &str) {
    game.handle_packet(
        0,
        play::Serverbound::ClientCommand(play::ClientCommand::RequestStats),
    );
    let bytes: Vec<_> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    while let Ok(body) = packets.try_recv() {
        let mut input = Reader::new(&body);
        if input.varint().unwrap() == play::AwardStats::ID {
            assert_eq!(
                counters(&body[body.len() - input.remaining()..]),
                counters(&bytes)
            );
            return;
        }
    }
    panic!("missing statistics packet");
}

fn reconnect(game: &mut Game) -> OutboundReceiver {
    let (out, packets) = play_channel();
    let player = &game.players[0];
    let join = Joining {
        conn: player.conn + 1,
        uuid: player.uuid,
        name: player.name.clone(),
        ip: std::net::Ipv4Addr::LOCALHOST.into(),
        properties: Vec::new(),
        client: Default::default(),
        out,
    };
    game.leave(player.conn, None);
    game.begin_join(join);
    let deadline = Instant::now() + Duration::from_secs(10);
    while game.players.is_empty() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
        game.world.tick();
        game.finish_joins();
    }
    packets
}

#[test]
fn statistics_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_STATS_TRACE") else {
        return;
    };
    let recording = std::fs::read_to_string(path).unwrap();
    let (actions, json) = recording.split_once("json ").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    load(&mut game, ChunkPos { x: 0, z: 0 });
    let pos = [8.5, 100., 8.756];
    let mut packets = join_probe(&mut game, pos);
    let player = &mut game.players[0];
    let uuid = player.uuid;
    player.awaiting_teleport = None;
    player.on_ground = true;
    game.shared
        .admin
        .write()
        .unwrap()
        .op(uuid, player.name.clone());
    player.tick_statistics(&game.entities);
    game.tick_sleep(0);
    game.moved(0, [8.5, 100., 8.5], true);
    let stack = |name, count| ItemStack::new(ItemId::from_name(name).unwrap(), count, None);
    let inventory = &mut game.players[0].inventory;
    for slot in 9..45 {
        inventory.set_slot(slot, stack("stone", 64));
    }
    inventory.set_slot(36, stack("dirt", 62));
    game.spawn_item(pos, [0.; 3], stack("dirt", 7), 0, None);
    game.pick_up_items(0);
    for line in actions.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields[..] {
            ["partial", left, held] => {
                let inv = &mut game.players[0].inventory;
                assert_eq!(inv.main_hand().count(), held.parse::<i32>().unwrap());
                let items = game.entities.items_in(&game.players[0].hitbox());
                assert_eq!(
                    game.entities.item(items[0]).stack.count(),
                    left.parse::<i32>().unwrap()
                );
                game.players[0].inventory.set_slot(36, stack("dirt", 63));
                game.drop_from_player(0, stack("dirt", 1), false);
                game.players[0].inventory.set_slot(37, ItemStack::EMPTY);
                game.pick_up_items(0);
                let at = BlockPos::new(8, 100, 9);
                game.world.set_block(at, block::DIRT);
                assert!(game.destroy_block(0, at));
                game.players[0].inventory.set_slot(36, stack("apple", 1));
                game.start_eating(0, Hand::Main, 36);
                assert!(game.players[0].draw.is_none());
            }
            ["before" | "packet", hex] => compare_packet(&mut game, &mut packets, hex),
            [
                "xp",
                level,
                total,
                progress,
                points,
                damage,
                ref action @ ..,
            ] => {
                match action {
                    ["repair"] => {
                        game.players[0].inventory.set_slot(
                            36,
                            crate::game::bows::tests::enchanted("iron_pickaxe", "mending", 1)
                                .with_component(
                                    ComponentType::from_name("minecraft:damage").unwrap(),
                                    Some(Component::Integer(5)),
                                ),
                        );
                        game.add_experience_orb(pos, 6);
                        game.pick_up_orbs();
                    }
                    ["reconnect"] => packets = reconnect(&mut game),
                    ["death"] => game.kill(0),
                    _ => commands::execute(&mut game, 0, &action.join(" ").replace("Tester", "@s")),
                }
                let xp = game.players[0].experience;
                assert_eq!(
                    (xp.level, xp.total, xp.points()),
                    (
                        level.parse().unwrap(),
                        total.parse().unwrap(),
                        points.parse().unwrap()
                    ),
                    "{line}"
                );
                assert_eq!(xp.progress, progress.parse::<f32>().unwrap(), "{line}");
                assert_eq!(
                    game.players[0]
                        .inventory
                        .main_hand()
                        .integer_component("minecraft:damage", Some(0))
                        .unwrap_or_default(),
                    damage.parse::<i32>().unwrap(),
                    "{line}"
                );
            }
            _ => panic!("{line}"),
        }
    }
    game.save_and_flush();
    let saved = std::fs::read(dir.path().join(Statistics::path(uuid.as_u128()))).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&saved).unwrap(),
        serde_json::from_str::<serde_json::Value>(json).unwrap()
    );
    game.shutdown();
}
