use super::*;
use crate::game::entity_chunks::tests::{join_probe, load, open_game};
use crate::{container::BlockEntityStore, world::chunk::ChunkPos};
use bytes::BytesMut;
use glowberry_data::block;
use glowberry_data::{BlockId, ItemId, packets::play::serverbound};
use glowberry_nbt::Compound;
use glowberry_protocol::{
    Clientbound, WriteExt,
    packets::{
        inventory::{ContainerInput, ContainerSetData, OpenScreen},
        play::Serverbound,
    },
};

const POS: BlockPos = BlockPos::new(0, 140, 0);

fn load_corner(game: &mut Game) {
    for x in -1..=0 {
        for z in -1..=0 {
            load(game, ChunkPos { x, z });
        }
    }
}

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
    load_corner(&mut game);
    let _out = join_probe(&mut game, [0.5, 140., 2.5]);
    game.world.set_block(POS, block::BEACON);
    base(&mut game, 1);
    tick(&mut game, 1);
    tick(&mut game, 80);
    game.open_menu(0, POS);
    let speed = Some(i32::from(EffectId::named("minecraft:speed").unwrap().0));
    game.select_beacon(0, [speed, None]);
    let selected = |game: &Game| game.world.beacon(POS).unwrap().powers[0].is_some();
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
    load_corner(&mut game);
    let mut packets = join_probe(&mut game, [0.5, 140., 2.5]);
    game.world.set_block(POS, block::BEACON);
    tick(&mut game, 1);
    let mut levels = 0;
    let mut menu = 0;
    let mut actual = Vec::new();
    let mut expected = Vec::new();
    let mut menus = std::collections::VecDeque::new();
    let award = glowberry_data::advancements::find("minecraft:nether/create_beacon").unwrap();

    for line in trace.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields.as_slice() {
            ["sound", name] if name.starts_with("minecraft:block.beacon.") => expected.push(*name),
            ["remove"] => {
                game.players[0].position = [0.5, 140., 2.5];
                crate::block::Blocks::set_block(&mut game.world, POS, block::WATER);
                game.send_block_changes();
            }
            ["comparator", _] if game.world.block(POS) != block::BEACON => break,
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
                let body: bytes::Bytes = menus.pop_front().unwrap();
                assert_eq!(body[0], OpenScreen::ID as u8);
                assert_eq!(body[1..], bytes(hex));
            }
            ["data", id, value] => {
                let expected = glowberry_protocol::encode(&ContainerSetData {
                    container_id: menu,
                    id: id.parse().unwrap(),
                    value: value.parse().unwrap(),
                });
                let body = menus.pop_front().unwrap();
                assert_eq!(body, expected);
            }
            ["slot", "0", "1", "minecraft:diamond"] => {
                crate::game::tests::storage::click(&mut game, 0, 28, ContainerInput::Pickup);
                crate::game::tests::storage::click(&mut game, 0, 0, ContainerInput::Pickup);
            }
            ["request", hex] | ["illegal", hex, _, _] => {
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
                if fields[0] == "illegal" {
                    assert_eq!(station.inputs[0].count(), fields[2].parse::<i32>().unwrap());
                    assert_update(&game, fields[3]);
                    continue;
                }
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
                    let saved = game.world.block_entity(POS).unwrap().data.save_nbt(POS, 0);
                    game.world.set_block(POS, block::AIR);
                    game.send_block_changes();
                    game.world.set_block(POS, block::BEACON);
                    game.world
                        .set_block_entity(POS, BlockEntityData::from_nbt(Box::new(saved)));
                } else {
                    assert_update(&game, fields[2]);
                    let mut saved = game.world.block_entity(POS).unwrap().data.save_nbt(POS, 0);
                    for key in ["id", "x", "y", "z", "keepPacked"] {
                        saved.remove(key);
                    }
                    assert_eq!(saved, crate::game::commands::probe_tag(fields[1]));
                }
                let data = game.world.beacon(POS).unwrap();
                assert!(line.contains(&format!("Levels:{}", data.level())));
                for (power, key) in data
                    .powers
                    .into_iter()
                    .zip(["primary_effect", "secondary_effect"])
                {
                    assert_eq!(
                        power.map(EffectId::name),
                        line.contains(key).then_some("minecraft:speed")
                    );
                }
            }
            ["height", y, expected] => {
                game.players[0].position = [0.5, y.parse().unwrap(), 0.5];
                tick(&mut game, 80);
                assert_eq!(
                    game.players[0].effects.level("minecraft:speed") > 0,
                    *expected == "true",
                    "{line}"
                );
                game.players[0].effects.clear(None);
            }
            ["reach", distance, expected] => {
                let x = distance.parse::<f64>().unwrap();
                game.players[0].position = [0.5 + x, if x == 0.0 { 240.0 } else { 140.0 }, 0.5];
                tick(&mut game, 80);
                tick(&mut game, 80);
                assert_eq!(
                    game.players[0].effects.level("minecraft:speed") > 0,
                    *expected == "true",
                    "{line}"
                );
                game.players[0].effects.clear(None);
            }
            ["filter", height, block, hex] => {
                let pos = offset(0, height.parse().unwrap(), 0);
                game.world
                    .set_block(pos, BlockId::from_name(block).unwrap().default_state());
                let mut payload = BytesMut::new();
                glowberry_protocol::packets::block::BlockUpdate {
                    pos,
                    state: game.world.block(pos),
                }
                .write(&mut payload);
                assert_eq!(payload[..], bytes(hex), "{line}");
            }
            ["beam", _, powered, ..] => {
                game.players[0].position = [0.5, 140., 2.5];
                tick(&mut game, 80);
                let beacon = game.world.beacon(POS).unwrap();
                assert_eq!(
                    beacon.scan.get() & (1 << 15) != 0,
                    !line.contains("[]"),
                    "{line}"
                );
                assert!(line.contains(&format!("Levels:{}", beacon.level())));
                assert_eq!(
                    game.players[0].effects.level("minecraft:speed") > 0,
                    *powered == "true",
                    "{line}"
                );
                game.players[0].effects.clear(None);
            }
            ["column", x, y, step, visible, earned, tag] => {
                let tall = *x == "0" && *y == "0";

                if *step == "1" {
                    game.players[0].position = [
                        0.5 + x.parse::<f64>().unwrap(),
                        140. + y.parse::<f64>().unwrap(),
                        0.5,
                    ];
                    game.world.set_block(
                        offset(0, 19, 0),
                        if tall { block::GLASS } else { block::AIR },
                    );
                    reload(&mut game);
                    game.change_advancement(0, award, None, false);
                }
                if *step == "3" && !tall {
                    game.change_advancement(0, award, None, false);
                    let neighbour = ChunkPos { x: -1, z: -1 };
                    game.world.unload_unless(|at| at != neighbour);
                    tick(&mut game, 80);
                    assert_eq!(game.world.beacon(POS).unwrap().level(), 4);
                    load(&mut game, neighbour);
                }
                tick(&mut game, 80);
                assert_update(&game, tag);
                assert_eq!(
                    game.world.beacon(POS).unwrap().level() > 0,
                    *visible == "true",
                    "{line}"
                );
                assert_eq!(
                    game.players[0].progress.done(award),
                    *earned == "true",
                    "{line}"
                );
            }

            _ => {}
        }
        while let Ok(body) = packets.try_recv() {
            if [OpenScreen::ID as u8, ContainerSetData::ID as u8].contains(&body[0]) {
                menus.push_back(body);
            } else if let Some(name) = sound(&body)
                && name.starts_with("minecraft:block.beacon.")
            {
                actual.push(name);
            }
        }
        if matches!(fields.first().copied(), Some("beam" | "column")) {
            assert_eq!(actual, expected, "{line}");
        }
    }
    assert_eq!(levels, 4);
    assert_eq!(actual, expected);
}

fn sound(body: &[u8]) -> Option<&'static str> {
    let mut reader = glowberry_protocol::Reader::new(body);
    if reader.varint().ok()? != Sound::ID {
        return None;
    }
    Some(glowberry_data::SoundEventId((reader.varint().ok()? - 1).try_into().ok()?).name())
}

fn assert_update(game: &Game, expected: &str) {
    let (_, update) = game
        .world
        .block_entity(POS)
        .unwrap()
        .data
        .power_update()
        .unwrap();
    assert_eq!(
        update.as_compound().unwrap(),
        &crate::game::commands::probe_tag(expected)
    );
}

#[test]
fn first_scan_after_reopening_keeps_the_chunk_clean() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    load_corner(&mut game);
    game.world.set_block(POS, block::BEACON);
    base(&mut game, 1);
    tick(&mut game, 1);
    tick(&mut game, 80);
    assert_eq!(game.world.beacon(POS).unwrap().level(), 1);
    game.shutdown_entities();
    game.world.shutdown();
    let mut game = open_game(dir.path());
    load_corner(&mut game);
    assert_eq!(game.world.beacon(POS).unwrap().level(), 0);
    tick(&mut game, 1);
    tick(&mut game, 80);
    assert_eq!(game.world.beacon(POS).unwrap().level(), 1);
    assert!(
        !game
            .world
            .loaded(ChunkPos::of_block(POS))
            .unwrap()
            .is_unsaved(game.world.game_time())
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
    load_corner(&mut game);
    for x in 1..=3 {
        load(&mut game, ChunkPos { x, z: 0 });
    }
    let swimmer = [1.5, 140., 0.5];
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
        .summon("minecraft:zombie", [4.5, 140., 0.5], Compound::new())
        .unwrap();
    game.world.set_block(offset(5, 0, 0), block::WATER);
    game.summon("minecraft:cow", [5.5, 140., 0.5], Compound::new())
        .unwrap();
    let dry = game
        .summon("minecraft:zombie", [6.5, 140., 0.5], Compound::new())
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
                let mut expected = crate::game::commands::probe_tag(f.last().unwrap());
                if expected.contains("Target") {
                    expected.insert(
                        "Target",
                        saved::uuid_words(game.entities.mob(mob).uuid.as_u128()),
                    );
                }
                let (_, update) = game
                    .world
                    .block_entity(POS)
                    .unwrap()
                    .data
                    .power_update()
                    .unwrap();
                assert_eq!(update.as_compound().unwrap(), &expected);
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
                    let neighbour = ChunkPos { x: -1, z: -1 };
                    game.world.unload_unless(|at| at != neighbour);
                    tick(&mut game, 40);
                    assert_eq!(
                        saved::read_uuid(
                            game.world.block_entity(POS).unwrap().metadata().unwrap(),
                            "Target"
                        ),
                        target
                    );
                    load(&mut game, neighbour);
                    reload(&mut game);
                    restored = true;
                }
            }
            ["rain", distance, wet, expected] => {
                let x = distance.parse::<f64>().unwrap();
                game.players[0].position = [0.5 + x, 140., 0.5];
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
    let actual = std::iter::from_fn(|| out.try_recv().ok())
        .filter_map(|body| sound(&body))
        .filter(|name| events.contains(name))
        .collect::<Vec<_>>();
    let expected = trace
        .lines()
        .filter_map(|line| line.strip_prefix("sound "))
        .filter(|name| events.contains(name))
        .collect::<Vec<_>>();
    assert_eq!(actual, expected);
    for pos in ring {
        game.world.set_block(pos, block::PRISMARINE);
    }
    for row in trace
        .lines()
        .filter_map(|line| line.strip_prefix("target "))
    {
        let (wet, victim) = row.split_once(' ').unwrap();
        let both = wet == "true";
        game.world.set_block(
            offset(6, 0, 0),
            if both { block::WATER } else { block::AIR },
        );
        game.world.set_block(POS, block::AIR);
        game.world.set_block(POS, block::CONDUIT);
        tick(&mut game, 40);
        let target = saved::read_uuid(
            game.world.block_entity(POS).unwrap().metadata().unwrap(),
            "Target",
        )
        .unwrap();
        let eligible = |name| name == "first" || (both && name == "second");
        assert!(eligible(victim));
        let picked = if target == game.entities.mob(mob).uuid.as_u128() {
            "first"
        } else if target == game.entities.mob(dry).uuid.as_u128() {
            "second"
        } else {
            "passive"
        };
        assert!(eligible(picked), "{row}: {picked}");
    }
    game.world.set_weather(0, 1000, true, false);
    for _ in 0..100 {
        game.world.step_time_and_weather();
    }
    game.world.set_block(offset(6, 0, 0), block::STONE);
    let mob = game.entities.mob(dry);
    let eye_y = mob.pos[1] + mob.dimensions()[2];
    let feet = game.world.rains_at(block_at(mob.pos));
    let eyes = game
        .world
        .rains_at(block_at([mob.pos[0], eye_y, mob.pos[2]]));
    let exposed = wet(&game.world, mob.bbox(), mob.pos, eye_y);
    assert_eq!(
        trace
            .lines()
            .find(|line| line.starts_with("exposed "))
            .unwrap(),
        format!("exposed {feet} {eyes} {exposed}")
    );
}

#[test]
fn beacon_ticker_order_matches_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_BEACON_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    load_corner(&mut game);
    for (i, state) in [block::BEACON, block::HOPPER, block::CONDUIT, block::FURNACE]
        .into_iter()
        .enumerate()
    {
        let pos = offset(8 + i as i32, 0, 0);
        crate::block::Blocks::set_block(&mut game.world, pos, state);
        if state == block::HOPPER {
            use crate::block_entity::{StorageBlockEntity, StorageKind};
            game.world.set_block_entity(
                pos,
                BlockEntityData::Storage(StorageBlockEntity::new(StorageKind::Hopper)),
            );
        }
    }
    let count = game.world.begin_inventory_ticks();
    let actual: Vec<_> = (0..count)
        .map(|i| {
            game.world
                .block(game.world.inventory_ticker(i))
                .block()
                .name()
        })
        .collect();
    game.world.finish_inventory_ticks();
    let expected: Vec<_> = trace
        .lines()
        .filter_map(|row| row.strip_prefix("order "))
        .collect();
    assert_eq!(actual, expected);
}
