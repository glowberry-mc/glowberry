//! Environmental hits, the death screen and offhand death protection.
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering::Relaxed};

use super::buckets::{select, wait_for, wait_for_spawn};
use azalea::{
    core::direction::Direction,
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket as Packet,
        s_player_action::{Action, ServerboundPlayerAction},
    },
    registry::builtin::MobEffect,
};

static HITS: AtomicU8 = AtomicU8::new(0);
static EFFECTS: AtomicU8 = AtomicU8::new(0);
static DEATH: AtomicBool = AtomicBool::new(false);
static RESPAWN: AtomicBool = AtomicBool::new(false);

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot).await {
                eprintln!("Damage test failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => match &*packet {
            Packet::DamageEvent(hit) if hit.entity_id == bot.minecraft_id()? => {
                let world = bot.world()?;
                let world = world.read();
                for (bit, name) in [
                    "minecraft:cactus",
                    "minecraft:hot_floor",
                    "minecraft:fall",
                    "minecraft:drown",
                ]
                .into_iter()
                .enumerate()
                {
                    if world
                        .registries
                        .identifier_to_protocol_id("minecraft:damage_type", name.into())
                        == Some(hit.source_type_id)
                    {
                        HITS.fetch_or(1 << bit, Relaxed);
                        println!("Took {name} damage");
                    }
                }
            }
            Packet::PlayerCombatKill(kill) => {
                println!("Death message {}", kill.message);
                let text = kill.message.to_string();
                DEATH.store(
                    text.contains(&bot.username()) && text.contains("drowned"),
                    Relaxed,
                );
            }
            Packet::Respawn(_) => RESPAWN.store(true, Relaxed),
            Packet::EntityEvent(event)
                if event.event_id == 35 && event.entity_id.0 == bot.minecraft_id()?.0 =>
            {
                EFFECTS.fetch_or(8, Relaxed);
            }
            Packet::UpdateMobEffect(effect) => {
                let flag = match (
                    effect.mob_effect,
                    effect.data.amplifier,
                    effect.data.duration,
                ) {
                    (MobEffect::Regeneration, 1, 900) => 1,
                    (MobEffect::Absorption, 1, 100) => 2,
                    (MobEffect::FireResistance, 0, 800) => 4,
                    _ => 0,
                };
                EFFECTS.fetch_or(flag, Relaxed);
            }
            _ => {}
        },
        Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Damage test failed: {event:?}");
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    bot.write_command_packet("difficulty normal");
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("gamerule natural_health_regeneration false");
    bot.write_command_packet("tp @s 40.5 -60 40.5");
    bot.wait_ticks(65).await;
    bot.write_command_packet("setblock 42 -61 40 sand");
    bot.write_command_packet("setblock 42 -60 40 cactus");
    bot.write_command_packet("tp @s 42.5 -58 40.5");
    wait_for(bot, "no cactus hit", || Ok(HITS.load(Relaxed) & 1 != 0)).await?;
    bot.write_command_packet("setblock 44 -61 40 magma_block");
    bot.write_command_packet("tp @s 44.5 -60 40.5");
    wait_for(bot, "no magma hit", || Ok(HITS.load(Relaxed) & 2 != 0)).await?;
    bot.write_command_packet("tp @s 46.5 -47 40.5");
    wait_for(bot, "no fall hit", || Ok(HITS.load(Relaxed) & 4 != 0)).await?;
    bot.write_command_packet("fill 48 -60 39 50 -57 41 stone");
    bot.write_command_packet("fill 49 -60 40 49 -58 40 water");
    bot.write_command_packet("tp @s 49.5 -60 40.5");
    for _ in 0..55 {
        if RESPAWN.load(Relaxed) {
            break;
        }
        bot.wait_ticks(10).await;
    }
    eyre::ensure!(
        HITS.load(Relaxed) == 15 && DEATH.load(Relaxed) && RESPAWN.load(Relaxed),
        "missing drowning hit, death message or respawn"
    );
    bot.write_command_packet("give @s totem_of_undying");
    select(bot, "minecraft:totem_of_undying").await?;
    bot.write_packet(ServerboundPlayerAction {
        action: Action::SwapItemWithOffhand,
        pos: Default::default(),
        direction: Direction::Down,
        seq: 0,
    });
    bot.wait_ticks(65).await;
    eyre::ensure!(
        bot.menu()?.slots()[45].kind().to_string() == "minecraft:totem_of_undying",
        "empty offhand"
    );
    bot.write_command_packet("tp @s 46.5 -20 40.5");
    wait_for(bot, "missing totem animation or effects", || {
        Ok(EFFECTS.load(Relaxed) == 15
            && bot.health()? > 0.
            && !bot.menu()?.slots()[45].is_present())
    })
    .await?;
    println!("Offhand totem consumed, animation and all three effects received");
    Ok(())
}
