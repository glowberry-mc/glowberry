//! Exercise the packet handlers, including two independent lectern menus.
use bytes::BytesMut;
use glowberry_data::{ItemId, block, packets::play::serverbound};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{Reader, WriteExt, item::StackCodec};

use super::*;
use crate::{
    crafting,
    inventory::{HOTBAR, OFF_HAND},
};

const POS: BlockPos = BlockPos::new(0, 140, 0);

fn readers() -> (TestWorld, Game, [OutboundReceiver; 2]) {
    let (dir, mut game, author) = joined_game();
    entity_chunks::tests::load(&mut game, ChunkPos::of_block(POS));
    game.players[0].name = "Author".into();
    game.players[0].uuid = Uuid::from_u128(1);
    let (out, reader) = play_channel();
    game.join(
        Joining {
            conn: 2,
            ip: std::net::Ipv4Addr::LOCALHOST.into(),
            uuid: Uuid::from_u128(2),
            name: "Reader".into(),
            properties: Vec::new(),
            client: ClientInformation::default(),
            out,
        },
        Ok(None),
    );
    for i in 0..2 {
        game.set_game_mode(i, GameMode::Survival);
        let player = &mut game.players[i];
        player.awaiting_teleport = None;
        player.position = [0.5, 140.0, 2.5 + i as f64];
        player.chunks.sent.insert(ChunkPos::of_block(POS));
    }
    game.world.set_block(BlockPos::new(0, 139, 0), block::STONE);
    game.world
        .set_block(POS, block::OAK_SIGN.with_str("rotation", "0").unwrap());
    (dir, game, [author, reader])
}

fn stack(name: &str) -> ItemStack {
    ItemStack::new(ItemId::from_name(name).unwrap(), 1, None)
}

fn sign(game: &Game) -> &crate::block_entity::Sign {
    game.world.block_entity(POS).unwrap().sign().unwrap()
}

fn submit(game: &mut Game, index: usize, front: bool, line: &str) {
    game.handle_packet(
        index,
        play::Serverbound::SignUpdate {
            pos: POS,
            front,
            lines: Box::new([line, "", "", ""].map(str::to_owned)),
        },
    );
}

fn round_trip(game: &Game) -> Compound {
    let disk = game.world.block_entity(POS).unwrap().data.save_nbt(POS, 0);
    let loaded = BlockEntityData::from_nbt(Box::new(disk.clone()));
    assert_eq!(disk, loaded.save_nbt(POS, 0));
    let mut tag = disk;
    for key in ["id", "x", "y", "z", "keepPacked"] {
        tag.remove(key);
    }
    tag
}

#[test]
fn only_the_active_editor_can_change_a_sign() {
    let (_dir, mut game, [_, mut other]) = readers();
    for state in [
        block::OAK_SIGN.with_str("rotation", "0").unwrap(),
        block::OAK_WALL_SIGN.with_str("facing", "south").unwrap(),
        block::OAK_HANGING_SIGN.with_str("rotation", "0").unwrap(),
        block::OAK_WALL_HANGING_SIGN
            .with_str("facing", "south")
            .unwrap(),
    ] {
        game.world.set_block(POS, state);
        game.use_sign(0, POS, Hand::Main);
        game.use_sign(1, POS, Hand::Main);
        submit(&mut game, 1, true, "stolen");
        submit(&mut game, 0, false, "wrong side");
        assert_eq!(
            sign(&game).faces[1].list("messages").unwrap()[0].as_str(),
            Some("")
        );
        game.world.set_block(POS, block::AIR);
        game.world.set_block(POS, state);
        submit(&mut game, 0, true, "stale");
        game.use_sign(0, POS, Hand::Main);
        game.players[0].position[2] = 9.5;
        submit(&mut game, 0, true, "too far");
        game.players[0].position[2] = 2.5;
        assert_eq!(
            sign(&game).faces[1].list("messages").unwrap()[0].as_str(),
            Some("")
        );
        for (front, z, line) in [(false, -1.5, "back"), (true, 2.5, "front")] {
            game.players[0].position[2] = z;
            game.use_sign(0, POS, Hand::Main);
            submit(&mut game, 0, front, line);
            assert_eq!(
                sign(&game).faces[usize::from(front)]
                    .list("messages")
                    .unwrap()[0]
                    .as_str(),
                Some(line)
            );
            let expected = game.sign_packet(POS).unwrap();
            assert!(std::iter::from_fn(|| other.try_recv().ok()).any(|packet| packet == expected));
        }
        for item in ["red_dye", "glow_ink_sac", "honeycomb"] {
            game.players[0]
                .inventory
                .set_slot(HOTBAR.start, stack(item));
            game.use_sign(0, POS, Hand::Main);
            assert!(game.players[0].inventory.main_hand().is_empty());
        }
        game.use_sign(0, POS, Hand::Main);
        assert!(game.world.sign_editors.is_empty());
        let tag = round_trip(&game);
        assert_eq!(tag.bool("is_waxed"), Some(true));
        let front = tag.compound("front_text").unwrap();
        assert_eq!(front.str("color"), Some("red"));
        assert_eq!(front.bool("has_glowing_text"), Some(true));
        assert_eq!(
            tag.compound("back_text").unwrap().str("color"),
            Some("black")
        );
    }
}

#[test]
fn sign_actions_follow_the_visible_lines_and_the_signs_permission() {
    let (_dir, mut game, _) = readers();
    let target = BlockPos::new(4, 140, 0);
    for allowed in [false, true] {
        let mut tag = commands::probe_tag(
            r#"{id:"minecraft:sign",is_waxed:1b,front_text:{messages:[{text:"go",click_event:{action:"run_command",command:"/setblock ~4 ~ ~ stone"}},"","",""],filtered_messages:["","","",""]}}"#,
        );
        tag.insert("allow_op_features", allowed);
        game.world
            .set_block_entity(POS, BlockEntityData::from_nbt(Box::new(tag)));
        game.players[0].client.text_filtering = true;
        game.use_sign(0, POS, Hand::Main);
        assert_eq!(game.world.block(target), block::AIR);
        game.players[0].client.text_filtering = false;
        game.use_sign(0, POS, Hand::Main);
        assert_eq!(game.world.block(target) == block::STONE, allowed);
        round_trip(&game);
    }
}

fn button(game: &mut Game, index: usize, button: i32) {
    let container_id = game.players[index].open_container.as_ref().unwrap().id();
    game.handle_packet(
        index,
        play::Serverbound::ContainerButtonClick {
            container_id,
            button,
        },
    );
}

fn open_desk(game: &mut Game, book: ItemStack) {
    game.world.set_block(POS, block::LECTERN);
    game.players[0].inventory.set_slot(HOTBAR.start, book);
    game.put_book(0, POS, Hand::Main);
    for i in 0..2 {
        game.open_menu(i, POS);
    }
}

fn check_readers(game: &mut Game, expected: i32) {
    for player in &mut game.players {
        let menu = player.open_container.as_mut().unwrap();
        menu.send_changes(
            &player.inventory,
            &game.world,
            &mut Player::sink(&player.out),
        );
        let ContainerKind::Lectern { page, .. } = menu.kind else {
            panic!()
        };
        assert_eq!(i32::from(page[0]), expected);
    }
}

#[test]
fn two_readers_share_one_book_and_only_one_can_take_it() {
    let (_dir, mut game, _) = readers();
    game.players[0]
        .inventory
        .set_slot(OFF_HAND, stack("writable_book"));
    for slot in [9, 39, 41, 40] {
        game.handle_packet(
            0,
            play::Serverbound::EditBook {
                slot,
                pages: vec!["one".into(), "two".into(), "three".into()],
                title: Some("Test".into()),
            },
        );
        assert_eq!(
            game.players[0].inventory.slot(OFF_HAND).item().name() == "minecraft:written_book",
            slot == 40
        );
    }
    let book = game.players[0].inventory.slot(OFF_HAND).clone();
    game.players[0]
        .inventory
        .set_slot(OFF_HAND, ItemStack::EMPTY);
    open_desk(&mut game, book.clone());
    button(&mut game, 0, 2);
    check_readers(&mut game, 1);
    button(&mut game, 1, 199);
    check_readers(&mut game, 2);
    assert_eq!(round_trip(&game).int("Page"), Some(2));
    let id = game.players[0].open_container.as_ref().unwrap().id();
    button(&mut game, 1, 3);
    game.handle_packet(
        0,
        play::Serverbound::ContainerButtonClick {
            container_id: id,
            button: 3,
        },
    );
    assert!(game.players.iter().all(|p| p.open_container.is_none()));
    assert!(game.players[0].inventory.main_hand().is_empty());
    assert!(crate::inventory::same_kind(
        game.players[1].inventory.main_hand(),
        &book
    ));
    assert!(!round_trip(&game).contains("Book"));
}

#[test]
fn filtered_pages_survive_copying_and_resolve_on_the_lectern() {
    let (_dir, mut game, _) = readers();
    let sample = commands::probe_tag(
        r#"{
        id:"minecraft:written_book",count:1,components:{"minecraft:written_book_content":{
            title:{raw:"Title",filtered:"Safe"},author:"Author",
            pages:[{raw:"hello",filtered:{selector:"@s"}}]
        }}
    }"#,
    );
    let book = ItemStack::from_nbt(&sample).unwrap();
    assert_eq!(book.to_nbt(|_| panic!()), Some(sample));
    open_desk(&mut game, crate::books::copy(&book, 1).unwrap());
    let saved = round_trip(&game);
    let content = saved
        .compound("Book")
        .unwrap()
        .compound("components")
        .unwrap()
        .compound("minecraft:written_book_content")
        .unwrap();
    assert_eq!(content.int("generation"), Some(1));
    assert_eq!(
        content.compound("title").unwrap().str("filtered"),
        Some("Safe")
    );
    let page = content.list("pages").unwrap()[0].as_compound().unwrap();
    assert_eq!(page.str("raw"), Some("hello"));
    assert_eq!(page.str("filtered"), Some(""));
}

mod probe;
