//! Cross the game thread and player file boundary with a result still on show.
use glowberry_data::{ItemId, block};
use glowberry_protocol::{
    item::HashedStack,
    packets::inventory::{ContainerClick, ContainerInput},
};

use super::*;
use crate::inventory::{HOTBAR, Known, SLOT_COUNT};

const POS: BlockPos = BlockPos::new(2, -60, 0);

fn click(game: &mut Game, slot: usize, input: ContainerInput) {
    let menu = game.players[0].open_container.as_ref().unwrap();
    game.handle_packet(
        0,
        play::Serverbound::ContainerClick(ContainerClick {
            container_id: menu.id(),
            state_id: menu.sync.state_id,
            slot: slot as i16,
            button: 0,
            input,
            changed_slots: Default::default(),
            carried_item: HashedStack::from_stack(&ItemStack::EMPTY).unwrap(),
        }),
    );
}

fn visible(game: &Game, slot: usize) -> &ItemStack {
    let menu = game.players[0].open_container.as_ref().unwrap();
    let Known::Stack(item) = &menu.sync.known[slot] else {
        panic!("unsynchronised slot")
    };
    item
}

fn contents(game: &Game) -> Vec<(&'static str, i32)> {
    let mut items: Vec<_> = (0..SLOT_COUNT)
        .map(|i| game.players[0].inventory.slot(i))
        .filter(|s| !s.is_empty())
        .map(|s| (s.item().name(), s.count()))
        .collect();
    items.sort();
    items
}

fn reconnect(game: &mut Game) -> OutboundReceiver {
    let (out, packets) = play_channel();
    let uuid = game.players[0].uuid;
    game.handle(Event::Leave { conn: 1 });
    game.begin_join(Joining {
        conn: 2,
        ip: std::net::Ipv4Addr::LOCALHOST.into(),
        uuid,
        name: "alice".into(),
        properties: vec![],
        client: ClientInformation::default(),
        out,
    });
    let started = Instant::now();
    while game.players.is_empty() {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "waiting for saved inventory"
        );
        game.world.tick();
        game.finish_joins();
        std::thread::sleep(Duration::from_millis(1));
    }
    packets
}

fn equipped(inputs: &[(&str, i32)]) -> (TestWorld, Game, OutboundReceiver) {
    let (dir, mut game, packets) = joined_game();
    entity_chunks::tests::load(&mut game, ChunkPos::of_block(POS));
    game.players[0].position = [0.5, -60.0, 0.5];
    for (slot, &(item, count)) in HOTBAR.zip(inputs) {
        game.players[0].inventory.set_slot(
            slot,
            ItemStack::new(ItemId::from_name(item).unwrap(), count, None),
        );
    }
    (dir, game, packets)
}

fn exercise(block: BlockState, inputs: &[(&str, i32)], result: &str) {
    let (_dir, mut game, _packets) = equipped(inputs);
    let before = contents(&game);
    let output = inputs.len();
    for action in ["close", "break", "rejoin"] {
        game.world.set_block(POS, block);
        game.open_menu(0, POS);
        let container_id = game.players[0].open_container.as_ref().unwrap().id();
        for &(item, _) in inputs {
            let slot = (output + 1..output + 37)
                .find(|&i| visible(&game, i).item() == ItemId::from_name(item).unwrap())
                .unwrap();
            click(&mut game, slot, ContainerInput::QuickMove);
        }
        let select = |game: &mut Game| {
            if block == block::STONECUTTER {
                let button = glowberry_data::recipes::stonecutting(visible(game, 0).item())
                    .position(|(item, _)| item.name() == result)
                    .unwrap() as i32;
                game.handle_packet(
                    0,
                    play::Serverbound::ContainerButtonClick {
                        container_id,
                        button,
                    },
                );
            }
            assert_eq!(visible(game, output).item().name(), result);
        };
        select(&mut game);
        click(&mut game, 0, ContainerInput::Pickup);
        assert!(visible(&game, output).is_empty());
        click(&mut game, 0, ContainerInput::Pickup);
        select(&mut game);
        match action {
            "close" => game.handle_packet(0, play::Serverbound::ContainerClose(container_id)),
            "break" => {
                game.world.set_block(POS, BlockState::AIR);
                game.tick_dimension();
            }
            _ => {
                let _new_packets = reconnect(&mut game);
            }
        }
        assert!(game.players[0].open_container.is_none());
        assert_eq!(
            contents(&game),
            before,
            "{action} at {}",
            block.block().name()
        );
    }
}

#[test]
fn workstation_inputs_survive_closing_breaking_and_reconnecting() {
    exercise(block::STONECUTTER, &[("stone", 9)], "minecraft:stone_slab");
    exercise(
        block::SMITHING_TABLE,
        &[
            ("netherite_upgrade_smithing_template", 2),
            ("diamond_sword", 1),
            ("netherite_ingot", 3),
        ],
        "minecraft:netherite_sword",
    );
    exercise(
        block::LOOM,
        &[
            ("white_banner", 3),
            ("red_dye", 2),
            ("creeper_banner_pattern", 1),
        ],
        "minecraft:white_banner",
    );
}

#[test]
fn workstation_shutdown_saves_the_cut_and_unspent_input_once() {
    let (dir, mut game, _packets) = equipped(&[("stone", 7)]);
    game.world.set_block(POS, block::STONECUTTER);
    let uuid = game.players[0].uuid.as_u128();
    let stone = ItemId::from_name("stone").unwrap();
    game.open_menu(0, POS);
    click(&mut game, 29, ContainerInput::QuickMove);
    let row = glowberry_data::recipes::stonecutting(stone)
        .position(|(id, _)| id.name() == "minecraft:stone_slab")
        .unwrap();
    let id = game.players[0].open_container.as_ref().unwrap().id();
    game.workstation_button(0, id, row as i32);
    click(&mut game, 1, ContainerInput::Pickup);
    assert_eq!(visible(&game, 1).count(), 2);
    game.shutdown();
    let saved = PlayerData::read(&dir.0, uuid).unwrap().unwrap();
    let mut items: Vec<_> = player_data::restore(&saved, "alice")
        .items
        .into_iter()
        .map(|(_, item)| (item.item().name(), item.count()))
        .collect();
    items.sort();
    assert_eq!(items, [("minecraft:stone", 6), ("minecraft:stone_slab", 2)]);
}

#[test]
fn workstation_loom_shift_click_stops_at_the_last_dye_and_keeps_the_pattern() {
    let (_dir, mut game, _packets) = equipped(&[
        ("white_banner", 3),
        ("red_dye", 2),
        ("creeper_banner_pattern", 1),
    ]);
    game.world.set_block(POS, block::LOOM);
    game.open_menu(0, POS);
    for slot in 31..34 {
        click(&mut game, slot, ContainerInput::QuickMove);
    }
    let woven = visible(&game, 3).clone();
    assert!(woven.patch().is_some());
    click(&mut game, 3, ContainerInput::QuickMove);
    assert_eq!(visible(&game, 0).count(), 1);
    assert!(visible(&game, 1).is_empty());
    assert_eq!(
        visible(&game, 2).item().name(),
        "minecraft:creeper_banner_pattern"
    );
    assert!(visible(&game, 3).is_empty());
    let made: i32 = (4..40)
        .map(|i| visible(&game, i))
        .filter(|item| crate::inventory::same_kind(item, &woven))
        .map(ItemStack::count)
        .sum();
    assert_eq!(made, 2);
}
