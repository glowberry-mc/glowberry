//! `--recipe`: the recipe book end to end. Picking up a log unlocks planks
//! with a toast, placing the recipe fills the 2x2 grid, the planks craft,
//! a shift-placed crafting table fills all four cells, placing with nothing
//! to hand gets a ghost, and `/recipe take` removes the entry.
//!
//! `--recipe-dump <file> <recipe folder>` instead gives every recipe in the
//! data generator's recipe folder, one `/recipe give` each, and writes every
//! entry the server sends, one per line, sorted, with display and group ids
//! normalised, so the dumps from Glowberry and vanilla can be diffed. One at a
//! time because this Azalea can't read smithing trim displays, and a single
//! `/recipe give @s *` packet would be lost whole. `<file>.ids` lists the
//! raw display ids beside each display.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use azalea::{
    prelude::*,
    protocol::{
        common::recipe::{RecipeDisplayData, SlotDisplayData},
        packets::game::{ClientboundGamePacket, c_recipe_book_add::Entry},
    },
    registry::builtin::ItemKind,
};
use azalea_inventory::operations::{ClickOperation, QuickMoveClick};

/// What the bot has heard about its recipe book.
#[derive(Default)]
pub struct Heard {
    /// Every entry by display id, with the flags it last arrived with.
    entries: BTreeMap<u32, Entry>,
    /// Entries that arrived in a `recipe_book_add` that didn't replace the book.
    added: Vec<Entry>,
    removed: Vec<u32>,
    ghosts: Vec<RecipeDisplayData>,
}

pub type Book = Arc<Mutex<Heard>>;

const PLACE_RECIPE: u8 = 39;
const SEEN_RECIPE: u8 = 48;

/// Records recipe book packets.
pub fn listen(book: &Book, event: &Event) {
    let Event::Packet(packet) = event else {
        return;
    };
    let mut heard = book.lock().expect("recipe book log");
    match &**packet {
        ClientboundGamePacket::RecipeBookAdd(add) => {
            if add.replace {
                heard.entries.clear();
            }
            for entry in &add.entries {
                heard.entries.insert(entry.contents.id, entry.clone());
                if !add.replace {
                    heard.added.push(entry.clone());
                }
            }
        }
        ClientboundGamePacket::RecipeBookRemove(remove) => {
            for id in &remove.recipes {
                heard.entries.remove(id);
                heard.removed.push(*id);
            }
        }
        ClientboundGamePacket::PlaceGhostRecipe(ghost) => heard.ghosts.push(ghost.recipe.clone()),
        _ => {}
    }
}

fn varint(out: &mut Vec<u8>, mut value: u32) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

/// Sends a raw packet after queued actions have gone out ahead of it.
pub(super) async fn send_raw(bot: &Client, id: u8, body: &[u8]) -> eyre::Result<()> {
    bot.wait_ticks(2).await;
    let mut packet = vec![id];
    packet.extend_from_slice(body);
    bot.with_raw_connection_mut(|mut connection| {
        connection
            .net_conn()
            .map(|net| net.write_raw(azalea::buf::Ctx::default(), &packet))
    })?
    .ok_or_else(|| eyre::eyre!("no connection"))??;
    Ok(())
}

pub(super) async fn place_recipe(bot: &Client, display: u32, shift: bool) -> eyre::Result<()> {
    // This Azalea sends a recipe identifier, but the packet takes a display id.
    let mut body = vec![0]; // the player's own inventory
    varint(&mut body, display);
    body.push(u8::from(shift));
    send_raw(bot, PLACE_RECIPE, &body).await
}

/// The display id and flags of the known crafting entry making `item`.
pub(super) fn display_for(book: &Book, item: ItemKind) -> Option<(u32, u8)> {
    let heard = book.lock().expect("recipe book log");
    heard.entries.values().find_map(|entry| {
        let result = match &entry.contents.display {
            RecipeDisplayData::Shapeless(display) => &display.result,
            RecipeDisplayData::Shaped(display) => &display.result,
            _ => return None,
        };
        let SlotDisplayData::ItemStack(result) = result else {
            return None;
        };
        (result.stack.kind == item).then_some((entry.contents.id, entry.flags))
    })
}

fn slot(bot: &Client, index: usize) -> eyre::Result<String> {
    let stack = &bot.menu()?.slots()[index];
    Ok(if stack.is_present() {
        format!("{} x{}", stack.kind(), stack.count())
    } else {
        "empty".into()
    })
}

pub(super) async fn wait_for(
    bot: &Client,
    what: &str,
    mut done: impl FnMut() -> eyre::Result<bool>,
) -> eyre::Result<()> {
    for _ in 0..100 {
        if done()? {
            return Ok(());
        }
        bot.wait_ticks(1).await;
    }
    eyre::bail!("{what}")
}

pub async fn handle(
    bot: Client,
    event: Event,
    book: Book,
    dump: Option<String>,
) -> eyre::Result<()> {
    listen(&book, &event);
    match event {
        Event::Spawn => {
            let result = match dump {
                Some(path) => dump_book(&bot, &book, &path).await,
                None => run(&bot, &book, false).await,
            };
            if let Err(err) = result {
                if let Ok(menu) = bot.menu() {
                    let slots: Vec<String> = menu
                        .slots()
                        .iter()
                        .enumerate()
                        .filter(|(_, s)| s.is_present())
                        .map(|(i, s)| format!("{i}: {} x{}", s.kind(), s.count()))
                        .collect();
                    eprintln!("[{}] slots {slots:?}", bot.username());
                }
                eprintln!("[{}] recipe test failed: {err:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] recipe test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => Ok(()),
    }
}

pub(super) async fn run(bot: &Client, book: &Book, pickup: bool) -> eyre::Result<()> {
    let name = bot.username();
    bot.wait_ticks(10).await;
    eyre::ensure!(
        display_for(book, ItemKind::OakPlanks).is_none(),
        "planks known before any log"
    );
    let (table, table_flags) = display_for(book, ItemKind::CraftingTable)
        .ok_or_else(|| eyre::eyre!("the crafting table recipe never unlocked"))?;
    eyre::ensure!(
        table_flags == 2,
        "crafting table came with flags {table_flags}, not highlight alone"
    );

    if pickup {
        bot.write_command_packet(
            r#"summon item ~ ~ ~ {PickupDelay:0s,Item:{id:"minecraft:oak_log",count:1}}"#,
        );
    } else {
        bot.write_command_packet("give @s oak_log 1");
    }
    wait_for(bot, "a log did not unlock oak planks", || {
        Ok(display_for(book, ItemKind::OakPlanks).is_some())
    })
    .await?;
    let (planks, flags) = display_for(book, ItemKind::OakPlanks).expect("just checked");
    eyre::ensure!(
        flags == 3,
        "planks came with flags {flags}, not toast and highlight"
    );
    println!("[{name}] oak log unlocked oak planks (display {planks}) with a toast");
    let mut seen = Vec::new();
    varint(&mut seen, planks);
    send_raw(bot, SEEN_RECIPE, &seen).await?;

    // The 2x2 grid: 0 is the result, 1 to 4 the grid.
    place_recipe(bot, planks, false).await?;
    wait_for(bot, "placing planks did not fill the grid", || {
        Ok(slot(bot, 1)? == "minecraft:oak_log x1" && slot(bot, 0)? == "minecraft:oak_planks x4")
    })
    .await?;
    let menu = bot
        .open_inventory()?
        .ok_or_else(|| eyre::eyre!("failed to open the inventory"))?;
    menu.click(ClickOperation::QuickMove(QuickMoveClick::Left { slot: 0 }));
    wait_for(bot, "the planks did not craft", || {
        Ok(bot.menu()?.slots()[9..45]
            .iter()
            .any(|s| s.count() == 4 && s.kind().to_string() == "minecraft:oak_planks"))
    })
    .await?;
    println!("[{name}] placed and crafted oak planks x4");

    // Shift places as many crafting tables as there are planks for: one.
    place_recipe(bot, table, true).await?;
    wait_for(
        bot,
        "placing the crafting table did not fill the grid",
        || {
            Ok(
                (1..5).all(|i| slot(bot, i).is_ok_and(|s| s == "minecraft:oak_planks x1"))
                    && slot(bot, 0)? == "minecraft:crafting_table x1",
            )
        },
    )
    .await?;
    menu.click(ClickOperation::QuickMove(QuickMoveClick::Left { slot: 0 }));
    wait_for(bot, "the crafting table did not craft", || {
        Ok(bot.menu()?.slots()[9..45]
            .iter()
            .any(|s| s.kind().to_string() == "minecraft:crafting_table"))
    })
    .await?;
    println!("[{name}] shift-placed and crafted a crafting table");

    // No planks left: the server answers with a ghost.
    place_recipe(bot, table, false).await?;
    wait_for(bot, "no ghost recipe for missing planks", || {
        Ok(!book.lock().expect("recipe book log").ghosts.is_empty())
    })
    .await?;
    println!("[{name}] missing planks showed a ghost recipe");

    bot.write_command_packet("recipe take @s minecraft:oak_planks");
    wait_for(bot, "/recipe take did not remove the planks entry", || {
        Ok(book.lock().expect("recipe book log").removed == [planks])
    })
    .await?;
    menu.close();
    println!("[{name}] /recipe take removed display {planks}; recipe book done");
    Ok(())
}

async fn dump_book(bot: &Client, book: &Book, args: &str) -> eyre::Result<()> {
    let (path, folder) = args
        .split_once('\n')
        .ok_or_else(|| eyre::eyre!("usage: --recipe-dump <file> <recipe folder>"))?;
    let mut ids: Vec<String> = std::fs::read_dir(folder)?
        .filter_map(|entry| {
            let name = entry.ok()?.file_name().into_string().ok()?;
            Some(format!("minecraft:{}", name.strip_suffix(".json")?))
        })
        .collect();
    ids.sort();
    bot.wait_ticks(10).await;
    for (i, id) in ids.iter().enumerate() {
        bot.write_command_packet(&format!("recipe give @s {id}"));
        // Leave room in the play packet budget for movement and batch replies.
        if i % 5 == 4 {
            bot.wait_ticks(1).await;
        }
    }
    bot.wait_ticks(60).await;
    let heard = book.lock().expect("recipe book log");
    let mut lines: Vec<(String, u32, u8)> = heard
        .entries
        .values()
        .map(|entry| {
            let c = &entry.contents;
            (
                format!(
                    "{:?} {:?} {:?}",
                    c.display, c.category, c.crafting_requirements
                ),
                c.group,
                entry.flags,
            )
        })
        .collect();
    lines.sort();
    // Group ids are the server's own; number them by first use instead.
    let mut groups = BTreeMap::new();
    let mut out = String::new();
    for (text, group, flags) in &lines {
        let label = if *group == 0 {
            0
        } else {
            let next = groups.len() + 1;
            *groups.entry(*group).or_insert(next)
        };
        out.push_str(&format!("{text} group={label} flags={flags}\n"));
    }
    std::fs::write(path, out)?;
    // The raw display ids beside each entry, for checking them separately.
    let ids: String = heard
        .entries
        .values()
        .map(|entry| format!("{} {:?}\n", entry.contents.id, entry.contents.display))
        .collect();
    std::fs::write(format!("{path}.ids"), ids)?;
    println!(
        "[{}] wrote {} entries to {path}",
        bot.username(),
        lines.len()
    );
    Ok(())
}
