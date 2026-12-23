//! Freezes the world, steps it and sprints, and times it with a stopwatch.
use super::buckets::{wait_for, wait_for_spawn};
use azalea::{prelude::*, registry::builtin::ItemKind};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

static STARTED: AtomicBool = AtomicBool::new(false);

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Spawn if !STARTED.swap(true, Ordering::Relaxed) => {
            if let Err(error) = run(&bot).await {
                eprintln!("Tick control failed: {error:#}");
                std::process::exit(1);
            }
            println!("Freeze, step, sprint, stopwatch and random verified");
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
    for command in [
        "gamerule spawn_mobs false",
        // A slime may have spawned already, with a long sprint to hunt in.
        "difficulty peaceful",
        "scoreboard objectives add probe dummy",
        // A diamond over the bot's head stays there while the world is frozen.
        "tick freeze",
        "execute at @s run summon item ~ ~6 ~ {Item:{id:\"minecraft:diamond\",count:1}}",
        "stopwatch create bot:real",
    ] {
        bot.write_command_packet(command);
    }
    retry(
        bot,
        &["execute if stopwatch bot:real 2.. run give @s clock"],
        ItemKind::Clock,
    )
    .await?;
    eyre::ensure!(
        !has(bot, ItemKind::Diamond)?,
        "the diamond fell in a frozen world"
    );
    bot.write_command_packet("tick step 3s");
    holds(bot, ItemKind::Diamond).await?;

    // Ten minutes in a few seconds, with the bot still connected after them.
    for command in [
        "tick unfreeze",
        "execute store result score before probe run time query gametime",
        "tick sprint 12000",
    ] {
        bot.write_command_packet(command);
    }
    retry(
        bot,
        &[
            "execute store result score now probe run time query gametime",
            "scoreboard players operation now probe -= before probe",
            "execute if score now probe matches 12000.. run give @s nether_star",
        ],
        ItemKind::NetherStar,
    )
    .await?;

    // The same start gives the same draw.
    for command in [
        "random reset bot:dice 7",
        "execute store result score first probe run random value 1..1000000 bot:dice",
        "random reset bot:dice 7",
        "execute store result score second probe run random value 1..1000000 bot:dice",
        "execute if score first probe = second probe run give @s gold_ingot",
    ] {
        bot.write_command_packet(command);
    }
    holds(bot, ItemKind::GoldIngot).await
}

/// Repeats the commands until they have given the bot something.
async fn retry(bot: &Client, commands: &[&str], reward: ItemKind) -> eyre::Result<()> {
    for _ in 0..120 {
        for command in commands {
            bot.write_command_packet(command);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        if has(bot, reward)? {
            return Ok(());
        }
    }
    eyre::bail!("no {reward}")
}

fn has(bot: &Client, kind: ItemKind) -> eyre::Result<bool> {
    let slots = bot.menu()?.slots();
    Ok(slots[9..45].iter().any(|stack| stack.kind() == kind))
}

async fn holds(bot: &Client, kind: ItemKind) -> eyre::Result<()> {
    wait_for(bot, &format!("no {kind}"), || has(bot, kind)).await
}
