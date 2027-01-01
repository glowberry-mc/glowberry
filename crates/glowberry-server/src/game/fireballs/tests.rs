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
        entity_chunks::tests::{TestWorld, join_probe, open_game},
    },
    inventory::{HOTBAR, OFF_HAND},
    rng::Rng,
    vitals::Difficulty,
    world::{Dimension, chunk::ChunkPos, wait::Wait},
};

const START: [f64; 3] = [8.5, 100.0, 4.5];
const ORIGIN: ChunkPos = ChunkPos { x: 0, z: 0 };

fn fixture() -> (TestWorld, Game) {
    let dir = TestWorld(std::env::temp_dir().join(format!("glowberry-throw-{}", Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    game.world.set_difficulty(Difficulty::Normal);
    load_chunk(&mut game, ORIGIN);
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

fn advance(game: &mut Game, ticks: u64) {
    for _ in 0..ticks {
        game.ticks += 1;
        game.players[0].tick_cooldowns();
    }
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
            yaw: game.players[0].yaw,
            pitch: game.players[0].pitch,
        },
    );
    assert_eq!(game.entities.len(), index + 1, "{name}");
    game.entities.at(index)
}

fn trace(name: &str) -> Option<String> {
    let root = PathBuf::from(std::env::var_os("GLOWBERRY_THROW_TRACE")?);
    Some(crate::checks::read_recording(&root.join(name)))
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
            "summon" => {
                let slot = game
                    .summon(&format!("minecraft:{name}"), START, Compound::new())
                    .unwrap();
                let saved = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
                close(saved.double("acceleration_power").unwrap(), f[2]);
            }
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
                p.on_ground = p.game_mode == GameMode::Creative;
                let moving = hand == Hand::Off;
                p.known_movement = if moving { [0.3, 0.2, -0.1] } else { [0.; 3] };
                [p.yaw, p.pitch] = if moving { [40., -35.] } else { [0.; 2] };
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
                    u64::from(p.cooldowns.remaining(item(name).item().name())),
                    delay
                );
                assert_eq!(ball.owner == p.uuid.as_u128(), f[7] == "true");
                close(ball.pos[1], f[8]);
                for i in 0..3 {
                    assert!(
                        (ball.velocity[i] - f[9 + i].parse::<f64>().unwrap()).abs() < 0.052,
                        "{row}"
                    );
                }
                game.entities.fireball_mut(slot).velocity = [0.0, 0.0, 1.5];
                if delay != 0 {
                    advance(&mut game, delay - 1);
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
                    advance(&mut game, 1);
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
                let mut level = blocks!(game);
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

fn enchantment(id: &str) -> Compound {
    Compound::new().with("minecraft:enchantments", Compound::new().with(id, 4))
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
        24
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
        advance(&mut game, 20);
        let p = &mut game.players[0];
        p.game_mode = GameMode::Creative;
        p.awaiting_teleport = None;
        p.position = START;
        let mut nbt = Compound::new().with("NoGravity", true);
        let target = match f[2] {
            "armour" | "protected" | "breach" => {
                let mut chest = Compound::new().with("id", "minecraft:diamond_chestplate");
                if f[2] == "protected" {
                    chest.insert("components", enchantment("minecraft:projectile_protection"));
                }
                nbt.insert("NoAI", true);
                nbt.insert("equipment", Compound::new().with("chest", chest));
                "blaze"
            }
            name => name,
        };
        let mob = game
            .summon(&format!("minecraft:{target}"), [8.5, 100.0, 8.5], nbt)
            .unwrap();
        // The probe gives an equipped target one turn to apply its armour.
        if matches!(f[2], "armour" | "protected" | "breach") {
            game.tick_mob(mob, 0);
        }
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
        if f[2] == "breach" {
            let mace = Compound::new()
                .with("id", "minecraft:mace")
                .with("components", enchantment("minecraft:breach"));
            let mace = ItemStack::from_nbt(&mace).unwrap();
            assert!(!crate::enchantments::list(&mace, false).is_empty());
            game.players[0].inventory.set_slot(HOTBAR.start, mace);
        }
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
            advance(&mut game, 20);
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
        // Estimate the variance from vanilla alone so an inflated spawn rate
        // cannot widen its own tolerance. Both samples have the same size.
        assert!(trials >= 16_384);
        for (observed, expected) in [(singles, f[3]), (fours, f[4])] {
            let expected = expected.parse::<f64>().unwrap();
            let rate = expected / f64::from(trials);
            let tolerance = 4.0 * (2.0 * expected * (1.0 - rate)).sqrt();
            assert!(
                (expected - f64::from(observed)).abs() <= tolerance,
                "{observed} vs {row}"
            );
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
                advance(&mut game, 10);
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
        expected.push((ball.uuid, ball.thrown(), ball.pos, ball.velocity));
    }
    game.shutdown();

    let mut game = open_game(&dir.0);
    load_chunk(&mut game, ORIGIN);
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
        assert!(expected.contains(&(ball.uuid, ball.thrown(), ball.pos, ball.velocity)));
        game.tick_fireball(slot);
        assert!(game.entities.fireball(slot).removed);
    }
    game.sweep_entities();
    game.shutdown();

    let mut game = open_game(&dir.0);
    load_chunk(&mut game, ORIGIN);
    let data = PlayerData::read(&dir.0, uuid.as_u128()).unwrap().unwrap();
    rejoin(&mut game, uuid, data);
    assert!((0..game.entities.len()).all(|i| {
        !(crate::entity::ICE_BALLS..=crate::entity::WIND_CHARGES)
            .contains(&game.entities.at(i).pool())
    }));
    game.shutdown();
}

fn load_chunk(game: &mut Game, pos: ChunkPos) {
    let mut wait = Wait::new("the pearl's chunk");
    while game.world.chunk(pos).is_none() {
        game.world.wait_for_chunks();
        game.install_entities();
        wait.on_world(&game.world);
    }
    game.world.finish_inventory_ticks();
}

fn tick_pearls_until(game: &mut Game, done: impl Fn(&Game) -> bool) {
    for _ in 0..10_000 {
        if done(game) {
            return;
        }
        game.world.wait_for_chunks();
        game.install_entities();
        game.ticks += 1;
        game.world.tick();
        game.install_entities();
        game.tick_entities();
        game.sweep_entities();
        game.finish_dimension_tick();
    }
    panic!("waiting for pearl flight after 10000 ticks");
}

fn line_matches(expected: &str, actual: &str) -> bool {
    let mut exp = expected.split_whitespace();
    let mut act = actual.split_whitespace();
    loop {
        match (exp.next(), act.next()) {
            (None, None) => return true,
            (Some(e), Some(a)) => {
                if e == a {
                    continue;
                }
                match (e.parse::<f64>(), a.parse::<f64>()) {
                    (Ok(ev), Ok(av)) if (ev - av).abs() < 1e-6 => continue,
                    _ => return false,
                }
            }
            _ => return false,
        }
    }
}

fn assert_pearl_lines(expected: &[&str], actual: &[String]) {
    let first_diff = expected
        .iter()
        .zip(actual.iter())
        .enumerate()
        .find(|(_, (e, a))| !line_matches(e, a));
    if let Some((index, (e, a))) = first_diff {
        panic!(
            "pearl trace mismatch (expected {} lines, actual {} lines); first differing line {}:\n  expected: {e}\n  actual:   {a}",
            expected.len(),
            actual.len(),
            index + 1,
        );
    }
    if expected.len() != actual.len() {
        let index = expected.len().min(actual.len());
        let e = expected.get(index).copied().unwrap_or("<end of trace>");
        let a = actual.get(index).map_or("<end of trace>", String::as_str);
        panic!(
            "pearl trace length mismatch (expected {} lines, actual {} lines); first differing line {}:\n  expected: {e}\n  actual:   {a}",
            expected.len(),
            actual.len(),
            index + 1,
        );
    }
}

fn land_line(game: &mut Game, slot: Slot, label: &str) -> String {
    load_chunk(game, ORIGIN);
    game.world.set_block(BlockPos::new(8, 159, 8), block::STONE);
    let ball = game.entities.fireball_mut(slot);
    let before = ball.pos;
    ball.pos = [8.5, 160.5, 8.5];
    ball.velocity = [0., -1., 0.];
    game.entities.refile(slot, before);
    game.tick_fireball(slot);
    let removed = game.entities.fireball(slot).removed;
    let Some(p) = game.players.first() else {
        return format!(
            "{label} <missing player in {}; pearl removed={removed}, chunk loaded={}>",
            game.dimension().id(),
            game.world.has_entity_chunk(ORIGIN),
        );
    };
    assert_eq!(p.vitals.fall_distance, 0., "{label}: fall distance");
    assert!(
        !game.entities.held_by_pearl(ORIGIN),
        "{label}: pearl ticket"
    );
    format!(
        "{label} {} {} {} {} {} {} {} {} {}",
        p.position[0],
        p.position[1],
        p.position[2],
        p.vitals.health,
        removed,
        game.dimension().id(),
        p.known_movement[0],
        p.known_movement[1],
        p.known_movement[2],
    )
}

fn die_after_throw(game: &mut Game, vanish: bool) -> Slot {
    game.world.set_game_rule(
        find_rule("minecraft:ender_pearls_vanish_on_death").unwrap(),
        RuleValue::Bool(vanish),
    );
    let slot = launch(game, "ender_pearl", Hand::Main);
    game.kill(0);
    game.tick_fireball(slot);
    slot
}

#[test]
fn a_surviving_pearl_only_hurts_after_loading() {
    for (loaded, health) in [(false, 20.), (true, 15.)] {
        let (_dir, mut game) = fixture();
        let slot = die_after_throw(&mut game, false);
        game.finish_respawn(0, Dimension::Overworld, START, [0.; 2]);
        if loaded {
            game.apply_packet(0, play::Serverbound::PlayerLoaded);
        }
        land_line(&mut game, slot, "respawn");
        assert_eq!(game.players[0].vitals.health, health, "loaded={loaded}");
        game.shutdown();
    }
}

#[test]
fn pearl_lifecycle_matches_vanilla() {
    use glowberry_protocol::Clientbound;
    let Some(rows) = trace("pearls.txt") else {
        return;
    };
    let expected: Vec<&str> = rows
        .lines()
        .filter(|line| {
            !["save ", "fast ", "mite ", "concurrent "]
                .iter()
                .any(|prefix| line.starts_with(prefix))
        })
        .collect();
    if expected.is_empty() {
        crate::checks::incomplete_recording("no pearl lifecycle rows in pearls.txt");
    }
    let mut actual = Vec::new();
    let (dir, mut game) = fixture();
    let uuid = game.players[0].uuid;
    let (out, mut packets) = crate::net::play_channel();
    game.players[0].out = out;
    let slot = launch(&mut game, "ender_pearl", Hand::Main);
    let packet = play::Cooldown {
        group: "minecraft:ender_pearl",
        ticks: 20,
    };
    while packets.try_recv().expect("missing cooldown") != encode(&packet) {}
    let mut bytes = bytes::BytesMut::new();
    packet.write(&mut bytes);
    actual.push(format!("cooldown {bytes:x}"));
    game.players[0].known_movement = [0.5, 0.2, -0.3];
    game.players[0].vitals.fall_distance = 12.;
    actual.push(land_line(&mut game, slot, "impact"));
    game.sweep_entities();
    game.players[0].awaiting_teleport = None;
    game.players[0].vitals = Default::default();

    for vanish in [true, false] {
        game.acknowledge_spawn(0);
        advance(&mut game, 20);
        let slot = die_after_throw(&mut game, vanish);
        actual.push(format!(
            "death {vanish} {}",
            game.entities.fireball(slot).removed
        ));
        game.finish_respawn(0, Dimension::Overworld, START, [0.; 2]);
        game.apply_packet(0, play::Serverbound::PlayerLoaded);
        if !vanish {
            actual.push(land_line(&mut game, slot, "respawn"));
        }
        game.sweep_entities();
    }

    game.players[0].awaiting_teleport = None;
    game.players[0].vitals = Default::default();
    game.world.set_game_rule(
        find_rule("minecraft:fall_damage").unwrap(),
        RuleValue::Bool(false),
    );
    advance(&mut game, 20);
    let slot = launch(&mut game, "ender_pearl", Hand::Off);
    actual.push(land_line(&mut game, slot, "no_fall"));
    game.sweep_entities();
    game.world.set_game_rule(
        find_rule("minecraft:fall_damage").unwrap(),
        RuleValue::Bool(true),
    );

    advance(&mut game, 20);
    game.players[0].awaiting_teleport = None;
    game.players[0].vitals = Default::default();
    let slot = launch(&mut game, "ender_pearl", Hand::Main);
    let id = game.entities.fireball(slot).uuid;
    game.leave(1, None);
    actual.push(format!("logout {}", game.entities.fireball(slot).removed));
    game.sweep_entities();
    game.save_and_flush();
    let data = PlayerData::read(&dir.0, uuid.as_u128()).unwrap().unwrap();
    rejoin(&mut game, uuid, data);
    actual.push(format!("login {}", game.entities.player_pearls().count()));
    let slot = (0..game.entities.len())
        .map(|i| game.entities.at(i))
        .find(|s| s.pool() == PEARLS)
        .unwrap();
    let ball = game.entities.fireball_mut(slot);
    assert_eq!(ball.uuid, id);
    ball.no_gravity = true;
    ball.velocity = [0.; 3];
    game.change_dimension(0, Dimension::Nether, [8.5, 160., 8.5], [31., -22.], false);
    let (out, mut packets) = crate::net::play_channel();
    game.players[0].out = out;
    game.players[0].known_movement = [0.5, 0.2, -0.3];
    actual.push(format!("away {}", game.dimension().id()));
    game.enter(Dimension::Overworld);
    for _ in 0..100 {
        game.ticks += 1;
        game.tick_entities();
        game.finish_dimension_tick();
    }
    actual.push(format!(
        "ticking {}",
        game.entities.fireball(slot).flight_ticks == 100
    ));
    assert!(game.entities.held_by_pearl(ORIGIN));
    // Move the ticket to a fresh chunk with no player view and wait for IO.
    let ball = game.entities.fireball_mut(slot);
    let before = ball.pos;
    ball.pos[0] += 64.;
    ball.velocity[0] = 0.25;
    game.entities.refile(slot, before);
    game.views_changed = true;
    game.tick_fireball(slot);
    assert_eq!(game.entities.fireball(slot).flight_ticks, 100);
    tick_pearls_until(&mut game, |g| g.entities.fireball(slot).flight_ticks > 100);
    assert!(game.entities.fireball(slot).pos[0] > before[0] + 64.);
    actual.push(land_line(&mut game, slot, "return"));
    if let Some(p) = game.players.first() {
        assert_eq!([p.yaw, p.pitch], [31., -22.]);
        let probe = encode(&play::PlayerPosition {
            teleport_id: p.last_teleport_id,
            position: p.position,
            yaw: 0.,
            pitch: 0.,
            relative_flags: 0,
        });
        let prefix = &probe[..probe.len() - 4];
        let mut flags = None;
        while let Ok(body) = packets.try_recv() {
            if body.len() == probe.len() && &body[..prefix.len()] == prefix {
                flags = Some(i32::from_be_bytes(body[prefix.len()..].try_into().unwrap()));
            }
        }
        if let Some(flags) = flags {
            actual.push(format!("flags {flags}"));
        }
    }
    assert_pearl_lines(&expected, &actual);
    game.sweep_entities();
    game.shutdown();
}

#[test]
fn cross_dimension_endermite_matches_vanilla() {
    let Some(rows) = trace("pearls.txt") else {
        return;
    };
    let row = rows
        .lines()
        .find(|r| r.starts_with("mite "))
        .expect("missing mite line in pearls.txt");
    let f: Vec<_> = row.split_whitespace().collect();
    let (_dir, mut game) = fixture();
    let slot = launch(&mut game, "ender_pearl", Hand::Main);
    game.change_dimension(0, Dimension::Nether, [5.5, 160., 6.5], [0.; 2], false);
    game.enter(Dimension::Overworld);
    // Pick a stream whose first draw rolls an endermite.
    game.rng = (0..)
        .map(Rng::seeded)
        .find(|r| r.clone().next_f32() < 0.05)
        .unwrap();
    let expected_return = rows
        .lines()
        .find(|r| r.starts_with("return "))
        .expect("missing return line in pearls.txt");
    let actual_return = land_line(&mut game, slot, "return");
    assert_pearl_lines(&[expected_return], &[actual_return]);
    game.enter(Dimension::from_id(f[1]).unwrap());
    let mob = game
        .entities
        .mob_slots()
        .next()
        .expect("endermite in the pearl's dimension");
    let mite = game.entities.mob(mob);
    assert_eq!(mite.type_id.name(), "minecraft:endermite");
    for (value, expected) in mite.pos.into_iter().zip(&f[2..]) {
        close(value, expected);
    }
    game.shutdown();
}

#[test]
fn fast_pearl_crosses_unloaded_chunks() {
    let (_dir, mut game) = fixture();
    let off_path = ChunkPos { x: 0, z: 2 };
    load_chunk(&mut game, off_path);
    let wall = BlockPos::new(128, 101, 4);
    load_chunk(&mut game, ChunkPos::of_block(wall));
    game.world.set_block(wall, block::STONE);
    let slot = launch(&mut game, "ender_pearl", Hand::Main);
    let ball = game.entities.fireball_mut(slot);
    ball.no_gravity = true;
    ball.velocity = [80., 0., 0.];
    game.change_dimension(0, Dimension::Nether, START, [0.; 2], false);
    game.enter(Dimension::Overworld);
    game.tick_entities();
    let destination = ChunkPos { x: 5, z: 0 };
    assert!(game.world.is_loading(destination));
    assert_eq!(game.entities.fireball(slot).pos[0], START[0]);
    game.finish_dimension_tick();
    assert!(!game.world.has_entity_chunk(off_path));
    assert!(!game.world.has_entity_chunk(ChunkPos::of_block(wall)));
    tick_pearls_until(&mut game, |g| g.entities.fireball(slot).flight_ticks == 1);
    let ball = game.entities.fireball(slot);
    assert_eq!(ChunkPos::containing(ball.pos[0], ball.pos[2]), destination);
    if let Some(rows) = trace("pearls.txt") {
        let row = rows.lines().find(|r| r.starts_with("fast ")).unwrap();
        let f: Vec<_> = row.split_whitespace().collect();
        close(ball.pos[0], f[1]);
        close(ball.velocity[0], f[2]);
    }
    // The wall lies in an intermediate chunk of the second step.
    let landing = ball.pos;
    tick_pearls_until(&mut game, |g| {
        g.entities.player_pearls().all(|p| p.flight_ticks >= 2)
    });
    assert!(game.entities.player_pearls().next().is_none());
    assert_eq!(game.players[0].position, landing);
    assert!(!game.entities.held_by_pearl(destination));
    game.shutdown();
}

#[test]
fn death_releases_pending_pearl_loads_in_both_dimensions() {
    let (_dir, mut game) = fixture();
    for dimension in [Dimension::Overworld, Dimension::Nether] {
        if game.dimension() != dimension {
            game.change_dimension(0, dimension, START, [0.; 2], false);
            game.acknowledge_spawn(0);
            advance(&mut game, 20);
        }
        let slot = launch(&mut game, "ender_pearl", Hand::Main);
        let ball = game.entities.fireball_mut(slot);
        let before = ball.pos;
        ball.pos[0] += 1024.;
        game.entities.refile(slot, before);
        game.tick_entities();
    }
    for dimension in [Dimension::Overworld, Dimension::Nether] {
        game.enter(dimension);
        game.finish_dimension_tick();
        assert!(game.world.is_loading(ChunkPos { x: 64, z: 0 }));
    }
    game.kill(0);
    for dimension in [Dimension::Nether, Dimension::Overworld] {
        game.enter(dimension);
        assert!(game.views_changed, "cancel pending loads in {dimension:?}");
        assert!(!game.entities.held_by_pearl(ChunkPos { x: 64, z: 0 }));
    }
    game.shutdown();
}

#[test]
fn distant_pearls_keep_flying_until_the_owner_logs_out() {
    let (_dir, mut game) = fixture();
    for i in 1..=17 {
        game.players[0].position = [8.5 + 64. * f64::from(i), 170., 8.5];
        advance(&mut game, 20);
        let slot = launch(&mut game, "ender_pearl", Hand::Main);
        let ball = game.entities.fireball_mut(slot);
        ball.no_gravity = true;
        ball.velocity = [0., 0., 0.2];
    }
    game.change_dimension(0, Dimension::Nether, START, [0.; 2], false);
    game.enter(Dimension::Overworld);

    // No player sees these chunks. Let each pearl load its own square and
    // cross into the next chunk, including the usual periodic unloads.
    tick_pearls_until(&mut game, |g| {
        g.ticks.is_multiple_of(20)
            && g.world.waiting_chunks() == 0
            && g.entities.player_pearls().all(|p| p.flight_ticks >= 100)
    });
    let flying = game
        .entities
        .player_pearls()
        .filter(|p| p.pos[2] >= 16.)
        .count();
    assert_eq!(flying, 17);
    if let Some(rows) = trace("pearls.txt") {
        let row = rows.lines().find(|r| r.starts_with("concurrent ")).unwrap();
        assert_eq!(format!("concurrent {flying}"), row);
    }
    assert_eq!(game.world.loaded_chunks(), 17 * 9);

    game.leave(1, None);
    game.enter(Dimension::Overworld);
    game.ticks += 20;
    game.finish_dimension_tick();
    assert_eq!(game.world.loaded_chunks(), 0);
    game.shutdown();
}

#[test]
fn wither_blasts_match_vanilla() {
    let Ok(path) = std::env::var("GLOWBERRY_WITHER_BLASTS") else {
        return;
    };
    let trace = fs::read_to_string(path).unwrap();
    let start = [8.5, 100., 8.5];
    let wall = BlockPos::new(12, 100, 8);
    for kind in ["spawn", "black", "blue"] {
        for grief in [true, false] {
            let (_dir, mut game) = fixture();
            game.world.set_game_rule(
                find_rule("minecraft:mob_griefing").unwrap(),
                RuleValue::Bool(grief),
            );
            game.world.set_block(wall, block::OBSIDIAN);
            game.world.trace = Some(Vec::new());
            let slot = if kind == "spawn" {
                game.summon("minecraft:wither", start, Compound::new().with("Invul", 1))
                    .unwrap()
            } else {
                game.launch_fireball(
                    (0, 0),
                    start,
                    [1., 0., 0.],
                    Some(Blast::Skull {
                        blue: kind == "blue",
                    }),
                )
            };
            let plot = if kind == "blue" && !grief {
                "protected"
            } else {
                kind
            };
            let mut checked = false;
            for line in trace.lines() {
                let fields = line.split_whitespace().collect::<Vec<_>>();
                if fields[1] != plot {
                    continue;
                }
                match fields[0] {
                    "flight" if kind == "spawn" => game.tick_entities(),
                    "flight" => {
                        let shot = game.entities.fireball(slot);
                        assert!(
                            (shot.pos[0] - fields[3].parse::<f64>().unwrap()).abs() < 1e-8,
                            "{line} {:?}",
                            shot.pos
                        );
                        game.tick_fireball(slot);
                    }
                    "blast" => {
                        let x = fields[2].parse::<f64>().unwrap();
                        let y = fields[3].parse::<f64>().unwrap();
                        let radius = fields[4].parse::<f32>().unwrap();
                        assert!(game.world.trace.as_ref().unwrap().iter().any(|event| matches!(event,crate::world::Traced::Explosion(pos,power) if (pos[0]-x).abs()<1e-6 && (pos[1]-y).abs()<1e-6 && *power==radius)),"{line}");
                        assert_eq!(
                            game.world.block(wall).data().is_air(),
                            fields[5] == "true",
                            "{line}"
                        );
                        checked = true;
                    }
                    _ => panic!("{line}"),
                }
            }
            assert!(checked);
        }
    }
}

#[test]
fn frozen_pearl_expiry_matches_vanilla() {
    let Some(root) = std::env::var_os("GLOWBERRY_PEARL_TRACE") else {
        return;
    };
    for (scene, crossing, expected) in [("isolated", false, 12), ("prepared", true, 9)] {
        let rows = crate::checks::read_recording(
            &std::path::Path::new(&root).join(scene).join("trace.tsv"),
        );
        let (_dir, mut game) = fixture();
        load_chunk(&mut game, ChunkPos { x: 1, z: 0 });
        let slot = launch(&mut game, "ender_pearl", Hand::Main);
        let shot = game.entities.fireball_mut(slot);
        shot.no_gravity = true;
        shot.velocity = [0.; 3];
        let mut elapsed = 0;
        let mut samples = 0;
        for row in rows
            .lines()
            .filter_map(|line| line.strip_prefix("expiry\t"))
        {
            let (age, last) = row.split_once('\t').unwrap();
            let age = age.parse::<i32>().unwrap();
            game.set_frozen(false);
            while elapsed < age {
                let shot = game.entities.fireball_mut(slot);
                shot.velocity[0] = if crossing && elapsed == 10 { 9. } else { 0. };
                game.tick_fireball(slot);
                elapsed += 1;
            }
            game.set_frozen(true);
            game.retire_pearl(slot);
            let (pos, expires) = game.entities.pearl_holds.pop().unwrap();
            assert_eq!(pos.x, i32::from(crossing));
            // The recording samples at the start of a tick. Expiry happens at its end.
            assert_eq!(
                expires - game.world.game_time() - 1,
                last.parse::<i64>().unwrap(),
                "{scene} at {age}"
            );
            samples += 1;
        }
        game.shutdown();
        if samples != expected {
            crate::checks::incomplete_recording(&format!(
                "{scene} had {samples} expiry rows, expected {expected}"
            ));
        }
    }
}

#[test]
fn clearing_a_blue_skull_updates_viewers_but_not_new_pairings() {
    let (_dir, mut game) = fixture();
    let slot = game.launch_fireball(
        (0, 0),
        START,
        [1., 0., 0.],
        Some(Blast::Skull { blue: true }),
    );
    let id = game.entities.fireball(slot).id;
    let (out, mut packets) = crate::net::play_channel();
    game.players[0].out = out;
    game.players[0].tracking.insert(id);
    let mut data = game.entities.snapshot_data(slot).unwrap();
    data.insert("dangerous", 0i8);
    assert!(game.edit_entity(slot, data));
    let reset = encode(&play::SetEntityData {
        entity_id: id,
        values: &[(8, EntityData::Bool(false))],
    });
    assert!(std::iter::from_fn(|| packets.try_recv().ok()).any(|body| body == reset));
    assert_eq!(
        pairing(game.entities.fireball(slot), game.entities.tracking(slot)).len(),
        1
    );
}

#[test]
fn a_snowball_hits_the_right_target_in_a_crowd() {
    let (_dir, mut game) = fixture();
    game.players[0].game_mode = GameMode::Creative;
    let still = Compound::new().with("NoGravity", true).with("NoAI", true);
    // A farm's worth of snowballs filed around two blazes in one section.
    // The hit lookup passes whole runs of them by; the nearer blaze must
    // still be the one struck, and the crowd itself left alone.
    let mut crowd = 0;
    let mut file_crowd = |game: &mut Game| {
        for _ in 0..48 {
            game.summon("minecraft:snowball", [8.5, 100.5, 7.0], Compound::new())
                .unwrap();
            crowd += 1;
        }
    };
    file_crowd(&mut game);
    let near = game
        .summon("minecraft:blaze", [8.5, 100.0, 8.5], still.clone())
        .unwrap();
    file_crowd(&mut game);
    let far = game
        .summon("minecraft:blaze", [8.5, 100.0, 11.5], still)
        .unwrap();
    file_crowd(&mut game);
    let far_health = game.entities.mob(far).health;
    let slot = launch(&mut game, "snowball", Hand::Main);
    let ball = game.entities.fireball_mut(slot);
    ball.pos = [8.5, 100.5, 5.5];
    ball.velocity = [0.0, 0.0, 1.5];
    let mut ticks = 0;
    while !game.entities.fireball(slot).removed && ticks < 10 {
        game.tick_fireball(slot);
        ticks += 1;
    }
    assert!(game.entities.fireball(slot).removed, "the snowball landed");
    assert!(
        game.entities.mob(near).health < far_health,
        "the nearer blaze was struck"
    );
    assert_eq!(game.entities.mob(far).health, far_health);
    let left = game
        .entities
        .all_slots()
        .filter(|&slot| {
            slot.pool() == crate::entity::SNOWBALLS && !game.entities.fireball(slot).removed
        })
        .count();
    assert_eq!(left, crowd, "the crowd was left alone");
    game.shutdown();
}
