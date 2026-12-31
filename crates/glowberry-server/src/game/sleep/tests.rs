use crate::world::wait::Wait;
use std::path::PathBuf;

use glowberry_anvil::{RuleValue, gamerules::find_rule};
use glowberry_data::{custom_stat as stat, stat_type::CUSTOM};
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
        player.statistics.add(CUSTOM, stat::TIME_SINCE_REST, 20);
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
                player.statistics.get(CUSTOM, stat::SLEEP_IN_BED),
                player.statistics.get(CUSTOM, stat::SLEEP_IN_STRAW_BED),
                player.statistics.get(CUSTOM, stat::TIME_SINCE_REST)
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
            game.acknowledge_spawn(0);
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
    // Beside the bed it sleeps on, and the bed counts as taken.
    refused(&mut game, &mut packets, "block.minecraft.bed.occupied");
    assert_eq!(
        game.entities.mob(villager).villager().unwrap().sleeping,
        Some(SITE)
    );
    game.entities.put(villager, [8.5, 160.6875, 8.5]);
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
    let mut wait = Wait::new("the player");
    while game.online() == 0 {
        wait.on_world(&game.world);
        game.world.tick();
        game.finish_joins();
    }
    (game, packets)
}

fn die(game: &mut Game) {
    let death = (
        game.dimension().id(),
        crate::entity::mob::block_at(game.players[0].position),
    );
    game.acknowledge_spawn(0);
    game.kill(0);
    game.handle_packet(
        0,
        play::Serverbound::ClientCommand(play::ClientCommand::Respawn),
    );
    game.run_travels();
    assert!(game.travels.is_empty());
    assert!(!game.players[0].vitals.is_dead());
    assert_eq!(game.players[0].death_location(), Some(death));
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
    assert_eq!(
        game.players[0].statistics.get(CUSTOM, stat::SLEEP_IN_BED),
        1
    );
    let expected = game.players[0].statistics.clone().take_changes();
    game.handle_packet(
        0,
        play::Serverbound::ClientCommand(play::ClientCommand::RequestStats),
    );
    expect(&mut packets, &play::AwardStats(&expected));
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
        if line == "border" {
            crate::game::commands::console(&mut game, "worldborder center 8 8");
            crate::game::commands::console(&mut game, "worldborder set 4");
            continue;
        }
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
            let [sleeper, awake, spectator] = [0, 1, 2].map(|i| {
                game.players[i]
                    .statistics
                    .get(CUSTOM, stat::TIME_SINCE_REST)
            });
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

#[test]
fn bed_clearance_and_nearby_mobs_match_vanilla() {
    use glowberry_data::{
        BlockId,
        property::{SLAB_TYPE, SlabLayer},
    };
    let Some(trace) = trace("conditions.txt") else {
        return;
    };
    let (_dir, mut game, _packets) = plot();
    game.world.set_day_time(18_000);
    for line in trace.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        let (bound, sleeping) = match fields[..] {
            ["roof", kind, top, head, bound, sleeping] => {
                let mut roof = BlockId::from_name(kind).unwrap().default_state();
                if top == "true" {
                    roof = roof.with(SLAB_TYPE, SlabLayer::Top).unwrap();
                }
                let half = if head == "true" { SITE } else { FOOT };
                game.world.set_block(relative(half, Direction::Up), roof);
                (bound, sleeping)
            }
            ["mob", kind, y, bound, sleeping] => {
                game.summon(kind, [11.5, y.parse().unwrap(), 8.5], Compound::new())
                    .unwrap();
                (bound, sleeping)
            }
            _ => panic!("{line}"),
        };
        game.players[0].data.as_mut().unwrap().set_respawn(None);
        game.players[0].position = HERE;
        game.use_respawn_block(0, SITE);
        let player = &game.players[0];
        assert_eq!(
            player.data.as_ref().unwrap().respawn().is_some(),
            bound == "true",
            "{line}"
        );
        assert_eq!(player.sleep.bed.is_some(), sleeping == "true", "{line}");
        game.wake_player(0);
        game.entities.remove_where(|_, _| true);
        for half in [SITE, FOOT] {
            game.world
                .set_block(relative(half, Direction::Up), block::AIR);
        }
    }
    game.shutdown();
}

#[test]
fn damage_while_sleeping_matches_vanilla() {
    use crate::{
        effects::{Effect, EffectId},
        vitals::DamageKind,
    };
    let Some(trace) = trace("hits.txt") else {
        return;
    };
    let (_dir, mut game, _packets) = plot();
    game.players[0].spawn_protection = 0;
    game.world.set_day_time(18_000);
    for line in trace.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        game.players[0].vitals = Default::default();
        game.players[0].position = HERE;
        let mut damage = DamageKind::Magic;
        match fields[0] {
            "normal" | "zero" => {}
            "cooldown" => game.hurt(0, damage, 3.0),
            "creative" => {
                game.set_game_mode(0, GameMode::Creative);
            }
            "fire_resistance" => {
                let player = &mut game.players[0];
                let id = EffectId::named("minecraft:fire_resistance").unwrap();
                player
                    .effects
                    .add(player.entity_id, Effect::new(id, 100, 0, true));
                damage = DamageKind::OnFire;
            }
            "immune" => {
                use glowberry_data::{ItemId, SyncedRegistry};
                use glowberry_protocol::item::{Enchantment, ItemStack};
                let boots = ItemStack::new(
                    ItemId::from_name("minecraft:diamond_boots").unwrap(),
                    1,
                    None,
                );
                let id = SyncedRegistry::get("minecraft:enchantment")
                    .unwrap()
                    .id_of("minecraft:frost_walker")
                    .unwrap();
                game.players[0].inventory.set_slot(
                    8,
                    crate::enchantments::with_list(
                        &boots,
                        false,
                        &[Enchantment {
                            id: id as i32,
                            level: 1,
                        }],
                    ),
                );
                damage = DamageKind::HotFloor;
            }
            _ => panic!("{line}"),
        }
        game.use_respawn_block(0, SITE);
        assert_eq!(game.players[0].sleep.bed, Some(SITE));
        let health = game.players[0].vitals.health;
        game.hurt(0, damage, if fields[0] == "zero" { 0.0 } else { 1.0 });
        assert_eq!(
            health - game.players[0].vitals.health,
            fields[1].parse::<f32>().unwrap(),
            "{line}"
        );
        assert_eq!(
            game.players[0].sleep.bed.is_some(),
            fields[2] == "true",
            "{line}"
        );
        game.wake_player(0);
        game.set_game_mode(0, GameMode::Survival);
    }
    game.shutdown();
}

#[test]
fn lightning_leaves_a_sleeping_villagers_bed_occupied() {
    let (_dir, mut game, _packets) = plot();
    game.world
        .set_difficulty(glowberry_anvil::Difficulty::Normal);
    game.world.set_day_time(18_000);
    let slot = game
        .summon("minecraft:villager", HERE, Compound::new())
        .unwrap();
    game.villager_goal(slot);
    for at in [SITE, FOOT] {
        assert_eq!(game.world.block(at).get(OCCUPIED), Some(true));
    }
    game.strike(HERE, false, None);
    game.tick_lightning();
    for at in [SITE, FOOT] {
        assert_eq!(game.world.block(at).get(OCCUPIED), Some(true));
    }
    game.shutdown();
}

#[test]
fn a_villager_wakes_on_the_tick_after_its_bed_breaks() {
    let (_dir, mut game, _packets) = plot();
    game.world.set_day_time(18_000);
    let slot = game
        .summon("minecraft:villager", HERE, Compound::new())
        .unwrap();
    let asleep = |game: &Game| game.entities.mob(slot).villager().unwrap().sleeping == Some(SITE);
    game.villager_goal(slot);
    assert!(asleep(&game));
    let mut level = blocks!(game);
    level.set_block(SITE, block::AIR, flags::DEFAULT);
    let broken = asleep(&game);
    game.villager_goal(slot);
    let tick = asleep(&game);
    layout(&mut game, "open", block::RED_BED);
    game.use_respawn_block(0, SITE);
    let replaced = asleep(&game);
    let sleeping = game.players[0].sleep.bed == Some(SITE);
    assert!(!tick && !replaced && sleeping);
    if let Some(expected) = trace("villager.txt") {
        // Replacing and using the bed before the villager ticks is different:
        // vanilla never sees the gap in occupancy.
        game.wake_player(0);
        let mob = game.entities.mob_mut(slot);
        mob.villager_mut().unwrap().sleeping = Some(SITE);
        game.world.set_block(SITE, block::AIR);
        layout(&mut game, "open", block::RED_BED);
        game.use_respawn_block(0, SITE);
        let immediate = asleep(&game);
        let player = game.players[0].sleep.bed.is_some();
        game.villager_goal(slot);
        let next = asleep(&game);
        let after = game.players[0].sleep.bed.is_some();
        assert_eq!(
            format!(
                "broken {broken}\ntick {tick}\nreplaced {replaced} {sleeping}\nimmediate {immediate} {player}\nnext {next} {after}\n"
            ),
            expected
        );
    }
    game.shutdown();
}

#[test]
fn progress_tracks_the_sleepers_and_the_quorum() {
    let Some(trace) = trace("progress.txt") else {
        return;
    };
    let (_dir, mut game, mut packets) = plot();
    game.world.set_day_time(18_000);
    let mut other = join(&mut game);
    let second = BlockPos::new(6, 160, 8);
    game.world.set_block(second, game.world.block(SITE));
    game.world
        .set_block(relative(second, Direction::South), game.world.block(FOOT));
    for line in trace.lines() {
        while packets.try_recv().is_ok() {}
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields[0] {
            "first" | "restart" | "alone" => game.use_respawn_block(0, SITE),
            "second" | "again" | "both" => game.use_respawn_block(1, second),
            "wake" => game.wake_player(1),
            "spectator" | "sleeping_spectator" => {
                game.set_game_mode(1, GameMode::Spectator);
            }
            "survival" => {
                game.set_game_mode(1, GameMode::Survival);
            }
            "disconnect" | "awake_leave" => game.leave(2, None),
            "last" | "end" => game.wake_player(0),
            "empty_join" | "awake_join" => other = join(&mut game),
            "dawn" => {
                for _ in 0..100 {
                    game.tick_sleep(0);
                }
                game.skip_night();
                assert!(game.players[0].sleep.bed.is_none());
            }
            _ => panic!("{line}"),
        }
        let mut overlays = Vec::new();
        while let Ok(body) = packets.try_recv() {
            if body.windows(6).any(|chunk| chunk == b"sleep.") {
                overlays.push(body);
            }
        }
        let expected = fields.get(1).map(|key| {
            let text = match *key {
                "sleep.players_sleeping" => Text::translate(
                    "sleep.players_sleeping",
                    [2, 3].map(|i| fields[i].parse::<i32>().unwrap().into()),
                ),
                "sleep.skipping_night" => Text::translate("sleep.skipping_night", []),
                _ => panic!("{line}"),
            };
            encode(&play::SystemChat {
                text: &text,
                overlay: true,
            })
        });
        assert_eq!(overlays, expected.as_slice(), "{line}");
    }
    drop(other);
    game.shutdown();
}

#[test]
fn autosave_during_sleep_wakes_on_login() {
    let (dir, mut game, _packets) = plot();
    let uuid = game.players[0].uuid;
    // Head, foot and exit are in three different chunks.
    let head = BlockPos::new(31, 160, 15);
    let foot = relative(head, Direction::South);
    for x in 1..=2 {
        for z in 0..=1 {
            load(&mut game, ChunkPos { x, z });
        }
    }
    for x in 29..=33 {
        for z in 13..=17 {
            game.world.set_block(BlockPos::new(x, 159, z), block::STONE);
        }
    }
    game.world.set_block(head, game.world.block(SITE));
    game.world.set_block(foot, game.world.block(FOOT));
    game.world.set_day_time(18_000);
    game.players[0].position = [32.5, 160.0, 15.5];
    game.use_respawn_block(0, head);
    game.tick_sleep(0);
    game.tick_sleep(0);
    game.save_and_flush();
    assert_eq!(game.players[0].sleep.bed, Some(head));
    // Close just the IO worker, without the normal disconnect and wake-up.
    game.world.shutdown();

    let saved = || {
        glowberry_anvil::PlayerData::read(&dir.0, uuid.as_u128())
            .unwrap()
            .unwrap()
            .data
    };
    let data = saved();
    let pos = data.int_array("sleeping_pos").unwrap();
    let ticks = data.short("SleepTimer").unwrap();
    let (game, _packets) = reconnect(&dir, uuid);
    let player = &game.players[0];
    assert_eq!(pos, [31, 160, 15]);
    assert_eq!(ticks, 2);
    assert_eq!(player.sleep.bed, None);
    assert_eq!(player.position, [32.5, 160.0, 15.5]);
    for at in [head, foot] {
        assert_eq!(game.world.block(at).get(OCCUPIED), Some(false));
    }
    if let Some(trace) = trace("reload.txt") {
        let fields: Vec<_> = trace.split_whitespace().collect();
        assert_eq!(pos, [0, 1, 2].map(|i| fields[i].parse::<i32>().unwrap()));
        assert_eq!(ticks, fields[3].parse::<i16>().unwrap());
        assert_eq!(&fields[4..9], ["true", "true", "false", "false", "false"]);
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
    assert!(saved().int_array("sleeping_pos").is_none());
}

#[test]
fn dying_far_from_home_resends_the_level_and_other_players() {
    let (_dir, mut game, mut packets) = plot();
    let mut other = join(&mut game);
    game.world.set_weather(0, 1200, true, false);
    for _ in 0..20 {
        game.world.step_time_and_weather();
    }
    for dimension in [Dimension::Overworld, Dimension::Nether] {
        if dimension == Dimension::Nether {
            game.change_dimension(0, dimension, HERE, [0.0; 2], false);
            game.enter(Dimension::Overworld);
            game.change_dimension(0, dimension, HERE, [0.0; 2], false);
            load(&mut game, CHUNK);
            layout(&mut game, "open", block::RESPAWN_ANCHOR);
        }
        for player in &mut game.players {
            player.chunks.sent.insert(CHUNK);
        }
        game.sync_peers();
        game.use_respawn_block(0, SITE);
        game.teleport_player(0, [520.5, 160.0, 8.5], [0.0; 2], [false; 5]);
        game.views_changed = false;
        game.players[0].chunks.batches_in_flight = 1;
        while packets.try_recv().is_ok() {}
        while other.try_recv().is_ok() {}
        die(&mut game);
        assert!(game.players[0].peers.is_empty());
        game.players[0].chunks.sent.insert(CHUNK);
        game.sync_peers();
        let player = &game.players[0];
        let neighbour = &game.players[1];
        let bodies: Vec<_> = std::iter::from_fn(|| packets.try_recv().ok()).collect();
        let time = encode(&play::SetTime {
            game_time: game.world.game_time(),
            clocks: &game.time_packet(),
        });
        let rain = encode(&play::GameEvent {
            kind: play::GameEventKind::StartRaining,
            param: 0.0,
        });
        let add = encode(&neighbour.add_entity(game.player_entity_type));
        let current = game.views_changed && player.view.contains(CHUNK);
        let old = player.view.contains(ChunkPos { x: 32, z: 0 });
        let actual = [
            current,
            old,
            bodies.contains(&time),
            bodies.contains(&rain),
            bodies.contains(&add),
        ];
        if let Some(trace) = trace("packets.txt") {
            let line = trace
                .lines()
                .find(|line| line.starts_with(dimension.id()))
                .unwrap();
            assert_eq!(
                actual.as_slice(),
                line.split_whitespace()
                    .skip(1)
                    .map(|f| f == "true")
                    .collect::<Vec<_>>()
            );
        }
        assert_eq!(
            actual,
            [true, false, true, dimension == Dimension::Overworld, true],
            "{dimension:?}"
        );
        assert_eq!(player.chunks.batches_in_flight, 0);
        expect(&mut other, &play::RemoveEntities(&[player.entity_id]));
        expect(&mut other, &player.add_entity(game.player_entity_type));
    }
    game.shutdown();
}

/// Replays the scoreboard probe's `sleep-clock` recording on whole ticks: the
/// night skipped with the clock running, paused and stopped by the game rule,
/// and through a storm. Start both counters at the probe's join.
#[test]
fn skipping_the_night_matches_vanilla_clock() {
    let Some(path) = std::env::var_os("GLOWBERRY_SLEEP_CLOCK_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let mut lines = trace.lines();
    let mut start = lines.next().unwrap().split('\t');
    assert_eq!(start.next(), Some("join"), "record sleep-clock again");
    let dir = TestWorld(std::env::temp_dir().join(format!("glowberry-clock-{}", Uuid::new_v4())));
    let mut game = new_game(&dir);
    game.world.tick_at(start.next().unwrap().parse().unwrap());
    game.ticks = start.next().unwrap().parse().unwrap();
    let mut packets = join(&mut game);
    // The game time and each clock's bytes. Vanilla writes the clocks in the
    // order of a hash map, which changes from one run to the next.
    let clocks = |body: &[u8]| {
        let mut r = glowberry_protocol::Reader::new(body);
        let game_time = r.i64().unwrap();
        let mut clocks: Vec<_> = (0..r.varint().unwrap())
            .map(|_| {
                let start = body.len() - r.remaining();
                r.varint().unwrap();
                while r.u8().unwrap() & 128 != 0 {}
                r.bytes(8).unwrap();
                body[start..body.len() - r.remaining()].to_vec()
            })
            .collect();
        assert_eq!(r.remaining(), 0);
        clocks.sort();
        (game_time, clocks)
    };
    let clock_packets = |packets: &mut OutboundReceiver| {
        std::iter::from_fn(|| packets.try_recv().ok())
            .filter_map(|body| {
                let mut r = glowberry_protocol::Reader::new(&body);
                (r.varint().unwrap() == glowberry_data::packets::play::clientbound::SET_TIME)
                    .then(|| clocks(r.bytes(r.remaining()).unwrap()))
            })
            .collect::<Vec<_>>()
    };
    let decode = |hex: &str| -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    };
    let mut scenario = "";
    let mut expected = Vec::new();
    for line in lines {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields[0] {
            "travel" => {
                let dimension = match fields[1] {
                    "the_nether" => Dimension::Nether,
                    "overworld" => Dimension::Overworld,
                    _ => panic!("{line}"),
                };
                game.change_dimension(0, dimension, HERE, None, false);
            }
            "scenario" => scenario = fields[1],
            "setup" => crate::game::commands::console(&mut game, fields[1]),
            "warmup" => {
                for _ in 0..fields[1].parse::<u32>().unwrap() {
                    game.tick();
                }
            }
            "sleeping" => {
                layout(&mut game, "open", block::RED_BED);
                game.players[0].position = HERE;
                game.use_respawn_block(0, SITE);
                assert_eq!(game.players[0].sleep.bed.is_some().to_string(), fields[1]);
                assert_eq!(clock_packets(&mut packets), expected, "{scenario} setup");
                expected.clear();
            }
            "tick" => game.tick(),
            "alice" if fields[1] == "clientbound/minecraft:set_time" => {
                expected.push(clocks(&decode(fields[2])));
            }
            "state" => {
                let tick = fields[1];
                let value = |key: &str| {
                    fields
                        .iter()
                        .find_map(|f| f.strip_prefix(key)?.strip_prefix('='))
                        .unwrap()
                };
                let world = &game.world;
                let context = format!("{scenario} tick {tick}");
                assert_eq!(
                    world.game_time(),
                    value("game").parse::<i64>().unwrap(),
                    "{context}"
                );
                assert_eq!(world.day_time().to_string(), value("clock"), "{context}");
                assert_eq!(world.sky_darken().to_string(), value("sky"), "{context}");
                let rain = world.rain_level();
                for (actual, key) in [(rain, "rain"), (world.thunder_level() * rain, "thunder")] {
                    let expected: f32 = value(key).parse().unwrap();
                    assert!((actual - expected).abs() < 1e-6, "{context} {key} {actual}");
                }
                assert_eq!(
                    world.is_raining().to_string(),
                    value("raining"),
                    "{context}"
                );
                assert_eq!(
                    world.is_thundering().to_string(),
                    value("thundering"),
                    "{context}"
                );
                assert_eq!(
                    game.players[0].sleep.bed.is_some().to_string(),
                    value("sleeping"),
                    "{context}"
                );
                assert_eq!(clock_packets(&mut packets), expected, "{context}");
                expected.clear();
            }
            _ => {}
        }
    }
    assert!(!scenario.is_empty(), "no scenarios recorded");
    game.shutdown();
}

fn saved_sleeper() -> (TestWorld, Uuid) {
    let (dir, mut game, _packets) = plot();
    game.world.set_day_time(18000);
    game.use_respawn_block(0, SITE);
    let id = game.players[0].uuid;
    assert_eq!(game.players[0].sleep.bed, Some(SITE));
    game.save_and_flush();
    game.world.shutdown();
    (dir, id)
}

#[test]
fn a_full_server_leaves_the_rejected_sleepers_bed_occupied() {
    let (dir, id) = saved_sleeper();
    let mut game = new_game(&dir);
    game.shared.config.max_players.set(1);
    let (hello, _packets) = joining(id, 2);
    game.begin_join(hello);
    let _other = join(&mut game);
    let mut wait = Wait::new("admission decision");
    while !game.joining.is_empty() {
        wait.on_world(&game.world);
        game.world.tick();
        game.finish_joins();
    }
    assert_eq!(game.online(), 1);
    assert_eq!(game.world.block(SITE).get(OCCUPIED), Some(true));
    game.shutdown();
}

#[test]
fn a_sleeping_join_holds_the_exit_through_an_unload() {
    let (dir, id) = saved_sleeper();
    let mut game = open_game(&dir.0);
    let (hello, _packets) = joining(id, 1);
    game.begin_join(hello);
    let mut wait = Wait::new("bed exit");
    while !game.world.is_loading(CHUNK) {
        wait.on_world(&game.world);
        game.world.tick();
        game.finish_joins();
    }
    game.finish_dimension_tick();
    assert!(game.world.forced.entities_wait(CHUNK));
    game.finish_joins();
    assert!(!game.views_changed);
    load(&mut game, CHUNK);
    game.unload_chunks();
    assert!(game.world.loaded(CHUNK).is_some());
    game.finish_joins();
    assert_eq!(game.online(), 1);
    assert_eq!(game.world.block(SITE).get(OCCUPIED), Some(false));
    game.shutdown();
}

#[test]
fn a_cross_dimension_respawn_precedes_sleep_progress() {
    use glowberry_data::packets::play::clientbound as ids;
    let (_dir, mut game, _sleeper) = plot();
    let mut packets = join(&mut game);
    game.world.set_day_time(18000);
    game.use_respawn_block(0, SITE);
    game.change_dimension(1, Dimension::Nether, HERE, None, false);
    while packets.try_recv().is_ok() {}
    game.finish_respawn(0, Dimension::Overworld, HERE, [0.; 2]);
    let order: Vec<_> = std::iter::from_fn(|| packets.try_recv().ok())
        .map(|body| glowberry_protocol::Reader::new(&body).varint().unwrap())
        .filter(|&id| id == ids::RESPAWN || id == ids::SYSTEM_CHAT)
        .collect();
    assert_eq!(order, [ids::RESPAWN, ids::SYSTEM_CHAT]);
    game.shutdown();
}

#[test]
fn abandoned_sleeping_joins_release_the_exit_view() {
    for disconnect in [true, false] {
        let (dir, id) = saved_sleeper();
        let mut game = open_game(&dir.0);
        let (hello, _packets) = joining(id, 1);
        game.begin_join(hello);
        let mut wait = Wait::new("bed exit");
        while !game.world.is_loading(CHUNK) {
            wait.on_world(&game.world);
            game.world.tick();
            game.finish_joins();
        }
        game.finish_dimension_tick();
        assert_eq!(game.sleeping_joins().count(), 1);
        if disconnect {
            game.handle(crate::game::Event::Leave { conn: 1 });
        } else {
            game.shared.config.max_players.set(0);
        }
        game.finish_joins();
        assert!(game.views_changed);
        assert_eq!(game.sleeping_joins().count(), 0);
        game.shutdown();
    }
}
