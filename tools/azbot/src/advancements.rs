//! A survival visit and a fresh connection after restarting on the same world.
use std::sync::Mutex;

use azalea::{
    FormattedText, prelude::*, protocol::packets::game::ClientboundGamePacket,
    registry::builtin::ItemKind,
};
use eyre::{Result, ensure};

use super::recipe::{self, Book, display_for, wait_for};

#[derive(Default)]
struct Heard {
    reset: bool,
    log: bool,
    table: bool,
    stone: bool,
    toast: bool,
    chat: usize,
}

static HEARD: Mutex<Heard> = Mutex::new(Heard {
    reset: false,
    log: false,
    table: false,
    stone: false,
    toast: false,
    chat: 0,
});

pub(super) async fn handle(bot: Client, event: Event, book: Book, restart: bool) -> Result<()> {
    recipe::listen(&book, &event);
    match event {
        Event::Spawn => {
            if let Err(error) = run(&bot, &book, restart).await {
                eprintln!("[{}] advancement test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => {
            let mut heard = HEARD.lock().unwrap();
            match &*packet {
                ClientboundGamePacket::UpdateAdvancements(update) => {
                    if update.should_reset {
                        *heard = Heard::default();
                        heard.reset = update.added.iter().any(|node| {
                            node.advancement.id.to_string() == "minecraft:recipes/root"
                        });
                    }
                    for added in &update.added {
                        let a = &added.advancement;
                        if a.id.to_string() == "minecraft:story/mine_stone" {
                            heard.toast = a.value.display.as_ref().is_some_and(|d| d.show_toast);
                        }
                    }
                    for (id, criteria) in &update.progress {
                        let done = criteria.values().any(|c| c.date.is_some());
                        match id.to_string().as_str() {
                            "minecraft:story/root" => heard.table = done,
                            "minecraft:recipes/building_blocks/oak_planks" => heard.log = done,
                            "minecraft:story/mine_stone" => heard.stone = done,
                            _ => {}
                        }
                    }
                }
                ClientboundGamePacket::SystemChat(chat) if matches!(&chat.content,FormattedText::Translatable(t) if t.key=="chat.type.advancement.task") => {
                    heard.chat += 1
                }
                _ => {}
            }
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] advancement test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn run(bot: &Client, book: &Book, restart: bool) -> Result<()> {
    wait_for(bot, "missing initial tree", || {
        Ok(HEARD.lock().unwrap().reset)
    })
    .await?;
    if restart {
        {
            let h = HEARD.lock().unwrap();
            ensure!(
                h.log && h.table && !h.stone && h.chat == 0,
                "wrong progress or repeated announcement on login"
            );
        }
        ensure!(
            display_for(book, ItemKind::CraftingTable).is_some(),
            "missing saved recipe book"
        );
        bot.write_command_packet("give @s oak_log 1");
        wait_for(bot, "another log never arrived", || {
            Ok(bot.menu()?.slots()[9..45]
                .iter()
                .any(|s| s.kind().to_string() == "minecraft:oak_log"))
        })
        .await?;
        bot.wait_ticks(6).await;
        ensure!(
            display_for(book, ItemKind::OakPlanks).is_none(),
            "the taken recipe came back"
        );
        println!(
            "[{}] saved progress and recipe removal survived restart",
            bot.username()
        );
    } else {
        recipe::run(bot, book, true).await?;
        {
            let h = HEARD.lock().unwrap();
            ensure!(
                h.log && h.table && h.toast && !h.stone,
                "missing log, crafting table or Stone Age display"
            );
        }
        bot.write_command_packet("advancement grant @s only minecraft:story/mine_stone");
        wait_for(bot, "missing grant or announcement", || {
            let h = HEARD.lock().unwrap();
            Ok(h.stone && h.chat == 1)
        })
        .await?;
        bot.write_command_packet("advancement revoke @s only minecraft:story/mine_stone");
        wait_for(bot, "missing revoke", || Ok(!HEARD.lock().unwrap().stone)).await?;
        println!("[{}] advancement granted and revoked", bot.username());
    }
    Ok(())
}
