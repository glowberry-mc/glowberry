//! Two visits. A forced chunk 4,000 blocks away moves items through a hopper
//! on both, and the first also searches for places and spreads the player.
use super::buckets::{wait_for, wait_for_spawn};
use azalea::{prelude::*, protocol::packets::game::ClientboundGamePacket as Packet};
use std::sync::Mutex;

static CHAT: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Waits for the first reply that `read` accepts.
async fn reply<T>(
    bot: &Client,
    command: &str,
    read: impl Fn(&str) -> Option<T>,
) -> eyre::Result<T> {
    CHAT.lock().unwrap().clear();
    bot.write_command_packet(command);
    // Searches run on a worker that may still be busy with chunks.
    for _ in 0..600 {
        if let Some(found) = CHAT.lock().unwrap().iter().find_map(|line| read(line)) {
            return Ok(found);
        }
        bot.wait_ticks(1).await;
    }
    eyre::bail!("{command}: {:?}", CHAT.lock().unwrap());
}

async fn expect(bot: &Client, command: &str, wanted: &str) -> eyre::Result<()> {
    reply(bot, command, |line| (line == wanted).then_some(())).await
}

/// How many items are in the far chest, which starts with one.
async fn moved(bot: &Client) -> eyre::Result<u32> {
    let test = "execute if items block 4000 200 4000 container.* minecraft:stone";
    reply(bot, test, |line| {
        if line == "Test failed" {
            return Some(0);
        }
        line.strip_prefix("Test passed. Count: ")?.parse().ok()
    })
    .await
}

async fn wait_for_items(bot: &Client, count: u32) -> eyre::Result<()> {
    for _ in 0..60 {
        if moved(bot).await? >= count {
            return Ok(());
        }
        bot.wait_ticks(10).await;
    }
    eyre::bail!("The far hopper stopped before {count}")
}

async fn first(bot: &Client) -> eyre::Result<()> {
    bot.write_command_packet("gamerule spawn_mobs false");
    expect(
        bot,
        "forceload add 4000 4000",
        "Marked chunk [250, 250] in minecraft:overworld to be force loaded",
    )
    .await?;
    for _ in 0..60 {
        let loaded = reply(bot, "execute if loaded 4000 200 4000", |line| match line {
            "Test passed" => Some(true),
            "Test failed" => Some(false),
            _ => None,
        });
        if loaded.await? {
            break;
        }
        bot.wait_ticks(10).await;
    }
    for command in [
        "setblock 4000 200 4000 chest{Items:[{Slot:0b,id:\"minecraft:stone\",count:1}]}",
        "setblock 4000 201 4000 hopper{Items:[{Slot:0b,id:\"minecraft:stone\",count:64},\
         {Slot:1b,id:\"minecraft:stone\",count:64},{Slot:2b,id:\"minecraft:stone\",count:64},\
         {Slot:3b,id:\"minecraft:stone\",count:64},{Slot:4b,id:\"minecraft:stone\",count:64}]}",
    ] {
        bot.write_command_packet(command);
    }
    wait_for_items(bot, 4).await?;
    // Vanilla's own answers for this seed.
    expect(
        bot,
        "execute positioned 0 64 0 run locate structure village_plains",
        "The nearest minecraft:village_plains is at [656, ~, -304] (723 blocks away)",
    )
    .await?;
    expect(
        bot,
        "execute positioned 0 64 0 run locate biome desert",
        "The nearest minecraft:desert is at [-1632, 64, -1632] (2307 blocks away)",
    )
    .await?;
    let from = bot.position()?;
    expect(
        bot,
        "spreadplayers -31.5 0.5 0 60 false @s",
        "Spread 1 entity/entities around -31.5, 0.5 with an average distance of 0.00 block(s) apart",
    )
    .await?;
    wait_for(bot, "The spread did not move the player", || {
        let to = bot.position()?;
        let inside = (to.x + 31.5).abs() <= 61. && (to.z - 0.5).abs() <= 61.;
        Ok(inside && (to.x, to.z) != (from.x, from.z))
    })
    .await
}

async fn second(bot: &Client) -> eyre::Result<()> {
    expect(
        bot,
        "forceload query",
        "A force loaded chunk was found in minecraft:overworld at: [250, 250]",
    )
    .await?;
    let before = moved(bot).await?;
    eyre::ensure!(before >= 4, "Only {before} items were saved");
    wait_for_items(bot, before + 3).await?;
    println!("A forced chunk kept its hopper running before and after the restart");
    Ok(())
}

pub(super) async fn handle(bot: Client, event: Event, restart: bool) -> eyre::Result<()> {
    match event {
        Event::Init => {
            let mut done = wait_for_spawn(&bot).await;
            if done.is_ok() {
                done = if restart {
                    second(&bot).await
                } else {
                    first(&bot).await
                };
            }
            if let Err(error) = done {
                eprintln!("Locations failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => {
            if let Packet::SystemChat(chat) = &*packet {
                let line = chat.content.to_string();
                println!("{line}");
                CHAT.lock().unwrap().push(line);
            }
        }
        Event::Disconnect(_) | Event::Death(_) | Event::ConnectionFailed(_) => {
            std::process::exit(1)
        }
        _ => {}
    }
    Ok(())
}
