//! Exercise consumption and sprint exhaustion over a survival connection.
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use azalea::{
    SprintDirection, WalkDirection,
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket as Packet, s_interact::InteractionHand,
        s_use_item::ServerboundUseItem,
    },
    registry::builtin::MobEffect,
};

use super::buckets::{select, wait_for, wait_for_spawn};

static SPEED: AtomicBool = AtomicBool::new(false);
static POISON: AtomicBool = AtomicBool::new(false);
static COOLDOWN: AtomicBool = AtomicBool::new(false);

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot).await {
                eprintln!("Consumption failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => match &*packet {
            Packet::UpdateMobEffect(p) if p.mob_effect == MobEffect::Speed => {
                SPEED.store(true, Relaxed)
            }
            Packet::UpdateMobEffect(p) if p.mob_effect == MobEffect::Poison => {
                POISON.store(true, Relaxed)
            }
            Packet::RemoveMobEffect(p) if p.effect == MobEffect::Speed => {
                SPEED.store(false, Relaxed)
            }
            Packet::RemoveMobEffect(p) if p.effect == MobEffect::Poison => {
                POISON.store(false, Relaxed)
            }
            Packet::Cooldown(p)
                if p.group.to_string() == "minecraft:chorus_fruit" && p.duration == 20 =>
            {
                COOLDOWN.store(true, Relaxed)
            }
            _ => {}
        },
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Consumption failed: {event:?}");
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    for command in [
        "difficulty normal",
        "gamerule spawn_mobs false",
        "gamerule natural_health_regeneration false",
        "give @s milk_bucket",
        "give @s honey_bottle",
        "give @s chorus_fruit",
        "effect give @s speed 60",
    ] {
        bot.write_command_packet(command);
    }
    let use_item = |seq| {
        bot.write_packet(ServerboundUseItem {
            hand: InteractionHand::MainHand,
            seq,
            y_rot: 0.,
            x_rot: 0.,
        })
    };
    let milk = select(bot, "minecraft:milk_bucket").await?;
    wait_for(bot, "No speed effect", || Ok(SPEED.load(Relaxed))).await?;
    use_item(1);
    wait_for(bot, "Milk did not clear speed and return a bucket", || {
        Ok(!SPEED.load(Relaxed)
            && bot.menu()?.slots()[milk].kind().to_string() == "minecraft:bucket")
    })
    .await?;
    bot.write_command_packet("effect give @s poison 60");
    let honey = select(bot, "minecraft:honey_bottle").await?;
    wait_for(bot, "No poison effect", || Ok(POISON.load(Relaxed))).await?;
    use_item(2);
    wait_for(
        bot,
        "Honey did not clear poison and return a bottle",
        || {
            Ok(!POISON.load(Relaxed)
                && bot.menu()?.slots()[honey].kind().to_string() == "minecraft:glass_bottle")
        },
    )
    .await?;
    select(bot, "minecraft:chorus_fruit").await?;
    let from = bot.position()?;
    use_item(3);
    wait_for(bot, "No chorus teleport and cooldown", || {
        Ok(COOLDOWN.load(Relaxed) && bot.position()? != from)
    })
    .await?;

    // Empty the saturation from both foods, then let exhaustion settle before sprinting.
    bot.write_command_packet("effect give @s hunger 30 255 true");
    wait_for(bot, "Saturation did not drain", || {
        Ok(bot.hunger()?.food < 20)
    })
    .await?;
    bot.write_command_packet("effect clear @s hunger");
    bot.wait_ticks(10).await;
    let food = bot.hunger()?.food;
    bot.set_direction(0., 0.)?;
    bot.sprint(SprintDirection::Forward);
    for _ in 0..120 {
        bot.wait_ticks(2).await;
        if bot.hunger()?.food < food {
            bot.walk(WalkDirection::None);
            println!("Milk, honey, chorus fruit and sprint exhaustion passed");
            return Ok(());
        }
    }
    eyre::bail!("Sprinting did not lower food")
}
