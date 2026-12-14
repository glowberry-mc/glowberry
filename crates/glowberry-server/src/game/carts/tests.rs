use super::*;
use crate::{
    entity::saved::StoredEntity,
    game::{
        commands::saved_compound,
        entity_chunks::tests::{TestWorld, join_probe, load, open_game},
        redstone::tests::state,
    },
};
use glowberry_anvil::{RuleValue, gamerules::find_rule};
use glowberry_nbt::{Compound, Tag};

const ORIGIN: ChunkPos = ChunkPos { x: 0, z: 0 };
fn world() -> TestWorld {
    TestWorld(std::env::temp_dir().join(format!("glowberry-carts-{}", Uuid::new_v4())))
}

#[test]
fn mineshaft_cart_rolls_once_and_keeps_the_empty_inventory() {
    use glowberry_anvil::{Compression, EntityChunk, RegionStorage, entities::overworld_folder};
    let dir = world();
    let chest = Compound::new()
        .with("id", "minecraft:chest_minecart")
        .with(
            "Pos",
            vec![Tag::Double(4.5), Tag::Double(-59.5), Tag::Double(8.5)],
        )
        .with("UUID", vec![1_i32, 2, 3, 4])
        .with("Motion", vec![Tag::Double(0.); 3])
        .with("Rotation", vec![Tag::Float(0.); 2])
        .with("HasTicked", true)
        .with("LootTable", "minecraft:chests/abandoned_mineshaft")
        .with("LootTableSeed", 42_i64);
    let chunk = EntityChunk {
        data_version: glowberry_data::WORLD_VERSION,
        position: [0, 0],
        entities: vec![chest],
        extra: Compound::new(),
    };
    let mut storage = RegionStorage::new(overworld_folder(&dir.0), Compression::default(), 1);
    storage.write(0, 0, &chunk.to_bytes().unwrap()).unwrap();
    storage.close_all();
    for first in [true, false] {
        let mut game = open_game(&dir.0);
        load(&mut game, ORIGIN);
        let _out = join_probe(&mut game, [4.5, -60., 6.5]);
        assert_eq!(game.entities.len(), 1);
        let slot = game.entities.at(0);
        let cart = game.entities.cart(slot);
        assert_eq!(cart.kind, Kind::Chest);
        assert!(cart.items.is_none());
        game.set_game_mode(0, GameMode::Survival);
        game.interact_cart(0, slot, Hand::Main);
        assert_eq!(game.menu_cart(0), Some(slot));
        let cart = game.entities.cart(slot);
        assert!(!cart.data().is_some_and(|nbt| nbt.contains("LootTable")));
        let occupied: Vec<_> = cart
            .items
            .as_deref()
            .unwrap_or_default()
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.is_empty())
            .map(|(i, _)| i as i16)
            .collect();
        assert_eq!(!occupied.is_empty(), first);
        for index in occupied {
            crate::game::tests::storage::click(
                &mut game,
                0,
                index,
                glowberry_protocol::packets::inventory::ContainerInput::QuickMove,
            );
        }
        assert!(
            game.entities
                .cart(slot)
                .items
                .as_deref()
                .unwrap_or_default()
                .iter()
                .all(ItemStack::is_empty)
        );
        game.close_open_container(0, false);
        game.shutdown();
    }
}

#[test]
fn seeded_mineshaft_contents_match_vanilla() {
    let Ok(path) = std::env::var("GLOWBERRY_CART_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, ORIGIN);
    let _out = join_probe(&mut game, [4.5, -60., 6.5]);
    let mut expected = std::collections::BTreeMap::new();
    for line in trace.lines().filter_map(|s| s.strip_prefix("loot ")) {
        let [seed, slot, name, count] = line
            .split_whitespace()
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        expected
            .entry(seed.parse::<i64>().unwrap())
            .or_insert_with(Vec::new)
            .push((
                slot.parse::<usize>().unwrap(),
                name,
                count.parse::<i32>().unwrap(),
            ));
    }
    assert_eq!(expected.len(), 8);
    for (seed, slots) in expected {
        let cart = game
            .summon(
                Kind::Chest.name(),
                [4.5, -60., 8.5],
                Compound::new()
                    .with("LootTable", "minecraft:chests/abandoned_mineshaft")
                    .with("LootTableSeed", seed),
            )
            .unwrap();
        game.open_cart(0, cart);
        let actual: Vec<_> = game
            .entities
            .cart(cart)
            .items
            .as_deref()
            .unwrap()
            .iter()
            .enumerate()
            .filter(|(_, stack)| !stack.is_empty())
            .map(|(i, stack)| (i, stack.item().name(), stack.count()))
            .collect();
        assert_eq!(actual, slots, "seed {seed}");
        game.close_open_container(0, false);
        game.entities.remove_where(|_, _| true);
    }
    game.world.shutdown();
}

#[test]
fn breaking_a_reloaded_hopper_cart_drops_its_inventory_once() {
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, ORIGIN);
    let cart = game
        .summon(Kind::Hopper.name(), [4.5, -60., 8.5], Compound::new())
        .unwrap();
    let item = ItemId::from_name("minecraft:emerald").unwrap();
    let hopper = game.entities.cart_mut(cart);
    assert!(hopper.items.is_none());
    hopper.slots_mut()[3] = ItemStack::new(item, 7, None);
    hopper.enabled = false;
    game.shutdown();

    let mut game = open_game(&dir.0);
    load(&mut game, ORIGIN);
    let slot = game.entities.at(0);
    let cart = game.entities.cart(slot);
    assert!(!cart.enabled);
    assert_eq!(cart.items.as_deref().unwrap()[3].count(), 7);
    game.hurt_cart(slot, 4., false, false);
    assert!(!game.entities.removed(slot));
    game.hurt_cart(slot, 1., false, false);
    game.hurt_cart(slot, 5., false, false);
    game.sweep_entities();
    let mut drops: Vec<_> = game
        .entities
        .slots()
        .map(|s| {
            let stack = &game.entities.item(s).stack;
            (stack.item().name(), stack.count())
        })
        .collect();
    drops.sort_unstable();
    assert_eq!(
        drops,
        [("minecraft:emerald", 7), ("minecraft:hopper_minecart", 1)]
    );
    game.world.shutdown();
}

#[test]
fn only_trusted_command_carts_can_change_the_world() {
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, ORIGIN);
    let rail = BlockPos::new(4, 100, 8);
    let above = BlockPos::new(4, 101, 8);
    game.world
        .set_block(rail, state("activator_rail[powered=true,shape=east_west]"));
    for (permission, enabled) in [
        (None, true),
        (Some(false), true),
        (Some(true), false),
        (Some(true), true),
    ] {
        game.world.set_game_rule(
            find_rule("command_blocks_work").unwrap(),
            RuleValue::Bool(enabled),
        );
        let mut data = Compound::new().with("Command", "setblock ~ ~1 ~ stone");
        if let Some(allowed) = permission {
            data.insert("allow_op_features", allowed);
        }
        let slot = game
            .summon(Kind::Command.name(), [4.5, 100., 8.5], data)
            .unwrap();
        for tick in 1..=5 {
            game.world.step_time_and_weather();
            game.tick_entities();
            let runs = permission == Some(true) && enabled && tick >= 4;
            assert_eq!(
                game.world.block(above) == block::STONE,
                runs,
                "{permission:?} {enabled} {tick}"
            );
            assert_eq!(game.entities.cart(slot).signal(), u8::from(runs));
        }
        game.entities.remove_where(|_, _| true);
    }
    game.world.shutdown();
}

#[test]
fn spawner_cart_matches_vanilla() {
    let Ok(path) = std::env::var("GLOWBERRY_SPAWNER_CART_TRACE") else {
        return;
    };
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, ORIGIN);
    let _out = join_probe(&mut game, [8.5, 160., 5.]);
    game.world.set_block(BlockPos::new(8, 159, 8), block::STONE);
    game.world.set_block(BlockPos::new(8, 160, 8), block::RAIL);
    game.world
        .set_block(BlockPos::new(10, 159, 8), block::GRASS_BLOCK);
    let mut slot = None;
    let mut ticks = 0;
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let [scenario, tick, delay, pigs] = line
            .split_whitespace()
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        if tick == "1" {
            game.entities.remove_where(|_, _| true);
            game.players[0].position[2] = if scenario == "far" { 30. } else { 5. };
            game.world.set_block(
                BlockPos::new(10, 160, 8),
                if scenario == "blocked" {
                    block::STONE
                } else {
                    block::AIR
                },
            );
            game.world.set_game_rule(
                find_rule("spawner_blocks_work").unwrap(),
                RuleValue::Bool(scenario != "disabled"),
            );
            let data = saved_compound(
                "{Delay:2s,SpawnCount:1s,MaxNearbyEntities:1s,MinSpawnDelay:3s,MaxSpawnDelay:3s,\
                 SpawnData:{entity:{id:'minecraft:pig',Pos:[10.5d,160.0d,8.5d]}}}",
            )
            .unwrap();
            slot = Some(
                game.summon(Kind::Spawner.name(), [8.5, 160., 8.5], data)
                    .unwrap(),
            );
        }
        let slot = slot.unwrap();
        game.tick_cart(slot);
        let cart = game.entities.cart(slot);
        assert_eq!(
            cart.data().unwrap().short("Delay"),
            Some(delay.parse().unwrap()),
            "{line}"
        );
        assert_eq!(
            game.entities.mob_slots().count(),
            pigs.parse::<usize>().unwrap(),
            "{line}"
        );
        for pig in game.entities.mob_slots() {
            assert_eq!(game.entities.mob(pig).pos, [10.5, 160., 8.5]);
        }
        ticks += 1;
    }
    assert_eq!(ticks, 32);
    game.world.shutdown();
}

fn start_case(game: &mut Game, shape: &str) -> Slot {
    let kind = match shape {
        "chest" => Kind::Chest,
        "furnace" => Kind::Furnace,
        "tnt" => Kind::Tnt,
        "hopper" => Kind::Hopper,
        "command" => Kind::Command,
        _ => Kind::Rideable,
    };
    let at = if shape == "down" {
        [7.5, 101., 8.5]
    } else {
        [4.5, 100., 8.5]
    };
    let slot = game.summon(kind.name(), at, Compound::new()).unwrap();
    let cart = game.entities.cart_mut(slot);
    cart.velocity[0] = match shape {
        "fast" => 1.3,
        "down" => -0.32,
        "boost" => 0.12,
        "furnace" | "tnt" | "command" => 0.,
        _ => 0.32,
    };
    let id = cart.id;
    game.players[0].position = [2.5, 100., 8.5];
    match shape {
        "impact" => {
            game.summon(Kind::Rideable.name(), [6.5, 100., 8.5], Compound::new())
                .unwrap();
        }
        "rider" | "activator" => game.board_player(0, id),
        "furnace" => {
            let inv = &mut game.players[0].inventory;
            inv.set_slot(
                crate::inventory::HOTBAR.start + inv.selected(),
                ItemStack::new(ItemId::from_name("coal").unwrap(), 1, None),
            );
            game.interact_cart(0, slot, Hand::Main);
        }
        _ => {}
    }
    slot
}

fn check_steps(packet: &[u8], id: i32, hex: &str, label: &str) {
    use glowberry_protocol::Reader;
    let expected: Vec<_> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    let mut expected = Reader::new(&expected);
    let mut actual = Reader::new(packet);
    assert_eq!(
        actual.varint().unwrap(),
        glowberry_data::packets::play::clientbound::MOVE_MINECART_ALONG_TRACK
    );
    expected.varint().unwrap();
    assert_eq!(actual.varint().unwrap(), id);
    let count = expected.varint().unwrap();
    assert_eq!(actual.varint().unwrap(), count, "{label}");
    for _ in 0..count {
        for _ in 0..6 {
            let a = actual.f64().unwrap();
            let b = expected.f64().unwrap();
            assert!((a - b).abs() < 1e-6, "{label} {a} vs {b}");
        }
        for _ in 0..2 {
            assert_eq!(actual.u8().unwrap(), expected.u8().unwrap(), "{label}");
        }
        let a = actual.f32().unwrap();
        let b = expected.f32().unwrap();
        assert!((a - b).abs() < 1e-6, "{label} weight {a} vs {b}");
    }
    assert_eq!((actual.remaining(), expected.remaining()), (0, 0));
}

#[test]
fn cart_travel_matches_vanilla() {
    let Ok(path) = std::env::var("GLOWBERRY_CART_TRACE") else {
        return;
    };
    let dir = world();
    let mut game = open_game(&dir.0);
    load(&mut game, ORIGIN);
    use glowberry_data::packets::play::clientbound as ids;
    let mut out = join_probe(&mut game, [2.5, 100., 8.5]);
    let trace = std::fs::read_to_string(path).unwrap();
    let origin = [4.5, 100., 8.5];
    game.world
        .set_block(BlockPos::new(4, 99, 8), block::REDSTONE_BLOCK);
    for line in trace.lines().filter(|l| l.starts_with("command ")) {
        let [_, permission, tick, result] = line
            .split_whitespace()
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        let above = BlockPos::new(4, 101, 8);
        if tick == "1" {
            game.entities.remove_where(|_, _| true);
            game.world.set_block(above, block::AIR);
            game.world.set_block(
                BlockPos::new(4, 100, 8),
                state("activator_rail[powered=true,shape=east_west]"),
            );
            let extra = if permission == "absent" {
                String::new()
            } else {
                format!(",allow_op_features:{permission}")
            };
            let command = format!(
                "summon command_block_minecart ~ ~ ~ {{Command:'setblock ~ ~1 ~ stone'{extra}}}"
            );
            assert!(crate::game::commands::cart_command(
                &mut game, origin, &command
            ));
        }
        game.tick_entities();
        assert_eq!(
            game.world.block(above) == block::STONE,
            result == "true",
            "{line}"
        );
    }
    game.entities.remove_where(|_, _| true);
    let mut cases = 0;
    let mut ticks = 0;
    for case in trace.split("case ").skip(1) {
        let mut lines = case.lines();
        let header = lines.next().unwrap();
        let [improved, shape, limit] = header
            .split_whitespace()
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        game.world.set_cart_experiment(improved.parse().unwrap());
        game.world.set_game_rule(
            find_rule("max_minecart_speed").unwrap(),
            RuleValue::Int(limit.parse().unwrap()),
        );
        for x in 1..=14 {
            for z in 8..=14 {
                for (y, state) in [(99, block::STONE), (100, block::AIR), (101, block::AIR)] {
                    game.world.set_block(BlockPos::new(x, y, z), state);
                }
            }
        }
        let mut slot = None;
        let mut tick = 0;
        let mut label = String::new();
        let mut movement = None;
        for line in lines {
            let row: Vec<_> = line.split_whitespace().collect();
            let number = |i: usize| row[i].parse::<f64>().unwrap();
            match row[0] {
                "block" => {
                    let [x, y, z] = [1, 2, 3].map(|i| row[i].parse::<i32>().unwrap());
                    if y > 100 {
                        game.world.set_block(BlockPos::new(x, 100, z), block::STONE);
                    }
                    game.world.set_block(BlockPos::new(x, y, z), state(row[4]));
                }
                "tick" => {
                    let slot = *slot.get_or_insert_with(|| start_case(&mut game, shape));
                    tick += 1;
                    ticks += 1;
                    assert_eq!(tick, row[1].parse::<usize>().unwrap());
                    label = format!("{header} tick {tick}");
                    assert!(movement.is_none(), "extra movement after {label}");
                    game.tick_entities();
                    game.players[0].tracking.insert(game.entities.cart(slot).id);
                    game.sync_cart(slot, true);
                    while let Ok(body) = out.try_recv() {
                        let kind = glowberry_protocol::Reader::new(&body).varint().unwrap();
                        if matches!(
                            kind,
                            ids::MOVE_ENTITY_POS
                                | ids::MOVE_ENTITY_POS_ROT
                                | ids::MOVE_MINECART_ALONG_TRACK
                        ) {
                            assert!(movement.replace((kind, body)).is_none(), "{label}");
                        }
                    }
                    let cart = game.entities.cart(slot);
                    for (axis, a) in cart.pos.into_iter().chain(cart.velocity).enumerate() {
                        let b = number(axis + 2);
                        assert!((a - b).abs() < 1e-6, "{label} axis {axis}: {a} vs {b}");
                    }
                    let player = &game.players[0];
                    assert_eq!(
                        player.controls.vehicle == cart.id,
                        row[10] != "-",
                        "{label}"
                    );
                    if row[10] != "-" {
                        assert!((player.position[1] - number(10)).abs() < 1e-6, "{label}");
                    }
                }
                "other" => {
                    let other = game.entities.cart(game.entities.at(1));
                    assert!(
                        (other.pos[0] - number(1)).abs() < 1e-6
                            && (other.velocity[0] - number(2)).abs() < 1e-6,
                        "{label} {line} {:?} {:?}",
                        other.pos,
                        other.velocity
                    );
                }
                "steps" => {
                    let (_, body) = movement
                        .take()
                        .unwrap_or_else(|| panic!("{label}: missing steps"));
                    check_steps(&body, game.entities.cart(slot.unwrap()).id, row[1], &label);
                }
                "packet" if matches!(row[1], "Pos" | "PosRot") => {
                    let expected = if row[1] == "Pos" {
                        ids::MOVE_ENTITY_POS
                    } else {
                        ids::MOVE_ENTITY_POS_ROT
                    };
                    assert_eq!(
                        movement.take().map(|(kind, _)| kind),
                        Some(expected),
                        "{label}"
                    );
                }
                "packet" => {}
                "save" => {
                    let cart = game.entities.cart(slot.unwrap());
                    let nbt = StoredEntity::Cart(cart.clone()).into_nbt().unwrap();
                    match cart.kind {
                        Kind::Furnace => {
                            assert!(line.contains(&format!("Fuel:{}s", nbt.short("Fuel").unwrap())))
                        }
                        Kind::Tnt => {
                            assert!(line.contains(&format!("fuse:{}", nbt.int("fuse").unwrap())))
                        }
                        Kind::Hopper => assert!(line.contains(&format!(
                            "Enabled:{}b",
                            u8::from(nbt.bool("Enabled").unwrap())
                        ))),
                        _ => {}
                    }
                }
                _ => panic!("{line}"),
            }
        }
        assert!(movement.is_none(), "extra movement after {label}");
        game.unseat(game.players[0].entity_id);
        game.entities.remove_where(|_, _| true);
        cases += 1;
    }
    assert_eq!((cases, ticks), (32, 496));
    game.world.shutdown();
}
