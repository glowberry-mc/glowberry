//! Drinks an ominous bottle in a village, meets the first wave, restarts
//! with two raiders left and sees the raid through to its victory.
use super::buckets::{select, wait_for, wait_for_spawn};
use azalea::{
    ecs::query::With,
    entity::metadata::Pillager,
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket as Packet, c_boss_event::Operation, s_interact::InteractionHand,
        s_use_item::ServerboundUseItem,
    },
    registry::builtin::MobEffect,
};
use std::sync::Mutex;

#[derive(Clone, Copy)]
pub(super) enum Visit {
    Start,
    Return,
}

#[derive(Debug)]
struct Seen {
    omen: bool,
    hero: bool,
    title: String,
    progress: f32,
    /// Times the bar jumped to full, once for each wave.
    waves: u32,
}

static SEEN: Mutex<Seen> = Mutex::new(Seen {
    omen: false,
    hero: false,
    title: String::new(),
    progress: 0.,
    waves: 0,
});

const RAIDERS: &str = "@e[type=#minecraft:raiders]";

/// Waits up to a number of ticks, sending a command now and then.
async fn hold_out(
    bot: &Client,
    message: &str,
    ticks: usize,
    command: Option<&str>,
    ready: impl Fn(&Seen) -> bool,
) -> eyre::Result<()> {
    for _ in 0..ticks / 10 {
        if ready(&SEEN.lock().unwrap()) {
            return Ok(());
        }
        if let Some(command) = command {
            bot.write_command_packet(command);
        }
        bot.wait_ticks(10).await;
    }
    eyre::bail!("{message}")
}

async fn check(bot: &Client, visit: Visit) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    match visit {
        Visit::Start => {
            for command in [
                "gamerule spawn_mobs false",
                "difficulty easy",
                "effect give @s resistance infinite 4 true",
                "tp @s 8.5 -60 5.5 0 0",
                "setblock 8 -60 8 red_bed",
                "summon villager 11.5 -60 8.5 {NoAI:1b,Invulnerable:1b,Brain:{memories:{\"minecraft:home\":{value:{dimension:\"minecraft:overworld\",pos:[I;8,-60,8]}}}}}",
                "give @s ominous_bottle",
                "give @s diamond_sword",
            ] {
                bot.write_command_packet(command);
            }
            select(bot, "minecraft:ominous_bottle").await?;
            bot.write_packet(ServerboundUseItem {
                hand: InteractionHand::MainHand,
                seq: 1,
                y_rot: 0.,
                x_rot: 0.,
            });
            hold_out(bot, "no Raid Omen in the village", 100, None, |s| s.omen).await?;
            // The rest of its half minute is only a wait.
            bot.write_command_packet("effect clear @s raid_omen");
            bot.write_command_packet("effect give @s raid_omen 1");
            hold_out(bot, "no raid bar", 80, None, |s| !s.title.is_empty()).await?;
            hold_out(bot, "no first wave", 400, None, |s| s.waves == 1).await?;
            for command in [
                "execute as @e[type=pillager,limit=2] run tag @s add kept",
                // A stray in the village joins the wave. The bot earns its
                // Hero of the Village on this one.
                "summon pillager 8.5 -60 7.5 {NoAI:1b,Health:4f}",
            ] {
                bot.write_command_packet(command);
            }
            select(bot, "minecraft:diamond_sword").await?;
            // Raiders look around once a second.
            bot.wait_ticks(25).await;
            let mut hits = 0;
            while SEEN.lock().unwrap().progress > 0.99 {
                eyre::ensure!(hits < 20, "the bar never fell");
                hits += 1;
                if let Some(raider) = bot.nearest_entity_by::<(), With<Pillager>>(|_| true)? {
                    raider.look_at()?;
                    raider.attack();
                }
                bot.wait_ticks(14).await;
            }
            bot.write_command_packet("kill @e[type=#minecraft:raiders,tag=!kept]");
            wait_for(bot, "the bar does not count two raiders", || {
                Ok(SEEN.lock().unwrap().title.contains('2'))
            })
            .await?;
            println!("Omen called a raid and two raiders are left");
        }
        Visit::Return => {
            // A title or a wave of its own would mean the raiders were lost
            // or counted twice.
            hold_out(bot, "the raid did not come back", 200, None, |s| {
                s.title.contains('2')
            })
            .await?;
            bot.wait_ticks(60).await;
            {
                let seen = SEEN.lock().unwrap();
                eyre::ensure!(
                    seen.title.contains('2') && seen.waves == 0 && seen.progress < 0.9,
                    "the wave changed over the restart: {seen:?}"
                );
            }
            println!("The same two raiders came back after the restart");
            let kill = format!("kill {RAIDERS}");
            hold_out(bot, "the village never won", 1200, Some(&kill), |s| s.hero).await?;
            let waves = SEEN.lock().unwrap().waves;
            eyre::ensure!(waves == 2, "{waves} waves after the restart");
            println!("Won the raid after the restart");
        }
    }
    Ok(())
}

pub(super) async fn handle(bot: Client, event: Event, visit: Visit) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot, visit).await {
                eprintln!("Raid failed: {error:#} {:?}", SEEN.lock().unwrap());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => {
            let mut seen = SEEN.lock().unwrap();
            match &*packet {
                Packet::UpdateMobEffect(effect) => match effect.mob_effect {
                    MobEffect::RaidOmen => seen.omen = true,
                    MobEffect::HeroOfTheVillage => seen.hero = true,
                    _ => (),
                },
                Packet::BossEvent(event) => match &event.operation {
                    Operation::Add(add) => {
                        seen.title = add.name.to_string();
                        seen.progress = add.progress;
                    }
                    Operation::UpdateName(name) => seen.title = name.to_string(),
                    Operation::UpdateProgress(value) => {
                        if *value == 1. {
                            seen.waves += 1;
                        }
                        seen.progress = *value;
                    }
                    _ => (),
                },
                Packet::SystemChat(message) => println!("{}", message.content),
                _ => (),
            }
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Raid interrupted: {event:?}");
            std::process::exit(1);
        }
        _ => (),
    }
    Ok(())
}
