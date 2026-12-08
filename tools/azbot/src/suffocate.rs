use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU32, Ordering},
};

use azalea::{
    BlockPos, prelude::*, protocol::packets::game::ClientboundGamePacket,
    registry::builtin::BlockKind,
};

use super::buckets::wait_for;

static TICKS: AtomicU32 = AtomicU32::new(0);
pub(super) type Hits = Arc<Mutex<Vec<(u32, bool)>>>;

pub(super) async fn handle(bot: Client, event: Event, hits: Hits) -> eyre::Result<()> {
    match event {
        Event::Spawn => {
            if let Err(error) = check(&bot, &hits).await {
                eprintln!("[{}] suffocation test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Tick => {
            TICKS.fetch_add(1, Ordering::Relaxed);
        }
        Event::Packet(packet) => {
            if let ClientboundGamePacket::DamageEvent(hit) = &*packet
                && hit.entity_id == bot.minecraft_id()?
            {
                let world = bot.world()?;
                let in_wall = world
                    .read()
                    .registries
                    .identifier_to_protocol_id("minecraft:damage_type", "minecraft:in_wall".into());
                hits.lock().unwrap().push((
                    TICKS.load(Ordering::Relaxed),
                    Some(hit.source_type_id) == in_wall
                        && hit.source_direct_id.0.is_none()
                        && hit.source_cause_id.0.is_none()
                        && hit.source_position.is_none(),
                ));
            }
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] suffocation test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client, hits: &Hits) -> eyre::Result<()> {
    bot.write_command_packet("difficulty normal");
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("tp @s 64.5 -60 40.5");
    // Prevent natural regeneration from masking some of the damage.
    bot.write_command_packet("effect give @s hunger 10 255 true");
    let head = BlockPos::new(64, -59, 40);
    let world = bot.world()?;
    let block = || world.read().get_block_state(head).map(BlockKind::from);
    wait_for(
        bot,
        "Suffocation plot did not load or hunger did not take effect",
        || Ok(bot.position()?.x > 64.0 && block().is_some() && bot.hunger()?.food <= 17),
    )
    .await?;
    bot.write_command_packet("effect clear @s hunger");
    let health = bot.health()?;

    // Glass at foot height keeps the player from ducking under the stone.
    bot.write_command_packet("setblock 64 -60 40 glass");
    bot.write_command_packet("setblock 64 -59 40 stone");
    wait_for(bot, "Stone did not deal three hits", || {
        Ok(hits.lock().unwrap().len() >= 3 && bot.health()? < health - 2.0)
    })
    .await?;
    bot.write_command_packet("setblock 64 -59 40 glass");
    wait_for(bot, "Glass did not replace the stone", || {
        Ok(block() == Some(BlockKind::Glass))
    })
    .await?;
    bot.wait_ticks(25).await;

    let hits = hits.lock().unwrap();
    eyre::ensure!(
        hits.len() == 3 && hits.iter().all(|&(_, in_wall)| in_wall),
        "expected three unsourced in-wall damage packets, got {hits:?}",
    );
    let gaps = [hits[1].0 - hits[0].0, hits[2].0 - hits[1].0];
    eyre::ensure!(
        gaps.iter().all(|gap| (8..=12).contains(gap)),
        "expected about 10 client ticks between hits, got {gaps:?}",
    );
    eyre::ensure!(
        bot.health()? == health - 3.0,
        "expected three 1 HP hits and unchanged health in glass, got {} HP",
        bot.health()?,
    );
    println!(
        "[{}] stone dealt three 1 HP in-wall hits with gaps of {gaps:?} client ticks. Glass dealt none in 25 ticks.",
        bot.username(),
    );
    Ok(())
}
