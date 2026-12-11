//! The Timber mod through a vanilla client connection.

use std::sync::atomic::{AtomicBool, Ordering};

use azalea::{
    BlockPos, Vec3,
    buf::AzBuf,
    prelude::*,
    protocol::{
        common::recipe::{RecipeDisplayData, SlotDisplayData},
        packets::game::ClientboundGamePacket,
    },
    registry::{
        HolderSet,
        builtin::{BlockKind, ItemKind},
        item::components::Damage,
    },
};

use azalea_inventory::operations::{ClickOperation, QuickMoveClick};

use super::{
    buckets::{select, wait_for},
    recipe::send_raw,
};

static LEATHER_RECIPE: AtomicBool = AtomicBool::new(false);

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Spawn => {
            if let Err(error) = check(&bot).await {
                eprintln!("[{}] Timber test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => {
            if let ClientboundGamePacket::RecipeBookAdd(add) = &*packet
                && add.entries.iter().any(|entry| {
                    let RecipeDisplayData::Furnace(recipe) = &entry.contents.display else {
                        return false;
                    };
                    matches!(&recipe.ingredient, SlotDisplayData::Tag(tag)
                        if matches!(&tag.tag, HolderSet::Named { key, .. }
                            if key.to_string() == "timber:leather_ingredients"))
                        && matches!(&recipe.result, SlotDisplayData::ItemStack(result)
                            if result.stack.kind == ItemKind::Leather && result.stack.count == 1)
                })
            {
                LEATHER_RECIPE.store(true, Ordering::Relaxed);
            }
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] Timber test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client) -> eyre::Result<()> {
    let world = bot.world()?;
    let kind = |pos| world.read().get_block_state(pos).map(BlockKind::from);
    let name = bot.username();
    bot.wait_ticks(10).await;
    bot.write_command_packet("tp @s 32.5 -60 32.5");
    wait_for(bot, "Timber test area did not load", || {
        let feet = bot.position()?;
        Ok((feet.x - 32.5).abs() < 0.2
            && (feet.z - 32.5).abs() < 0.2
            && kind(BlockPos::new(34, -61, 32)) == Some(BlockKind::GrassBlock))
    })
    .await?;
    // The client can fall into the grass if it moves before the chunk arrives.
    bot.write_command_packet("tp @s 32.5 -60 32.5");
    wait_for(bot, "could not stand on the test area", || {
        Ok(bot.position()?.distance_to(Vec3::new(32.5, -60.0, 32.5)) < 0.2)
    })
    .await?;

    bot.write_command_packet("give @s iron_axe");
    let axe = select(bot, "minecraft:iron_axe").await?;
    let damage = || {
        let slots = bot.menu()?.slots();
        eyre::ensure!(slots[axe].kind() == ItemKind::IronAxe, "missing iron axe");
        Ok::<i32, eyre::Report>(slots[axe].get_component::<Damage>().map_or(0, |d| d.amount))
    };
    let logs = |x| [-60, -59, -58].map(|y| BlockPos::new(x, y, 32));
    let [base, upper, top] = logs(34);
    let leaves = BlockPos::new(34, -57, 32);
    bot.write_command_packet("fill 34 -60 32 34 -58 32 oak_log");
    bot.write_command_packet("setblock 34 -57 32 oak_leaves[distance=1,persistent=false]");
    wait_for(bot, "natural tree did not appear", || {
        Ok(logs(34)
            .into_iter()
            .all(|pos| kind(pos) == Some(BlockKind::OakLog))
            && kind(leaves) == Some(BlockKind::OakLeaves))
    })
    .await?;

    bot.set_crouching(true)?;
    bot.look_at(base.center());
    bot.wait_ticks(4).await;
    dig(bot, base).await?;
    wait_for(bot, "sneak break did not fell all three logs", || {
        Ok([base, upper, top]
            .into_iter()
            .all(|pos| kind(pos) == Some(BlockKind::Air)))
    })
    .await?;
    bot.write_command_packet("tp @s 34.5 -60 32.5");
    wait_for(
        bot,
        "the bot did not collect three logs and receive three points of axe wear",
        || {
            let logs: i32 = bot
                .menu()?
                .slots()
                .iter()
                .filter(|stack| stack.kind() == ItemKind::OakLog)
                .map(|stack| stack.count())
                .sum();
            Ok(logs == 3 && damage()? == 3)
        },
    )
    .await?;
    println!("[{name}] Timber felled three logs, collected oak_log x3 and wore the axe by 3");

    let [base, upper, top] = logs(36);
    bot.write_command_packet("fill 36 -60 32 36 -58 32 oak_log");
    wait_for(bot, "leafless pillar did not appear", || {
        Ok(logs(36)
            .into_iter()
            .all(|pos| kind(pos) == Some(BlockKind::OakLog)))
    })
    .await?;
    bot.look_at(base.center());
    bot.wait_ticks(4).await;
    dig(bot, base).await?;
    wait_for(
        bot,
        "pillar base did not break with one point of wear",
        || Ok(kind(base) == Some(BlockKind::Air) && damage()? == 4),
    )
    .await?;
    eyre::ensure!(
        kind(upper) == Some(BlockKind::OakLog) && kind(top) == Some(BlockKind::OakLog),
        "Timber felled the leafless pillar"
    );
    println!("[{name}] Timber left both upper logs of the leafless pillar");

    bot.set_crouching(false)?;
    bot.write_command_packet("give @s rotten_flesh");
    bot.write_command_packet("give @s coal");
    bot.write_command_packet("setblock 34 -60 34 furnace");
    wait_for(
        bot,
        "rotten flesh did not unlock Timber's leather recipe",
        || Ok(LEATHER_RECIPE.load(Ordering::Relaxed)),
    )
    .await?;
    println!("[{name}] rotten flesh unlocked Timber's leather recipe in the book");

    let furnace = BlockPos::new(34, -60, 34);
    wait_for(bot, "furnace did not appear", || {
        Ok(kind(furnace) == Some(BlockKind::Furnace))
    })
    .await?;
    bot.look_at(furnace.center());
    bot.wait_ticks(3).await;
    let menu = bot
        .open_container_at(furnace)
        .await?
        .ok_or_else(|| eyre::eyre!("furnace menu did not open"))?;
    let slots = menu
        .slots()
        .ok_or_else(|| eyre::eyre!("furnace menu closed"))?;
    for item in [ItemKind::Coal, ItemKind::RottenFlesh] {
        let slot = slots
            .iter()
            .position(|stack| stack.kind() == item)
            .ok_or_else(|| eyre::eyre!("missing {item}"))?;
        menu.click(ClickOperation::QuickMove(QuickMoveClick::Left {
            slot: u16::try_from(slot)?,
        }));
    }
    for _ in 0..65 {
        bot.wait_ticks(5).await;
        let slots = menu
            .slots()
            .ok_or_else(|| eyre::eyre!("furnace menu closed"))?;
        if slots[2].kind() == ItemKind::Leather && slots[2].count() == 1 {
            println!("[{name}] Timber's furnace recipe produced leather x1");
            return Ok(());
        }
    }
    eyre::bail!("furnace did not produce leather")
}

/// Azalea still sends the pre-26.3 finish action, which the server reads as
/// an abort. Use the current action id and let the server time the dig.
async fn dig(bot: &Client, pos: BlockPos) -> eyre::Result<()> {
    const PLAYER_ACTION: u8 = 41;
    let mut body = vec![0]; // start destroying
    pos.azalea_write(Default::default(), &mut body)?;
    body.extend([4, 0]); // west face, no local prediction
    send_raw(bot, PLAYER_ACTION, &body).await?;
    bot.wait_ticks(20).await;
    body[0] = 3; // stop destroying
    send_raw(bot, PLAYER_ACTION, &body).await
}
