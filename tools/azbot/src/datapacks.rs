//! Edits the pack run-e2e.sh writes while the server runs. The bot crafts
//! with its recipe, digs up a block with a table of the pack's, asks for its
//! predicate and uses its item modifier. It reloads and finds all of them
//! changed, then turns the pack off and finds them gone.
use azalea::{
    BlockPos,
    ecs::query::With,
    entity::metadata::{Item, ItemItem},
    prelude::*,
    protocol::packets::game::ClientboundGamePacket as Packet,
    registry::{
        builtin::{BlockKind, ItemKind},
        data::Enchantment,
        item::components::Enchantments,
    },
};
use azalea_inventory::operations::{ClickOperation, QuickMoveClick};
use std::sync::atomic::{AtomicBool, Ordering};

use super::recipe::{self, Book, display_for, place_recipe, wait_for};

const PACK: &str = "world/datapacks/bot/data/bot";

/// The table of vanilla's that the pack replaces.
const SAND: &str = "minecraft/loot_table/blocks/sand.json";

static KILLED: AtomicBool = AtomicBool::new(false);
static RESPAWNED: AtomicBool = AtomicBool::new(false);
static STARTED: AtomicBool = AtomicBool::new(false);

pub(super) async fn handle(
    bot: Client,
    event: Event,
    book: Book,
    restart: bool,
) -> eyre::Result<()> {
    recipe::listen(&book, &event);
    match event {
        Event::Spawn if !STARTED.swap(true, Ordering::Relaxed) => {
            if let Err(error) = run(&bot, &book, restart).await {
                eprintln!("Data packs failed: {error:#}");
                std::process::exit(1);
            }
            if restart {
                println!("Pack sword and damage type survived restart");
            } else {
                println!("Pack tag, recipe and loot followed an edit, a reload and a disable");
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => match &*packet {
            Packet::PlayerCombatKill(kill) => {
                println!("Pack death message {}", kill.message);
                KILLED.store(
                    kill.message.to_string().contains("death.attack.bot.zap"),
                    Ordering::Relaxed,
                );
            }
            Packet::Respawn(_) => RESPAWNED.store(true, Ordering::Relaxed),
            _ => {}
        },
        Event::Disconnect(_) | Event::ConnectionFailed(_) => std::process::exit(1),
        Event::Chat(message) => println!("{}", message.message()),
        _ => {}
    }
    Ok(())
}

async fn run(bot: &Client, book: &Book, restart: bool) -> eyre::Result<()> {
    bot.wait_ticks(10).await;
    if !restart {
        edits(bot, book).await?;
        bot.write_command_packet("datapack enable \"file/bot\"");
        wait_for(bot, "the pack did not come back", || {
            Ok(display_for(book, ItemKind::GoldIngot).is_some())
        })
        .await?;
        bot.write_command_packet("gamerule keep_inventory true");
        bot.write_command_packet("item replace entity @s weapon.mainhand with diamond_sword");
        bot.write_command_packet("enchant @s bot:keen 2");
    }
    let keen = Enchantment::Other(Box::new("bot:keen".into()));
    wait_for(bot, "missing Keen II sword", || {
        Ok(bot.menu()?.slots()[9..45].iter().any(|stack| {
            stack.kind() == ItemKind::DiamondSword
                && stack
                    .get_component::<Enchantments>()
                    .and_then(|list| list.levels.get(&keen))
                    == Some(&2)
        }))
    })
    .await?;
    bot.write_command_packet("damage @s 1000 bot:zap");
    wait_for(bot, "missing pack death message or respawn", || {
        Ok(KILLED.load(Ordering::Relaxed) && RESPAWNED.load(Ordering::Relaxed))
    })
    .await
}

async fn edits(bot: &Client, book: &Book) -> eyre::Result<()> {
    bot.write_command_packet("give @s dirt 2");
    bot.write_command_packet("recipe give @s bot:made");
    craft(bot, book, ItemKind::Emerald).await?;
    dig(bot, ItemKind::AmethystShard).await?;
    modify(bot, 3).await?;
    bot.write_command_packet("execute if predicate bot:lucky run give @s feather");
    holds(bot, ItemKind::Feather).await?;
    // The edit makes something else of the same tag and adds sticks to it. That
    // uses up the last of the dirt.
    std::fs::write(
        format!("{PACK}/tags/item/fuel.json"),
        r#"{"values":["dirt","stick"]}"#,
    )?;
    let recipe = format!("{PACK}/recipe/made.json");
    let edited = std::fs::read_to_string(&recipe)?.replace("emerald", "gold_ingot");
    std::fs::write(&recipe, edited)?;
    for (path, from, to) in [
        (SAND, "amethyst_shard", "quartz"),
        ("bot/item_modifier/more.json", "3", "5"),
        ("bot/predicate/lucky.json", "1", "0"),
    ] {
        let path = format!("{PACK}/../{path}");
        let edited = std::fs::read_to_string(&path)?.replace(from, to);
        std::fs::write(&path, edited)?;
    }
    bot.write_command_packet("reload");
    craft(bot, book, ItemKind::GoldIngot).await?;
    bot.write_command_packet("give @s stick");
    bot.write_command_packet("execute if items entity @s container.* #bot:fuel run give @s clock");
    holds(bot, ItemKind::Clock).await?;
    dig(bot, ItemKind::Quartz).await?;
    modify(bot, 5).await?;
    bot.write_command_packet("execute unless predicate bot:lucky run give @s flint");
    holds(bot, ItemKind::Flint).await?;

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
        bot.write_command_packet(&format!(
            "execute {test} predicate bot:lucky run give @s compass"
        ));
    }
    dig(bot, ItemKind::Sand).await?;
    bot.write_command_packet("give @s paper");
    holds(bot, ItemKind::Paper).await?;
    eyre::ensure!(
        !has(bot, ItemKind::Compass)?,
        "the tag or the predicate is still there"
    );
    Ok(())
}

/// Digs up the sand beside the bot by hand and picks up what it drops, which
/// can slide out of reach.
async fn dig(bot: &Client, drop: ItemKind) -> eyre::Result<()> {
    let feet = BlockPos::from(bot.position()?);
    let pos = BlockPos::new(feet.x + 1, feet.y, feet.z);
    bot.write_command_packet(&format!("setblock {} {} {} sand", pos.x, pos.y, pos.z));
    wait_for(bot, "no sand to dig", || {
        let state = bot.world()?.read().get_block_state(pos);
        Ok(state.map(BlockKind::from) == Some(BlockKind::Sand))
    })
    .await?;
    bot.mine(pos).await;
    // Azalea predicts the break locally. The drop confirms the server saw it.
    wait_for(bot, "sand did not drop the expected item", || {
        Ok(has(bot, drop)?
            || bot
                .nearest_entity_by::<&ItemItem, With<Item>>(|item: &ItemItem| {
                    item.0.kind() == drop
                })?
                .is_some())
    })
    .await?;
    bot.write_command_packet("tp @e[type=item] @s");
    holds(bot, drop).await
}

/// Puts a bone in the last hotbar slot and has the pack's modifier count it.
async fn modify(bot: &Client, count: i32) -> eyre::Result<()> {
    bot.write_command_packet("item replace entity @s hotbar.8 with bone");
    bot.write_command_packet("item modify entity @s hotbar.8 bot:more");
    wait_for(bot, &format!("there aren't {count} bones"), || {
        let stack = &bot.menu()?.slots()[44];
        Ok(stack.kind() == ItemKind::Bone && stack.count() == count)
    })
    .await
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
