//! The final item only arrives when both forks, the score and the Nether test passed.
//! A sheep is also teleported in view, then to the Nether ahead of the bot.
use super::buckets::{wait_for, wait_for_spawn};
use azalea::{
    Vec3,
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket as Packet, c_entity_position_sync::PositionPath,
    },
    registry::builtin::ItemKind,
};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

static STARTED: AtomicBool = AtomicBool::new(false);

const SHEEP: u128 = 77;
/// The sheep's network id and where the server last said it was.
static SEEN: Mutex<Option<(i32, Vec3)>> = Mutex::new(None);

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
        Event::Packet(packet) => {
            let mut seen = SEEN.lock().unwrap();
            match &*packet {
                Packet::AddEntity(add) if add.uuid.as_u128() == SHEEP => {
                    *seen = Some((add.id.0, add.position));
                }
                Packet::EntityPositionSync(sync) => {
                    if let Some((_, at)) = seen.as_mut().filter(|(id, _)| *id == sync.id.0)
                        && let PositionPath::Linear(position) = sync.position
                    {
                        *at = position;
                    }
                }
                _ => {}
            }
        }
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
        "execute in minecraft:the_nether run summon chicken 2 135 2 {Tags:[marker],NoAI:1b,NoGravity:1b}",
    ] {
        bot.write_command_packet(cmd);
    }
    bot.write_command_packet(&format!(
        "summon sheep ~ ~ ~3 {{UUID:[I;0,0,0,{SHEEP}],Tags:[sent],NoAI:1b,NoGravity:1b}}"
    ));
    wait_for(bot, "a sheep", || Ok(sheep().is_some())).await?;
    bot.write_command_packet("tp @e[tag=sent] ~ ~ ~20");
    wait_for(bot, "the sheep to move", || {
        let here = bot.position()?;
        Ok(sheep().is_some_and(|at| (at.z - here.z - 20.).abs() < 1.))
    })
    .await?;
    bot.write_command_packet("execute in the_nether run tp @e[tag=sent] 4 135 4");
    super::ghast::enter_nether(bot).await?;
    wait_for(bot, "the sheep in the Nether", || {
        Ok(sheep().is_some_and(|at| (at - Vec3::new(4.5, 135., 4.5)).length() < 0.1))
    })
    .await?;
    bot.write_command_packet(
        "execute if entity @e[tag=marker,distance=..8] if score found probe matches 2 run give @s emerald",
    );
    wait_for(bot, "emerald", || {
        Ok(bot.menu()?.slots()[9..45]
            .iter()
            .any(|stack| stack.kind() == ItemKind::Emerald))
    })
    .await
}

fn sheep() -> Option<Vec3> {
    SEEN.lock().unwrap().map(|(_, at)| at)
}
