//! Exercise the edit packets and check the block updates received on the wire.
use super::buckets::{select, wait_for, wait_for_spawn};
use azalea::{
    BlockPos,
    core::direction::Direction,
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket,
        s_container_button_click::ServerboundContainerButtonClick,
        s_edit_book::ServerboundEditBook,
        s_interact::InteractionHand,
        s_sign_update::ServerboundSignUpdate,
        s_use_item::ServerboundUseItem,
        s_use_item_on::{BlockHit, ServerboundUseItemOn},
    },
    registry::builtin::ItemKind,
};
use eyre::{Result, ensure};
use std::sync::{Arc, Mutex};

const SIGN: BlockPos = BlockPos::new(0, -60, 2);
const DESK: BlockPos = BlockPos::new(2, -60, 4);

#[derive(Default)]
pub(super) struct Seen {
    editors: Vec<bool>,
    front: String,
    back: String,
    waxed: bool,
    nbt: String,
    opened: bool,
    page: Option<u16>,
    menu: i32,
}
pub(super) type Wire = Arc<Mutex<Seen>>;

pub(super) async fn handle(bot: Client, event: Event, wire: Wire) -> Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot, &wire).await {
                eprintln!("[{}] signs test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => {
            let mut seen = wire.lock().unwrap();
            match &*packet {
                ClientboundGamePacket::OpenSignEditor(editor) if editor.pos == SIGN => {
                    seen.editors.push(editor.is_front_text);
                }
                ClientboundGamePacket::BlockEntityData(data) if data.pos == SIGN => {
                    let line = |key| {
                        data.tag
                            .compound(key)?
                            .list("messages")?
                            .strings()?
                            .first()
                            .map(|s| s.to_str().into_owned())
                    };
                    seen.front = line("front_text").unwrap_or_default();
                    seen.back = line("back_text").unwrap_or_default();
                    seen.waxed = data.tag.byte("is_waxed") == Some(1);
                }
                ClientboundGamePacket::OpenBook(_) => seen.opened = true,
                ClientboundGamePacket::SystemChat(chat) => {
                    let text = chat.content.to_string();
                    if text.contains("minecraft:written_book_content") {
                        seen.nbt = text;
                    }
                }
                ClientboundGamePacket::ContainerSetData(data) if data.id == 0 => {
                    seen.page = Some(data.value);
                    seen.menu = data.container_id;
                }
                _ => {}
            }
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] signs test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client, wire: &Wire) -> Result<()> {
    wait_for_spawn(bot).await?;
    let seen = || wire.lock().unwrap();
    let click = |pos: BlockPos, seq| {
        bot.write_packet(ServerboundUseItemOn {
            hand: InteractionHand::MainHand,
            block_hit: BlockHit {
                block_pos: pos,
                direction: Direction::Up,
                location: pos.center(),
                inside: false,
                world_border: false,
            },
            seq,
        });
    };
    let write = |front, line: &str| {
        bot.write_packet(ServerboundSignUpdate {
            pos: SIGN,
            lines: [line, "", "", ""].map(str::to_owned),
            is_front_text: front,
        })
    };
    bot.write_command_packet("give @s oak_sign");
    select(bot, "minecraft:oak_sign").await?;
    let ground = BlockPos::new(0, -61, 2);
    bot.look_at(ground.center());
    bot.wait_ticks(4).await;
    click(ground, 1);
    wait_for(bot, "no placement editor", || Ok(seen().editors == [true])).await?;
    write(true, "North");
    wait_for(bot, "missing front text", || Ok(seen().front == "North")).await?;
    bot.write_command_packet("tp @s 0.5 -60 4.5");
    wait_for(bot, "did not reach back of sign", || {
        Ok(bot.position()?.z > 4.0)
    })
    .await?;
    click(SIGN, 2);
    wait_for(
        bot,
        "no back editor",
        || Ok(seen().editors == [true, false]),
    )
    .await?;
    write(false, "South");
    wait_for(bot, "missing back text", || Ok(seen().back == "South")).await?;
    bot.write_command_packet("give @s honeycomb");
    select(bot, "minecraft:honeycomb").await?;
    click(SIGN, 3);
    wait_for(bot, "sign was not waxed", || Ok(seen().waxed)).await?;
    click(SIGN, 4);
    write(false, "Changed");
    super::input_barrier(bot).await?;
    {
        let sign = seen();
        ensure!(
            sign.editors.len() == 2 && sign.front == "North" && sign.back == "South",
            "waxed sign accepted edits"
        );
    }
    println!(
        "[{}] edited both faces and checked the waxed sign",
        bot.username()
    );

    bot.write_command_packet("give @s writable_book");
    let slot = select(bot, "minecraft:writable_book").await?;
    let edit = |title| {
        bot.write_packet(ServerboundEditBook {
            slot: (slot - 36) as u32,
            pages: ["One", "Two", "Three"].map(str::to_owned).into(),
            title,
        })
    };
    edit(None);
    wait_for(bot, "draft was not saved", || {
        Ok(bot.menu()?.slots()[slot]
            .get_component::<azalea::registry::item::components::WritableBookContent>()
            .is_some_and(|book| book.pages.len() == 3))
    })
    .await?;
    edit(Some("Journal".into()));
    select(bot, "minecraft:written_book").await?;
    bot.write_command_packet("data get entity @s SelectedItem");
    wait_for(bot, "no book data", || Ok(!seen().nbt.is_empty())).await?;
    {
        let nbt = &seen().nbt;
        for key in [
            "Journal",
            "author: \"alice\"",
            "One",
            "Two",
            "Three",
            "resolved: 1b",
        ] {
            ensure!(nbt.contains(key), "missing {key} in {nbt}");
        }
    }
    bot.write_packet(ServerboundUseItem {
        hand: InteractionHand::MainHand,
        seq: 5,
        y_rot: 0.0,
        x_rot: 0.0,
    });
    wait_for(bot, "book did not open", || Ok(seen().opened)).await?;
    bot.write_command_packet("setblock 2 -60 4 lectern");
    bot.write_command_packet("setblock 3 -60 4 comparator[facing=west]");
    bot.write_command_packet("setblock 4 -60 4 redstone_wire");
    let world = bot.world()?;
    let power = || {
        world
            .read()
            .get_block_state(BlockPos::new(4, -60, 4))?
            .to_trait()
            .get_property("power")
    };
    wait_for(bot, "missing comparator circuit", || {
        Ok(power() == Some("0"))
    })
    .await?;
    click(DESK, 6);
    wait_for(bot, "first page should supply 1", || {
        Ok(power() == Some("1") && bot.menu()?.slots()[slot].is_empty())
    })
    .await?;
    click(DESK, 7);
    wait_for(bot, "no lectern menu", || Ok(seen().menu != 0)).await?;
    let container_id = seen().menu;
    let button = |button_id| {
        bot.write_packet(ServerboundContainerButtonClick {
            container_id,
            button_id,
        })
    };
    for (page, signal) in [(0, "1"), (1, "8"), (2, "15")] {
        if page > 0 {
            button(2);
        }
        wait_for(bot, "page or comparator out of sync", || {
            Ok(seen().page == Some(page) && power() == Some(signal))
        })
        .await?;
    }
    button(3);
    wait_for(bot, "missing book or comparator still powered", || {
        Ok(power() == Some("0")
            && bot
                .menu()?
                .slots()
                .iter()
                .filter(|s| s.kind() == ItemKind::WrittenBook)
                .count()
                == 1)
    })
    .await?;
    println!(
        "[{}] signed and opened Journal, measured 1, 8, 15 and took the book back",
        bot.username()
    );
    Ok(())
}
