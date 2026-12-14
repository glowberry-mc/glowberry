use super::buckets::{select, wait_for, wait_for_spawn};
use azalea::{
    ecs::query::With,
    entity::metadata::{AbstractCubeMobSize, Pig, Slime},
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket as Packet, s_interact::InteractionHand,
        s_use_item::ServerboundUseItem,
    },
    registry::builtin::{Attribute, MobEffect},
};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

static BOOST: AtomicBool = AtomicBool::new(false);
static SPEED: AtomicBool = AtomicBool::new(false);
static REFRESHES: AtomicUsize = AtomicUsize::new(0);
static REMOVED: AtomicUsize = AtomicUsize::new(0);

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot).await {
                eprintln!("Effects failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => match &*packet {
            Packet::UpdateAttributes(update) => {
                for value in &update.values {
                    match value.attribute {
                        Attribute::MaxHealth => BOOST.store(
                            value.base + value.modifiers.iter().map(|m| m.amount).sum::<f64>()
                                == 28.,
                            Relaxed,
                        ),
                        Attribute::MovementSpeed => {
                            let boosted = value
                                .modifiers
                                .iter()
                                .any(|m| m.amount == f64::from(0.2_f32));
                            SPEED.store(boosted, Relaxed);
                            if boosted {
                                REFRESHES.fetch_add(1, Relaxed);
                            }
                        }
                        _ => {}
                    }
                }
            }
            Packet::RemoveMobEffect(p) => match p.effect {
                MobEffect::Speed => {
                    REMOVED.fetch_or(1, Relaxed);
                }
                MobEffect::HealthBoost => {
                    REMOVED.fetch_or(2, Relaxed);
                }
                _ => {}
            },
            _ => {}
        },
        Event::Chat(message) => println!("{}", message.message()),
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Effects failed: {event:?}");
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    for cmd in [
        "difficulty peaceful",
        "gamerule spawn_mobs false",
        "give @s milk_bucket",
        "effect give @s health_boost 60 1",
    ] {
        bot.write_command_packet(cmd);
    }
    wait_for(bot, "Missing maximum health of 28", || {
        Ok(BOOST.load(Relaxed))
    })
    .await?;
    for (n, cmd) in ["effect give @s speed 30", "effect give @s speed 60"]
        .into_iter()
        .enumerate()
    {
        bot.write_command_packet(cmd);
        wait_for(bot, "Missing speed attribute", || {
            Ok(REFRESHES.load(Relaxed) > n)
        })
        .await?;
    }
    select(bot, "minecraft:milk_bucket").await?;
    bot.write_packet(ServerboundUseItem {
        hand: InteractionHand::MainHand,
        seq: 1,
        y_rot: 0.,
        x_rot: 0.,
    });
    wait_for(bot, "Milk did not reset effects and attributes", || {
        Ok(REMOVED.load(Relaxed) == 3 && !BOOST.load(Relaxed) && !SPEED.load(Relaxed))
    })
    .await?;
    bot.write_command_packet("difficulty normal");
    crate::spider::summoned::<Pig>(bot, "summon pig ~ ~ ~5 {NoAI:1b}").await?;
    bot.write_command_packet("effect give @e[type=pig] oozing 60");
    bot.wait_ticks(3).await;
    bot.write_command_packet("kill @e[type=pig]");
    wait_for(bot, "Expected two size 2 slimes", || {
        Ok(bot
            .nearest_entities_by::<&AbstractCubeMobSize, With<Slime>>(
                |size: &AbstractCubeMobSize| size.0 == 2,
            )?
            .len()
            == 2)
    })
    .await?;
    println!("Health Boost, Speed refresh, milk and Oozing passed");
    Ok(())
}
