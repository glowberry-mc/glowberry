use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use glowberry_anvil::{RuleValue, gamerules::find_rule};
use glowberry_nbt::Compound;
use glowberry_protocol::encode;
use uuid::Uuid;

use super::*;
use crate::{
    game::{
        Joining,
        entity_chunks::tests::{TestWorld, load, open_game},
    },
    net::{OutboundReceiver, play_channel},
    world::chunk::ChunkPos,
};

const SITE: BlockPos = BlockPos::new(8, 160, 8);
const FOOT: BlockPos = BlockPos::new(8, 160, 9);
const HERE: [f64; 3] = [9.5, 160.0, 8.5];
const CHUNK: ChunkPos = ChunkPos { x: 0, z: 0 };

fn new_game(dir: &TestWorld) -> Game {
    let mut game = open_game(&dir.0);
    Arc::get_mut(&mut game.shared)
        .unwrap()
        .config
        .experimental_end = true;
    load(&mut game, CHUNK);
    game
}

fn joining(uuid: Uuid, conn: u64) -> (Joining, OutboundReceiver) {
    let (out, packets) = play_channel();
    (
        Joining {
            conn,
            ip: std::net::Ipv4Addr::LOCALHOST.into(),
            uuid,
            name: format!("Sleeper{conn}"),
            properties: Vec::new(),
            client: Default::default(),
            out,
        },
        packets,
    )
}

fn join(game: &mut Game) -> OutboundReceiver {
    let (hello, packets) = joining(Uuid::new_v4(), game.online() as u64 + 1);
    game.join(hello, Ok(None));
    let player = game.players.last_mut().unwrap();
    player.position = HERE;
    player.yaw = 90.0;
    player.pitch = 35.0;
    player.awaiting_teleport = None;
    packets
}

fn plot() -> (TestWorld, Game, OutboundReceiver) {
    let dir = TestWorld(std::env::temp_dir().join(format!("glowberry-rest-{}", Uuid::new_v4())));
    let mut game = new_game(&dir);
    let packets = join(&mut game);
    layout(&mut game, "open", block::RED_BED);
    (dir, game, packets)
}

fn layout(game: &mut Game, layout: &str, kind: BlockState) {
    for x in 5..=11 {
        for z in 5..=11 {
            for y in 159..=163 {
                let wall = match layout {
                    "side" => x > 8 || z < 8,
                    "boxed" => x != 8 || z != 8 || y > 162,
                    "sealed" => true,
                    _ => false,
                };
                game.world.set_block(
                    BlockPos::new(x, y, z),
                    if y == 159 || wall {
                        block::STONE
                    } else {
                        block::AIR
                    },
                );
            }
        }
    }
    if layout == "missing" {
        return;
    }
    if kind == block::RESPAWN_ANCHOR {
        let charges = if layout == "empty" { 0 } else { 2 };
        game.world
            .set_block(SITE, kind.with(CHARGES, charges).unwrap());
    } else {
        let bed = kind.with(FACING, Direction::North).unwrap();
        game.world
            .set_block(SITE, bed.with(PART, Part::Head).unwrap());
        game.world
            .set_block(FOOT, bed.with(PART, Part::Foot).unwrap());
    }
}

fn rule(game: &mut Game, name: &str, value: RuleValue) {
    game.world.set_game_rule(find_rule(name).unwrap(), value);
}

fn expect(packets: &mut OutboundReceiver, packet: &impl glowberry_protocol::Clientbound) {
    let expected = encode(packet);
    while let Ok(body) = packets.try_recv() {
        if body == expected {
            return;
        }
    }
    panic!("missing packet {expected:?}");
}

fn angle(player: &Player, yaw: f32, pitch: f32) {
    assert!(
        super::super::commands::wrap_degrees(player.yaw - yaw).abs() < 0.0001,
        "{} != {yaw}",
        player.yaw
    );
    assert_eq!(player.pitch, pitch);
}

fn trace(name: &str) -> Option<String> {
    let dir = PathBuf::from(std::env::var_os("GLOWBERRY_RESPAWN_TRACE")?);
    Some(std::fs::read_to_string(dir.join(name)).unwrap())
}

#[test]
fn sleeping_and_waking_match_vanilla() {
    let Some(trace) = trace("sleep.txt") else {
        return;
    };
    let (_dir, mut game, _packets) = plot();
    for line in trace.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        let kind = if fields[0] == "block.minecraft.red_bed" {
            block::RED_BED
        } else {
            block::STRAW_BED
        };
        layout(&mut game, "open", kind);
        game.world.set_day_time(fields[1].parse().unwrap());
        let player = &mut game.players[0];
        player.position = HERE;
        player.yaw = 90.0;
        player.pitch = 35.0;
        player.data.as_mut().unwrap().set_respawn(None);
        player.rest.since_rest += 20;
        game.use_respawn_block(0, FOOT);
        let player = &game.players[0];
        assert_eq!(
            player.data.as_ref().unwrap().respawn().is_some(),
            fields[2] == "true",
            "{line}"
        );
        assert_eq!(player.sleep.bed.is_some(), fields[3] == "true", "{line}");
        assert_eq!(player.position[1], fields[4].parse::<f64>().unwrap());
        assert_eq!(
            [
                player.rest.beds,
                player.rest.straw_beds,
                player.rest.since_rest
            ],
            [5, 6, 7].map(|i| fields[i].parse::<i32>().unwrap()),
            "{line}"
        );
        game.handle_packet(
            0,
            play::Serverbound::PlayerCommand(play::PlayerCommand::LeaveBed),
        );
        let player = &game.players[0];
        assert_eq!(game.world.block(SITE).data().is_air(), fields[8] == "true");
        assert_eq!(
            player.position,
            [9, 10, 11].map(|i| fields[i].parse::<f64>().unwrap())
        );
        angle(
            player,
            fields[12].parse().unwrap(),
            fields[13].parse().unwrap(),
        );
    }
    game.shutdown();
}

#[test]
fn using_spawn_blocks_matches_vanilla() {
    let Some(trace) = trace("bind.txt") else {
        return;
    };
    let (_dir, mut game, _packets) = plot();
    for line in trace.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        let dimension = Dimension::from_id(fields[0]).unwrap();
        if game.dimension() != dimension {
            game.change_dimension(0, dimension, HERE, [90.0, 35.0], false);
            load(&mut game, CHUNK);
            layout(&mut game, "open", block::RESPAWN_ANCHOR);
        }
        let prior = RespawnPoint {
            dimension: fields[0].into(),
            pos: [8, 160, 8],
            yaw: 30.0,
            pitch: 40.0,
            forced: fields[1] == "forced",
        };
        game.players[0]
            .data
            .as_mut()
            .unwrap()
            .set_respawn((fields[1] != "none").then_some(&prior));
        game.use_respawn_block(0, SITE);
        let saved = game.players[0].data.as_ref().unwrap().respawn().unwrap();
        assert_eq!(
            saved,
            RespawnPoint {
                forced: fields[2] == "true",
                yaw: fields[3].parse().unwrap(),
                pitch: fields[4].parse().unwrap(),
                ..prior
            },
            "{line}"
        );
    }
    game.shutdown();
}

#[test]
fn death_and_end_returns_match_vanilla() {
    let Some(trace) = trace("respawn.txt") else {
        return;
    };
    let (_dir, mut game, mut packets) = plot();
    rule(&mut game, "minecraft:respawn_radius", RuleValue::Int(0));
    for line in trace.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        let (dimension, kind) = if fields[0] == "bed" {
            (Dimension::Overworld, block::RED_BED)
        } else {
            (Dimension::Nether, block::RESPAWN_ANCHOR)
        };
        game.enter(dimension);
        load(&mut game, CHUNK);
        layout(&mut game, fields[1], kind);
        let index = game.locate(1).unwrap();
        let death = fields[4] == "true";
        let from = if death {
            Dimension::Overworld
        } else {
            Dimension::End
        };
        if game.dimension() != from {
            game.change_dimension(index, from, HERE, [0.0; 2], false);
        }
        let point = RespawnPoint {
            dimension: dimension.id().into(),
            pos: [8, 160, 8],
            yaw: fields[2].parse().unwrap(),
            pitch: 35.0,
            forced: fields[3] == "true",
        };
        game.players[0]
            .data
            .as_mut()
            .unwrap()
            .set_respawn(Some(&point));
        while packets.try_recv().is_ok() {}
        if death {
            game.kill(0);
            game.respawn(0);
            game.respawn(0);
        } else {
            game.finish_end_credits(0);
        }
        game.run_travels();
        assert!(game.travels.is_empty(), "{line}");
        if fields[5] == "true" {
            expect(
                &mut packets,
                &play::GameEvent {
                    kind: play::GameEventKind::NoRespawnBlockAvailable,
                    param: 0.0,
                },
            );
            assert_eq!(game.dimension(), Dimension::Overworld);
            assert_eq!(game.players[0].position, game.spawn);
        } else {
            assert_eq!(game.dimension(), dimension);
            let player = &game.players[0];
            assert_eq!(
                player.position,
                [6, 7, 8].map(|i| fields[i].parse::<f64>().unwrap()),
                "{line}"
            );
            angle(
                player,
                fields[9].parse().unwrap(),
                fields[10].parse().unwrap(),
            );
            assert_eq!(player.data.as_ref().unwrap().respawn(), Some(point));
        }
        game.enter(dimension);
        assert_eq!(
            game.world
                .block(SITE)
                .get(CHARGES)
                .map(i32::from)
                .unwrap_or(-1),
            fields[11].parse::<i32>().unwrap(),
            "{line}"
        );
    }
    game.shutdown();
}

#[test]
fn invalid_dimensions_remove_the_block_and_blast_unless_straw() {
    use glowberry_protocol::{Clientbound, Reader};
    let (_dir, mut game, mut packets) = plot();
    game.set_game_mode(0, GameMode::Creative);
    for dimension in Dimension::ALL {
        if dimension != game.dimension() {
            game.change_dimension(0, dimension, HERE, [0.0; 2], false);
            load(&mut game, CHUNK);
        }
        let anchor = dimension == Dimension::Overworld;
        let kind = if anchor {
            block::RESPAWN_ANCHOR
        } else {
            block::RED_BED
        };
        if anchor {
            layout(&mut game, "empty", kind);
            game.use_respawn_block(0, SITE);
            assert_eq!(game.world.block(SITE), kind);
        } else {
            layout(&mut game, "open", block::STRAW_BED);
            game.use_respawn_block(0, FOOT);
            assert!(game.world.block(SITE).data().is_air());
            assert!(game.world.block(FOOT).data().is_air());
        }
        layout(&mut game, "open", kind);
        game.use_respawn_block(0, if anchor { SITE } else { FOOT });
        assert_ne!(game.world.block(SITE).block(), kind.block());
        assert_ne!(game.world.block(FOOT).block(), kind.block());
        let mut blasts = 0;
        while let Ok(bytes) = packets.try_recv() {
            if Reader::new(&bytes).varint().unwrap() == play::Explode::ID {
                blasts += 1;
            }
        }
        assert_eq!(blasts, 1);
    }
    game.shutdown();
}

#[test]
fn refusals_preserve_or_set_spawn_and_occupancy() {
    let (_dir, mut game, mut packets) = plot();
    let refused = |game: &mut Game, packets: &mut OutboundReceiver, key| {
        game.use_respawn_block(0, FOOT);
        expect(
            packets,
            &play::SystemChat {
                text: &Text::translate(key, []),
                overlay: true,
            },
        );
        assert!(game.players[0].sleep.bed.is_none());
    };
    game.world.set_day_time(18_000);
    game.players[0].position[0] += 3.0;
    refused(&mut game, &mut packets, "block.minecraft.bed.too_far_away");
    game.players[0].position = HERE;
    let above = relative(FOOT, Direction::Up);
    game.world.set_block(above, block::STONE);
    refused(&mut game, &mut packets, "block.minecraft.bed.obstructed");
    assert!(game.players[0].data.as_ref().unwrap().respawn().is_none());
    game.world.set_block(above, block::AIR);
    let zombie = game
        .summon("minecraft:zombie", [11.5, 160.0, 8.5], Compound::new())
        .unwrap();
    refused(&mut game, &mut packets, "block.minecraft.bed.not_safe");
    assert_eq!(
        game.players[0]
            .data
            .as_ref()
            .unwrap()
            .respawn()
            .unwrap()
            .pos,
        [8, 160, 8]
    );
    game.entities.mob_mut(zombie).health = 0.0;
    let _second = join(&mut game);
    game.use_respawn_block(1, SITE);
    refused(&mut game, &mut packets, "block.minecraft.bed.occupied");
    assert_eq!(game.world.block(FOOT).get(OCCUPIED), Some(true));
    game.leave(2, None);
    assert_eq!(game.world.block(FOOT).get(OCCUPIED), Some(false));

    let villager = game
        .summon("minecraft:villager", HERE, Compound::new())
        .unwrap();
    game.entities
        .mob_mut(villager)
        .villager_mut()
        .unwrap()
        .sleeping = Some(SITE);
    game.world
        .set_block(SITE, game.world.block(SITE).with(OCCUPIED, true).unwrap());
    game.use_respawn_block(0, SITE);
    assert!(
        game.entities
            .mob(villager)
            .villager()
            .unwrap()
            .sleeping
            .is_none()
    );
    assert!(game.players[0].sleep.bed.is_none());
    game.use_respawn_block(0, SITE);
    assert_eq!(game.players[0].sleep.bed, Some(SITE));
    game.shutdown();
}

fn reconnect(dir: &TestWorld, uuid: Uuid) -> (Game, OutboundReceiver) {
    let mut game = new_game(dir);
    let (hello, packets) = joining(uuid, 1);
    game.begin_join(hello);
    let deadline = Instant::now() + Duration::from_secs(5);
    while game.online() == 0 {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
        game.world.tick();
        game.finish_joins();
    }
    (game, packets)
}

fn die(game: &mut Game) {
    game.kill(0);
    game.handle_packet(
        0,
        play::Serverbound::ClientCommand(play::ClientCommand::Respawn),
    );
    game.run_travels();
    assert!(game.travels.is_empty());
    assert!(!game.players[0].vitals.is_dead());
}

#[test]
fn saved_spawn_survives_disconnect_and_death_in_each_dimension() {
    let (dir, mut game, _packets) = plot();
    let uuid = game.players[0].uuid;
    game.world.set_day_time(18_000);
    game.use_respawn_block(0, FOOT);
    game.leave(1, None);
    game.shutdown();

    let (mut game, mut packets) = reconnect(&dir, uuid);
    assert_eq!(game.world.block(SITE).get(OCCUPIED), Some(false));
    assert_eq!(game.players[0].rest.beds, 1);
    game.handle_packet(
        0,
        play::Serverbound::ClientCommand(play::ClientCommand::RequestStats),
    );
    expect(
        &mut packets,
        &play::CustomStats(&game.players[0].rest.entries()),
    );
    for dimension in Dimension::ALL {
        if dimension != Dimension::Overworld {
            game.change_dimension(0, dimension, HERE, [0.0; 2], false);
        }
        die(&mut game);
        assert_eq!(game.dimension(), Dimension::Overworld);
        assert_eq!(game.players[0].position, HERE);
        angle(&game.players[0], 90.0, 0.0);
    }

    game.change_dimension(0, Dimension::Nether, HERE, [0.0; 2], false);
    load(&mut game, CHUNK);
    layout(&mut game, "open", block::RESPAWN_ANCHOR);
    game.use_respawn_block(0, SITE);
    game.leave(1, None);
    game.shutdown();

    let (mut game, _packets) = reconnect(&dir, uuid);
    assert_eq!(game.dimension(), Dimension::Nether);
    load(&mut game, CHUNK);
    game.change_dimension(0, Dimension::Overworld, HERE, [0.0; 2], false);
    die(&mut game);
    assert_eq!(game.dimension(), Dimension::Nether);
    assert_eq!(game.players[0].position, [8.5, 160.0, 7.5]);
    assert_eq!(game.world.block(SITE).get(CHARGES), Some(1));
    game.shared
        .admin
        .write()
        .unwrap()
        .op(uuid, "Sleeper1".into());
    game.handle_packet(
        0,
        play::Serverbound::ChatCommand("spawnpoint @s 8 160 8 75 20".into()),
    );
    die(&mut game);
    assert_eq!(game.world.block(SITE).get(CHARGES), Some(1));
    assert!(
        game.players[0]
            .data
            .as_ref()
            .unwrap()
            .respawn()
            .unwrap()
            .forced
    );
    game.handle_packet(
        0,
        play::Serverbound::ChatCommand("spawnpoint @s 6 160 6 75 20".into()),
    );
    die(&mut game);
    assert_eq!(game.players[0].position, [6.5, 160.1, 6.5]);
    angle(&game.players[0], 75.0, 20.0);
    game.shutdown();
}

#[test]
fn world_spawn_radius_matches_vanilla() {
    let Some(trace) = trace("radius.txt") else {
        return;
    };
    let (_dir, mut game, _packets) = plot();
    let mut spawn = game.world.spawn();
    spawn.pos = [8, 190, 8];
    spawn.yaw = 71.0;
    spawn.pitch = 24.0;
    game.world.set_spawn(spawn);
    for line in trace.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        let radius = fields[0].parse().unwrap();
        rule(
            &mut game,
            "minecraft:respawn_radius",
            RuleValue::Int(radius),
        );
        for x in 6..=10 {
            for z in 6..=10 {
                let dry = fields[1] == "false" && (x, z) == (8 + radius, 8 - radius);
                game.world.set_block(
                    BlockPos::new(x, 160, z),
                    if dry { block::STONE } else { block::WATER },
                );
            }
        }
        die(&mut game);
        let player = &game.players[0];
        assert_eq!(
            player.position,
            [2, 3, 4].map(|i| fields[i].parse::<f64>().unwrap()),
            "{line}"
        );
        angle(
            player,
            fields[5].parse().unwrap(),
            fields[6].parse().unwrap(),
        );
    }
    game.shutdown();
}

#[test]
fn thunder_sleep_counts_only_local_non_spectators() {
    let (_dir, mut game, _packets) = plot();
    let _others = [join(&mut game), join(&mut game), join(&mut game)];
    game.set_game_mode(2, GameMode::Spectator);
    game.change_dimension(3, Dimension::Nether, HERE, [0.0; 2], false);
    game.enter(Dimension::Overworld);
    game.world.set_weather(0, 1200, true, true);
    for _ in 0..110 {
        game.world.step_time_and_weather();
    }
    game.world.set_day_time(6000);
    rule(
        &mut game,
        "minecraft:players_sleeping_percentage",
        RuleValue::Int(51),
    );
    game.use_respawn_block(0, SITE);
    assert_eq!(game.players[0].sleep.bed, Some(SITE));
    let mut actual = String::new();
    // The probe ticks the level and players, leaving the server clock stationary.
    for tick in 1..=102 {
        if tick == 102 {
            assert!(game.world.is_raining());
            rule(
                &mut game,
                "minecraft:players_sleeping_percentage",
                RuleValue::Int(50),
            );
        }
        game.skip_night();
        for i in 0..3 {
            game.tick_sleep(i);
        }
        if tick == 1 || tick >= 99 {
            use std::fmt::Write;
            let [sleeper, awake, spectator] = [0, 1, 2].map(|i| game.players[i].rest.since_rest);
            writeln!(
                actual,
                "{tick} {} {} {} {} {sleeper} {awake} {spectator}",
                game.players[0].sleep.bed.is_some(),
                game.world.day_time(),
                game.world.is_raining(),
                game.world.is_thundering()
            )
            .unwrap();
        }
    }
    assert!(!game.world.is_raining());
    assert_eq!(game.world.day_time(), 24_000);
    assert!(game.players[0].sleep.bed.is_none());
    if let Some(expected) = trace("group.txt") {
        assert_eq!(actual, expected);
    }
    game.shutdown();
}
