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
    let reader = join_reader(&mut game, 2, "Reader");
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

fn reader_level(dir: &TestWorld, game: &Game, level: u8) {
    let ops = format!(
        r#"[{{"name":"Reader","uuid":"{}","level":{level}}}]"#,
        game.players[1].uuid
    );
    std::fs::write(dir.0.join("ops.json"), ops).unwrap();
    *game.shared.admin.write().unwrap() = crate::admin::AdminLists::load(&dir.0, false).unwrap();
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
            let expected = game.block_entity_packet(POS).unwrap();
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
    let (_dir, mut game, [mut packets, _]) = readers();
    let target = BlockPos::new(4, 140, 0);
    for (allowed, waxed) in [(false, true), (false, false), (true, true)] {
        let mut tag = commands::probe_tag(
            r#"{id:"minecraft:sign",front_text:{messages:[{text:"go",click_event:{action:"run_command",command:"/setblock ~4 ~ ~ stone"}},"","",""],filtered_messages:["","","",""]}}"#,
        );
        tag.insert("allow_op_features", allowed);
        tag.insert("is_waxed", waxed);
        game.world
            .set_block_entity(POS, BlockEntityData::from_nbt(Box::new(tag)));
        game.players[0].client.text_filtering = true;
        game.use_sign(0, POS, Hand::Main);
        assert_eq!(game.world.block(target), block::AIR);
        game.players[0].client.text_filtering = false;
        if !waxed {
            while packets.try_recv().is_ok() {}
            game.players[0]
                .inventory
                .set_slot(HOTBAR.start, stack("red_dye"));
        }
        game.use_sign(0, POS, Hand::Main);
        assert_eq!(game.world.block(target) == block::STONE, allowed);
        if !waxed {
            assert_eq!(sign(&game).faces[1].str("color"), Some("red"));
            let overlay = encode(&play::SystemChat {
                text: &Text::translate("sign.click_actions_disabled", []).color("red"),
                overlay: true,
            });
            assert!(std::iter::from_fn(|| packets.try_recv().ok()).any(|body| body == overlay));
        }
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

fn place_on_wall(game: &mut Game) {
    game.world.set_block(POS, block::AIR);
    let support = BlockPos::new(0, 139, 0);
    let wall = block::COBBLESTONE_WALL
        .with_str("east", "low")
        .unwrap()
        .with_str("west", "low")
        .unwrap()
        .with_str("up", "false")
        .unwrap();
    game.world.set_block(support, wall);
    game.players[0]
        .inventory
        .set_slot(HOTBAR.start, stack("oak_sign"));
    game.use_item_on(
        0,
        UseItemOn {
            hand: Hand::Main,
            sequence: 1,
            hit: glowberry_protocol::packets::block::BlockHit {
                pos: support,
                face: Direction::Up,
                cursor: [0.5, 1.0, 0.5],
                inside: false,
                world_border: false,
            },
        },
    );
    assert_eq!(game.world.block(support).get_str("up"), Some("true"));
    assert_eq!(game.world.block(POS).block(), block::OAK_SIGN.block());
}

#[test]
fn placing_a_sign_opens_its_editor_even_when_the_wall_gains_a_post() {
    let (_dir, mut game, [mut packets, _]) = readers();
    while packets.try_recv().is_ok() {}
    place_on_wall(&mut game);
    let editor = encode(&play::OpenSignEditor {
        pos: POS,
        front: true,
    });
    let update = |pos| {
        encode(&BlockUpdate {
            pos,
            state: game.world.block(pos),
        })
    };
    let sign_update = update(POS);
    let support = update(BlockPos::new(0, 139, 0));
    let shown: Vec<_> = std::iter::from_fn(|| packets.try_recv().ok())
        .filter(|body| body == &editor || body == &sign_update || body == &support)
        .collect();
    assert_eq!(shown, [sign_update.clone(), editor, support, sign_update]);
    submit(&mut game, 0, true, "welcome");
    assert_eq!(
        sign(&game).faces[1].list("messages").unwrap()[0].as_str(),
        Some("welcome")
    );
}

fn unsaved(game: &Game) -> bool {
    game.world
        .loaded(ChunkPos::of_block(POS))
        .unwrap()
        .is_unsaved(game.world.game_time())
}

#[test]
fn unchanged_and_waxed_edits_leave_a_clean_chunk_alone() {
    let (_dir, mut game, _) = readers();
    let data = commands::probe_tag(
        r#"{id:"minecraft:sign",front_text:{messages:["same","","",""],filtered_messages:["safe","","",""]}}"#,
    );
    game.world
        .set_block_entity(POS, BlockEntityData::from_nbt(Box::new(data)));
    game.save_and_flush();
    game.use_sign(0, POS, Hand::Main);
    submit(&mut game, 0, true, "same");
    assert!(!sign(&game).faces[1].contains("filtered_messages"));
    assert!(unsaved(&game));

    for waxed in [false, true] {
        game.use_sign(0, POS, Hand::Main);
        assert!(game.world.sign_editors.contains_key(&POS));
        if waxed {
            let BlockEntityData::Sign(sign) = &mut game.world.block_entity_mut(POS).unwrap().data
            else {
                panic!()
            };
            sign.waxed = true;
        }
        game.save_and_flush();
        assert!(!unsaved(&game));
        submit(&mut game, 0, true, if waxed { "changed" } else { "same" });
        assert!(!unsaved(&game), "waxed={waxed}");
        assert!(!game.world.sign_editors.contains_key(&POS));
    }
}

#[test]
fn loading_a_chunk_does_not_evaluate_saved_text() {
    let (dir, mut game, _) = readers();
    let desk = BlockPos::new(1, 140, 0);
    game.world
        .set_block(desk, block::LECTERN.with_str("has_book", "true").unwrap());
    for (at, data) in [
        (
            POS,
            r#"{id:"minecraft:sign",allow_op_features:1b,front_text:{messages:[{selector:"@p"},"","",""]}}"#,
        ),
        (
            desk,
            r#"{id:"minecraft:lectern",Book:{id:"minecraft:written_book",components:{"minecraft:written_book_content":{title:{raw:"Names"},author:"A",pages:[{raw:{selector:"@p"}}]}}}}"#,
        ),
    ] {
        game.world.set_block_entity(
            at,
            BlockEntityData::from_nbt(Box::new(commands::probe_tag(data))),
        );
    }
    let saved = |game: &Game| {
        [POS, desk].map(|at| game.world.block_entity(at).unwrap().data.save_nbt(at, 0))
    };
    let expected = saved(&game);
    game.world.shutdown();
    let mut game = open_game(&dir.0);
    entity_chunks::tests::load(&mut game, ChunkPos::of_block(POS));
    assert!(!unsaved(&game));
    game.tick_dimension();
    assert_eq!(saved(&game), expected);
    assert!(!unsaved(&game));
}

mod probe;
mod resolution;

#[test]
fn edits_keep_filtered_sign_lines_book_pages_and_titles() {
    use filter::Mask;
    let (_dir, mut game, _) = readers();
    game.use_sign(0, POS, Hand::Main);
    game.masks = Some(vec![
        Mask::Replace(vec![0b110]),
        Mask::Pass,
        Mask::Pass,
        Mask::Pass,
    ]);
    submit(&mut game, 0, true, "abcd");
    let saved = round_trip(&game);
    let face = saved.compound("front_text").unwrap();
    assert_eq!(face.list("messages").unwrap()[0].as_str(), Some("abcd"));
    assert_eq!(
        face.list("filtered_messages").unwrap()[0].as_str(),
        Some("a##d")
    );
    for filtered in [true, false] {
        game.players[0].client.text_filtering = filtered;
        game.players[0]
            .inventory
            .set_slot(HOTBAR.start, stack("writable_book"));
        game.masks = Some(vec![Mask::Replace(vec![6]), Mask::Hide]);
        game.edit_book(0, 0, vec!["abcd".into()], Some("title".into()));
        let book = game.players[0].inventory.main_hand();
        let nbt = book.to_nbt(|_| panic!()).unwrap();
        let content = nbt
            .compound("components")
            .unwrap()
            .compound("minecraft:written_book_content")
            .unwrap();
        let title = content.compound("title").unwrap();
        let page = content.list("pages").unwrap()[0].as_compound().unwrap();
        if filtered {
            assert_eq!(page.str("raw"), Some("a##d"));
            assert_eq!(title.str("raw"), Some(""));
            assert!(!page.contains("filtered"));
        } else {
            assert_eq!(page.str("raw"), Some("abcd"));
            assert_eq!(page.str("filtered"), Some("a##d"));
            assert_eq!(title.str("filtered"), Some(""));
        }
    }
}

#[test]
fn offhand_stone_places_on_waxed_sign_while_mainhand_does_not() {
    let (_dir, mut game, _) = readers();
    let BlockEntityData::Sign(sign) = &mut game.world.block_entity_mut(POS).unwrap().data else {
        panic!()
    };
    sign.waxed = true;
    let above = BlockPos::new(POS.x, POS.y + 1, POS.z);
    let hit = |hand, sequence| glowberry_protocol::packets::block::UseItemOn {
        hand,
        hit: glowberry_protocol::packets::block::BlockHit {
            pos: POS,
            face: Direction::Up,
            cursor: [0.5, 1.0, 0.5],
            inside: false,
            world_border: false,
        },
        sequence,
    };

    game.players[0].inventory.set_slot(OFF_HAND, stack("stone"));
    game.use_item_on(0, hit(Hand::Main, 1));
    game.use_item_on(0, hit(Hand::Off, 2));
    assert_eq!(game.world.block(above), block::STONE);

    game.world.set_block(above, block::AIR);
    game.players[0]
        .inventory
        .set_slot(OFF_HAND, ItemStack::EMPTY);
    game.players[0]
        .inventory
        .set_slot(HOTBAR.start, stack("stone"));
    game.use_item_on(0, hit(Hand::Main, 3));
    assert_eq!(game.world.block(above), block::AIR);
}

#[test]
fn sign_treatment_check_agrees_with_use_sign_for_filtered_text_and_dead_players() {
    let (_dir, mut game, _) = readers();
    let tag = commands::probe_tag(
        r#"{id:"minecraft:sign",front_text:{messages:["hi","","",""],filtered_messages:["","","",""]}}"#,
    );
    game.world
        .set_block_entity(POS, BlockEntityData::from_nbt(Box::new(tag)));
    let hit = |hand, sequence| glowberry_protocol::packets::block::UseItemOn {
        hand,
        hit: glowberry_protocol::packets::block::BlockHit {
            pos: POS,
            face: Direction::Up,
            cursor: [0.5, 1.0, 0.5],
            inside: false,
            world_border: false,
        },
        sequence,
    };

    // With text filtering on, the visible lines are blank, so off-hand dye must
    // neither dye the sign nor open the editor from the off hand.
    game.players[0].client.text_filtering = true;
    game.players[0]
        .inventory
        .set_slot(OFF_HAND, stack("red_dye"));
    game.use_item_on(0, hit(Hand::Off, 1));
    assert_eq!(
        sign(&game).faces[1].str("color"),
        Some("black"),
        "blank filtered sign must not be dyed"
    );
    assert!(
        game.world.sign_editors.is_empty(),
        "off-hand click must not open the sign editor"
    );

    // A dead player cannot treat a sign from the off hand either.
    game.players[0].client.text_filtering = false;
    game.players[0].vitals.health = 0.0;
    game.players[0]
        .inventory
        .set_slot(OFF_HAND, stack("honeycomb"));
    game.use_item_on(0, hit(Hand::Off, 2));
    assert!(!sign(&game).waxed);
    assert!(game.world.sign_editors.is_empty());
}
