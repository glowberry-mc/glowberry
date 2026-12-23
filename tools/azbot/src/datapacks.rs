//! Edits the pack run-e2e.sh writes while the server runs. The bot crafts
//! with its recipe, reloads and crafts with the changed one, then turns the
//! pack off and finds that both the tag and the recipe have gone.
use azalea::{prelude::*, registry::builtin::ItemKind};
use azalea_inventory::operations::{ClickOperation, QuickMoveClick};
use std::sync::atomic::{AtomicBool, Ordering};

use super::recipe::{self, Book, display_for, place_recipe, wait_for};

const PACK: &str = "world/datapacks/bot/data/bot";

static STARTED: AtomicBool = AtomicBool::new(false);

pub(super) async fn handle(bot: Client, event: Event, book: Book) -> eyre::Result<()> {
    recipe::listen(&book, &event);
    match event {
        Event::Spawn if !STARTED.swap(true, Ordering::Relaxed) => {
            if let Err(error) = run(&bot, &book).await {
                eprintln!("Data packs failed: {error:#}");
                std::process::exit(1);
            }
            println!("Pack tag and recipe followed an edit, a reload and a disable");
            std::process::exit(0);
        }
        Event::Disconnect(_) | Event::Death(_) | Event::ConnectionFailed(_) => {
            std::process::exit(1)
        }
        Event::Chat(message) => println!("{}", message.message()),
        _ => {}
    }
    Ok(())
}

async fn run(bot: &Client, book: &Book) -> eyre::Result<()> {
    bot.wait_ticks(10).await;
    bot.write_command_packet("give @s dirt 2");
    bot.write_command_packet("recipe give @s bot:made");
    craft(bot, book, ItemKind::Emerald).await?;
    // The edit makes something else of the same tag and adds sticks to it. That
    // uses up the last of the dirt.
    std::fs::write(
        format!("{PACK}/tags/item/fuel.json"),
        r#"{"values":["dirt","stick"]}"#,
    )?;
    let recipe = format!("{PACK}/recipe/made.json");
    let edited = std::fs::read_to_string(&recipe)?.replace("emerald", "gold_ingot");
    std::fs::write(&recipe, edited)?;
    bot.write_command_packet("reload");
    craft(bot, book, ItemKind::GoldIngot).await?;
    bot.write_command_packet("give @s stick");
    bot.write_command_packet("execute if items entity @s container.* #bot:fuel run give @s clock");
    holds(bot, ItemKind::Clock).await?;

    bot.write_command_packet("datapack disable \"file/bot\"");
    wait_for(bot, "the recipe stayed in the book", || {
        Ok(display_for(book, ItemKind::GoldIngot).is_none())
    })
    .await?;
    // A tag that has gone is an error, so neither of these gives anything.
    for test in ["if", "unless"] {
        bot.write_command_packet(&format!(
            "execute {test} items entity @s container.* #bot:fuel run give @s compass"
        ));
    }
    bot.write_command_packet("give @s paper");
    holds(bot, ItemKind::Paper).await?;
    eyre::ensure!(!has(bot, ItemKind::Compass)?, "the tag is still there");
    Ok(())
}

/// Has the server lay the recipe for `item` out in the 2x2 grid and takes it.
async fn craft(bot: &Client, book: &Book, item: ItemKind) -> eyre::Result<()> {
    wait_for(bot, &format!("no recipe for {item} in the book"), || {
        Ok(display_for(book, item).is_some())
    })
    .await?;
    let (display, _) = display_for(book, item).expect("just checked");
    place_recipe(bot, display, false).await?;
    wait_for(bot, &format!("the grid doesn't make {item}"), || {
        Ok(bot.menu()?.slots()[0].kind() == item)
    })
    .await?;
    let menu = bot
        .open_inventory()?
        .ok_or_else(|| eyre::eyre!("failed to open the inventory"))?;
    menu.click(ClickOperation::QuickMove(QuickMoveClick::Left { slot: 0 }));
    holds(bot, item).await?;
    menu.close();
    Ok(())
}

fn has(bot: &Client, item: ItemKind) -> eyre::Result<bool> {
    let menu = bot.menu()?;
    Ok(menu.slots()[9..45].iter().any(|stack| stack.kind() == item))
}

async fn holds(bot: &Client, item: ItemKind) -> eyre::Result<()> {
    wait_for(bot, &format!("no {item}"), || has(bot, item)).await
}
