use super::*;
use crate::{
    block::{BlockWorld, EntityView, flags},
    game::{
        entity_chunks::tests::{TestWorld, join_probe, load, open_game},
        redstone::{Present, tests::state},
    },
};
use glowberry_data::{ItemId, block};
use glowberry_nbt::Compound;
use glowberry_protocol::{
    item::ItemStack,
    packets::block::{BlockPos, PlayerInput, UseItem},
};

const ORIGIN: ChunkPos = ChunkPos { x: 0, z: 0 };

fn game() -> (TestWorld, Game) {
    let dir = TestWorld(std::env::temp_dir().join(format!("glowberry-boats-{}", Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    load(&mut game, ORIGIN);
    (dir, game)
}

fn course(game: &mut Game, surface: &str) {
    for x in 1..=14 {
        for z in 6..=10 {
            for y in 99..=105 {
                let block = if y == 99 {
                    match surface {
                        "ice" | "packed_ice" | "blue_ice" => state(surface),
                        "up" => block::SOUL_SAND,
                        "down" => block::MAGMA_BLOCK,
                        _ => block::STONE,
                    }
                } else {
                    match surface {
                        "wall" if x == 8 => block::STONE,
                        "swamped" => block::WATER,
                        "waterfall" => state("water[level=8]"),
                        "water" | "splash" | "collision" if y == 100 => block::WATER,
                        "flow" if y == 100 => {
                            state(&format!("water[level={}]", (x - 4_i32).clamp(0, 7)))
                        }
                        "up" if y == 100 => state("bubble_column[drag=false]"),
                        "down" if y == 100 => state("bubble_column[drag=true]"),
                        _ => block::AIR,
                    }
                };
                game.world.set_block(BlockPos::new(x, y, z), block);
            }
        }
    }
}

fn summon(game: &mut Game, kind: &str, pos: [f64; 3]) -> Slot {
    game.summon(&format!("minecraft:{kind}"), pos, Compound::new())
        .unwrap()
}

#[test]
fn boat_movement_matches_vanilla() {
    let Ok(path) = std::env::var("GLOWBERRY_BOAT_TRACE") else {
        return;
    };
    let (_dir, mut game) = game();
    let mut out = join_probe(&mut game, [2.5, 100., 3.5]);
    use glowberry_data::packets::play::clientbound as ids;
    let mut ticks = 0;
    let mut cases = 0;
    for case in std::fs::read_to_string(path)
        .unwrap()
        .split("case ")
        .skip(1)
    {
        let mut lines = case.lines();
        let header = lines.next().unwrap();
        let mut params = header.split_whitespace();
        let surface = params.next().unwrap();
        let rider = params.next().unwrap();
        let y = params.next().unwrap().parse().unwrap();
        let speed = params.next().unwrap().parse().unwrap();
        course(&mut game, surface);
        game.players[0].position = if surface == "bystander" {
            [7.5, 100., 8.5]
        } else {
            [2.5, 100., 3.5]
        };
        let pos = [5.5, y, 8.5];
        let slot = summon(&mut game, "oak_boat", pos);
        let id = game.entities.boat(slot).id;
        game.entities.boat_mut(slot).velocity[0] = speed;
        let other = (surface == "collision").then(|| summon(&mut game, "oak_boat", [7.5, y, 8.5]));
        match rider {
            "player" => {
                game.board_player(0, id);
                game.players[0].controls.reported = true;
                game.paddle_boat(0, [true; 2]);
            }
            "pig" | "steer" => {
                let pig = summon(&mut game, "pig", pos);
                game.entities.mount(slot, pig);
            }
            "empty" => {}
            _ => panic!("{header}"),
        }
        game.players[0].tracking.insert(id);
        game.entities.boat_mut(slot).sync.velocity[0] = speed;
        let mut packets = std::collections::VecDeque::new();
        let mut tick = 0;
        for line in lines {
            let row = line.split_whitespace().collect::<Vec<_>>();
            let num = |i: usize| row[i].parse::<f64>().unwrap();
            match row[0] {
                "tick" => {
                    assert!(
                        packets.is_empty(),
                        "{header} tick {tick} extra packets {packets:?}"
                    );
                    ticks += 1;
                    tick += 1;
                    assert_eq!(num(1), f64::from(tick));
                    game.tick_boat(slot);
                    if rider == "steer" {
                        // The probe invokes the local steering step after free travel.
                        let keys = u8::from(tick <= 12)
                            | u8::from(tick >= 18) << 1
                            | u8::from((8..=10).contains(&tick)) << 2
                            | u8::from(tick >= 15) << 3;
                        game.entities.boat_mut(slot).steer(PlayerInput(keys));
                    }
                    if let Some(other) = other {
                        game.tick_boat(other);
                    }
                    game.sync_boat(slot, true);
                    while let Ok(packet) = out.try_recv() {
                        let mut reader = glowberry_protocol::Reader::new(&packet);
                        let name = match reader.varint().unwrap() {
                            ids::MOVE_ENTITY_POS => "Pos",
                            ids::MOVE_ENTITY_POS_ROT => "PosRot",
                            ids::MOVE_ENTITY_ROT => "Rot",
                            ids::ENTITY_POSITION_SYNC => "ClientboundEntityPositionSyncPacket",
                            ids::SET_ENTITY_MOTION => "ClientboundSetEntityMotionPacket",
                            _ => continue,
                        };
                        if reader.varint().unwrap() == id {
                            packets.push_back(name);
                        }
                    }
                    let boat = game.entities.boat(slot);
                    for (axis, value) in boat
                        .pos
                        .into_iter()
                        .chain(boat.velocity)
                        .chain([f64::from(boat.rotation[0])])
                        .enumerate()
                    {
                        assert!(
                            (value - num(axis + 2)).abs() < 1e-6,
                            "{header} tick {tick} axis {axis} got {value}, expected {}",
                            num(axis + 2)
                        );
                    }
                    assert_eq!(boat.on_ground, row[9] == "true", "{header} {line}");
                    assert_eq!(
                        game.entities.links.riders(id).next().is_some(),
                        row[10] == "true",
                        "{header} {line}"
                    );
                    assert_eq!(boat.removed, row[11] == "true", "{header} {line}");
                    assert!(
                        (boat.fall - num(12)).abs() < 1e-6,
                        "{header} {line} fall {}",
                        boat.fall
                    );
                }
                "packet" if row[1] != "ClientboundSetPassengersPacket" => {
                    assert_eq!(packets.pop_front(), Some(row[1]), "{header} tick {tick}");
                }
                "other" => {
                    let boat = game.entities.boat(other.unwrap());
                    assert!(
                        (boat.pos[0] - num(1)).abs() < 1e-6
                            && (boat.velocity[0] - num(2)).abs() < 1e-6,
                        "{header} tick {tick} {line} {:?} {:?}",
                        boat.pos,
                        boat.velocity
                    );
                }
                "data" if row[1] == "13" => assert_eq!(
                    game.entities.boat(slot).bubbles,
                    num(2) as u8,
                    "{header} {line}"
                ),
                "data" if matches!(row[1], "11" | "12") => {
                    assert_eq!(
                        game.entities.boat(slot).paddles[num(1) as usize - 11],
                        row[2] == "true",
                        "{header} {line}"
                    );
                }
                _ => {}
            }
        }
        assert!(
            packets.is_empty(),
            "{header} tick {tick} extra packets {packets:?}"
        );
        cases += 1;
        game.unseat(game.players[0].entity_id);
        game.entities.remove_where(|_, _| true);
    }
    assert_eq!((cases, ticks), (49, 1712));
    game.world.shutdown();
}

#[test]
fn boat_seats_match_vanilla() {
    let Ok(path) = std::env::var("GLOWBERRY_BOAT_SEATS") else {
        return;
    };
    let (_dir, mut game) = game();
    let _out = join_probe(&mut game, [8.5, -60., 6.5]);
    game.set_game_mode(0, GameMode::Survival);
    let pos = [8.5, -60., 8.5];
    let mut count = 0;
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let row = line.split_whitespace().collect::<Vec<_>>();
        let slot = summon(&mut game, row[1], pos);
        for passenger in row[2].split('_') {
            if passenger == "player" {
                game.interact_boat(0, slot);
                game.close_open_container(0, false);
            } else {
                summon(&mut game, passenger, pos);
                game.tick_boat(slot);
            }
        }
        game.entities.boat_mut(slot).rotation[0] = row[3].parse().unwrap();
        let boat = game.entities.boat(slot);
        let riders: Vec<_> = game.entities.links.riders(boat.id).collect();
        assert_eq!(riders.len() * 2 + 4, row.len(), "{line}");
        for (id, pair) in riders.into_iter().zip(row[4..].as_chunks::<2>().0) {
            let name = game
                .entities
                .by_id(id)
                .map_or("minecraft:player", |s| game.entities.description(s).0);
            assert_eq!(name, format!("minecraft:{}", pair[0]), "{line}");
            let seat = Vehicle::Boat(slot).seat(&game.entities, id);
            for (axis, n) in pair[1].split(',').enumerate() {
                assert!(
                    (seat[axis] - boat.pos[axis] - n.parse::<f64>().unwrap()).abs() < 1e-5,
                    "{line} {seat:?}"
                );
            }
        }
        game.unseat(game.players[0].entity_id);
        game.entities.remove_where(|_, _| true);
        count += 1;
    }
    assert_eq!(count, 96);
    game.world.shutdown();
}

#[test]
fn chest_boat_hopper_matches_vanilla() {
    let Ok(path) = std::env::var("GLOWBERRY_BOAT_STORAGE") else {
        return;
    };
    let (_dir, mut game) = game();
    let mut packets = join_probe(&mut game, [5.5, 141., 6.5]);
    let at = BlockPos::new(5, 140, 8);
    let mut ticks = 0;
    for case in std::fs::read_to_string(path)
        .unwrap()
        .split("boat ")
        .skip(1)
    {
        let mut lines = case.lines();
        let name = lines.next().unwrap();
        BlockWorld::new(&mut game.world, &game.rules, &mut game.changes).set_block(
            at,
            block::HOPPER,
            flags::DEFAULT,
        );
        let slot = summon(&mut game, name, [5.5, 141., 8.5]);
        let hex = lines.next().unwrap().strip_prefix("menu\t").unwrap();
        let wire = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect::<Vec<_>>();
        let screen = |mut r: glowberry_protocol::Reader<'_>| {
            let id = r.varint().unwrap();
            let kind = r.varint().unwrap();
            let title = glowberry_nbt::read_network(
                r.bytes(r.remaining()).unwrap(),
                glowberry_nbt::Limits::network(),
            )
            .unwrap();
            (id, kind, title)
        };
        let expected = screen(glowberry_protocol::Reader::new(&wire));
        let insertion = expected.2.as_compound().unwrap().str("insertion").unwrap();
        game.entities.boat_mut(slot).uuid = Uuid::parse_str(insertion).unwrap().as_u128();
        game.players[0].sneaking = true;
        game.interact_boat(0, slot);
        use glowberry_protocol::{Clientbound, packets::inventory::OpenScreen};
        let actual = std::iter::from_fn(|| packets.try_recv().ok()).find_map(|packet| {
            let mut r = glowberry_protocol::Reader::new(&packet);
            (r.varint().ok()? == OpenScreen::ID).then(|| screen(r))
        });
        assert_eq!(actual, Some(expected));
        assert_eq!(lines.next(), Some("opened true 27"));
        assert_eq!(game.menu_vehicle(0), Some(slot));
        game.close_open_container(0, false);
        assert!(game.entities.cargo(slot).items.is_none());
        let slots = game.entities.cargo_mut(slot).slots_mut();
        assert_eq!(slots.len(), 27);
        slots[26] = ItemStack::new(ItemId::from_name("diamond").unwrap(), 3, None);
        for line in lines {
            if let Some(signal) = line.strip_prefix("signal ") {
                game.entities.cargo_mut(slot).slots_mut()[0] =
                    ItemStack::new(ItemId::from_name("diamond").unwrap(), 64, None);
                let view = Present {
                    entities: &game.entities,
                    players: &game.players,
                };
                let got = view
                    .cart_signal(&game.entities.boat(slot).bounds())
                    .unwrap_or(0);
                assert_eq!(got, signal.parse::<u8>().unwrap());
                continue;
            }
            game.world.tick();
            game.tick_block_entities();
            let row: Vec<_> = line.split_whitespace().collect();
            let left = game
                .entities
                .cargo(slot)
                .items
                .as_ref()
                .map_or(0, |items| items[26].count());
            let got = game
                .world
                .block_entity(at)
                .unwrap()
                .as_storage()
                .unwrap()
                .items[0]
                .count();
            assert_eq!(
                (left, got),
                (row[2].parse().unwrap(), row[3].parse().unwrap()),
                "{name} {line}"
            );
            ticks += 1;
        }
        game.entities.remove_where(|_, _| true);
        BlockWorld::new(&mut game.world, &game.rules, &mut game.changes).set_block(
            at,
            block::AIR,
            flags::DEFAULT,
        );
    }
    assert_eq!(ticks, 36);
    game.world.shutdown();
}

fn place_and_break(game: &mut Game, name: &str, sequence: i32) -> [f64; 3] {
    let item = ItemId::from_name(name).unwrap();
    let slot = crate::inventory::HOTBAR.start + game.players[0].inventory.selected();
    game.players[0]
        .inventory
        .set_slot(slot, ItemStack::new(item, 1, None));
    game.use_equipped_item(
        0,
        UseItem {
            sequence,
            hand: Hand::Main,
            yaw: 0.,
            pitch: 45.,
        },
    );
    assert!(game.players[0].inventory.main_hand().is_empty(), "{name}");
    let boat = game.entities.at(0);
    assert_eq!(game.entities.boat(boat).kind.name(), item.name());
    assert!(game.entities.cargo(boat).items.is_none());
    let pos = game.entities.boat(boat).pos;
    game.hurt_boat(boat, 4., false);
    assert!(!game.entities.removed(boat));
    game.hurt_boat(boat, 1., false);
    game.sweep_entities();
    assert_eq!(game.entities.len(), 1);
    let stack = &game.entities.item(game.entities.at(0)).stack;
    assert_eq!((stack.item(), stack.count()), (item, 1));
    game.entities.remove_where(|_, _| true);
    pos
}

#[test]
fn place_and_recover_every_boat_and_raft() {
    let (_dir, mut game) = game();
    let _out = join_probe(&mut game, [5.5, 101., 6.5]);
    game.players[0].awaiting_teleport = None;
    game.set_game_mode(0, GameMode::Survival);
    let mut count = 0;
    if let Ok(path) = std::env::var("GLOWBERRY_BOAT_TRACE") {
        let trace = std::fs::read_to_string(path).unwrap();
        let mut lines = trace.lines();
        let mut surface = "";
        while let Some(line) = lines.next() {
            let row = line.split_whitespace().collect::<Vec<_>>();
            if row[0] != "place" {
                break;
            }
            if surface != row[1] {
                surface = row[1];
                course(&mut game, surface);
            }
            let name = row[2];
            assert_eq!(name, row[3]);
            let pos = place_and_break(&mut game, name, count);
            for i in 0..3 {
                assert!(
                    (pos[i] - row[i + 4].parse::<f64>().unwrap()).abs() < 1e-6,
                    "{line} {pos:?}"
                );
            }
            assert_eq!(lines.next().unwrap(), format!("break true true 1 {name} 1"));
            count += 1;
        }
        assert_eq!(count, 132);
    } else {
        course(&mut game, "flow");
        for name in Kind::names() {
            let pos = place_and_break(&mut game, name, count);
            assert!((pos[1] - (100. + 7. / 9.)).abs() < 1e-6);
            count += 1;
        }
        assert_eq!(count, 22);
    }
    game.world.shutdown();
}

#[test]
fn ridden_raft_landings_match_vanilla() {
    let Ok(path) = std::env::var("GLOWBERRY_BOAT_TRACE") else {
        return;
    };
    let (_dir, mut game) = game();
    course(&mut game, "stone");
    let mut cases = 0;
    for line in std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter(|s| s.starts_with("landing "))
    {
        let row = line.split_whitespace().collect::<Vec<_>>();
        let pos = [5.5, 100. + row[1].parse::<f64>().unwrap(), 8.5];
        let boat = summon(&mut game, "bamboo_chest_raft", pos);
        let pig = summon(&mut game, "pig", pos);
        game.entities.mount(boat, pig);
        let landing = row[2].parse::<usize>().unwrap();
        for tick in 1..=landing {
            game.tick_boat(boat);
            assert_eq!(
                game.entities.boat(boat).on_ground,
                tick == landing,
                "{line}"
            );
        }
        assert_eq!(game.entities.removed(boat), row[3] == "true");
        assert_eq!(
            game.entities.mob(pig).health,
            row[4].parse::<f32>().unwrap()
        );
        assert_eq!(game.entities.parent(pig).is_some(), row[5] == "true");
        game.entities.remove_where(|_, _| true);
        cases += 1;
    }
    assert_eq!(cases, 10);
    game.world.shutdown();
}

#[test]
fn chest_raft_keeps_passenger_and_unopened_loot_across_restart() {
    let (dir, mut game) = game();
    let pos = [6.5, -60., 6.5];
    let boat = game
        .summon(
            "minecraft:bamboo_chest_raft",
            pos,
            Compound::new()
                .with("LootTable", "minecraft:chests/abandoned_mineshaft")
                .with("LootTableSeed", 42_i64),
        )
        .unwrap();
    let pig = summon(&mut game, "pig", pos);
    let uuid = game.entities.identity(pig).1;
    game.tick_boat(boat);
    assert_eq!(game.entities.parent(pig), Some(game.entities.boat(boat).id));
    game.shutdown();

    let mut game = open_game(&dir.0);
    load(&mut game, ORIGIN);
    let slot = game
        .entities
        .all_slots()
        .find(|s| s.pool() == BOATS)
        .unwrap();
    let boat = game.entities.boat(slot);
    assert!(boat.cargo.items.is_none());
    let pig = game.entities.links.riders(boat.id).next().unwrap();
    assert_eq!(
        game.entities.identity(game.entities.by_id(pig).unwrap()).1,
        uuid
    );
    game.unpack_vehicle(slot, 0.);
    let cargo = game.entities.cargo(slot);
    assert!(cargo.items.as_ref().unwrap().iter().any(|s| !s.is_empty()));
    assert!(!cargo.data().is_some_and(|data| data.contains("LootTable")));
    game.world.shutdown();
}

#[test]
fn only_the_front_player_can_paddle_or_report_travel() {
    let (_dir, mut game) = game();
    course(&mut game, "wall");
    let _driver = join_probe(&mut game, [5.5, 100., 7.5]);
    let _passenger = join_probe(&mut game, [5.5, 100., 9.5]);
    let start = [5.5, 100., 8.5];
    let slot = summon(&mut game, "poplar_boat", start);
    for i in 0..2 {
        game.players[i].awaiting_teleport = None;
        game.interact_boat(i, slot);
        assert_eq!(
            game.players[i].controls.vehicle,
            game.entities.boat(slot).id
        );
    }
    let report = play::VehiclePosition {
        position: [6., 100., 8.5],
        rotation: [-90., 0.],
    };
    game.move_vehicle(1, report, true);
    game.paddle_boat(1, [true; 2]);
    assert_eq!(game.entities.boat(slot).pos, start);
    assert_eq!(game.entities.boat(slot).paddles, [false; 2]);
    game.paddle_boat(0, [true, false]);
    game.tick_boat(slot);
    assert_eq!(game.entities.boat(slot).paddles, [true, false]);
    game.move_vehicle(0, report, true);
    game.players[0].controls.input = PlayerInput(1);
    game.tick_boat(slot);
    assert_eq!(game.entities.boat(slot).pos, report.position);
    assert_eq!(game.entities.boat(slot).rotation, report.rotation);
    game.move_vehicle(
        0,
        play::VehiclePosition {
            position: [9., 100., 8.5],
            ..report
        },
        true,
    );
    assert_eq!(game.entities.boat(slot).pos, report.position);
    game.unseat(game.players[0].entity_id);
    game.paddle_boat(1, [false, true]);
    assert_eq!(game.entities.boat(slot).paddles, [false, true]);
    game.world.shutdown();
}
