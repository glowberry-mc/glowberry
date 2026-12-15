use super::*;
use crate::game::entity_chunks::tests::{join_probe, load, open_game};
use bytes::BytesMut;
use glowberry_data::{BlockId, ItemId, packets::play::serverbound};
use glowberry_nbt::Compound;
use glowberry_protocol::{
    Clientbound, WriteExt,
    packets::{
        inventory::{ContainerInput, ContainerSetData, OpenScreen},
        play::Serverbound,
    },
};

const POS: BlockPos = BlockPos::new(8, 140, 8);

fn offset(x: i32, y: i32, z: i32) -> BlockPos {
    BlockPos::new(POS.x + x, POS.y + y, POS.z + z)
}

fn tick(game: &mut Game, step: i64) {
    let now = game.world.game_time();
    game.world.tick_at(now - now.rem_euclid(step) + step);
    game.tick_block_entities();
}

fn reload(game: &mut Game) {
    let data = game.world.block_entity(POS).unwrap().data.save_nbt(POS, 0);
    game.world
        .set_block_entity(POS, BlockEntityData::from_nbt(Box::new(data)));
}

fn base(game: &mut Game, depth: i32) {
    for x in -depth..=depth {
        for z in -depth..=depth {
            game.world
                .set_block(offset(x, -depth, z), block::IRON_BLOCK);
        }
    }
}

#[test]
fn selection_requires_payment_and_an_unlocked_tier() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    load(&mut game, ChunkPos::of_block(POS));
    let _out = join_probe(&mut game, [8.5, 140., 10.5]);
    game.world.set_block(POS, block::BEACON);
    base(&mut game, 1);
    tick(&mut game, 1);
    tick(&mut game, 80);
    game.open_menu(0, POS);
    let speed = Some(i32::from(EffectId::named("minecraft:speed").unwrap().0));
    game.select_beacon(0, [speed, None]);
    let selected = |game: &Game| {
        game.world
            .block_entity(POS)
            .unwrap()
            .metadata()
            .unwrap()
            .contains("primary_effect")
    };
    assert!(!selected(&game));
    let ContainerKind::Workstation(station) =
        &mut game.players[0].open_container.as_mut().unwrap().kind
    else {
        panic!()
    };
    station.inputs[0] = ItemStack::new(ItemId::from_name("minecraft:diamond").unwrap(), 1, None);
    game.select_beacon(0, [speed, speed]);
    game.select_beacon(0, [speed, Some(i32::MAX)]);
    assert!(!selected(&game));
    game.select_beacon(0, [speed, None]);
    assert!(selected(&game));
    assert!(
        game.players[0]
            .progress
            .done(glowberry_data::advancements::find("minecraft:nether/create_beacon").unwrap())
    );
    game.world.set_block(offset(0, 1, 0), block::STONE);
    tick(&mut game, 1);
    tick(&mut game, 80);
    assert_eq!(game.players[0].effects.level("minecraft:speed"), 0);
}

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn matches_vanilla_beacon() {
    let Some(path) = std::env::var_os("GLOWBERRY_BEACON_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    load(&mut game, ChunkPos::of_block(POS));
    let mut packets = join_probe(&mut game, [8.5, 140., 10.5]);
    game.world.set_block(POS, block::BEACON);
    tick(&mut game, 1);
    let mut levels = 0;
    let mut menu = 0;
    let mut paid = std::collections::BTreeSet::new();
    for line in trace.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields.as_slice() {
            ["powers", ..] => {
                let names: Vec<_> = line[8..line.len() - 1].split(", ").collect();
                for level in 1..=4 {
                    for (i, name) in names.iter().enumerate() {
                        for j in -1..names.len() as i32 {
                            let expected = format!("valid {level} {i} {j}");
                            assert_eq!(
                                valid(level, name, names.get(j as usize).copied()),
                                trace.lines().any(|row| row == expected),
                                "{expected}"
                            );
                        }
                    }
                }
            }
            ["base", ..] => {
                levels += 1;
                base(&mut game, levels);
                tick(&mut game, 80);
                assert!(line.contains(&format!("Levels:{levels}")));
                game.players[0].inventory.set_slot(
                    crate::inventory::HOTBAR.start,
                    ItemStack::new(ItemId::from_name("minecraft:diamond").unwrap(), 1, None),
                );
                game.open_menu(0, POS);
                menu = game.players[0].open_container.as_ref().unwrap().id();
            }
            ["menu", hex] => {
                let body = std::iter::from_fn(|| packets.try_recv().ok())
                    .find(|body| body[0] == OpenScreen::ID as u8)
                    .unwrap();
                assert_eq!(body[1..], bytes(hex));
            }
            ["data", id, value] => {
                let expected = glowberry_protocol::encode(&ContainerSetData {
                    container_id: menu,
                    id: id.parse().unwrap(),
                    value: value.parse().unwrap(),
                });
                let body = std::iter::from_fn(|| packets.try_recv().ok())
                    .find(|body| body[0] == ContainerSetData::ID as u8)
                    .unwrap();
                assert_eq!(body, expected);
            }
            ["pay", item] => {
                paid.insert(ItemId::from_name(item).unwrap().0);
            }
            ["request", hex] => {
                crate::game::tests::storage::click(&mut game, 0, 28, ContainerInput::Pickup);
                crate::game::tests::storage::click(&mut game, 0, 0, ContainerInput::Pickup);
                let mut buf = BytesMut::new();
                buf.put_varint(serverbound::SET_BEACON);
                buf.extend_from_slice(&bytes(hex));
                game.handle_packet(0, Serverbound::decode(&buf).unwrap());
                let p = &mut game.players[0];
                let container = p.open_container.as_mut().unwrap();
                container.send_changes(
                    &p.inventory,
                    &game.world,
                    &mut super::super::Player::sink(&p.out),
                );
                let ContainerKind::Workstation(station) = &container.kind else {
                    panic!()
                };
                assert!(station.inputs[0].is_empty());
                game.close_open_container(0, false);
                tick(&mut game, 80);
            }
            ["speed", ..] => {
                let speed = game.players[0].effects.iter().next().unwrap();
                assert_eq!(speed.id.name(), "minecraft:speed");
                assert_eq!(
                    format!(
                        "speed {} {} {} {}",
                        speed.amplifier,
                        speed.duration,
                        speed.ambient(),
                        speed.visible()
                    ),
                    line
                );
                game.players[0].effects.clear(None);
            }
            ["chosen", ..] | ["reload", ..] => {
                if fields[0] == "reload" {
                    reload(&mut game);
                }
                let data = game.world.block_entity(POS).unwrap().metadata().unwrap();
                assert!(line.contains(&format!("Levels:{}", data.int("Levels").unwrap())));
                for key in ["primary_effect", "secondary_effect"] {
                    assert_eq!(
                        data.str(key),
                        line.contains(key).then_some("minecraft:speed")
                    );
                }
            }
            ["reach", distance, expected] => {
                let x = distance.parse::<f64>().unwrap();
                game.players[0].position = [8.5 + x, if x == 0.0 { 240.0 } else { 140.0 }, 8.5];
                tick(&mut game, 80);
                tick(&mut game, 80);
                assert_eq!(
                    game.players[0].effects.level("minecraft:speed") > 0,
                    *expected == "true",
                    "{line}"
                );
                game.players[0].effects.clear(None);
            }
            ["beam", block, ..] => {
                game.world
                    .set_block(offset(0, 1, 0), block::RED_STAINED_GLASS);
                game.world.set_block(
                    offset(0, 3, 0),
                    BlockId::from_name(block).unwrap().default_state(),
                );
                assert_eq!(
                    scan(&game.world, POS, 0) == CLEAR,
                    !line.contains("[]"),
                    "{line}"
                );
            }
            _ => {}
        }
    }
    assert_eq!(levels, 4);
    assert_eq!(
        paid,
        tags::item::BEACON_PAYMENT_ITEMS
            .ids()
            .iter()
            .copied()
            .collect()
    );
}

#[test]
fn matches_vanilla_conduit() {
    let Some(path) = std::env::var_os("GLOWBERRY_BEACON_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    for x in 0..=3 {
        load(&mut game, ChunkPos { x, z: 0 });
    }
    let swimmer = [9.5, 140., 8.5];
    let mut out = join_probe(&mut game, swimmer);
    let mut ring = Vec::new();
    for x in -2i32..=2 {
        for y in -2i32..=2 {
            for z in -2i32..=2 {
                if x.abs().max(y.abs()).max(z.abs()) < 2 {
                    game.world.set_block(offset(x, y, z), block::WATER);
                } else if x * y * z == 0 {
                    ring.push(offset(x, y, z));
                }
            }
        }
    }
    game.world.set_block(POS, block::CONDUIT);
    game.world.set_block(offset(4, 0, 0), block::WATER);
    let mob = game
        .summon("minecraft:zombie", [12.5, 140., 8.5], Compound::new())
        .unwrap();
    let mut restored = false;
    let mut air = None;
    for line in trace.lines() {
        let f: Vec<_> = line.split_whitespace().collect();
        match f.as_slice() {
            ["underwater", ..] => air = Some(line),
            ["frame", size, active, hunting, health, ..] => {
                let count = size.parse::<usize>().unwrap();
                for (i, &pos) in ring.iter().enumerate() {
                    game.world.set_block(
                        pos,
                        if i < count {
                            block::PRISMARINE
                        } else {
                            block::AIR
                        },
                    );
                }
                tick(&mut game, 40);
                let player = &game.players[0];
                let power = player
                    .effects
                    .iter()
                    .find(|e| e.id.name() == "minecraft:conduit_power");
                assert_eq!(power.is_some(), *active == "true", "{line}");
                let data = game.world.block_entity(POS).unwrap().metadata().unwrap();
                let target = saved::read_uuid(data, "Target");
                assert_eq!(target.is_some(), line.contains("Target:"), "{line}");
                assert_eq!(
                    target,
                    (*hunting == "true").then_some(game.entities.mob(mob).uuid.as_u128())
                );
                assert_eq!(
                    game.entities.mob(mob).health,
                    health.parse::<f32>().unwrap()
                );
                if let Some(power) = power {
                    assert!(trace.contains(&format!(
                        "effect minecraft:conduit_power {} {}",
                        power.amplifier, power.duration
                    )));
                    let flags = (power.ambient(), power.visible());
                    game.players[0].air = 200;
                    game.tick_player_effects(0);
                    let p = &game.players[0];
                    assert_eq!(
                        air.take().unwrap(),
                        format!(
                            "underwater {} {} {} {}",
                            p.air,
                            p.effects.level("minecraft:night_vision") > 0,
                            flags.0,
                            flags.1
                        )
                    );
                }
                if target.is_some() && !restored {
                    reload(&mut game);
                    restored = true;
                }
            }
            ["rain", distance, wet, expected] => {
                let x = distance.parse::<f64>().unwrap();
                game.players[0].position = [8.5 + x, 140., 8.5];
                game.world.set_weather(0, 1000, *wet == "true", false);
                for _ in 0..100 {
                    game.world.step_time_and_weather();
                }
                tick(&mut game, 40);
                assert_eq!(
                    game.players[0].effects.breathes_underwater(),
                    *expected == "true",
                    "{line}"
                );
            }
            ["dry", active] => {
                game.players[0].position = swimmer;
                game.world.set_block(offset(0, -1, 0), block::GLASS);
                tick(&mut game, 40);
                assert_eq!(
                    game.players[0].effects.breathes_underwater(),
                    *active == "true"
                );
                game.world.set_block(offset(0, -1, 0), block::WATER);
            }
            _ => continue,
        }
        game.players[0].effects.clear(None);
    }
    assert!(restored);
    // The short ambient call is random and the long call follows world time.
    let events = [
        "minecraft:block.conduit.activate",
        "minecraft:block.conduit.deactivate",
        "minecraft:block.conduit.attack.target",
    ];
    let ids =
        events.map(|name| i32::from(glowberry_data::SoundEventId::from_name(name).unwrap().0));
    let actual = std::iter::from_fn(|| out.try_recv().ok())
        .filter_map(|body| {
            let mut reader = glowberry_protocol::Reader::new(&body);
            if reader.varint().ok()? != Sound::ID {
                return None;
            }
            let id = reader.varint().ok()? - 1;
            ids.iter().position(|value| *value == id).map(|i| events[i])
        })
        .collect::<Vec<_>>();
    let expected = trace
        .lines()
        .filter_map(|line| line.strip_prefix("sound "))
        .filter(|name| events.contains(name))
        .collect::<Vec<_>>();
    assert_eq!(actual, expected);
}
