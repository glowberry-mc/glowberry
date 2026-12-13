use bytes::BytesMut;
use glowberry_data::{BlockId, ItemId, block, property::FACING, tags};
use glowberry_protocol::{
    WriteExt,
    item::{HashedStack, StackCodec},
    packets::inventory::{ContainerClick, ContainerInput, OpenScreen},
};

use super::*;
use crate::{
    block::relative,
    block_entity::DIRECTION_IDS,
    inventory::{HOTBAR, Known},
};

const POS: BlockPos = BlockPos::new(4, 140, 4);

fn plot() -> (TestWorld, Game, OutboundReceiver) {
    let (dir, mut game, packets) = joined_game();
    entity_chunks::tests::load(&mut game, ChunkPos::of_block(POS));
    game.players[0].position = [4.5, 140.0, 6.5];
    game.players[0].awaiting_teleport = None;
    game.set_game_mode(0, GameMode::Survival);
    (dir, game, packets)
}

fn stack(name: &str, count: i32) -> ItemStack {
    ItemStack::new(ItemId::from_name(name).unwrap(), count, None)
}

fn click(game: &mut Game, player: usize, slot: i16, input: ContainerInput) {
    let menu = game.players[player].open_container.as_ref().unwrap();
    game.handle_packet(
        player,
        play::Serverbound::ContainerClick(ContainerClick {
            container_id: menu.id(),
            state_id: menu.sync.state_id,
            slot,
            button: 0,
            input,
            changed_slots: Default::default(),
            carried_item: HashedStack::from_stack(&ItemStack::EMPTY).unwrap(),
        }),
    );
}

fn second_player(game: &mut Game) -> OutboundReceiver {
    let receiver = join_reader(game, 2, "bob");
    game.players[1].position = game.players[0].position;
    game.set_game_mode(1, GameMode::Survival);
    receiver
}

fn only_drop(game: &Game) -> &ItemStack {
    assert_eq!(game.entities.len(), 1);
    &game.entities.item(game.entities.at(0)).stack
}

#[test]
fn ender_inventory_is_private_and_survives_both_kinds_of_break() {
    let (_dir, mut game, mut packets) = plot();
    let _other = second_player(&mut game);
    let above = relative(POS, Direction::Up);
    game.world.set_block(POS, block::ENDER_CHEST);
    game.world.set_block(above, block::STONE);
    game.open_menu(0, POS);
    assert!(game.players[0].open_container.is_none());
    assert!(game.players[0].inventory.ender.is_none());
    game.world.set_block(above, block::GLASS);
    game.players[0]
        .inventory
        .set_slot(HOTBAR.start, stack("diamond", 7));
    game.open_menu(0, POS);
    click(&mut game, 0, 54, ContainerInput::QuickMove);
    game.open_menu(1, POS);
    assert!(game.players[1].inventory.ender.as_ref().unwrap()[0].is_empty());
    assert!(game.world.block_entity(POS).is_none());
    game.run_block_events();
    game.close_open_container(0, false);
    game.close_open_container(1, false);
    game.run_block_events();
    let expected = [1, 2, 1, 0].map(|param| {
        encode(&BlockEvent {
            pos: POS,
            action: 1,
            param,
            block: block::ENDER_CHEST.block(),
        })
    });
    let actual: Vec<_> = std::iter::from_fn(|| packets.try_recv().ok())
        .filter(|p| expected.contains(p))
        .collect();
    assert_eq!(actual, expected);
    for silk in [false, true] {
        game.world.set_block(POS, block::ENDER_CHEST);
        let tool = if silk {
            ItemStack::from_nbt(&commands::probe_tag(r#"{id:"minecraft:diamond_pickaxe",count:1,components:{"minecraft:enchantments":{"minecraft:silk_touch":1}}}"#)).unwrap()
        } else {
            stack("diamond_pickaxe", 1)
        };
        game.players[0].inventory.set_slot(HOTBAR.start, tool);
        assert!(game.destroy_block(0, POS));
        let item = only_drop(&game);
        assert_eq!(
            (item.item().name(), item.count()),
            if silk {
                ("minecraft:ender_chest", 1)
            } else {
                ("minecraft:obsidian", 8)
            }
        );
        game.discard_entities_for_trace();
    }
    game.world.set_block(POS, block::ENDER_CHEST);
    game.open_menu(0, POS);
    let menu = game.players[0].open_container.as_ref().unwrap();
    assert!(
        matches!(&menu.sync.known[0], Known::Stack(item) if item.count() == 7 && item.item().name() == "minecraft:diamond")
    );
}

#[test]
fn all_shulker_faces_check_the_swept_half_block_and_reject_nested_boxes() {
    let (_dir, mut game, _packets) = plot();
    for (i, &id) in tags::block::SHULKER_BOXES.ids().iter().enumerate() {
        let face = DIRECTION_IDS[i % 6];
        let front = relative(POS, face);
        let state = BlockId(id).default_state().with(FACING, face).unwrap();
        game.world.set_block(POS, state);
        game.world.set_block(front, block::GLASS);
        game.open_menu(0, POS);
        assert!(game.players[0].open_container.is_none());
        game.world.set_block(
            front,
            if face == Direction::Up {
                block::OAK_SLAB.with_str("type", "top").unwrap()
            } else {
                block::AIR
            },
        );
        let nested = ItemStack::new(state.block().as_item(), 1, None);
        game.players[0]
            .inventory
            .set_slot(HOTBAR.start, nested.clone());
        game.open_menu(0, POS);
        click(&mut game, 0, 54, ContainerInput::QuickMove);
        click(&mut game, 0, 0, ContainerInput::Swap);
        click(&mut game, 0, 54, ContainerInput::Pickup);
        click(&mut game, 0, 1, ContainerInput::Pickup);
        assert!(
            game.world
                .block_entity(POS)
                .unwrap()
                .as_storage()
                .unwrap()
                .items
                .iter()
                .all(ItemStack::is_empty)
        );
        assert_eq!(
            game.players[0]
                .open_container
                .as_ref()
                .unwrap()
                .carried
                .item(),
            nested.item()
        );
        game.close_open_container(0, false);
        game.world.set_block(front, block::AIR);
    }
}

#[test]
fn a_double_chest_checks_both_lids_and_both_keys_before_sharing_slots() {
    let (_dir, mut game, _packets) = plot();
    let _other = second_player(&mut game);
    let left = relative(POS, Direction::West);
    let chest = block::TRAPPED_CHEST.with(FACING, Direction::North).unwrap();
    game.world
        .set_block(POS, chest.with_str("type", "right").unwrap());
    game.world
        .set_block(left, chest.with_str("type", "left").unwrap());
    let tag = commands::probe_tag(
        r##"{id:"minecraft:trapped_chest",lock:{items:"#minecraft:planks",components:{"minecraft:custom_name":"Key"},predicates:{"minecraft:custom_data":{key:12}}}}"##,
    );
    game.world
        .set_block_entity(left, BlockEntityData::from_nbt(Box::new(tag)));
    let key = ItemStack::from_nbt(&commands::probe_tag(r#"{id:"minecraft:oak_planks",count:2,components:{"minecraft:custom_name":"Key","minecraft:custom_data":{key:12,other:3}}}"#)).unwrap();
    game.players[0]
        .inventory
        .set_slot(HOTBAR.start, key.clone());
    let above = relative(left, Direction::Up);
    game.world.set_block(above, block::STONE);
    game.open_menu(0, POS);
    assert!(game.players[0].open_container.is_none());
    game.world.set_block(above, block::AIR);
    game.open_menu(0, POS);
    game.players[1]
        .inventory
        .set_slot(HOTBAR.start, stack("oak_planks", 2));
    game.open_menu(1, POS);
    assert!(game.players[1].open_container.is_none());
    assert_eq!(game.world.viewers[&left], 1);
    game.players[1].inventory.set_slot(HOTBAR.start, key);
    game.open_menu(1, left);
    assert_eq!(game.world.viewers[&POS], 2);
    click(&mut game, 0, 81, ContainerInput::QuickMove);
    click(&mut game, 1, 0, ContainerInput::QuickMove);
    assert_eq!(game.players[1].inventory.main_hand().count(), 4);
    game.handle(Event::Leave { conn: 2 });
    assert_eq!(game.world.viewers[&POS], 1);
    game.close_open_container(0, false);
    assert!(game.world.viewers.is_empty());
}

#[test]
fn breaking_and_replacing_a_box_keeps_its_name_key_and_slot() {
    let (_dir, mut game, _packets) = plot();
    for mode in [GameMode::Survival, GameMode::Creative] {
        game.set_game_mode(0, mode);
        let tag = commands::probe_tag(
            r#"{id:"minecraft:shulker_box",CustomName:"Vault",lock:{items:"minecraft:stick"},Items:[{Slot:26b,id:"minecraft:diamond",count:3}]}"#,
        );
        game.world.set_block(POS, block::GREEN_SHULKER_BOX);
        game.world
            .set_block_entity(POS, BlockEntityData::from_nbt(Box::new(tag)));
        assert!(game.destroy_block(0, POS));
        let packed = only_drop(&game).clone();
        assert_eq!(packed.item().name(), "minecraft:green_shulker_box");
        game.discard_entities_for_trace();
        game.world.set_block(POS, block::GREEN_SHULKER_BOX);
        game.place_container(POS, Some(&packed));
        game.open_menu(0, POS);
        assert!(game.players[0].open_container.is_none());
        game.players[0]
            .inventory
            .set_slot(HOTBAR.start, stack("stick", 1));
        game.open_menu(0, POS);
        assert!(game.players[0].open_container.is_some());
        let entity = game.world.block_entity(POS).unwrap();
        assert_eq!(entity.metadata().unwrap().str("CustomName"), Some("Vault"));
        let item = &entity.as_storage().unwrap().items[26];
        assert_eq!((item.item().name(), item.count()), ("minecraft:diamond", 3));
        game.close_open_container(0, false);
        game.players[0]
            .inventory
            .set_slot(HOTBAR.start, ItemStack::EMPTY);
        game.world.set_block(POS, block::AIR);
    }
    game.world.set_block(POS, block::GREEN_SHULKER_BOX);
    game.place_container(POS, None);
    assert!(game.destroy_block(0, POS));
    assert_eq!(game.entities.len(), 0);
}

#[test]
fn an_open_lid_supports_entities_until_it_retracts() {
    let (_dir, mut game, _packets) = plot();
    game.world.set_block(POS, block::SHULKER_BOX);
    let above = glowberry_data::Aabb {
        min: [4.25, 142.0, 4.25],
        max: [4.75, 142.5, 4.75],
    };
    game.open_menu(0, POS);
    for step in (1..=10).chain((0..10).rev()) {
        game.tick_shulker_lids();
        let moved = crate::entity::physics::collide(&game.world, &above, [0.0, -1.5, 0.0]);
        assert!((moved.delta[1] + 1.0 - f64::from(step) / 20.0).abs() < 1e-6);
        if step == 10 {
            game.close_open_container(0, false);
        }
    }
    assert!(game.world.shulker_lids.is_empty());
}

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn storage_matches_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_STORAGE_PROBE") else {
        return;
    };
    let (_dir, mut game, mut packets) = plot();
    let pos = BlockPos::new(0, 140, 0);
    game.players[0].position = [0.5, 140.0, 2.5];
    game.world.set_block(pos, block::ENDER_CHEST);
    game.open_menu(0, pos);
    game.players[0].inventory.ender.as_mut().unwrap()[26] = stack("diamond", 7);
    game.save_players();
    let mut opened = false;
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let fields: Vec<_> = line.split('\t').collect();
        match fields[..] {
            ["key", predicate, held, expected] => {
                let predicate = glowberry_nbt::Tag::compound(commands::probe_tag(predicate));
                let held = ItemStack::from_nbt(&commands::probe_tag(held)).unwrap();
                assert_eq!(
                    crate::game::storage::lock::matches(&predicate, &held),
                    expected == "true",
                    "{line}"
                );
            }
            ["ender", items] => {
                let data = &game.players[0].data.as_ref().unwrap().data;
                let expected = commands::probe_tag(&format!("{{EnderItems:{items}}}"));
                assert_eq!(data.get("EnderItems"), expected.get("EnderItems"));
            }
            [action @ ("block" | "spectate"), name] => {
                let state = BlockId::from_name(name).unwrap().default_state();
                game.world.set_block(pos, state);
                let mut tag = commands::probe_tag(
                    r#"{components:{"minecraft:custom_name":"Vault","minecraft:lock":{count:{min:2},items:"minecraft:stick"}}}"#,
                );
                tag.insert("id", state.block().as_item().name());
                game.place_container(pos, Some(&ItemStack::from_nbt(&tag).unwrap()));
                if let Some(entity) = game.world.block_entity(pos) {
                    let saved = entity.data.save_nbt(pos, 0);
                    assert_eq!(saved.int("y"), Some(pos.y));
                    game.world
                        .set_block_entity(pos, BlockEntityData::from_nbt(Box::new(saved)));
                }
                if action == "spectate" {
                    game.set_game_mode(0, GameMode::Spectator);
                    game.players[0]
                        .inventory
                        .set_slot(HOTBAR.start, ItemStack::EMPTY);
                    while packets.try_recv().is_ok() {}
                    game.use_item_on(
                        0,
                        UseItemOn {
                            hand: Hand::Main,
                            sequence: 1,
                            hit: glowberry_protocol::packets::block::BlockHit {
                                pos,
                                face: Direction::Up,
                                cursor: [0.5, 1.0, 0.5],
                                inside: false,
                                world_border: false,
                            },
                        },
                    );
                    opened = game.players[0].open_container.is_some();
                    assert!(game.world.viewers.is_empty());
                }
            }
            ["try", count] => {
                while packets.try_recv().is_ok() {}
                game.players[0]
                    .inventory
                    .set_slot(HOTBAR.start, stack("stick", count.parse().unwrap()));
                game.open_menu(0, pos);
            }
            ["menu" | "locked" | "sound", hex] => {
                let id = match fields[0] {
                    "menu" => OpenScreen::ID,
                    "locked" => play::SystemChat::ID,
                    _ => Sound::ID,
                };
                let mut expected = BytesMut::new();
                expected.put_varint(id);
                expected.extend_from_slice(&bytes(hex));
                let body = std::iter::from_fn(|| packets.try_recv().ok())
                    .find(|packet| {
                        glowberry_protocol::Reader::new(packet).varint().ok() == Some(id)
                    })
                    .unwrap_or_else(|| panic!("{line}"));
                let trailing = if id == Sound::ID { 8 } else { 0 };
                assert_eq!(&body[..body.len() - trailing], &expected[..], "{line}");
                if id == OpenScreen::ID {
                    game.close_open_container(0, false);
                } else {
                    assert!(game.players[0].open_container.is_none());
                }
            }
            ["saved", saved] => {
                let storage = game
                    .world
                    .block_entity_mut(pos)
                    .unwrap()
                    .as_storage_mut()
                    .unwrap();
                storage.items[3] = stack("diamond", 7);
                let mut actual = game.world.block_entity(pos).unwrap().data.save_nbt(pos, 0);
                for name in ["x", "y", "z", "id", "keepPacked"] {
                    actual.remove(name);
                }
                let expected = commands::probe_tag(saved);
                assert_eq!(actual, expected);
            }
            ["drop", wire, saved] => {
                assert!(game.destroy_block(0, pos));
                let item = only_drop(&game);
                let mut encoded = Vec::new();
                item.encode_optional(&mut encoded, StackCodec::Trusted);
                assert_eq!(encoded, bytes(wire));
                assert_eq!(
                    item.to_nbt(|_| panic!()).unwrap(),
                    commands::probe_tag(saved)
                );
            }
            ["clearance", name, above] => {
                while packets.try_recv().is_ok() {}
                game.world.set_block(pos, block::AIR);
                game.world
                    .set_block(pos, BlockId::from_name(name).unwrap().default_state());
                let obstruction = match above {
                    "oak_slab[type=top]" => block::OAK_SLAB.with_str("type", "top").unwrap(),
                    _ => BlockId::from_name(above).unwrap().default_state(),
                };
                game.world
                    .set_block(relative(pos, Direction::Up), obstruction);
                game.open_menu(0, pos);
                opened = game.players[0].open_container.is_some();
            }
            ["opened", expected] => assert_eq!(opened, expected == "true", "{line}"),
            _ => panic!("{line}"),
        }
    }
}
