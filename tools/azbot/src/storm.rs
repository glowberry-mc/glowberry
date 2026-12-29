//! A rod pulse, living targets and snowfall, then a round trip in a storm.
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

use azalea::{
    BlockPos,
    ecs::query::With,
    entity::metadata::{Creeper, IsPowered, Pig, ZombifiedPiglin},
    prelude::*,
    protocol::packets::game::{ClientboundGamePacket, c_game_event::EventType},
    registry::builtin::{BlockKind, EntityKind},
    world::WorldName,
};
use eyre::{Result, ensure};

use super::buckets::{wait_for, wait_for_spawn};

static TRAP_FLASH: AtomicBool = AtomicBool::new(false);
static SURGE: AtomicBool = AtomicBool::new(false);
static WEATHER: Mutex<Vec<(EventType, f32)>> = Mutex::new(Vec::new());

pub(super) async fn handle(bot: Client, event: Event) -> Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot).await {
                eprintln!("[{}] storm test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => match &*packet {
            ClientboundGamePacket::AddEntity(entity)
                if entity.entity_type == EntityKind::LightningBolt =>
            {
                TRAP_FLASH.store(true, Ordering::Relaxed);
            }
            ClientboundGamePacket::UpdateAdvancements(update) => {
                if update.progress.values().any(|criteria| {
                    criteria
                        .get("lightning_rod_with_villager_no_fire")
                        .is_some_and(|progress| progress.date.is_some())
                }) {
                    SURGE.store(true, Ordering::Relaxed);
                }
            }
            ClientboundGamePacket::Respawn(_) => WEATHER.lock().unwrap().clear(),
            ClientboundGamePacket::GameEvent(event)
                if matches!(
                    event.event,
                    EventType::StartRaining
                        | EventType::StopRaining
                        | EventType::RainLevelChange
                        | EventType::ThunderLevelChange
                ) =>
            {
                WEATHER.lock().unwrap().push((event.event, event.param))
            }
            _ => {}
        },
        Event::Chat(message) => println!("[{}] chat: {}", bot.username(), message.message()),
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] storm test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client) -> Result<()> {
    use EventType::{RainLevelChange, StartRaining, ThunderLevelChange};

    wait_for_spawn(bot).await?;
    for command in [
        "gamerule spawn_mobs false",
        "gamerule fire_spread_radius_around_player 0",
        "gamerule random_tick_speed 0",
        "difficulty normal",
        "weather thunder 600s",
        "tp @s 2.5 -60 2.5",
        "setblock 8 -61 8 redstone_lamp",
        "setblock 8 -60 8 lightning_rod",
        "summon creeper 9 -60 8 {NoAI:1b}",
        "summon pig 7 -60 8 {NoAI:1b}",
        "summon villager 14 -60 8 {NoAI:1b}",
    ] {
        bot.write_command_packet(command);
    }
    let world = bot.world()?;
    let property = |pos, name: &str| {
        world
            .read()
            .get_block_state(pos)?
            .to_trait()
            .get_property(name)
    };
    let rod = BlockPos::new(8, -60, 8);
    let lamp = BlockPos::new(8, -61, 8);
    wait_for(bot, "rod or pig missing", || {
        Ok(property(rod, "powered").as_deref() == Some("false")
            && bot.nearest_entity_by::<(), With<Pig>>(|_| true)?.is_some())
    })
    .await?;
    // A nearby player springs the trap. Its flash must leave the pig alone.
    bot.write_command_packet("summon skeleton_horse 6 -60 8 {SkeletonTrap:1b}");
    wait_for(bot, "missing trap lightning", || {
        Ok(TRAP_FLASH.load(Ordering::Relaxed))
    })
    .await?;
    bot.write_command_packet("kill @e[type=skeleton]");
    bot.write_command_packet("kill @e[type=skeleton_horse]");
    // A command outside the pig's reach must not redirect to the nearby rod.
    bot.write_command_packet("summon lightning_bolt 8 -59 12");
    bot.wait_ticks(3).await;
    ensure!(
        property(rod, "powered").as_deref() == Some("false"),
        "command was redirected"
    );
    ensure!(
        bot.nearest_entity_by::<(), With<Pig>>(|_| true)?.is_some(),
        "cosmetic strike transformed pig"
    );
    bot.write_command_packet("summon lightning_bolt 8 -59 8 {visual:1b}");
    wait_for(bot, "rod did not power the lamp", || {
        Ok(property(rod, "powered").as_deref() == Some("true")
            && property(lamp, "lit").as_deref() == Some("true"))
    })
    .await?;
    wait_for(bot, "missing charged creeper or converted pig", || {
        Ok(bot
            .nearest_entity_by::<&IsPowered, With<Creeper>>(|power: &IsPowered| power.0)?
            .is_some()
            && bot
                .nearest_entity_by::<(), With<ZombifiedPiglin>>(|_| true)?
                .is_some()
            && bot.nearest_entity_by::<(), With<Pig>>(|_| true)?.is_none())
    })
    .await?;
    wait_for(bot, "rod stayed powered", || {
        Ok(property(rod, "powered").as_deref() == Some("false")
            && property(lamp, "lit").as_deref() == Some("false"))
    })
    .await?;
    wait_for(bot, "missing Surge Protector", || {
        Ok(SURGE.load(Ordering::Relaxed))
    })
    .await?;
    println!("Rod pulse, charged creeper, zombified piglin and Surge Protector observed");

    // The launcher makes the next chunk snowy plains.
    wait_for(bot, "snow plot did not load", || {
        Ok(world
            .read()
            .get_block_state(BlockPos::new(20, -61, 2))
            .is_some())
    })
    .await?;
    for command in [
        "fill 20 -61 2 27 -61 9 water",
        "gamerule max_snow_accumulation_height 3",
        "gamerule random_tick_speed 512",
    ] {
        bot.write_command_packet(command);
    }
    wait_for(bot, "no shoreline ice or accumulating snow", || {
        let ice = (20..=27).any(|x| {
            world
                .read()
                .get_block_state(BlockPos::new(x, -61, 2))
                .is_some_and(|state| BlockKind::from(state) == BlockKind::Ice)
        });
        let layers = (16..32).any(|x| {
            (10..16).any(|z| {
                matches!(
                    property(BlockPos::new(x, -60, z), "layers").as_deref(),
                    Some("2" | "3")
                )
            })
        });
        Ok(ice && layers)
    })
    .await?;
    bot.write_command_packet("gamerule random_tick_speed 0");
    println!("Shoreline ice and snow layers observed");
    // From clear skies the transition lasts just over 100 ticks.
    bot.wait_ticks(40).await;
    wait_for(bot, "storm did not build to full intensity", || {
        Ok(WEATHER
            .lock()
            .unwrap()
            .ends_with(&[(RainLevelChange, 1.0), (ThunderLevelChange, 1.0)]))
    })
    .await?;
    ensure!(
        WEATHER.lock().unwrap().contains(&(StartRaining, 0.0)),
        "missing rain transition"
    );
    bot.write_command_packet("execute in minecraft:the_nether run tp @s 0.5 128 0.5");
    wait_for(bot, "did not enter the Nether", || {
        Ok(bot.component::<WorldName>()?.to_string() == "minecraft:the_nether")
    })
    .await?;
    bot.wait_ticks(3).await;
    ensure!(WEATHER.lock().unwrap().is_empty(), "weather in the Nether");
    bot.write_command_packet("execute in minecraft:overworld run tp @s 2.5 -60 2.5");
    wait_for(bot, "storm missing on return", || {
        Ok(
            bot.component::<WorldName>()?.to_string() == "minecraft:overworld"
                && WEATHER.lock().unwrap().as_slice()
                    == [
                        (StartRaining, 0.0),
                        (RainLevelChange, 1.0),
                        (ThunderLevelChange, 1.0),
                    ],
        )
    })
    .await?;
    println!("Weather cleared in the Nether and resumed in the Overworld");
    Ok(())
}
