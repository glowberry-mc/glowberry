//! Replay the Java probes against the public use, entity tick and save paths.

use std::{fs, path::PathBuf};

use glowberry_anvil::{PlayerData, RuleValue, gamerules::find_rule};
use glowberry_data::{ItemId, block, property::Direction};
use glowberry_nbt::Compound;
use glowberry_protocol::{
    item::ItemStack,
    packets::block::{BlockPos, Hand},
};

use super::*;
use crate::{
    block::Dispense,
    block_entity::{BlockEntityData, StorageBlockEntity, StorageKind},
    entity::{ITEMS, PEARLS},
    game::{
        Joining,
        entity_chunks::tests::{TestWorld, join_probe, load, open_game},
    },
    inventory::{HOTBAR, OFF_HAND},
    rng::Rng,
    vitals::Difficulty,
    world::Dimension,
};

const START: [f64; 3] = [8.5, 100.0, 4.5];
const ORIGIN: ChunkPos = ChunkPos { x: 0, z: 0 };

fn fixture() -> (TestWorld, Game) {
    let dir = TestWorld(std::env::temp_dir().join(format!("glowberry-throw-{}", Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    game.world.set_difficulty(Difficulty::Normal);
    load(&mut game, ORIGIN);
    join_probe(&mut game, START);
    let p = &mut game.players[0];
    p.awaiting_teleport = None;
    p.spawn_protection = 0;
    p.game_mode = GameMode::Survival;
    game.rng = Rng::seeded(42);
    (dir, game)
}

fn item(name: &str) -> ItemStack {
    ItemStack::new(
        ItemId::from_name(&format!("minecraft:{name}")).unwrap(),
        3,
        None,
    )
}

fn launch(game: &mut Game, name: &str, hand: Hand) -> Slot {
    let slot = if hand == Hand::Main {
        HOTBAR.start
    } else {
        OFF_HAND
    };
    game.players[0].inventory.set_slot(slot, item(name));
    let index = game.entities.len();
    game.use_equipped_item(
        0,
        UseItem {
            hand,
            sequence: 1,
            yaw: 0.0,
            pitch: 0.0,
        },
    );
    assert_eq!(game.entities.len(), index + 1, "{name}");
    game.entities.at(index)
}

fn trace(name: &str) -> Option<String> {
    let root = PathBuf::from(std::env::var_os("GLOWBERRY_THROW_TRACE")?);
    Some(fs::read_to_string(root.join(name)).unwrap())
}

fn close(value: f64, expected: &str) {
    let target = expected.parse::<f64>().unwrap();
    assert!((value - target).abs() < 1e-6, "{value} vs {expected}");
}

#[test]
fn launch_and_flight_match_vanilla() {
    let Some(rows) = trace("flight.txt") else {
        return;
    };
    let (_dir, mut game) = fixture();
    let mut samples = 0;
    for row in rows.lines() {
        let f: Vec<_> = row.split_whitespace().collect();
        let name = f[1];
        match f[0] {
            "use" => {
                game.entities.remove_where(|_, _| true);
                let p = &mut game.players[0];
                p.game_mode = if f[2] == "CREATIVE" {
                    GameMode::Creative
                } else {
                    GameMode::Survival
                };
                let hand = if f[3] == "MAIN_HAND" {
                    Hand::Main
                } else {
                    Hand::Off
                };
                let slot = launch(&mut game, name, hand);
                let p = &game.players[0];
                let ball = game.entities.fireball(slot);
                assert_eq!(ball.name(), format!("minecraft:{}", f[4]));
                let held = if hand == Hand::Main {
                    p.inventory.main_hand()
                } else {
                    p.inventory.off_hand()
                };
                assert_eq!(held.count().to_string(), f[5]);
                let delay: u64 = f[6].parse().unwrap();
                assert_eq!(
                    p.pearl_ready.max(p.wind_ready).saturating_sub(game.ticks),
                    delay
                );
                assert_eq!(ball.owner == p.uuid.as_u128(), f[7] == "true");
                close(ball.pos[1], f[8]);
                for i in 1..=2 {
                    assert!(
                        (ball.velocity[i] - f[8 + i].parse::<f64>().unwrap()).abs() < 0.052,
                        "{row}"
                    );
                }
                game.entities.fireball_mut(slot).velocity = [0.0, 0.0, 1.5];
                if delay != 0 {
                    game.ticks += delay - 1;
                    game.use_equipped_item(
                        0,
                        UseItem {
                            hand,
                            sequence: 2,
                            yaw: 0.0,
                            pitch: 0.0,
                        },
                    );
                    assert_eq!(game.entities.len(), 1);
                    game.ticks += 1;
                }
                samples += 1;
            }
            "fly" => {
                let slot = game.entities.at(0);
                game.tick_fireball(slot);
                let ball = game.entities.fireball(slot);
                for (value, expected) in
                    [ball.pos[1], ball.pos[2], ball.velocity[1], ball.velocity[2]]
                        .into_iter()
                        .zip(&f[3..])
                {
                    close(value, expected);
                }
            }
            "dispense" => {
                game.entities.remove_where(|_, _| true);
                let pos = BlockPos::new(2, 100, 2);
                let state = block::DISPENSER.with_str("facing", "south").unwrap();
                game.world.set_block(pos, state);
                let mut box_data = StorageBlockEntity::new(StorageKind::Dispenser);
                box_data.items[0] = item(name);
                game.world
                    .set_block_entity(pos, BlockEntityData::Storage(box_data));
                let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
                (level.behaviour(state).scheduled_tick)(&mut level, pos, state);
                let effects = level.effects;
                game.apply_effects(effects);
                let storage = game.world.block_entity(pos).unwrap().as_storage().unwrap();
                assert_eq!(storage.items[0].count().to_string(), f[3]);
                let slot = game.entities.at(0);
                assert_eq!(
                    game.entities.description(slot).0,
                    format!("minecraft:{}", f[2])
                );
                let (_, _, at) = game.entities.identity(slot);
                close(at[1], f[4]);
                close(at[2], f[5]);
                if slot.pool() != ITEMS {
                    assert_eq!(game.entities.fireball(slot).owner != 0, f[6] == "true");
                }
            }
            "spread" => {
                let stack = item(name).with_count(1);
                let mut totals = [0.0; 3];
                for _ in 0..1024 {
                    game.entities.remove_where(|_, _| true);
                    let shot = if name == "ender_pearl" {
                        Dispense::Drop(stack.clone())
                    } else {
                        Dispense::Shoot(stack.clone())
                    };
                    game.dispense(BlockPos::new(2, 100, 2), Direction::South, shot);
                    let slot = game.entities.at(0);
                    let [x, y, z] = if slot.pool() == ITEMS {
                        game.entities.item(slot).vel
                    } else {
                        game.entities.fireball(slot).velocity
                    };
                    totals[0] += y;
                    totals[1] += z;
                    totals[2] += x * x;
                }
                let [y, z, variance] = totals.map(|sum| sum / 1024.0);
                for (value, expected) in [y, z, variance.sqrt()].into_iter().zip(&f[2..]) {
                    assert!(
                        (value - expected.parse::<f64>().unwrap()).abs() < 0.009,
                        "{value} vs {row}"
                    );
                }
            }
            _ => panic!("{row}"),
        }
    }
    assert_eq!(samples, 28);
    game.shutdown();
}

#[test]
fn impacts_match_vanilla() {
    let Some(rows) = trace("mobs.txt") else {
        return;
    };
    let (_dir, mut game) = fixture();
    let mut events = Vec::new();
    assert_eq!(
        rows.lines()
            .filter(|row| !row.starts_with("event "))
            .count(),
        18
    );
    for row in rows.lines() {
        let f: Vec<_> = row.split_whitespace().collect();
        if f[0] == "event" {
            events.push((f[1].parse::<i32>().unwrap(), f[2].parse::<i32>().unwrap()));
            continue;
        }
        let (out, mut packets) = crate::net::play_channel();
        game.players[0].out = out;
        game.entities.remove_where(|_, _| true);
        game.ticks += 20;
        let p = &mut game.players[0];
        p.game_mode = GameMode::Creative;
        p.awaiting_teleport = None;
        p.position = START;
        let mob = game
            .summon(
                &format!("minecraft:{}", f[2]),
                [8.5, 100.0, 8.5],
                Compound::new().with("NoGravity", true),
            )
            .unwrap();
        game.entities.mob_mut(mob).on_ground = true;
        let slot = if f[0] == "dispenser" {
            game.dispense(
                BlockPos::new(2, 100, 2),
                Direction::South,
                Dispense::Shoot(item(f[1]).with_count(1)),
            );
            game.entities.at(1)
        } else {
            launch(&mut game, f[1], Hand::Main)
        };
        let ball = game.entities.fireball_mut(slot);
        ball.pos = [8.5, 100.5, 5.5];
        ball.velocity = [0.0, 0.0, 1.5];
        let mut ticks = 0;
        while !game.entities.fireball(slot).removed && ticks < 5 {
            game.tick_fireball(slot);
            ticks += 1;
        }
        assert_eq!(ticks.to_string(), f[3], "{row}");
        close(game.entities.fireball(slot).pos[2], f[4]);
        let hit = game.entities.mob(mob);
        close(f64::from(hit.health), f[5]);
        close(hit.vel[1], f[6]);
        close(hit.vel[2], f[7]);
        close(game.players[0].position[2], f[8]);
        let pos = crate::entity::mob::block_at(game.entities.fireball(slot).pos);
        for (event, data) in events.drain(..) {
            let expected = encode(&glowberry_protocol::packets::block::LevelEvent {
                event,
                pos,
                data,
                global: false,
            });
            while packets.try_recv().expect("missing splash event") != expected {}
        }
    }
    game.shutdown();
}

#[test]
fn special_spawns_match_vanilla() {
    let Some(rows) = trace("spawns.txt") else {
        return;
    };
    let (_dir, mut game) = fixture();
    game.players[0].game_mode = GameMode::Creative;
    game.world.set_block(BlockPos::new(8, 99, 8), block::STONE);
    assert_eq!(rows.lines().count(), 5);
    for row in rows.lines() {
        let f: Vec<_> = row.split_whitespace().collect();
        let trials: i32 = f[2].parse().unwrap();
        let (mut singles, mut fours, mut min, mut max) = (0_i32, 0_i32, 100, 0);
        for _ in 0..trials {
            game.entities.remove_where(|_, _| true);
            game.ticks += 20;
            game.players[0].position = START;
            game.players[0].awaiting_teleport = None;
            let slot = launch(&mut game, f[1], Hand::Main);
            let ball = game.entities.fireball_mut(slot);
            ball.pos = [8.5, 100.5, 8.5];
            ball.velocity = [0.0, -1.0, 0.0];
            game.tick_fireball(slot);
            let mut count = 0;
            for slot in game.entities.mob_slots().collect::<Vec<_>>() {
                let mob = game.entities.mob(slot);
                if f[1] == "ender_pearl" {
                    assert_eq!(mob.type_id.name(), "minecraft:endermite");
                    assert_eq!(mob.pos, START);
                    let z = mob.pos[2];
                    let nbt = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
                    assert_eq!(format!("{}/{}", nbt.int("Lifetime").unwrap(), z), f[7]);
                } else {
                    assert_eq!(mob.type_id.name(), "minecraft:chicken");
                    assert_eq!(
                        format!(
                            "{}/{}",
                            mob.ty.variant_name(mob.variant, false).unwrap(),
                            mob.age
                        ),
                        f[7]
                    );
                }
                count += 1;
            }
            for slot in game.entities.orb_slots() {
                let orb = game.entities.orb(slot);
                count += orb.points * orb.count;
            }
            singles += i32::from(count == 1);
            fours += i32::from(count == 4);
            min = min.min(count);
            max = max.max(count);
        }
        println!(
            "{} in {trials} trials: {singles} singles, {fours} fours, range {min} to {max}",
            f[1]
        );
        assert_eq!(min.to_string(), f[5]);
        assert_eq!(max.to_string(), f[6]);
        // Independent random streams. Compare frequencies within five
        // standard deviations of the difference between the two samples.
        for (observed, expected) in [(singles, f[3]), (fours, f[4])] {
            let expected = expected.parse::<i32>().unwrap();
            let tolerance = 5.0 * f64::from(expected + observed).sqrt();
            assert!(f64::from((expected - observed).abs()) <= tolerance, "{row}");
        }
    }
    game.shutdown();
}

#[test]
fn wind_motion_and_landings_match_vanilla() {
    let Some(rows) = trace("wind.txt") else {
        return;
    };
    let (_dir, mut game) = fixture();
    game.world.set_block(BlockPos::new(8, 99, 8), block::STONE);
    let mut samples = 0;
    let mut rows = rows.lines();
    let effects: Vec<_> = rows.next().unwrap().split_whitespace().collect();
    for row in rows {
        let f: Vec<_> = row.split_whitespace().collect();
        match f[0] {
            "wind" => {
                game.entities.remove_where(|_, _| true);
                game.ticks += 10;
                let (out, mut packets) = crate::net::play_channel();
                let p = &mut game.players[0];
                p.out = out;
                p.position = [8.5 + f[1].parse::<f64>().unwrap(), 100., 8.5];
                p.vitals = Default::default();
                p.wind_origin = None;
                let slot = launch(&mut game, "wind_charge", Hand::Main);
                let ball = game.entities.fireball_mut(slot);
                ball.pos = [8.5, 100.9, 8.5];
                ball.velocity = [0., -1.5, 0.];
                let mut rng = game.rng.clone();
                game.tick_fireball(slot);
                let p = &game.players[0];
                close(f64::from(p.vitals.health), f[6]);
                let blast = Explosion {
                    centre: [8.5, f[2].parse().unwrap(), 8.5],
                    power: f[3].parse().unwrap(),
                    fire: false,
                    interaction: Interaction::Wind,
                    source: None,
                };
                let mut reached = std::collections::HashSet::new();
                let mut seeded = glowberry_features::random::CarverRandom::new(42);
                blast.trace_blocks(&game.world, || seeded.next_f32(), &mut reached);
                assert_eq!(reached.len().to_string(), f[7]);
                reached.clear();
                blast.trace_blocks(&game.world, || rng.next_f32(), &mut reached);
                let burst = encode(&play::Explode {
                    position: blast.centre,
                    power: blast.power,
                    block_count: reached.len() as i32,
                    sound: glowberry_data::SoundEventId::from_name(effects[2]),
                    particle_id: Some(
                        glowberry_data::StaticRegistry::get("minecraft:particle_type")
                            .unwrap()
                            .id_of(effects[1])
                            .unwrap() as i32,
                    ),
                    block_particles: &[],
                });
                let impulse = [f[4].parse().unwrap(), f[5].parse().unwrap(), 0.];
                let motion = encode(&play::AddEntityMotion {
                    entity_id: p.entity_id,
                    impulse,
                });
                let mut pushed = false;
                let mut exploded = false;
                while let Ok(body) = packets.try_recv() {
                    pushed |= body == motion;
                    exploded |= body == burst;
                }
                assert!(exploded, "{row}");
                assert_eq!(pushed, impulse != [0.; 3], "{row}");
                assert_eq!(p.wind_origin.is_some(), pushed);
                samples += 1;
            }
            "fall" => {
                game.players[0].on_ground = true;
                game.moved(0, game.players[0].position, true);
                game.tick_player_projectiles(0);
                let p = &mut game.players[0];
                p.position[1] = f[1].parse().unwrap();
                p.on_ground = true;
                let [x, y, z] = p.position;
                game.moved(0, [x, y + 12., z], false);
                close(f64::from(game.players[0].vitals.health), f[2]);
                assert!(game.players[0].wind_origin.is_none());
            }
            _ => panic!("{row}"),
        }
    }
    assert_eq!(samples, 8);
    game.shutdown();
}

fn rejoin(game: &mut Game, uuid: Uuid, data: PlayerData) {
    let (out, _) = crate::net::play_channel();
    game.join(
        Joining {
            conn: 1,
            ip: std::net::Ipv4Addr::LOCALHOST.into(),
            uuid,
            name: "ZombieProbe".into(),
            properties: Vec::new(),
            client: Default::default(),
            out,
        },
        Ok(Some(data)),
    );
    game.players[0].spawn_protection = 0;
    game.players[0].awaiting_teleport = None;
}

#[test]
fn in_flight_save_and_cleanup() {
    let Some(rows) = trace("pearls.txt") else {
        return;
    };
    let (dir, mut game) = fixture();
    let uuid = game.players[0].uuid;
    let mut expected = Vec::new();
    for (i, name) in [
        "snowball",
        "blue_egg",
        "experience_bottle",
        "wind_charge",
        "ender_pearl",
    ]
    .into_iter()
    .enumerate()
    {
        let x = 2 + 2 * i as i32;
        game.world.set_block(BlockPos::new(x, 99, 8), block::STONE);
        let slot = launch(&mut game, name, Hand::Off);
        let ball = game.entities.fireball_mut(slot);
        ball.pos = [f64::from(x) + 0.5, 101.5, 8.5];
        ball.velocity = [0., -1., 0.];
        game.tick_fireball(slot);
        let ball = game.entities.fireball(slot);
        expected.push((ball.uuid, ball.thrown, ball.pos, ball.velocity));
    }
    game.shutdown();

    let mut game = open_game(&dir.0);
    load(&mut game, ORIGIN);
    assert_eq!(game.entities.len(), 4);
    let data = PlayerData::read(&dir.0, uuid.as_u128()).unwrap().unwrap();
    let entries = data.data.list("ender_pearls").unwrap();
    let entry = entries[0].as_compound().unwrap();
    let save = format!(
        "save {} {} {}",
        entries.len(),
        entry.str("id").unwrap(),
        entry.str("ender_pearl_dimension").unwrap()
    );
    assert!(rows.lines().any(|row| row == save));
    rejoin(&mut game, uuid, data);
    assert_eq!(game.entities.len(), expected.len());
    for index in 0..expected.len() {
        let slot = game.entities.at(index);
        let ball = game.entities.fireball(slot);
        assert_eq!(ball.owner, uuid.as_u128());
        assert!(expected.contains(&(ball.uuid, ball.thrown, ball.pos, ball.velocity)));
        game.tick_fireball(slot);
        assert!(game.entities.fireball(slot).removed);
    }
    game.sweep_entities();
    game.shutdown();

    let mut game = open_game(&dir.0);
    load(&mut game, ORIGIN);
    let data = PlayerData::read(&dir.0, uuid.as_u128()).unwrap().unwrap();
    rejoin(&mut game, uuid, data);
    assert!((0..game.entities.len()).all(|i| {
        !(crate::entity::ICE_BALLS..=crate::entity::WIND_CHARGES)
            .contains(&game.entities.at(i).pool())
    }));
    game.shutdown();
}

fn land(game: &mut Game, slot: Slot, row: &str) {
    game.world.set_block(BlockPos::new(8, 159, 8), block::STONE);
    let ball = game.entities.fireball_mut(slot);
    let before = ball.pos;
    ball.pos = [8.5, 160.5, 8.5];
    ball.velocity = [0., -1., 0.];
    game.entities.refile(slot, before);
    game.tick_fireball(slot);
    let f: Vec<_> = row.split_whitespace().collect();
    assert_eq!(game.dimension().id(), f[6]);
    let p = &game.players[0];
    for (value, expected) in p.position.into_iter().zip(&f[1..]) {
        close(value, expected);
    }
    close(f64::from(p.vitals.health), f[4]);
    assert_eq!(p.vitals.fall_distance, 0.);
    assert_eq!(game.entities.fireball(slot).removed, f[5] == "true");
    assert!(game.pearl_views().next().is_none());
}

#[test]
fn pearl_lifecycle_matches_vanilla() {
    use glowberry_protocol::Clientbound;
    let Some(rows) = trace("pearls.txt") else {
        return;
    };
    let row = |key: &str| rows.lines().find(|s| s.starts_with(key)).unwrap();
    let (dir, mut game) = fixture();
    let uuid = game.players[0].uuid;
    let (out, mut packets) = crate::net::play_channel();
    game.players[0].out = out;
    let slot = launch(&mut game, "ender_pearl", Hand::Main);
    let packet = play::Cooldown {
        item: item("ender_pearl").item(),
        ticks: 20,
    };
    while packets.try_recv().expect("missing cooldown") != encode(&packet) {}
    let mut bytes = bytes::BytesMut::new();
    packet.write(&mut bytes);
    assert_eq!(format!("cooldown {bytes:x}"), row("cooldown "));
    game.players[0].vitals.fall_distance = 12.;
    land(&mut game, slot, row("impact "));
    game.sweep_entities();
    game.players[0].awaiting_teleport = None;
    game.players[0].vitals = Default::default();
    game.world.set_game_rule(
        find_rule("minecraft:fall_damage").unwrap(),
        RuleValue::Bool(false),
    );
    game.ticks += 20;
    let slot = launch(&mut game, "ender_pearl", Hand::Off);
    land(&mut game, slot, row("no_fall "));
    game.sweep_entities();
    game.world.set_game_rule(
        find_rule("minecraft:fall_damage").unwrap(),
        RuleValue::Bool(true),
    );

    for vanish in [true, false] {
        game.players[0].awaiting_teleport = None;
        game.ticks += 20;
        game.world.set_game_rule(
            find_rule("minecraft:ender_pearls_vanish_on_death").unwrap(),
            RuleValue::Bool(vanish),
        );
        let slot = launch(&mut game, "ender_pearl", Hand::Main);
        game.kill(0);
        game.tick_fireball(slot);
        assert_eq!(
            format!("death {vanish} {}", game.entities.fireball(slot).removed),
            row(&format!("death {vanish} "))
        );
        game.finish_respawn(0, Dimension::Overworld, START, [0.; 2]);
        if !vanish {
            land(&mut game, slot, row("respawn "));
        }
        game.sweep_entities();
    }
    game.ticks += 20;
    game.players[0].awaiting_teleport = None;
    game.players[0].vitals = Default::default();
    let slot = launch(&mut game, "ender_pearl", Hand::Main);
    let id = game.entities.fireball(slot).uuid;
    game.leave(1, None);
    assert_eq!(
        format!("logout {}", game.entities.fireball(slot).removed),
        row("logout ")
    );
    game.sweep_entities();
    game.save_and_flush();
    let data = PlayerData::read(&dir.0, uuid.as_u128()).unwrap().unwrap();
    rejoin(&mut game, uuid, data);
    assert_eq!(
        format!("login {}", game.entities.player_pearls().count()),
        row("login ")
    );
    let slot = (0..game.entities.len())
        .map(|i| game.entities.at(i))
        .find(|s| s.pool() == PEARLS)
        .unwrap();
    let ball = game.entities.fireball_mut(slot);
    assert_eq!(ball.uuid, id);
    ball.no_gravity = true;
    ball.velocity = [0.; 3];
    game.change_dimension(0, Dimension::Nether, [8.5, 160., 8.5], [0.; 2], false);
    assert_eq!(format!("away {}", game.dimension().id()), row("away "));
    game.enter(Dimension::Overworld);
    for _ in 0..100 {
        game.ticks += 1;
        game.tick_entities();
        game.finish_dimension_tick();
    }
    assert_eq!(
        format!(
            "ticking {}",
            game.entities.fireball(slot).flight_ticks == 100
        ),
        row("ticking ")
    );
    assert_eq!(game.pearl_views().next().unwrap().chunks().count(), 9);
    // Move the ticket to a fresh chunk with no player view and wait for IO.
    let ball = game.entities.fireball_mut(slot);
    let before = ball.pos;
    ball.pos[0] += 64.;
    ball.velocity[0] = 0.25;
    game.entities.refile(slot, before);
    game.tick_fireball(slot);
    assert_eq!(game.entities.fireball(slot).flight_ticks, 100);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while game.entities.fireball(slot).flight_ticks == 100 {
        assert!(
            std::time::Instant::now() < deadline,
            "waiting for the pearl's chunk"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
        game.world.tick();
        game.install_entities();
        game.tick_fireball(slot);
    }
    assert!(game.entities.fireball(slot).pos[0] > before[0] + 64.);
    land(&mut game, slot, row("return "));
    game.shutdown();
}
