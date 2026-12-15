//! The final item only arrives when both forks, the score and the Nether test passed.
use super::buckets::{wait_for, wait_for_spawn};
use azalea::{prelude::*, registry::builtin::ItemKind};
use std::sync::atomic::{AtomicBool, Ordering};

static STARTED: AtomicBool = AtomicBool::new(false);

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Spawn if !STARTED.swap(true, Ordering::Relaxed) => {
            if let Err(error) = run(&bot).await {
                eprintln!("Execute failed: {error:#}");
                std::process::exit(1);
            }
            println!("Execute forks, tags, scores and Nether verified");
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

async fn run(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    for cmd in [
        "gamerule spawn_mobs false",
        "scoreboard objectives add probe dummy",
        "summon pig ~2 ~ ~ {NoAI:1b}",
        "summon pig ~4 ~ ~ {NoAI:1b}",
        "execute as @e[type=pig] at @s run summon cow ~ ~1 ~ {NoAI:1b}",
        "tag @e[type=cow] add fork",
        "execute store result score count probe if entity @e[tag=fork]",
        "execute if score count probe matches 2 as @e[type=pig] at @s positioned ~ ~1 ~ if entity @e[tag=fork,distance=..0.1] run scoreboard players add found probe 1",
    ] {
        bot.write_command_packet(cmd);
    }
    super::ghast::enter_nether(bot).await?;
    for cmd in [
        "execute in minecraft:the_nether run setblock 2 135 2 emerald_block",
        "execute in minecraft:the_nether if block 2 135 2 emerald_block if score found probe matches 2 run give @s emerald",
    ] {
        bot.write_command_packet(cmd);
    }
    wait_for(bot, "emerald", || {
        Ok(bot.menu()?.slots()[9..45]
            .iter()
            .any(|stack| stack.kind() == ItemKind::Emerald))
    })
    .await
}
