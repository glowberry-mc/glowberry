//! A tadpole grows up, a turtle egg hatches, a dolphin speeds a swimmer up
//! and a tamed nautilus carries its rider.
use super::{
    buckets::{select, wait_for, wait_for_spawn},
    ride::interact,
    spider::summoned,
};
use azalea::{
    ecs::query::With,
    entity::{
        ActiveEffects,
        metadata::{
            AbstractAgeableBaby, AbstractNautilusDash, Dolphin, Frog, FrogVariant, Nautilus,
            Tadpole, Tame, Turtle,
        },
    },
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket as Packet,
        s_player_command::{Action, ServerboundPlayerCommand},
        s_player_input::ServerboundPlayerInput,
    },
    registry::{builtin::MobEffect, data as variants},
};
use eyre::{Result, ensure};
use std::sync::atomic::{AtomicI32, Ordering::Relaxed};

static VEHICLE: AtomicI32 = AtomicI32::new(-1);

pub(super) async fn handle(bot: Client, event: Event) -> Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot).await {
                eprintln!("Sea life failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0)
        }
        Event::Packet(packet) => {
            if let Packet::SetPassengers(p) = &*packet
                && p.passengers.contains(&bot.minecraft_id()?)
            {
                VEHICLE.store(p.vehicle.0, Relaxed);
            }
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Sea life interrupted: {event:?}");
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

fn command(bot: &Client, action: Action, data: u32) -> Result<()> {
    bot.write_packet(ServerboundPlayerCommand {
        id: bot.minecraft_id()?,
        action,
        data,
    });
    Ok(())
}

async fn check(bot: &Client) -> Result<()> {
    wait_for_spawn(bot).await?;
    for setup in [
        "gamerule spawn_mobs false",
        "gamerule random_tick_speed 0",
        "effect give @s water_breathing infinite",
        "effect give @s resistance infinite 4",
        "tp @s 0.5 -60 0.5",
        // A tank for the swimmers, and a sand bed beside it for the eggs.
        "fill -6 -61 4 6 -54 24 glass",
        "fill -5 -60 5 5 -55 23 water",
        "fill 8 -61 0 10 -61 2 sand",
    ] {
        bot.write_command_packet(setup);
    }
    bot.wait_ticks(10).await;

    summoned::<Tadpole>(bot, "summon tadpole 0.5 -58 7.5 {Age:23900}").await?;
    let mut frog = None;
    for _ in 0..200 {
        frog = bot.nearest_entity_by::<(), With<Frog>>(|_| true)?;
        if frog.is_some() {
            break;
        }
        bot.wait_ticks(1).await;
    }
    let Some(frog) = frog else {
        eyre::bail!("the tadpole never grew up");
    };
    let variant = frog.component::<FrogVariant>()?.0.clone();
    ensure!(
        variant == variants::FrogVariant::Temperate,
        "{variant:?} frog in plains"
    );
    println!("A tadpole grew into a frog");

    // The last hour of the night is when every random tick counts.
    bot.write_command_packet("time set 21500");
    bot.write_command_packet("setblock 9 -60 1 turtle_egg[eggs=3,hatch=2]");
    bot.write_command_packet("gamerule random_tick_speed 2048");
    let hatchlings = || {
        bot.nearest_entities_by::<&AbstractAgeableBaby, With<Turtle>>(
            |baby: &AbstractAgeableBaby| baby.0,
        )
    };
    let hatched = wait_for(bot, "the eggs never hatched", || {
        Ok(hatchlings()?.len() == 3)
    })
    .await;
    bot.write_command_packet("gamerule random_tick_speed 0");
    hatched?;
    println!("Three turtles hatched");

    bot.write_command_packet("tp @s 0.5 -58 8.5 0 0");
    bot.wait_ticks(10).await;
    summoned::<Dolphin>(bot, "summon dolphin 0.5 -58 14.5").await?;
    let mut graced = false;
    for _ in 0..200 {
        // The client stops sprinting at every wall it touches.
        command(bot, Action::StartSprinting, 0)?;
        bot.wait_ticks(1).await;
        graced = bot
            .component::<ActiveEffects>()?
            .get(MobEffect::DolphinsGrace)
            .is_some();
        if graced {
            break;
        }
    }
    ensure!(graced, "no grace from the dolphin");
    command(bot, Action::StopSprinting, 0)?;
    bot.write_command_packet("kill @e[type=dolphin]");
    println!("A dolphin sped a swimmer up");

    let nautilus = summoned::<Nautilus>(bot, "summon nautilus 0.5 -58 10.5 {NoAI:1b}").await?;
    bot.write_command_packet("tp @s 0.5 -58 8.5 0 0");
    bot.write_command_packet("give @s pufferfish 64");
    bot.write_command_packet("give @s saddle");
    select(bot, "minecraft:pufferfish").await?;
    let tame = || -> Result<bool> { Ok(nautilus.component::<Tame>()?.0) };
    // One fish in three wins it over.
    for _ in 0..60 {
        if tame()? {
            break;
        }
        interact(bot, &nautilus)?;
        bot.wait_ticks(3).await;
    }
    ensure!(tame()?, "sixty pufferfish did not tame the nautilus");
    let saddle = select(bot, "minecraft:saddle").await?;
    interact(bot, &nautilus)?;
    wait_for(bot, "the saddle stayed in hand", || {
        Ok(bot.menu()?.slots()[saddle].count() == 0)
    })
    .await?;
    bot.write_command_packet("data merge entity @e[type=nautilus,limit=1] {NoAI:0b}");
    interact(bot, &nautilus)?;
    let id = nautilus.minecraft_id()?.0;
    wait_for(bot, "no seat on the nautilus", || {
        Ok(VEHICLE.load(Relaxed) == id)
    })
    .await?;
    let from = nautilus.position()?;
    bot.write_packet(ServerboundPlayerInput {
        forward: true,
        ..Default::default()
    });
    wait_for(bot, "the nautilus did not carry its rider", || {
        Ok(nautilus.position()?.distance_to(from) > 2.)
    })
    .await?;
    command(bot, Action::StartRidingJump, 100)?;
    wait_for(bot, "the nautilus did not dash", || {
        Ok(nautilus.component::<AbstractNautilusDash>()?.0)
    })
    .await?;
    let breath = bot
        .component::<ActiveEffects>()?
        .get(MobEffect::BreathOfTheNautilus)
        .is_some();
    ensure!(breath, "the rider was left holding their breath");
    println!("A tamed nautilus carried its rider and dashed");
    Ok(())
}
