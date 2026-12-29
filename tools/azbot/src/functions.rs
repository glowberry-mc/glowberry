//! Drives the pack run-e2e.sh writes: a macro, a return value, a runaway
//! function, the tick tag and a schedule that outlives a restart.
use super::buckets::{wait_for, wait_for_spawn};
use azalea::{prelude::*, registry::builtin::ItemKind};
use std::sync::atomic::{AtomicBool, Ordering};

static STARTED: AtomicBool = AtomicBool::new(false);

pub(super) async fn handle(bot: Client, event: Event, restart: bool) -> eyre::Result<()> {
    match event {
        Event::Spawn if !STARTED.swap(true, Ordering::Relaxed) => {
            if let Err(error) = run(&bot, restart).await {
                eprintln!("Functions failed: {error:#}");
                std::process::exit(1);
            }
            println!(
                "{}",
                if restart {
                    "Scheduled function survived restart"
                } else {
                    "Macro, return, recursion limit and tick tag verified"
                }
            );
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

async fn run(bot: &Client, restart: bool) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    if restart {
        // The load tag put `late` back to 0, so only this server can set it.
        for _ in 0..30 {
            bot.write_command_packet(
                "execute if score late probe matches 1 run give @s nether_star",
            );
            if holds(bot, ItemKind::NetherStar, 1).await.is_ok() {
                return Ok(());
            }
        }
        eyre::bail!("the scheduled function never ran");
    }
    bot.write_command_packet("function bot:kit {item:\"emerald\",count:3}");
    holds(bot, ItemKind::Emerald, 3).await?;
    for command in [
        "execute store result score kit probe run function bot:kit {item:\"stick\",count:1}",
        "execute if score kit probe matches 7 run give @s diamond",
    ] {
        bot.write_command_packet(command);
    }
    holds(bot, ItemKind::Diamond, 1).await?;
    // Each call costs a command, as does the count.
    for command in [
        "function bot:runaway",
        "execute if score runaway probe matches 32768 run give @s gold_ingot",
    ] {
        bot.write_command_packet(command);
    }
    holds(bot, ItemKind::GoldIngot, 1).await?;
    // The commands above can finish before the tick tag has run 20 times.
    bot.write_command_packet("schedule function bot:check_ticks 20t");
    holds(bot, ItemKind::Clock, 1).await?;
    bot.write_command_packet("schedule function bot:late 10s");
    bot.write_command_packet("give @s paper");
    holds(bot, ItemKind::Paper, 1).await
}

async fn holds(bot: &Client, kind: ItemKind, count: i32) -> eyre::Result<()> {
    wait_for(bot, &format!("no {kind}"), || {
        Ok(bot.menu()?.slots()[9..45]
            .iter()
            .any(|stack| stack.kind() == kind && stack.count() == count))
    })
    .await
}
