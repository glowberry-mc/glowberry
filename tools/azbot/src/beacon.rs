use azalea::{
    BlockPos,
    prelude::*,
    protocol::packets::game::{ClientboundGamePacket, s_set_beacon::ServerboundSetBeacon},
    registry::builtin::MobEffect,
};
use azalea_inventory::operations::{ClickOperation, PickupClick};
use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};

use super::buckets::{wait_for, wait_for_spawn};

pub(super) async fn handle(bot: Client, event: Event, powers: Arc<AtomicU32>) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot, &powers).await {
                eprintln!("Beacon failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => {
            if let ClientboundGamePacket::UpdateMobEffect(effect) = &*packet {
                let bit = match (
                    effect.mob_effect,
                    effect.data.amplifier,
                    effect.data.duration,
                ) {
                    (MobEffect::Speed, 0, 220) => 1,
                    (MobEffect::ConduitPower, 0, 260) => 2,
                    _ => return Ok(()),
                };
                powers.fetch_or(bit, Ordering::Relaxed);
            }
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Beacon failed: {event:?}");
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client, powers: &AtomicU32) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    let feet = bot.position()?.to_block_pos_floor();
    bot.write_command_packet("fill ~1 ~-1 ~-1 ~3 ~-1 ~1 iron_block");
    bot.write_command_packet("setblock ~2 ~ ~ beacon");
    bot.write_command_packet("give @s diamond");
    // The first scan must finish before the next 80 tick base check.
    bot.wait_ticks(85).await;
    let menu = bot
        .open_container_at(BlockPos::new(feet.x + 2, feet.y, feet.z))
        .await?
        .ok_or_else(|| eyre::eyre!("beacon did not open"))?;
    let from = menu
        .slots()
        .and_then(|slots| {
            slots
                .iter()
                .position(|s| s.kind().to_string() == "minecraft:diamond")
        })
        .ok_or_else(|| eyre::eyre!("missing payment"))?;
    for slot in [u16::try_from(from)?, 0] {
        menu.click(ClickOperation::Pickup(PickupClick::Left {
            slot: Some(slot),
        }));
    }
    bot.write_packet(ServerboundSetBeacon {
        primary: Some(MobEffect::Speed as u32),
        secondary: None,
    });
    bot.wait_ticks(3).await;
    drop(menu);
    for _ in 0..50 {
        if powers.load(Ordering::Relaxed) & 1 != 0 {
            break;
        }
        bot.wait_ticks(2).await;
    }
    eyre::ensure!(powers.load(Ordering::Relaxed) & 1 != 0, "missing Speed");
    bot.write_command_packet("fill ~-6 ~ ~-2 ~-2 ~ ~2 prismarine");
    bot.write_command_packet("fill ~-5 ~-1 ~-1 ~-3 ~1 ~1 water");
    bot.write_command_packet("setblock ~-4 ~ ~ conduit[waterlogged=true]");
    bot.write_command_packet("setblock ~ ~ ~ water");
    wait_for(bot, "missing Conduit Power", || {
        Ok(powers.load(Ordering::Relaxed) & 2 != 0)
    })
    .await
}
