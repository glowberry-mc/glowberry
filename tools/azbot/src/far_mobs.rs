//! Summons entities where no player is, then looks for every one of them
//! after the server was killed: none lost and none twice.
use super::buckets::{wait_for, wait_for_spawn};
use azalea::{prelude::*, protocol::packets::game::ClientboundGamePacket as Packet};
use eyre::Result;
use std::{collections::BTreeMap, sync::Mutex};

/// Each spot's dimension, x and first UUID. The bot waits for the entities
/// at the first to unload. It saves straight after summoning the others.
const SPOTS: [(&str, i32, u32); 3] = [
    ("overworld", 2000, 11),
    ("overworld", 2400, 21),
    ("the_nether", 2000, 31),
];
/// The boat carries the cow, so a spot has five UUIDs.
const PER_SPOT: u32 = 5;

/// How often each UUID came into view since the bot last moved.
static SEEN: Mutex<BTreeMap<u32, u32>> = Mutex::new(BTreeMap::new());

pub(super) async fn handle(bot: Client, event: Event, restart: bool) -> Result<()> {
    match event {
        Event::Init => {
            let run = if restart {
                look(&bot).await
            } else {
                summon(&bot).await
            };
            if let Err(error) = run {
                eprintln!("[{}] far mobs failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => {
            if let Packet::AddEntity(add) = &*packet
                && add.uuid.as_u128() < 100
            {
                *SEEN
                    .lock()
                    .unwrap()
                    .entry(add.uuid.as_u128() as u32)
                    .or_default() += 1;
            }
        }
        Event::Disconnect(_) | Event::ConnectionFailed(_) => eyre::bail!("disconnected: {event:?}"),
        _ => {}
    }
    Ok(())
}

async fn summon(bot: &Client) -> Result<()> {
    wait_for_spawn(bot).await?;
    bot.write_command_packet("gamerule spawn_mobs false");
    for (dimension, x, first) in SPOTS {
        let at = format!(
            "execute in {dimension} positioned {x}.5 {} 8.5 run summon",
            height(dimension)
        );
        let common = |id: u32| format!("UUID:[I;0,0,0,{}],NoGravity:1b", first + id);
        for entity in [
            format!("pig ~ ~ ~ {{{},NoAI:1b,CustomName:\"far {x}\"}}", common(0)),
            format!(
                "item ~2 ~ ~ {{{},Item:{{id:\"minecraft:diamond\",count:3}}}}",
                common(1)
            ),
            format!(
                "oak_boat ~4 ~ ~ {{{},Passengers:[{{id:\"minecraft:cow\",{},NoAI:1b}}]}}",
                common(2),
                common(3)
            ),
            format!("chest_minecart ~18 ~ ~ {{{}}}", common(4)),
        ] {
            bot.write_command_packet(&format!("{at} {entity}"));
        }
        if first == SPOTS[0].2 {
            // Unloading runs once a second.
            bot.wait_ticks(50).await;
        }
    }
    bot.write_command_packet("save-all flush");
    bot.write_command_packet("tp @s 0.5 -50 40.5");
    // Commands run in order, so the save is on disk once the bot has moved.
    wait_for(bot, "the save did not finish", || {
        Ok(bot.position()?.z > 30.0)
    })
    .await?;
    println!(
        "Summoned {} entities far away",
        SPOTS.len() as u32 * PER_SPOT
    );
    Ok(())
}

/// Each entity has to come into view once per visit. The second round finds
/// what the first one's unload saved.
async fn look(bot: &Client) -> Result<()> {
    wait_for_spawn(bot).await?;
    bot.write_command_packet("gamemode creative");
    for round in 1..=2 {
        for (dimension, x, first) in SPOTS {
            SEEN.lock().unwrap().clear();
            bot.write_command_packet(&format!(
                "execute in {dimension} run tp @s {x}.5 {} 20.5",
                height(dimension)
            ));
            let all = first..first + PER_SPOT;
            let arrived = || {
                let seen = SEEN.lock().unwrap();
                all.clone().all(|id| seen.contains_key(&id))
            };
            // The Nether has to generate around the spot first.
            for _ in 0..200 {
                if arrived() {
                    break;
                }
                bot.wait_ticks(5).await;
            }
            // Leave time for a second copy to show up.
            bot.wait_ticks(25).await;
            let seen = SEEN.lock().unwrap().clone();
            eyre::ensure!(
                seen == all.map(|id| (id, 1)).collect(),
                "round {round}: {dimension} {x} has {seen:?}"
            );
        }
    }
    println!("Every far entity came back exactly once, twice over");
    Ok(())
}

/// Above the flat world's grass and the Nether's roof.
fn height(dimension: &str) -> i32 {
    if dimension == "the_nether" { 140 } else { -50 }
}
