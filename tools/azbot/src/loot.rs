//! Compare a chest opened now with an identical unopened chest after a restart.
use super::{
    buckets::{select, wait_for, wait_for_spawn},
    storage::open,
};
use azalea::{
    BlockPos,
    prelude::*,
    registry::builtin::{BlockKind, ItemKind},
};
use eyre::{Result, ensure};

pub(super) async fn handle(bot: Client, event: Event, restart: bool) -> Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot, restart).await {
                eprintln!("[{}] loot test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            std::process::exit(1)
        }
        _ => Ok(()),
    }
}

async fn check(bot: &Client, restart: bool) -> Result<()> {
    wait_for_spawn(bot).await?;
    bot.write_command_packet("tp @s 40.5 -60 40.5");
    let pos = BlockPos::new(if restart { 38 } else { 42 }, -60, 40);
    wait_for(bot, "loot plot not loaded", || {
        Ok(bot.position()?.x > 40. && bot.world()?.read().get_block_state(pos).is_some())
    })
    .await?;
    if !restart {
        bot.write_command_packet("loot give @s loot charged_creeper/zombie");
        select(bot, "minecraft:zombie_head").await?;
        bot.write_command_packet("summon pig ~ ~ ~2 {NoAI:1b}");
        bot.write_command_packet("loot spawn ~ ~ ~ kill @e[type=pig,limit=1,sort=nearest]");
        select(bot, "minecraft:porkchop").await?;
        bot.write_command_packet("setblock 40 -60 42 chest");
        bot.write_command_packet("setblock 40 -60 43 diamond_ore");
        bot.write_command_packet("loot insert 40 -60 42 mine 40 -60 43 diamond_pickaxe");
        bot.wait_ticks(6).await;
        let menu = open(bot, BlockPos::new(40, -60, 42)).await?;
        ensure!(
            menu.slots().unwrap()[0].kind() == ItemKind::Diamond,
            "missing mined diamond"
        );
        drop(menu);
        bot.wait_ticks(4).await;
        for x in [38, 42] {
            bot.write_command_packet(&format!("setblock {x} -60 40 chest{{LootTable:'minecraft:chests/simple_dungeon',LootTableSeed:42L}}"));
        }
    }
    wait_for(bot, "seeded chest missing", || {
        Ok(bot
            .world()?
            .read()
            .get_block_state(pos)
            .map(BlockKind::from)
            == Some(BlockKind::Chest))
    })
    .await?;
    bot.wait_ticks(10).await;
    let menu = open(bot, pos).await?;
    let slots = menu.slots().unwrap();
    let contents = slots[..27]
        .iter()
        .map(|s| format!("{} {}", s.kind(), s.count()))
        .collect::<Vec<_>>()
        .join("\n");
    ensure!(
        slots[..27].iter().any(|s| s.kind() == ItemKind::NameTag),
        "missing seeded name tag"
    );
    if restart {
        ensure!(
            std::fs::read_to_string("loot-slots.txt")? == contents,
            "seeded chest changed"
        );
        println!("Unopened loot matched all 27 slots after restart");
    } else {
        std::fs::write("loot-slots.txt", contents)?;
    }
    Ok(())
}
