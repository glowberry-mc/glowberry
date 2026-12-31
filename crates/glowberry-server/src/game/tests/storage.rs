use crate::world::wait::Wait;
use bytes::BytesMut;
use glowberry_data::{BlockId, ItemId, block, property::FACING, tags};
use glowberry_protocol::{
    WriteExt,
    item::{HashedStack, StackCodec},
    packets::block::Sound,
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

pub(in crate::game) fn click(game: &mut Game, player: usize, slot: i16, input: ContainerInput) {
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
fn container_drops_match_vanilla() {
    use crate::game::explosion::{Explosion, Interaction};
    let trace = std::env::var_os("GLOWBERRY_CONTAINER_DROPS")
        .map(|path| std::fs::read_to_string(path).unwrap());
    let sample = "tnt chest{Items:[{Slot:0b,id:diamond,count:3}]} {minecraft:diamond=3}
mine barrel{Items:[{Slot:0b,id:diamond,count:3}]} {minecraft:diamond=3}
tnt shulker_box{Items:[{Slot:0b,id:diamond,count:3}]} {}";
    let (_dir, mut game, _packets) = plot();
    commands::console(&mut game, "gamerule block_drops false");
    let rows = trace.as_deref().unwrap_or(sample).lines();
    assert_eq!(rows.clone().count(), if trace.is_some() { 84 } else { 3 });
    for row in rows {
        let mut parts = row.splitn(3, ' ');
        let mode = parts.next().unwrap();
        let block = parts.next().unwrap();
        let expected = parts.next().unwrap();
        commands::console(&mut game, &format!("setblock 4 140 4 {block}"));
        assert!(game.world.block_entity(POS).is_some(), "{row}");
        match mode {
            "mine" | "creative" => {
                game.set_game_mode(
                    0,
                    if mode == "mine" {
                        GameMode::Survival
                    } else {
                        GameMode::Creative
                    },
                );
                game.players[0]
                    .inventory
                    .set_slot(36, stack("diamond_pickaxe", 1));
                assert!(game.destroy_block(0, POS), "{row}");
            }
            "tnt" | "mob" => {
                game.set_game_mode(0, GameMode::Creative);
                game.explode(Explosion {
                    centre: [4.5, 140.5, 4.5],
                    power: 4.,
                    fire: false,
                    interaction: if mode == "tnt" {
                        Interaction::Tnt
                    } else {
                        Interaction::Mob
                    },
                    source: None,
                });
            }
            _ => panic!("{row}"),
        }
        assert_eq!(game.world.block(POS), block::AIR, "{row}");
        let mut drops = std::collections::BTreeMap::new();
        for slot in game.entities.slots() {
            let stack = &game.entities.item(slot).stack;
            *drops.entry(stack.item().name()).or_insert(0) += stack.count();
        }
        let items = drops
            .iter()
            .map(|(id, count)| format!("{id}={count}"))
            .collect::<Vec<_>>();
        assert_eq!(format!("{{{}}}", items.join(", ")), expected, "{row}");
        game.entities.remove_where(|_, _| true);
    }
    game.world.shutdown();
}

#[test]
fn stand_totals_match_vanilla() {
    use crate::block_entity::{BlockEntityData, StorageItems};

    let Some(path) = std::env::var_os("GLOWBERRY_BREW_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let mut lines = trace.lines();
    for _ in 0..2 {
        let mut input = commands::probe_tag(lines.next().unwrap().strip_prefix("input ").unwrap());
        input.insert("id", "minecraft:brewing_stand");
        let data = BlockEntityData::from_nbt(Box::new(input));
        let saved = data.save_nbt(POS, 0);
        let expected = commands::probe_tag(lines.next().unwrap().strip_prefix("saved ").unwrap());
        for key in [
            "BrewTime",
            "Fuel",
            "total_brew_time",
            "total_fuel",
            "speed_multiplier",
        ] {
            assert_eq!(saved.get(key), expected.get(key), "{key}");
        }
        assert!(lines.next().unwrap().starts_with("menu\t"));
        let BlockEntityData::Storage(stand) = data else {
            panic!()
        };
        let StorageItems::Stand { progress, .. } = &*stand.items else {
            panic!()
        };
        for (index, value) in progress.properties().into_iter().enumerate() {
            assert_eq!(lines.next().unwrap(), format!("property {index} {value}"));
        }
    }
    assert_eq!(lines.next(), None);
}

#[test]
fn spectators_cannot_open_their_ender_inventory() {
    let (_dir, mut game, _packets) = plot();
    game.world.set_block(POS, block::ENDER_CHEST);
    game.set_game_mode(0, GameMode::Spectator);
    let id = game.players[0].next_container_id;
    game.open_menu(0, POS);
    assert!(game.players[0].open_container.is_none());
    assert!(game.players[0].inventory.ender.is_none());
    assert_eq!(game.players[0].next_container_id, id);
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
    assert_eq!(game.world.open_inventories.viewers(left), 1);
    game.players[1].inventory.set_slot(HOTBAR.start, key);
    game.open_menu(1, left);
    assert_eq!(game.world.open_inventories.viewers(POS), 2);
    click(&mut game, 0, 81, ContainerInput::QuickMove);
    click(&mut game, 1, 0, ContainerInput::QuickMove);
    assert_eq!(game.players[1].inventory.main_hand().count(), 4);
    game.handle(Event::Leave { conn: 2 });
    assert_eq!(game.world.open_inventories.viewers(POS), 1);
    game.close_open_container(0, false);
    assert!(game.world.open_inventories.is_empty());
}

#[test]
fn a_lock_matches_enchantment_tags_in_unqualified_saved_data() {
    let lock = glowberry_nbt::Tag::compound(commands::probe_tag(
        r##"{predicates:{"minecraft:stored_enchantments":[{enchantments:"#minecraft:curse"}]}}"##,
    ));
    let book = ItemStack::from_nbt(&commands::probe_tag(
        r#"{id:"minecraft:enchanted_book",components:{"minecraft:stored_enchantments":{binding_curse:1}}}"#,
    )).unwrap();
    assert!(crate::game::storage::lock::matches(&lock, &book));
}

#[test]
fn a_replacement_inventory_rejects_old_clicks_and_keeps_its_own_viewers() {
    let (_dir, mut game, _packets) = plot();
    let _other = second_player(&mut game);
    game.players[1]
        .inventory
        .set_slot(HOTBAR.start, stack("stick", 1));
    for state in [
        block::SHULKER_BOX,
        block::CHEST,
        block::FURNACE,
        block::ENDER_CHEST,
    ] {
        game.world.set_block(POS, state);
        game.open_menu(0, POS);
        game.world.set_block(POS, block::AIR);
        game.world.set_block(POS, state);
        let tag =
            commands::probe_tag(r#"{components:{"minecraft:lock":{items:"minecraft:stick"}}}"#)
                .with("id", state.block().as_item().name());
        game.place_container(POS, Some(&ItemStack::from_nbt(&tag).unwrap()));
        game.open_menu(1, POS);
        game.players[0]
            .inventory
            .set_slot(HOTBAR.start, stack("stone", 1));
        click(&mut game, 0, 0, ContainerInput::Swap);
        assert_eq!(
            game.players[0].inventory.main_hand().item().name(),
            "minecraft:stone"
        );
        game.tick_dimension();
        assert!(game.players[0].open_container.is_none());
        assert!(game.players[1].open_container.is_some());
        if state != block::FURNACE {
            assert_eq!(game.world.open_inventories.viewers(POS), 1);
        }
        game.close_open_container(1, false);
        assert!(game.world.open_inventories.is_empty());
    }
}

#[test]
fn breaking_either_half_closes_the_surviving_copper_chest_at_its_centre() {
    use crate::world::Traced;

    let (_dir, mut game, _packets) = plot();
    let left = relative(POS, Direction::West);
    let chest = block::COPPER_CHEST.with(FACING, Direction::North).unwrap();
    for (broken, remaining) in [(POS, left), (left, POS)] {
        game.world
            .set_block(POS, chest.with_str("type", "right").unwrap());
        game.world
            .set_block(left, chest.with_str("type", "left").unwrap());
        game.open_menu(0, POS);
        assert!(game.destroy_block(0, broken));
        game.world.trace = Some(Vec::new());
        game.tick_dimension();
        assert!(game.players[0].open_container.is_none());
        assert!(game.world.open_inventories.is_empty());
        let trace = game.world.trace.take().unwrap();
        let sounds: Vec<_> = trace
            .iter()
            .filter_map(|event| match event {
                Traced::Sound(sound) => Some((sound.sound.name(), sound.position)),
                _ => None,
            })
            .collect();
        let centre = [f64::from(remaining.x) + 0.5, 140.5, 4.5];
        assert_eq!(sounds, [("minecraft:block.copper_chest.close", centre)]);
    }
}

#[test]
fn crafter_signal_counts_disabled_slots_and_each_stack_once() {
    let (_dir, mut game, _packets) = plot();
    let tag = commands::probe_tag(
        r#"{id:"minecraft:crafter",Items:[{Slot:1b,id:"minecraft:stone",count:64},{Slot:5b,id:"minecraft:stone",count:1}],disabled_slots:[I;0,2,6]}"#,
    );
    game.world.set_block(POS, block::CRAFTER);
    game.world
        .set_block_entity(POS, BlockEntityData::from_nbt(Box::new(tag)));
    let level = blocks!(game);
    assert_eq!(
        (level.behaviour(block::CRAFTER).comparator_output)(
            &level,
            POS,
            block::CRAFTER,
            Direction::North
        ),
        5
    );
}

#[test]
fn a_full_inventory_drops_the_cursor_before_leaving_the_dimension() {
    let (_dir, mut game, _packets) = plot();
    game.world.set_block(POS, block::ENDER_CHEST);
    game.open_menu(0, POS);
    let player = &mut game.players[0];
    for slot in crate::inventory::MAIN.chain(HOTBAR) {
        player.inventory.set_slot(slot, stack("stone", 64));
    }
    player.open_container.as_mut().unwrap().carried = stack("emerald", 3);
    game.change_dimension(0, Dimension::Nether, [4.5, 120.0, 6.5], None, false);
    assert!(game.players[0].inventory.take_thrown().is_empty());
    game.enter(Dimension::Overworld);
    let drop = only_drop(&game);
    assert_eq!((drop.item().name(), drop.count()), ("minecraft:emerald", 3));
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
fn a_lid_does_not_request_teleport_acknowledgements_for_pinned_or_dead_players() {
    let (_dir, mut game, _packets) = plot();
    game.world.set_block(POS, block::SHULKER_BOX);
    game.world.set_block(BlockPos::new(4, 143, 4), block::STONE);
    game.open_menu(0, POS);
    let pinned = 143.0 - f64::from(1.8_f32);
    game.players[0].position = [4.5, pinned, 4.5];
    for _ in 0..5 {
        game.tick_shulker_lids();
    }
    assert_eq!(game.players[0].position[1], pinned);
    assert_eq!(game.players[0].awaiting_teleport, None);
    game.world.set_block(BlockPos::new(4, 143, 4), block::AIR);
    game.players[0].vitals.health = 0.0;
    game.tick_shulker_lids();
    assert!((game.players[0].position[1] - 141.31).abs() < 1e-6);
    assert_eq!(game.players[0].awaiting_teleport, None);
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

pub(super) fn bytes(hex: &str) -> Vec<u8> {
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
    let mut compared = 0;
    for line in std::fs::read_to_string(path).unwrap().lines() {
        compared += 1;
        let fields: Vec<_> = line.split('\t').collect();
        match fields[..] {
            ["pair", first, other, id, second] => {
                game.world
                    .set_block(relative(pos, Direction::Up), block::AIR);
                let next = relative(pos, Direction::East);
                game.world.set_block(next, block::AIR);
                game.world
                    .set_block(pos, BlockId::from_name(first).unwrap().default_state());
                let floor = relative(next, Direction::Down);
                game.world.set_block(floor, block::STONE);
                game.players[0]
                    .inventory
                    .set_slot(HOTBAR.start, stack(other, 1));
                game.use_item_on(
                    0,
                    UseItemOn {
                        hand: Hand::Main,
                        sequence: 1,
                        hit: glowberry_protocol::packets::block::BlockHit {
                            pos: floor,
                            face: Direction::Up,
                            cursor: [0.5, 1., 0.5],
                            inside: false,
                            world_border: false,
                        },
                    },
                );
                assert_eq!(game.world.block(next).id(), second.parse::<u16>().unwrap());
                assert_eq!(game.world.block(pos).id(), id.parse::<u16>().unwrap());
                while packets.try_recv().is_ok() {}
                game.open_menu(0, pos);
            }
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
            ["block", name] | ["spectate", name, _] => {
                let test = fields.get(2).copied();
                let state = BlockId::from_name(name).unwrap().default_state();
                game.world.set_block(pos, block::AIR);
                game.world.set_block(
                    relative(pos, Direction::Up),
                    if test == Some("blocked") {
                        block::STONE
                    } else {
                        block::AIR
                    },
                );
                game.world.set_block(pos, state);
                if test == Some("loot") {
                    let loot = glowberry_nbt::Compound::new()
                        .with(
                            "id",
                            state.block().data().block_entity_type().unwrap().name(),
                        )
                        .with("LootTable", "minecraft:chests/simple_dungeon");
                    game.world
                        .set_block_entity(pos, BlockEntityData::from_nbt(Box::new(loot)));
                } else {
                    let tag = commands::probe_tag(
                        r#"{components:{"minecraft:custom_name":"Vault","minecraft:lock":{count:{min:2},items:"minecraft:stick"}}}"#,
                    ).with("id", state.block().as_item().name());
                    game.place_container(pos, Some(&ItemStack::from_nbt(&tag).unwrap()));
                }
                if let Some(entity) = game.world.block_entity(pos) {
                    let saved = entity.data.save_nbt(pos, 0);
                    assert_eq!(saved.int("y"), Some(pos.y));
                    game.world
                        .set_block_entity(pos, BlockEntityData::from_nbt(Box::new(saved)));
                }
                if test.is_some() {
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
                    assert_eq!(game.world.open_inventories.viewers(pos), 0);
                    if test == Some("loot") {
                        let entity = game.world.block_entity(pos).unwrap();
                        assert!(entity.metadata().unwrap().contains("LootTable"));
                    }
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
    if compared == 0 {
        crate::checks::incomplete_recording("no storage rows in recording");
    }
}

#[test]
fn opening_a_shulker_box_breaks_the_frame_on_its_lid() {
    let (_dir, mut game, _packets) = plot();
    game.world.set_block(POS, block::SHULKER_BOX);
    game.players[0]
        .inventory
        .set_slot(HOTBAR.start, stack("item_frame", 1));
    assert!(game.place_wall_entity(0, POS, Direction::Up, Hand::Main));
    assert_eq!(game.entities.frames().count(), 1);
    game.open_menu(0, POS);
    game.tick_shulker_lids();
    assert_eq!(game.entities.frames().count(), 0);
    game.entities.sweep();
    assert_eq!(only_drop(&game).item().name(), "minecraft:item_frame");
}

#[test]
fn killing_frames_clears_both_vertical_map_markers() {
    let (_dir, mut game, _packets) = plot();
    game.shared
        .admin
        .write()
        .unwrap()
        .op(game.players[0].uuid, "alice".into());
    game.world.set_block(POS, block::STONE);
    let map = game
        .world
        .maps()
        .survey("minecraft:overworld", POS)
        .unwrap();
    let item = ItemStack::from_nbt(
        &glowberry_nbt::Compound::new()
            .with("id", "minecraft:filled_map")
            .with(
                "components",
                glowberry_nbt::Compound::new().with("minecraft:map_id", map),
            ),
    )
    .unwrap();
    for face in [Direction::Up, Direction::Down] {
        game.players[0]
            .inventory
            .set_slot(HOTBAR.start, stack("item_frame", 1));
        let id = game.next_entity_id;
        assert!(game.place_wall_entity(0, POS, face, Hand::Main));
        let slot = game.entities.by_id(id).unwrap();
        game.entities.frame_mut(slot).item = item.clone();
        game.tick_frame(slot);
    }
    let view = |game: &mut Game| {
        game.world.carry_map(&item, 1, [0., 0., 0.], 0., false);
        let mut rotations = None;
        game.world.maps().finish_tick(|_, packet| {
            rotations = packet
                .decorations
                .map(|markers| markers.iter().map(|m| m.rotation).collect::<Vec<_>>());
        });
        rotations
    };
    assert_eq!(view(&mut game), Some(vec![12, 12, 0]));
    commands::execute(&mut game, 0, "kill @e[type=item_frame]");
    assert_eq!(game.entities.frames().count(), 0);
    for _ in 0..4 {
        assert_eq!(view(&mut game), None);
    }
    assert_eq!(view(&mut game), Some(vec![0]));
}

#[test]
fn bundles_match_vanilla() {
    use glowberry_protocol::Reader;
    let Ok(path) = std::env::var("GLOWBERRY_BUNDLE_TRACE") else {
        return;
    };
    let path = std::path::Path::new(&path);
    let player =
        glowberry_anvil::PlayerData::read(&path.parent().unwrap().join("worlds/storage"), 1)
            .unwrap()
            .unwrap();
    let trace = std::fs::read_to_string(path).unwrap();
    fn next_sound(receiver: &mut OutboundReceiver) -> Option<i32> {
        std::iter::from_fn(|| receiver.try_recv().ok()).find_map(|body| {
            let mut reader = Reader::new(&body);
            (reader.varint().ok()? == Sound::ID).then(|| reader.varint().unwrap() - 1)
        })
    }
    let (_dir, mut game, mut actor) = plot();
    let mut viewer = second_player(&mut game);
    let bundle = ItemId::from_name("minecraft:bundle").unwrap();
    let mut step = "";
    let mut setup = None;
    for line in trace.lines().chain(["end"]) {
        let fields: Vec<_> = line.split('\t').collect();
        if matches!(fields[0], "step" | "end") {
            assert_eq!(next_sound(&mut actor), None, "{step}: extra actor sound");
            assert_eq!(next_sound(&mut viewer), None, "{step}: extra witness sound");
        }
        match fields.as_slice() {
            ["end"] => break,
            ["step", action] => {
                step = action;
                let parts: Vec<_> = action.split_whitespace().collect();
                let slot: i16 = parts[0].parse().unwrap();
                match parts[1] {
                    "left" | "right" => game.handle_packet(
                        0,
                        play::Serverbound::ContainerClick(ContainerClick {
                            container_id: 0,
                            state_id: game.players[0].inventory.sync.state_id,
                            slot,
                            button: i8::from(parts[1] == "right"),
                            input: ContainerInput::Pickup,
                            changed_slots: Default::default(),
                            carried_item: HashedStack::Empty,
                        }),
                    ),
                    "select" => game.handle_packet(
                        0,
                        play::Serverbound::SelectBundle {
                            slot: slot.into(),
                            index: parts[2].parse().unwrap(),
                        },
                    ),
                    "use" => bows::tests::use_item(
                        &mut game,
                        if slot == 45 { Hand::Off } else { Hand::Main },
                        0.,
                    ),
                    "creative" => {
                        game.set_game_mode(0, GameMode::Creative);
                    }
                    "hungry" => game.players[0].vitals.food = 10,
                    "tick" => {
                        for _ in 0..parts.get(2).map_or(1, |n| n.parse().unwrap()) {
                            game.ticks += 1;
                            game.tick_player_use(0);
                        }
                    }
                    "stop" => game.release_bow(0),
                    _ => setup = Some(slot),
                }
            }
            ["use", active, count] => {
                let player = &game.players[0];
                assert_eq!(
                    player.draw.is_some(),
                    active.parse::<bool>().unwrap(),
                    "{step}"
                );
                assert_eq!(
                    player
                        .statistics
                        .get(glowberry_data::stat_type::USED, bundle.0),
                    count.parse::<i32>().unwrap(),
                    "{step}"
                );
            }
            [who @ ("heard" | "self"), name] => {
                let receiver = if *who == "self" {
                    &mut actor
                } else {
                    &mut viewer
                };
                assert_eq!(
                    next_sound(receiver),
                    Some(i32::from(
                        glowberry_data::SoundEventId::from_name(name).unwrap().0
                    )),
                    "{step}: {name}"
                );
            }
            ["slot", id, wire, hash, saved] => {
                let slot: i16 = id.parse().unwrap();
                let inventory = &mut game.players[0].inventory;
                let expected = bytes(wire);
                if setup == Some(slot) {
                    let stack = ItemStack::decode_optional(
                        &mut Reader::new(&expected),
                        StackCodec::Trusted,
                    )
                    .unwrap();
                    if (9..=20).contains(&slot) {
                        let (_, saved) = player
                            .inventory()
                            .find(|(id, _)| i16::from(*id) == slot)
                            .unwrap();
                        let loaded = ItemStack::from_nbt(saved).unwrap();
                        assert!(
                            crate::inventory::same_stack(&stack, &loaded),
                            "{step}: {loaded:?}"
                        );
                    }
                    inventory.set_slot(slot as usize, stack);
                    inventory.send_changes(&mut |_| {});
                    setup = None;
                }
                let stack = if slot < 0 {
                    &inventory.carried
                } else {
                    inventory.slot(slot as usize)
                };
                let mut actual = Vec::new();
                stack.encode_optional(&mut actual, StackCodec::Trusted);
                assert_eq!(actual, expected, "{step}: {line}");
                actual.clear();
                HashedStack::from_stack(stack).unwrap().encode(&mut actual);
                assert_eq!(actual, bytes(hash), "{step}: {line}");
                if *saved != "-" {
                    let nbt = commands::probe_tag(saved);
                    assert_eq!(
                        stack.to_nbt(|ty| panic!("{ty:?}")),
                        Some(nbt.clone()),
                        "{step}: {line}"
                    );
                    let restored = ItemStack::from_nbt(&nbt).unwrap();
                    assert!(
                        crate::inventory::same_stack(stack, &restored),
                        "{step}: {line}"
                    );
                    actual.clear();
                    restored.encode_optional(&mut actual, StackCodec::Untrusted);
                    let picked = ItemStack::decode_optional(
                        &mut Reader::new(&actual),
                        StackCodec::Untrusted,
                    )
                    .unwrap();
                    assert!(
                        crate::inventory::same_stack(stack, &picked),
                        "{step}: {line}"
                    );
                }
            }
            _ => panic!("{line}"),
        }
    }
}

#[test]
fn armour_break_is_visible_and_a_glider_ignores_combat_wear() {
    let (_dir, mut game, mut wearer) = plot();
    let mut viewer = second_player(&mut game);
    let helmet = ItemStack::from_nbt(&commands::probe_tag(
        r#"{id:"minecraft:iron_helmet",components:{"minecraft:damage":164}}"#,
    ))
    .unwrap();
    game.players[0].inventory.set_slot(5, helmet);
    game.players[0].inventory.set_slot(6, stack("elytra", 1));
    game.tick_player_use(0);
    game.players[0].spawn_protection = 0;
    game.hurt(0, crate::vitals::DamageKind::Cactus, 4.);
    let player = &game.players[0];
    assert!(player.inventory.slot(5).is_empty());
    assert!(player.inventory.slot(6).patch().is_none());
    let event = glowberry_protocol::encode(&play::EntityEvent {
        entity_id: player.entity_id,
        event: 49,
    });
    for receiver in [&mut wearer, &mut viewer] {
        assert!(std::iter::from_fn(|| receiver.try_recv().ok()).any(|body| body == event));
    }
}

#[test]
fn picked_bundle_crosses_menus_with_its_removals_and_hash() {
    use glowberry_protocol::packets::inventory::SetCreativeModeSlot;
    let (_dir, mut game, _packets) = plot();
    let item = ItemStack::from_nbt(&commands::probe_tag(
        r#"{id:"minecraft:blue_bundle",components:{"minecraft:bundle_contents":[{id:"minecraft:iron_helmet",components:{"!minecraft:equippable":{}}},{id:"minecraft:stone",count:20}]}}"#,
    )).unwrap();
    let hash = HashedStack::from_stack(&item).unwrap();
    game.set_game_mode(0, GameMode::Creative);
    game.handle_packet(
        0,
        play::Serverbound::SetCreativeModeSlot(SetCreativeModeSlot {
            slot: 9,
            item: item.clone(),
        }),
    );
    game.players[0].inventory.pick(item);
    game.set_game_mode(0, GameMode::Survival);
    game.world.set_block(POS, block::ENDER_CHEST);
    game.open_menu(0, POS);
    click(&mut game, 0, 54, ContainerInput::QuickMove);
    let stored = &game.players[0].inventory.ender.as_ref().unwrap()[0];
    assert!(hash.matches(stored).unwrap());
    let saved = stored.to_nbt(|_| panic!()).unwrap();
    let loaded = ItemStack::from_nbt(&saved).unwrap();
    assert!(hash.matches(&loaded).unwrap());
    game.handle_packet(0, play::Serverbound::SelectBundle { slot: 0, index: 1 });
    let menu = game.players[0].open_container.as_ref().unwrap();
    game.handle_packet(
        0,
        play::Serverbound::ContainerClick(ContainerClick {
            container_id: menu.id(),
            state_id: menu.sync.state_id,
            slot: 0,
            button: 1,
            input: ContainerInput::Pickup,
            changed_slots: Default::default(),
            carried_item: HashedStack::Empty,
        }),
    );
    click(&mut game, 0, 54, ContainerInput::Pickup);
    assert_eq!(game.players[0].inventory.main_hand().count(), 20);
}

fn map_crafter() -> (TestWorld, Game, OutboundReceiver, i32, BlockPos) {
    use crate::container::BlockEntityStore;
    let (dir, mut game, packets) = plot();
    for x in -1..=1 {
        for z in -1..=1 {
            entity_chunks::tests::load(&mut game, ChunkPos { x, z });
        }
    }
    let source = game
        .world
        .maps()
        .survey("minecraft:overworld", POS)
        .unwrap();
    let output = relative(POS, Direction::East);
    let mut level = blocks!(game);
    level.set_block(
        POS,
        block::CRAFTER
            .with(
                glowberry_data::property::ORIENTATION,
                glowberry_data::property::FaceAlignment::EastUp,
            )
            .unwrap(),
        crate::block::flags::DEFAULT,
    );
    level.set_block(output, block::CHEST, crate::block::flags::DEFAULT);
    let effects = level.effects;
    game.apply_effects(effects);
    for slot in 0..9 {
        let item = if slot == 4 {
            crate::game::commands::probe_item(&format!("filled_map[map_id={source}]"))
        } else {
            stack("paper", 1)
        };
        game.world.set_storage_slot(POS, slot, item);
    }
    (dir, game, packets, source, output)
}

fn power_crafter(game: &mut Game, power: glowberry_data::BlockState) {
    let mut level = blocks!(game);
    level.set_block(
        relative(POS, Direction::North),
        power,
        crate::block::flags::DEFAULT,
    );
    let effects = level.effects;
    game.apply_effects(effects);
}

#[test]
fn crafter_requests_a_late_map_and_retries_on_the_next_pulse() {
    use crate::{container::BlockEntityStore, crafting::maps};
    use glowberry_protocol::{Clientbound, Reader, packets::block::LevelEvent};
    let (_dir, mut game, mut packets, source, output) = map_crafter();
    let centre = game.world.storage_slot(POS, 4).clone();
    game.world.maps().evict(source);
    game.world.set_storage_slot(POS, 4, ItemStack::EMPTY);
    power_crafter(&mut game, block::REDSTONE_BLOCK);
    game.world.set_storage_slot(POS, 4, centre);
    for _ in 0..4 {
        game.world.tick();
        game.tick_dimension();
    }
    assert!(std::iter::from_fn(|| packets.try_recv().ok()).any(|bytes| {
        let mut reader = Reader::new(&bytes);
        reader.varint().unwrap() == LevelEvent::ID
            && reader.bytes(4).unwrap() == 1050i32.to_be_bytes()
            && reader.i64().unwrap() == POS.packed()
    }));
    for slot in 0..9 {
        assert_eq!(game.world.storage_slot(POS, slot).count(), 1);
    }
    assert!(game.world.storage_slot(output, 0).is_empty());
    power_crafter(&mut game, block::AIR);
    // Only poll the cache here. A lookup that requests the map would mask a missed request.
    let mut wait = Wait::new("the map's header");
    while game.world.cached_map_extension(source).is_none() {
        wait.on_world(&game.world);
        game.world.tick();
    }
    power_crafter(&mut game, block::REDSTONE_BLOCK);
    for _ in 0..4 {
        game.world.tick();
        game.tick_dimension();
    }
    assert_eq!(
        maps::id(game.world.storage_slot(output, 0)),
        Some(source + 1)
    );
}

#[test]
fn crafter_previews_the_source_map_and_delivers_a_new_scaled_map() {
    use crate::{container::BlockEntityStore, crafting::maps};
    let (_dir, mut game, _packets, source, output) = map_crafter();
    game.open_menu(0, POS);
    let menu = game.players[0].open_container.as_ref().unwrap();
    assert!(matches!(&menu.sync.known[45], Known::Stack(item) if maps::id(item) == Some(source)));
    power_crafter(&mut game, block::REDSTONE_BLOCK);
    for _ in 0..5 {
        game.world.tick();
        game.tick_dimension();
    }
    let result = game.world.storage_slot(output, 0);
    assert_eq!(maps::id(result), Some(source + 1));
    assert!(crate::inventory::same_stack(
        result,
        &crate::game::commands::probe_item(&format!("filled_map[map_id={}]", source + 1))
    ));
    assert!(game.world.maps().has_header(source + 1));
}

#[test]
fn open_crafter_refreshes_the_preview_after_an_external_slot_change() {
    use crate::container::BlockEntityStore;
    let (_dir, mut game, _packets) = plot();
    game.world.set_block(POS, block::CRAFTER);
    game.open_menu(0, POS);
    for (log, planks) in [("oak_log", "oak_planks"), ("birch_log", "birch_planks")] {
        game.world.set_storage_slot(POS, 0, stack(log, 1));
        game.tick_dimension();
        let menu = game.players[0].open_container.as_ref().unwrap();
        assert!(
            matches!(&menu.sync.known[45], Known::Stack(item) if crate::inventory::same_stack(item, &stack(planks, 4)))
        );
    }
}

#[test]
fn crafter_menu_matches_vanilla() {
    use glowberry_protocol::{
        Reader,
        packets::inventory::{ContainerSetContent, ContainerSetData, ContainerSetSlot},
    };
    let (_dir, mut game, mut packets) = plot();
    for x in -1..=1 {
        for z in -1..=1 {
            entity_chunks::tests::load(&mut game, ChunkPos { x, z });
        }
    }
    while packets.try_recv().is_ok() {}
    game.world.set_block(POS, block::CRAFTER);
    game.open_menu(0, POS);
    let container_id = game.players[0].open_container.as_ref().unwrap().id();
    let toggle = |slot| play::Serverbound::ContainerSlotStateChanged {
        slot,
        container_id,
        enabled: false,
    };
    game.handle_packet(0, toggle(0));
    game.tick_dimension();
    game.players[0].inventory.set_slot(10, stack("oak_log", 4));
    game.tick_dimension();
    click(&mut game, 0, 10, ContainerInput::QuickMove);
    game.handle_packet(0, toggle(1));
    click(&mut game, 0, 45, ContainerInput::QuickMove);
    assert!(
        game.players[0]
            .open_container
            .as_ref()
            .unwrap()
            .carried
            .is_empty()
    );
    let mut level = blocks!(game);
    level.set_block(
        relative(POS, Direction::East),
        block::REDSTONE_BLOCK,
        crate::block::flags::DEFAULT,
    );
    let effects = level.effects;
    game.apply_effects(effects);
    for _ in 0..10 {
        game.world.tick();
        game.tick_dimension();
    }
    let saved = game
        .world
        .block_entity(POS)
        .unwrap()
        .data
        .save_nbt(POS, game.world.game_time());
    assert_eq!(saved.int_array("disabled_slots").unwrap(), &[0]);
    let restored = BlockEntityData::from_nbt(Box::new(saved));
    assert!(restored.ticks_in_order());
    assert!(matches!(&restored, BlockEntityData::Storage(s) if s.extra.is_none()));
    let storage = game.world.block_entity(POS).unwrap().as_storage().unwrap();
    assert_eq!(storage.items[1].count(), 3);
    assert!(game.players[0].inventory.slot(10).is_empty());
    let Some(path) = std::env::var_os("GLOWBERRY_CRAFTER_MENU") else {
        return;
    };
    let mut rows = Vec::new();
    while let Ok(body) = packets.try_recv() {
        let mut r = Reader::new(&body);
        let id = r.varint().unwrap();
        if id == OpenScreen::ID {
            rows.push(format!(
                "menu\t{}",
                body[1..]
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            ));
        } else if matches!(
            id,
            ContainerSetContent::ID | ContainerSetData::ID | ContainerSetSlot::ID
        ) && r.varint().unwrap() == container_id
        {
            if id == ContainerSetData::ID {
                rows.push(format!("data {} {}", r.u16().unwrap(), r.u16().unwrap()));
            } else {
                r.varint().unwrap();
                if id == ContainerSetContent::ID {
                    rows.push(format!("slots {}", r.varint().unwrap()));
                } else {
                    let slot = r.u16().unwrap();
                    let item = ItemStack::decode_optional(&mut r, StackCodec::Trusted).unwrap();
                    rows.push(format!(
                        "slot {slot} {} {}",
                        item.count(),
                        item.item().name()
                    ));
                }
            }
        }
    }
    let reference = std::fs::read_to_string(path).unwrap();
    assert_eq!(
        rows,
        reference
            .lines()
            .filter(|row| !row.starts_with("tick "))
            .collect::<Vec<_>>()
    );
}
